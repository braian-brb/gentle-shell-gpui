//! The `gentle-shell.desktop-rpc/v1` server, fed by Claude Code's own records.
//!
//! The app asks a session about its subagents and background jobs with a
//! `/gentle:desktop <json>` prompt and reads the answer from a `setWidget`
//! request (widget key `gentle-desktop-rpc`, one JSON record per line). This
//! module builds those records from what Claude Code reports: `task_started` /
//! `task_updated` / `task_notification` for the task list, and the messages
//! carrying a `parent_tool_use_id` for a subagent's thread.
//!
//! Only the methods this bridge actually serves are advertised: there is no
//! per-subagent or per-job cancel, because Claude Code has none that this
//! bridge can reach.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The protocol this channel speaks, as the app's client checks it.
pub const SCHEMA: &str = "gentle-shell.desktop-rpc/v1";

/// The widget the app reads records from.
pub const WIDGET_KEY: &str = "gentle-desktop-rpc";

/// The prompt prefix the app sends a Desktop request in.
pub const PROMPT_COMMAND: &str = "/gentle:desktop";

/// Methods this bridge serves, and nothing else.
pub const METHODS: &[&str] = &[
    "capabilities",
    "get_snapshot",
    "list_subagents",
    "get_subagent_thread",
    "list_jobs",
    "get_job_output",
    "get_permission_mode",
    "set_permission_mode",
    // zanagsu: plan usage, read from the files zterm reads (`usage.rs`).
    "get_subscription_usage",
    "refresh_subscription_usage",
];

/// Events this bridge publishes.
pub const EVENTS: &[&str] = &["agents_update", "jobs_update", "rate_limit"];

/// One item of a subagent thread, in the protocol's own shape.
#[derive(Clone)]
enum Item {
    Text(String),
    Thinking(String),
    Tool {
        id: String,
        name: String,
        args: String,
        running: bool,
        is_error: bool,
        output: String,
    },
}

impl Item {
    fn value(&self) -> Value {
        match self {
            Self::Text(text) => json!({"kind": "text", "text": cut(text, 2000)}),
            Self::Thinking(text) => json!({"kind": "thinking", "text": cut(text, 2000)}),
            Self::Tool {
                name,
                args,
                running,
                is_error,
                output,
                ..
            } => json!({
                "kind": "tool",
                "name": name,
                "args": cut(args, 500),
                "running": running,
                "isError": is_error,
                "output": cut(output, 500),
            }),
        }
    }
}

/// Cut at `limit` characters, marking the cut the way the protocol does.
fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((index, _)) => format!("{}…", &text[..index]),
        None => text.to_string(),
    }
}

struct Agent {
    id: String,
    agent: String,
    /// zanagsu: the Agent call's `description`: the name zterm gives its pane.
    description: Option<String>,
    status: String,
    model: Option<String>,
    thread: Vec<Item>,
    turns: u64,
    tool_calls: u64,
    active_tool: Option<String>,
    total_tokens: u64,
    /// zanagsu: the first and last timestamps of its transcript (Unix ms).
    first_at: Option<u64>,
    last_at: Option<u64>,
    /// zanagsu: when its closing record says it ended (Unix ms), else when that record was read.
    ended_at: Option<u64>,
    /// zanagsu: each assistant message's usage (input, output, cache read) by
    /// message id: Claude Code writes one record per content block, each
    /// carrying the message's usage, so the last one of an id counts.
    usage: HashMap<String, (u64, u64, u64)>,
}

impl Agent {
    fn last_step(&self) -> &'static str {
        match self.status.as_str() {
            "done" => "completed",
            "failed" => "failed",
            "cancelled" => "cancelled",
            _ => "running",
        }
    }

    /// zanagsu: its last step in one line: the last tool call's `description`
    /// (else its command, path or pattern, else its name), or its last text.
    fn now(&self) -> Option<String> {
        self.thread.iter().rev().find_map(|item| match item {
            Item::Tool { name, args, .. } => {
                let args: Value = serde_json::from_str(args).unwrap_or(Value::Null);
                let subject = [
                    "description",
                    "command",
                    "file_path",
                    "pattern",
                    "url",
                    "prompt",
                ]
                .iter()
                .find_map(|key| args[*key].as_str().filter(|s| !s.trim().is_empty()));
                Some(match subject {
                    Some(subject) => first_line(subject),
                    None => name.clone(),
                })
            }
            Item::Text(text) if !text.trim().is_empty() => Some(first_line(text)),
            _ => None,
        })
    }

    fn value(&self) -> Value {
        let mut usage = json!({"total": self.total_tokens, "cost": 0.0});
        if !self.usage.is_empty() {
            let (input, output, cache) = self
                .usage
                .values()
                .fold((0, 0, 0), |sum, u| (sum.0 + u.0, sum.1 + u.1, sum.2 + u.2));
            usage = json!({
                "total": input + output + cache,
                "cost": 0.0,
                "input": input,
                "output": output,
                "cache": cache,
            });
        }
        let mut value = json!({
            "id": self.id,
            "agent": self.agent,
            "status": self.status,
            "model": self.model,
            "lastStep": self.last_step(),
            "turns": self.turns,
            "toolCalls": self.tool_calls,
            "activeTool": self.active_tool,
            "usage": usage,
        });
        if let Some(description) = &self.description {
            value["description"] = json!(description);
        }
        // zanagsu: one line of what it does now, for the strip above the composer.
        if let Some(now) = self.now() {
            value["now"] = json!(now);
        }
        if let Some(first) = self.first_at {
            value["startedAt"] = json!(first);
            // A running one's time runs to now, on the app's clock.
            if self.status != "running" {
                value["endedAt"] = json!(self.ended_at.or(self.last_at).unwrap_or(first));
            }
        }
        value
    }

    /// zanagsu: one record of its own transcript: its time span and, for an
    /// assistant message, its usage. `true` when either moved.
    fn track(&mut self, record: &Value) -> bool {
        let mut changed = false;
        if let Some(at) = record["timestamp"].as_str().and_then(iso_ms) {
            if self.first_at.is_none_or(|first| at < first) {
                self.first_at = Some(at);
                changed = true;
            }
            if self.last_at.is_none_or(|last| at > last) {
                self.last_at = Some(at);
                changed = true;
            }
        }
        let message = &record["message"];
        if record["type"] == "assistant"
            && let Some(id) = message["id"].as_str()
            && message["usage"].is_object()
        {
            let field = |name: &str| message["usage"][name].as_u64().unwrap_or(0);
            let usage = (
                field("input_tokens") + field("cache_creation_input_tokens"),
                field("output_tokens"),
                field("cache_read_input_tokens"),
            );
            changed |= self.usage.insert(id.to_string(), usage) != Some(usage);
        }
        changed
    }
}

/// zanagsu: an RFC 3339 UTC timestamp (`2026-12-01T10:20:30.123Z`) as Unix ms.
pub(crate) fn iso_ms(text: &str) -> Option<u64> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (y, m, d) = (date.next()??, date.next()??, date.next()??);
    let time = time.trim_end_matches('Z');
    let mut parts = time.splitn(3, ':');
    let (h, min) = (
        parts.next()?.parse::<i64>().ok()?,
        parts.next()?.parse::<i64>().ok()?,
    );
    let secs: f64 = parts.next()?.parse().ok()?;
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = (days * 86_400 + h * 3600 + min * 60) * 1000 + (secs * 1000.0).round() as i64;
    u64::try_from(ms).ok()
}

struct Job {
    id: String,
    label: String,
    status: String,
    started_at: u64,
    ended_at: Option<u64>,
    exit_code: Option<i32>,
    /// Where Claude Code writes this job's output.
    output_file: Option<String>,
    /// What the tool result itself said, when there was no file.
    said: String,
}

impl Job {
    fn value(&self) -> Value {
        json!({
            "id": self.id,
            "label": self.label,
            "status": self.status,
            "startedAt": self.started_at,
            "endedAt": self.ended_at,
            "exitCode": self.exit_code,
        })
    }
}

/// Everything the app can ask about: the subagents and the jobs Claude Code
/// reported, plus the sequence number its events carry.
#[derive(Default)]
pub struct Desktop {
    seq: u64,
    order: Vec<String>,
    agents: HashMap<String, Agent>,
    jobs: HashMap<String, Job>,
    /// Subagent: `tool_use` id -> the task id Claude Code filed it under.
    task_of_tool: HashMap<String, String>,
    /// A background command's `tool_use` id -> its job id.
    job_of_tool: HashMap<String, String>,
    /// The tool calls a top-level message opened, by id, so their results find
    /// their way back to what they started.
    started: HashMap<String, String>,
    /// zanagsu: a session `TaskStop` (`KillShell` before it) call -> the task
    /// it names, so its tool result ends that job.
    stops: HashMap<String, String>,
}

impl Desktop {
    /// Take one Claude Code record. `true` when the app's lists changed.
    pub fn observe(&mut self, record: &Value) -> bool {
        // zanagsu: a subagent's own transcript record (`agent_id` is the task
        // it is filed under) also moves its time span and usage.
        let tracked = record["agent_id"]
            .as_str()
            .and_then(|task| self.task_of_tool.get(task).cloned())
            .and_then(|id| self.agents.get_mut(&id))
            .is_some_and(|agent| agent.track(record));
        tracked
            | match record["type"].as_str() {
                Some("system") => self.system(record),
                Some("assistant") => self.assistant(record),
                Some("user") => self.result(record),
                // zanagsu: a turn's `result` ends no job: a background command
                // outlives the turn and ends with its `task_notification` or
                // the tool result of the `TaskStop` that stopped it.
                _ => false,
            }
    }

    fn system(&mut self, record: &Value) -> bool {
        match record["subtype"].as_str() {
            Some("task_started") => {
                let task_type = record["task_type"].as_str().unwrap_or_default();
                let tool_use_id = record["tool_use_id"].as_str().unwrap_or_default();
                let description = record["description"].as_str().unwrap_or_default();
                match task_type {
                    "local_agent" => {
                        let id = if tool_use_id.is_empty() {
                            record["task_id"].as_str().unwrap_or_default().to_string()
                        } else {
                            tool_use_id.to_string()
                        };
                        if self.agents.contains_key(&id) {
                            return false;
                        }
                        let agent = Agent {
                            id: id.clone(),
                            agent: record["subagent_type"]
                                .as_str()
                                .filter(|kind| !kind.is_empty())
                                .unwrap_or("subagent")
                                .to_string(),
                            description: Some(description.to_string()).filter(|d| !d.is_empty()),
                            status: "running".to_string(),
                            model: record["model"].as_str().map(str::to_string),
                            thread: Vec::new(),
                            turns: 0,
                            tool_calls: 0,
                            active_tool: None,
                            total_tokens: 0,
                            first_at: None,
                            last_at: None,
                            ended_at: None,
                            usage: HashMap::new(),
                        };
                        if let Some(task) = record["task_id"].as_str() {
                            self.task_of_tool.insert(task.to_string(), id.clone());
                        }
                        self.agents.insert(id.clone(), agent);
                        self.order.push(id);
                        true
                    }
                    _ => {
                        let id = record["task_id"].as_str().unwrap_or_default().to_string();
                        // zanagsu: a followed tab reads a subagent's notification
                        // as a job when it never saw the spawn; the subagent is
                        // already listed (from its metadata file), so no job.
                        if id.is_empty()
                            || self.jobs.contains_key(&id)
                            || self.agents.contains_key(&id)
                            || self.task_of_tool.contains_key(&id)
                        {
                            return false;
                        }
                        if !tool_use_id.is_empty() {
                            self.job_of_tool.insert(tool_use_id.to_string(), id.clone());
                        }
                        // zanagsu: the start the record names when it carries
                        // one, so a job the tab opens late shows its real span.
                        self.jobs.insert(
                            id.clone(),
                            Job {
                                id: id.clone(),
                                label: description.to_string(),
                                status: "running".to_string(),
                                started_at: record["timestamp"]
                                    .as_str()
                                    .and_then(iso_ms)
                                    .unwrap_or_else(now),
                                ended_at: None,
                                exit_code: None,
                                output_file: None,
                                said: String::new(),
                            },
                        );
                        self.order.push(id);
                        true
                    }
                }
            }
            Some("task_updated") => {
                let status = record["patch"]["status"].as_str().unwrap_or_default();
                // zanagsu: the end the record names when it carries one (the
                // record's own timestamp first, then the patch), in Unix ms
                // like every other end here.
                let ended = record["timestamp"]
                    .as_str()
                    .and_then(iso_ms)
                    .or_else(|| record["patch"]["end_time"].as_u64());
                self.close(
                    record["task_id"].as_str().unwrap_or_default(),
                    status,
                    ended,
                )
            }
            Some("task_notification") => {
                let status = record["status"].as_str().unwrap_or_default();
                let id = record["task_id"].as_str().unwrap_or_default();
                let file = record["output_file"].as_str().map(str::to_string);
                let summary = record["summary"].as_str().unwrap_or_default();
                // zanagsu: the notification's own timestamp is the job's end.
                let ended = record["timestamp"].as_str().and_then(iso_ms);
                if let Some(job) = self.jobs.get_mut(id) {
                    if let Some(file) = file {
                        job.output_file = Some(file);
                    }
                    job.exit_code = exit_code(summary).or(job.exit_code);
                    if !summary.is_empty() && job.said.is_empty() {
                        job.said = summary.to_string();
                    }
                }
                if let Some(agent) = self.agents.get_mut(id)
                    && let Some(usage) = record["usage"]["total_tokens"].as_u64()
                {
                    agent.total_tokens = usage;
                }
                self.close(id, status, ended)
            }
            _ => false,
        }
    }

    /// Move a task to its reported status; `true` when it moved.
    /// `ended`: the end's Unix ms, when the closing record names one.
    fn close(&mut self, id: &str, status: &str, ended: Option<u64>) -> bool {
        let status = match status {
            "completed" => "done",
            "failed" | "error" => "failed",
            "killed" | "cancelled" | "canceled" | "stopped" => "cancelled",
            _ => return false,
        };
        let ended_at = ended.or_else(|| Some(now()));
        let agent_id = self
            .task_of_tool
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_string());
        let mut moved = false;
        if let Some(agent) = self.agents.get_mut(&agent_id) {
            agent.status = status.to_string();
            agent.active_tool = None;
            // zanagsu: a second closing record that names no end (read again
            // when a tab opens) keeps the end the first one gave.
            agent.ended_at = ended.or(agent.ended_at).or(ended_at);
            moved = true;
        }
        // zanagsu: a job opened under the same id (a notification read before
        // its subagent was listed) ends with it.
        if let Some(job) = self.jobs.get_mut(id) {
            job.status = status.to_string();
            // zanagsu: the notification read again when Claude Code takes it
            // into a turn (its queue entry already ended the job) keeps the
            // first end.
            job.ended_at = job.ended_at.or(ended_at);
            moved = true;
        }
        moved
    }

    /// A message: a subagent's when it carries `parent_tool_use_id`, the
    /// session's own otherwise.
    fn assistant(&mut self, record: &Value) -> bool {
        let parent = record["parent_tool_use_id"]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                record["agent_id"]
                    .as_str()
                    .and_then(|task| self.task_of_tool.get(task).cloned())
            });
        let content = &record["message"]["content"];
        let Some(blocks) = content.as_array() else {
            return false;
        };
        if parent.is_none() {
            for block in blocks.iter().filter(|block| block["type"] == "tool_use") {
                let name = block["name"].as_str().unwrap_or_default();
                if !matches!(name, "TaskStop" | "KillShell" | "KillBash") {
                    continue;
                }
                let input = &block["input"];
                if let (Some(call), Some(task)) = (
                    block["id"].as_str(),
                    input["task_id"].as_str().or(input["shell_id"].as_str()),
                ) {
                    self.stops.insert(call.to_string(), task.to_string());
                }
            }
        }
        let Some(id) = parent.filter(|id| self.agents.contains_key(id)) else {
            return false;
        };
        let mut changed = false;
        for block in blocks {
            let text = match block["type"].as_str() {
                Some("text") => Item::Text(block["text"].as_str().unwrap_or_default().to_string()),
                Some("thinking") => {
                    Item::Thinking(block["thinking"].as_str().unwrap_or_default().to_string())
                }
                Some("tool_use") => {
                    let call = block["id"].as_str().unwrap_or_default().to_string();
                    self.started.insert(call.clone(), id.clone());
                    Item::Tool {
                        id: call,
                        name: block["name"].as_str().unwrap_or_default().to_string(),
                        args: block["input"].to_string(),
                        running: true,
                        is_error: false,
                        output: String::new(),
                    }
                }
                _ => continue,
            };
            let Some(agent) = self.agents.get_mut(&id) else {
                return changed;
            };
            if let Item::Tool { name, .. } = &text {
                agent.tool_calls += 1;
                agent.active_tool = Some(name.clone());
            }
            agent.thread.push(text);
            changed = true;
        }
        if let Some(agent) = self.agents.get_mut(&id) {
            agent.turns += 1;
        }
        changed
    }

    /// A tool result, and with it the end of a subagent or the first output of
    /// a background job.
    fn result(&mut self, record: &Value) -> bool {
        let content = &record["message"]["content"];
        let Some(blocks) = content.as_array() else {
            return false;
        };
        let parent = record["parent_tool_use_id"]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                record["agent_id"]
                    .as_str()
                    .and_then(|task| self.task_of_tool.get(task).cloned())
            });
        let mut changed = false;
        // The spawn prompt and any plain text the subagent said itself.
        if let Some(agent) = parent
            .clone()
            .and_then(|id| self.agents.get_mut(&id))
            .filter(|_| blocks.iter().all(|block| block["type"] != "tool_result"))
        {
            for block in blocks.iter().filter(|block| block["type"] == "text") {
                let text = block["text"].as_str().unwrap_or_default();
                if !text.trim().is_empty() {
                    agent.thread.push(Item::Text(text.to_string()));
                    changed = true;
                }
            }
        }
        for block in blocks.iter().filter(|block| block["type"] == "tool_result") {
            let call = block["tool_use_id"].as_str().unwrap_or_default();
            let text = tool_text(&block["content"]);
            let failed = block["is_error"].as_bool().unwrap_or(false);
            // Inside a subagent: the item it closes.
            let owner = self.started.get(call).cloned().or(parent.clone());
            if let Some(agent) = owner.and_then(|id| self.agents.get_mut(&id)) {
                if let Some(Item::Tool {
                    running,
                    is_error,
                    output,
                    ..
                }) = agent
                    .thread
                    .iter_mut()
                    .find(|item| matches!(item, Item::Tool { id, .. } if id == call))
                {
                    *running = false;
                    *is_error = failed;
                    *output = text.clone();
                }
                agent.active_tool = None;
                changed = true;
            }
            // The session's own message: it closes the subagent or the job the
            // tool call started.
            if parent.is_none() {
                // zanagsu: a background subagent's tool result comes right
                // away ("Async agent launched…", status async_launched): it
                // only says the subagent started. Its end comes later (its
                // task notification, its transcript); closing it here showed
                // it done while it still ran.
                let launched = ["toolUseResult", "tool_use_result"].iter().any(|key| {
                    record[key]["status"] == "async_launched" || record[key]["isAsync"] == true
                }) || text.trim_start().starts_with("Async agent launched");
                if !launched
                    && let Some(id) = self.task_of_tool.get(call).cloned()
                    && let Some(agent) = self.agents.get_mut(&id)
                {
                    agent.status = if failed { "failed" } else { "done" }.to_string();
                    agent.active_tool = None;
                    // zanagsu: its end, as `close` stamps it, so its row
                    // lingers its seconds instead of leaving at once.
                    if agent.ended_at.is_none() {
                        agent.ended_at = record["timestamp"]
                            .as_str()
                            .and_then(iso_ms)
                            .or_else(|| Some(now()));
                    }
                    changed = true;
                }
                // zanagsu: the stop's own result ends the job it names.
                if let Some(task) = self.stops.remove(call)
                    && !failed
                {
                    let task = ["toolUseResult", "tool_use_result"]
                        .iter()
                        .find_map(|key| record[key]["task_id"].as_str())
                        .map_or(task, str::to_string);
                    let ended = record["timestamp"].as_str().and_then(iso_ms);
                    changed |= self.close(&task, "killed", ended);
                }
                if let Some(id) = self.job_of_tool.get(call).cloned()
                    && let Some(job) = self.jobs.get_mut(&id)
                    && job.said.is_empty()
                {
                    job.said = text;
                    changed = true;
                }
            }
        }
        changed
    }

    /// What a list event is about: identity, status and the step a row shows.
    /// A message moving a thread is not a list change. zanagsu: the tokens
    /// count by the thousand, so each record of a running subagent does not
    /// publish (and redraw) the lists again.
    pub fn change_marker(&self) -> String {
        let agents: Vec<String> = self
            .order
            .iter()
            .filter_map(|id| self.agents.get(id))
            .map(|agent| {
                format!(
                    "{}:{}:{}:{}:{}:{}",
                    agent.id,
                    agent.status,
                    agent.last_step(),
                    agent.active_tool.as_deref().unwrap_or(""),
                    agent.now().unwrap_or_default(),
                    agent.usage.values().map(|u| u.1).sum::<u64>() / 1000
                )
            })
            .collect();
        let jobs: Vec<String> = self
            .order
            .iter()
            .filter_map(|id| self.jobs.get(id))
            .map(|job| format!("{}:{}:{:?}", job.id, job.status, job.exit_code))
            .collect();
        format!("{}{}", agents.join(","), jobs.join(","))
    }

    /// The `capabilities` answer: what is really served here.
    pub fn capabilities() -> Value {
        json!({
            "methods": METHODS,
            "events": EVENTS,
            "schema": SCHEMA,
            "command": PROMPT_COMMAND,
            "widget": WIDGET_KEY,
        })
    }

    /// Every subagent, in the order Claude Code started them.
    pub fn subagents(&self) -> Value {
        json!({"agents": self.ordered_agents()})
    }

    /// zanagsu: the running ones first, each group in start order.
    fn ordered_agents(&self) -> Vec<Value> {
        let mut agents: Vec<&Agent> = self
            .order
            .iter()
            .filter_map(|id| self.agents.get(id))
            .collect();
        agents.sort_by_key(|agent| agent.status != "running");
        agents.into_iter().map(Agent::value).collect()
    }

    /// Every background job, in the order Claude Code started them.
    pub fn jobs(&self) -> Value {
        let jobs: Vec<Value> = self
            .order
            .iter()
            .filter_map(|id| self.jobs.get(id))
            .map(Job::value)
            .collect();
        json!({"jobs": jobs})
    }

    /// One subagent's thread; `None` when the id is not one of ours.
    pub fn thread(&self, id: &str) -> Option<Value> {
        let agent = self.agents.get(id)?;
        let items: Vec<Value> = agent.thread.iter().map(Item::value).collect();
        Some(json!({
            "id": agent.id,
            "version": agent.thread.len() as u64,
            "items": items,
            "dropped": 0,
            "truncated": false,
        }))
    }

    /// One job's tail: the file Claude Code wrote, or what the tool result
    /// said when there was none.
    pub fn output(&self, id: &str) -> Option<(Value, String, bool)> {
        let job = self.jobs.get(id)?;
        let mut truncated = false;
        let text = match job
            .output_file
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
        {
            Some(text) => {
                let lines: Vec<&str> = text.lines().collect();
                truncated = lines.len() > 20;
                let tail = if truncated {
                    lines[lines.len() - 20..].join("\n")
                } else {
                    lines.join("\n")
                };
                strip_control(&tail)
            }
            None => job.said.clone(),
        };
        Some((job.value(), text, truncated))
    }

    /// `get_snapshot`: the channel's baseline. Only what this bridge serves:
    /// no session sections (the permission state is the bridge's own, and the
    /// two permission methods are answered by `bridge.rs`).
    pub fn snapshot(&mut self) -> Value {
        json!({"sequence": self.seq, "state": {}})
    }

    /// An event record, with its sequence advanced.
    pub fn event(&mut self, name: &str, data: Value) -> Value {
        self.seq += 1;
        json!({"schema": SCHEMA, "kind": "event", "seq": self.seq, "event": name, "data": data})
    }

    /// Answer one inner Desktop request: its data, or an error code and text.
    pub fn answer(&mut self, request: &Value) -> Result<Value, (String, String)> {
        let method = request["method"].as_str().unwrap_or_default();
        let params = &request["params"];
        match method {
            "capabilities" => Ok(Desktop::capabilities()),
            "get_snapshot" => Ok(self.snapshot()),
            "list_subagents" => Ok(self.subagents()),
            "list_jobs" => Ok(self.jobs()),
            "get_subscription_usage" | "refresh_subscription_usage" => {
                Ok(json!({"providers": crate::usage::providers()}))
            }
            "get_subagent_thread" => {
                let id = params["id"].as_str().unwrap_or_default();
                self.thread(id)
                    .ok_or_else(|| ("not_found".to_string(), format!("no subagent {id}")))
            }
            "get_job_output" => {
                let id = params["id"].as_str().unwrap_or_default();
                self.output(id).map_or_else(
                    || Err(("not_found".to_string(), format!("no job {id}"))),
                    |(job, output, truncated)| {
                        Ok(json!({"job": job, "output": output, "truncated": truncated}))
                    },
                )
            }
            other => Err((
                "unsupported_method".to_string(),
                format!("{other} is not served by gsg-claude-direct"),
            )),
        }
    }
}

/// The text of a tool result, whether it came as a string or as blocks.
fn tool_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        other => other
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// The `exit code N` a job's summary mentions, when it mentions one.
fn exit_code(summary: &str) -> Option<i32> {
    let rest = summary.split("exit code ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Job output as a terminal would show it: no escape sequences.
fn strip_control(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        if char == '\u{1b}' {
            // CSI and the like: drop until the final byte of the sequence.
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        if !char.is_control() || char == '\n' || char == '\t' {
            out.push(char);
        }
    }
    out
}

/// zanagsu: now as Unix ms, the same unit the recorded timestamps use: a job's
/// start and end go together into the duration the app shows.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// The `get_commands` answer: the one slash command the app's gate reads
/// before it opens this channel at all. Claude Code's own slash commands are
/// the pane's, never this channel's.
pub fn commands() -> Value {
    json!({"commands": [{
        "name": "gentle:desktop",
        "description": "Gentle Desktop RPC channel",
        "source": "builtin",
    }]})
}

/// The `capabilities` answer for a tab that follows a pane's session: the
/// permission mode is Claude Code's own, so the two methods that read and
/// write it are not advertised and the app's picker keeps its own path.
pub fn follow_capabilities() -> Value {
    let mut capabilities = Desktop::capabilities();
    if let Some(methods) = capabilities["methods"].as_array_mut() {
        methods.retain(|method| {
            !matches!(
                method.as_str(),
                Some("set_permission_mode")
            )
        });
    }
    if let Some(events) = capabilities["events"].as_array_mut() {
        events.push(json!("permission_mode_changed"));
    }
    }
    capabilities
}

/// Whether a prompt is a Desktop request this module answers.
pub fn is_request(message: &str) -> bool {
    message.starts_with(PROMPT_COMMAND)
}

/// The response record for one answered request.
pub fn response(request_id: Option<&str>, result: Result<Value, (String, String)>) -> Value {
    match result {
        Ok(data) => json!({
            "schema": SCHEMA,
            "kind": "response",
            "requestId": request_id,
            "ok": true,
            "data": data,
        }),
        Err((code, message)) => json!({
            "schema": SCHEMA,
            "kind": "response",
            "requestId": request_id,
            "ok": false,
            "error": {"code": code, "message": message},
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<Value> {
        let text = include_str!("../fixtures/desktop-run.jsonl");
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("fixture record"))
            .collect()
    }

    fn observed() -> Desktop {
        let mut desktop = Desktop::default();
        for record in fixture() {
            desktop.observe(&record);
        }
        desktop
    }

    #[test]
    fn the_run_reports_its_subagent_and_its_job() {
        let mut desktop = observed();
        let agents = desktop
            .answer(&json!({"method": "list_subagents"}))
            .unwrap();
        let list = agents["agents"].as_array().expect("agents");
        assert_eq!(list.len(), 1, "{agents}");
        assert_eq!(list[0]["agent"], "general-purpose");
        assert_eq!(list[0]["lastStep"], "completed");
        assert_eq!(list[0]["status"], "done");
        assert!(list[0]["turns"].as_u64().unwrap() > 0);

        let jobs = desktop.answer(&json!({"method": "list_jobs"})).unwrap();
        let jobs = jobs["jobs"].as_array().expect("jobs");
        assert_eq!(jobs.len(), 1, "{:?}", jobs);
        assert_eq!(jobs[0]["status"], "done");
        assert_eq!(jobs[0]["exitCode"], 0);
        assert!(jobs[0]["startedAt"].as_u64().unwrap() > 0);
        assert!(jobs[0]["endedAt"].as_u64().is_some());
    }

    /// zanagsu: in the bridge (`stream-json`) a turn's `result` left every
    /// background job `done` while it still ran; it ends with its
    /// notification or with the tool result of the `TaskStop` that names it.
    #[test]
    fn a_job_outlives_its_turn_until_its_notification_or_its_stop() {
        let mut desktop = Desktop::default();
        for id in ["ja", "jb"] {
            desktop.observe(&json!({"type": "system", "subtype": "task_started",
                "task_type": "local_bash", "task_id": id, "tool_use_id": format!("t{id}"),
                "description": id}));
        }
        desktop.observe(&json!({"type": "result", "subtype": "success"}));
        let status = |desktop: &Desktop, id: &str| desktop.jobs.get(id).unwrap().status.clone();
        assert_eq!(status(&desktop, "ja"), "running");
        assert_eq!(status(&desktop, "jb"), "running");
        desktop.observe(&json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "tstop", "name": "TaskStop", "input": {"task_id": "ja"}}]}}));
        desktop.observe(&json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "tstop", "content": "Successfully stopped task: ja"}]}}));
        assert_eq!(status(&desktop, "ja"), "cancelled");
        assert_eq!(status(&desktop, "jb"), "running");
        desktop.observe(&json!({"type": "system", "subtype": "task_notification",
            "task_id": "jb", "status": "completed", "summary": "done (exit code 0)"}));
        assert_eq!(status(&desktop, "jb"), "done");
    }

    #[test]
    fn a_subagent_thread_keeps_its_own_messages() {
        let mut desktop = observed();
        let agents = desktop.subagents();
        let id = agents["agents"][0]["id"].as_str().unwrap().to_string();
        let thread = desktop
            .answer(&json!({"method": "get_subagent_thread", "params": {"id": id}}))
            .unwrap();
        let items = thread["items"].as_array().expect("items");
        // The spawn prompt, the tool it ran, and its report: none of them the
        // session's own text.
        assert!(items.iter().any(|item| item["kind"] == "tool"), "{thread}");
        assert!(
            items
                .iter()
                .filter(|item| item["kind"] == "text")
                .any(|item| item["text"].as_str().unwrap().contains("files")),
            "{thread}"
        );
        assert!(
            !items
                .iter()
                .filter_map(|item| item["text"].as_str())
                .any(|text| text.contains("Background command")),
            "a job's text leaked into the subagent: {thread}"
        );
        assert!(desktop.thread("nope").is_none());
    }

    #[test]
    fn a_jobs_output_comes_back_bounded() {
        let mut desktop = observed();
        let jobs = desktop.jobs();
        let id = jobs["jobs"][0]["id"].as_str().unwrap().to_string();
        // Point the job at a file the test controls, in place of the one the
        // fixture recorded on another machine.
        let dir = std::env::temp_dir().join(format!("gsg-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.log");
        std::fs::write(&path, "job-line-1\njob-line-2\njob-line-3\n").unwrap();
        if let Some(job) = desktop.jobs.get_mut(&id) {
            job.output_file = Some(path.to_string_lossy().to_string());
        }
        let answer = desktop
            .answer(&json!({"method": "get_job_output", "params": {"id": id}}))
            .unwrap();
        assert_eq!(answer["output"], "job-line-1\njob-line-2\njob-line-3");
        assert_eq!(answer["truncated"], false);
        assert!(desktop.output("nope").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// zanagsu: a subagent its parent's tool result closes carries its end,
    /// as one closed by its notification does, so its row lingers.
    #[test]
    fn a_subagent_closed_by_its_result_stamps_its_end() {
        let mut desktop = Desktop::default();
        desktop.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_agent", "task_id": "toolu_1", "tool_use_id": "toolu_1",
            "timestamp": "2026-12-02T06:00:00.000Z"}));
        desktop.observe(
            &json!({"type": "assistant", "parent_tool_use_id": "toolu_1",
            "timestamp": "2026-12-02T06:00:01.000Z",
            "message": {"id": "m1", "content": [{"type": "text", "text": "busco"}]}}),
        );
        let changed = desktop.observe(&json!({"type": "user",
            "timestamp": "2026-12-02T06:00:09.000Z",
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "listo"}]}}));
        assert!(changed);
        let agents = desktop.subagents();
        let agent = &agents["agents"][0];
        assert_eq!(agent["status"], "done", "{agents}");
        assert_eq!(
            desktop.agents["toolu_1"].ended_at,
            iso_ms("2026-12-02T06:00:09.000Z")
        );
    }

    /// zanagsu: a background subagent's tool result ("Async agent
    /// launched…") only says it started: it stays running.
    #[test]
    fn a_background_subagent_runs_past_its_launch_result() {
        let mut desktop = Desktop::default();
        desktop.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_agent", "task_id": "toolu_1", "tool_use_id": "toolu_1",
            "timestamp": "2026-12-02T06:00:00.000Z"}));
        desktop.observe(&json!({"type": "user",
            "timestamp": "2026-12-02T06:00:01.000Z",
            "toolUseResult": {"isAsync": true, "status": "async_launched", "agentId": "a1"},
            "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1",
                 "content": [{"type": "text", "text": "Async agent launched successfully."}]}]}}));
        let agents = desktop.subagents();
        assert_eq!(agents["agents"][0]["status"], "running", "{agents}");
        assert_eq!(desktop.agents["toolu_1"].ended_at, None);
    }

    /// zanagsu: a followed tab that never saw a subagent's spawn reads its
    /// notification as a job start plus its end. With the subagent listed no
    /// job opens; a job opened before it was listed ends with it — no `bash`
    /// row left running for hours.
    #[test]
    fn a_subagent_notification_leaves_no_running_job() {
        let mut desktop = Desktop::default();
        desktop.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_agent", "task_id": "a71", "tool_use_id": "toolu_9"}));
        desktop.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_bash", "task_id": "a71", "tool_use_id": "toolu_9",
            "description": "Prove live preview"}));
        assert!(desktop.jobs.is_empty());

        let mut late = Desktop::default();
        late.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_bash", "task_id": "a72", "tool_use_id": "toolu_8",
            "description": "Rename sync"}));
        late.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_agent", "task_id": "a72", "tool_use_id": "toolu_8"}));
        late.observe(&json!({"type": "system", "subtype": "task_notification",
            "task_id": "a72", "tool_use_id": "toolu_8", "status": "completed"}));
        assert_eq!(late.jobs["a72"].status, "done");
        assert_eq!(late.agents["toolu_8"].status, "done");
    }

    /// zanagsu: a record of a running subagent that only moves its tokens a
    /// little does not change the list's marker (no redraw per record).
    #[test]
    fn the_marker_counts_tokens_by_the_thousand() {
        let mut desktop = Desktop::default();
        desktop.observe(&json!({"type": "system", "subtype": "task_started",
            "task_type": "local_agent", "task_id": "toolu_1", "tool_use_id": "toolu_1"}));
        let before = desktop.change_marker();
        if let Some(agent) = desktop.agents.get_mut("toolu_1") {
            agent.usage.insert("m1".to_string(), (10, 120, 0));
        }
        assert_eq!(desktop.change_marker(), before);
        if let Some(agent) = desktop.agents.get_mut("toolu_1") {
            agent.usage.insert("m2".to_string(), (10, 1500, 0));
        }
        assert_ne!(desktop.change_marker(), before);
    }

    #[test]
    fn only_what_is_served_is_advertised() {
        let capabilities = Desktop::capabilities();
        let methods = capabilities["methods"].as_array().unwrap();
        for method in ["list_subagents", "list_jobs", "get_job_output"] {
            assert!(methods.iter().any(|name| name == method), "{method}");
        }
        for method in ["cancel_job", "cancel_subagent"] {
            assert!(!methods.iter().any(|name| name == method), "{method}");
        }
        assert_eq!(capabilities["widget"], WIDGET_KEY);
        assert_eq!(capabilities["schema"], SCHEMA);
    }

    #[test]
    fn a_request_the_bridge_does_not_serve_is_answered_plainly() {
        let mut desktop = Desktop::default();
        let error = desktop
            .answer(&json!({"method": "cancel_job", "params": {"id": "x"}}))
            .unwrap_err();
        assert_eq!(error.0, "unsupported_method");
        let record = response(Some("d-1"), Err(error));
        assert_eq!(record["ok"], false);
        assert_eq!(record["requestId"], "d-1");
        assert_eq!(record["error"]["code"], "unsupported_method");
    }

    #[test]
    fn events_number_after_the_snapshot() {
        let mut desktop = Desktop::default();
        let snapshot = desktop.snapshot();
        assert_eq!(snapshot["sequence"], 0);
        let first = desktop.event("agents_update", json!({"agents": []}));
        assert_eq!(first["seq"], 1);
        assert_eq!(first["kind"], "event");
        assert_eq!(desktop.snapshot()["sequence"], 1);
    }
}

/// zanagsu: the first non-empty line of `text`, cut at 120 characters.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    cut(line, 120)
}
