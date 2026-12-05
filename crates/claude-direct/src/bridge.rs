//! The bridge itself: Pi's RPC on our stdin/stdout, Claude Code behind it.
//!
//! Claude Code runs once per session with `--input-format stream-json`, so a
//! turn is one user message on its stdin and the process stays alive between
//! turns; after an abort the session comes back with `--resume <id>`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};

use crate::args::{self, Options};
use crate::catalog;
use crate::desktop::{self, Desktop};
use crate::map::Translator;
use crate::models;
use crate::permissions::{self, Pending};
use crate::questions::{self, Asking};
use crate::resume;

/// How long an interrupt gets before the turn is declared gone.
const ABORT_GRACE: Duration = Duration::from_millis(4000);

enum Incoming {
    Command(Value),
    Record(Value),
    /// Our stdin closed: the app is done with this tab.
    Closed,
    /// Claude Code's stdout ended.
    ChildGone,
}

/// One thing waiting for the bridge.
enum Step {
    Command(Value),
    Record(Value),
    ChildGone,
    AbortExpired,
    /// Nothing came in for a while: time to look at the plan usage again.
    Idle,
    Closed,
}

struct Claude {
    child: Child,
    stdin: ChildStdin,
}

impl Claude {
    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Bridge {
    options: Options,
    /// The folder the conversation belongs to: what a resume is keyed by.
    cwd: PathBuf,
    model: String,
    thinking: String,
    permission_mode: String,
    /// The mode a new session would start in, as the app's picker names it.
    default_mode: String,
    /// The app picked a mode mid-turn: the process goes when the turn ends.
    mode_dirty: bool,
    /// Permission asks Claude Code is waiting on, by the dialog's id.
    pending: HashMap<String, Pending>,
    /// zanagsu: the `AskUserQuestion` asks among them, walked one dialog at a
    /// time, by the id of the dialog on screen.
    questions: HashMap<String, Asking>,
    /// How many permission dialogs went out, for their ids.
    permission_seq: u64,
    extra: Vec<String>,
    claude: Option<Claude>,
    session_id: Option<String>,
    busy: bool,
    /// The app closed stdin: leave once the turn in flight is done.
    closed: bool,
    /// The `abort` request waiting for its turn to end.
    abort: Option<String>,
    translator: Translator,
    /// What the app asks about subagents and jobs: Claude Code's own tasks.
    desktop: Desktop,
    /// How many Desktop widget records went out, for their Ui ids.
    widget: u64,
    /// The lists as last published, so only a real change is an event.
    published: String,
    /// zanagsu: the plan usage as last published (`rate_limit`).
    usage: crate::usage::Watch,
    messages: Vec<Value>,
    last_text: String,
    session_name: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    cache_read: u64,
    cache_write: u64,
    /// zanagsu: the context the last session message used (its input plus
    /// the cache on both sides), not a sum: what «N% until auto-compact»
    /// counts.
    context_tokens: u64,
    cost: f64,
    context_window: u64,
    user_messages: u64,
    assistant_messages: u64,
    tool_calls: u64,
    tool_results: u64,
    /// zanagsu: this session's floor in Gentle Tower.
    tower: crate::tower::Tower,
    sender: Sender<Incoming>,
}

impl Bridge {
    /// Run until the app closes stdin. `out` is our stdout, already locked.
    pub fn run(options: Options) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        Bridge::spawn_stdin_reader(sender.clone());
        let mut bridge = Bridge::new(options, sender);
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        bridge.sync_tower();
        loop {
            let outcome = match bridge.next(&receiver) {
                Step::Command(command) => bridge.command(&command, &mut out),
                Step::Record(record) => bridge.record(&record, &mut out),
                Step::ChildGone => bridge.child_gone(&mut out),
                Step::AbortExpired => bridge.abort_expired(&mut out),
                Step::Idle => bridge.publish_usage(false, &mut out),
                Step::Closed => {
                    // A prompt already sent still gets its whole turn out.
                    bridge.closed = true;
                    if !bridge.busy {
                        break;
                    }
                    continue;
                }
            };
            bridge.sync_tower();
            if bridge.closed && !bridge.busy {
                break;
            }
            if outcome.is_err() {
                // A closed stdout is the app letting go: nothing left to say.
                break;
            }
        }
        if let Some(claude) = bridge.claude.take() {
            claude.kill();
        }
        Ok(())
    }

    fn new(options: Options, sender: Sender<Incoming>) -> Self {
        let extra = args::extra_args();
        // The conversation this folder was left on, and its history, so the
        // tab opens where it was instead of a blank one.
        let cwd = options
            .cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let resumed = resume::remembered(&cwd);
        let history = resumed
            .as_deref()
            .map(|session| resume::load_transcript(&cwd, session))
            .unwrap_or_default();
        let permission_mode = args::permission_mode();
        let default_mode = permissions::wire_mode(&permission_mode).to_string();
        // The extras come last on the command line, so their model wins.
        let requested = args::model_in(&extra).unwrap_or_else(|| args::model(&options));
        Self {
            model: catalog::catalog().resolve(&requested),
            thinking: options
                .thinking
                .clone()
                .unwrap_or_else(|| "off".to_string()),
            default_mode,
            mode_dirty: false,
            permission_mode,
            pending: HashMap::new(),
            questions: HashMap::new(),
            permission_seq: 0,
            extra,
            cwd,
            options,
            claude: None,
            session_id: resumed,
            busy: false,
            closed: false,
            abort: None,
            translator: Translator::default(),
            desktop: Desktop::default(),
            widget: 0,
            published: String::new(),
            usage: crate::usage::Watch::default(),
            messages: history,
            last_text: String::new(),
            session_name: None,
            input_tokens: 0,
            context_tokens: 0,
            output_tokens: 0,
            cache_read: 0,
            cache_write: 0,
            cost: 0.0,
            context_window: 200_000,
            user_messages: 0,
            assistant_messages: 0,
            tool_calls: 0,
            tool_results: 0,
            tower: crate::tower::Tower::new(crate::tower::hub_dir()),
            sender,
        }
    }

    /// Read the app's commands on their own thread; a turn's records keep
    /// arriving while one is on its way in.
    fn spawn_stdin_reader(sender: Sender<Incoming>) {
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(line.trim()) {
                    Ok(command) => {
                        if sender.send(Incoming::Command(command)).is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        let parse = json!({
                            "type": "parse",
                            "error": format!("Failed to parse command: {error}"),
                        });
                        if sender.send(Incoming::Command(parse)).is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = sender.send(Incoming::Closed);
        });
    }

    /// The next thing to handle, waiting for an interrupt's end while one is
    /// outstanding.
    fn next(&mut self, receiver: &Receiver<Incoming>) -> Step {
        let incoming = if self.abort.is_none() {
            match receiver.recv_timeout(crate::usage::WATCH) {
                Ok(incoming) => incoming,
                Err(mpsc::RecvTimeoutError::Timeout) => return Step::Idle,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Step::Closed,
            }
        } else {
            match receiver.recv_timeout(ABORT_GRACE) {
                Ok(incoming) => incoming,
                Err(_) => return Step::AbortExpired,
            }
        };
        match incoming {
            Incoming::Command(command) => Step::Command(command),
            Incoming::Record(record) => Step::Record(record),
            Incoming::ChildGone => Step::ChildGone,
            Incoming::Closed => Step::Closed,
        }
    }

    /// Claude Code never closed the turn: take the tab back ourselves, and
    /// keep the conversation for the next one.
    fn abort_expired(&mut self, out: &mut impl Write) -> Result<()> {
        if let Some(claude) = self.claude.take() {
            claude.kill();
        }
        self.busy = false;
        self.emit(&[json!({"type": "agent_settled", "aborted": true})], out)?;
        self.answer_abort(out, true)
    }

    fn child_gone(&mut self, out: &mut impl Write) -> Result<()> {
        if let Some(mut claude) = self.claude.take() {
            let _ = claude.child.wait();
        }
        let was_busy = self.busy;
        self.busy = false;
        if was_busy {
            self.emit(
                &[json!({"type": "agent_settled", "aborted": self.abort.is_some()})],
                out,
            )?;
        }
        self.answer_abort(out, true)
    }

    fn answer_abort(&mut self, out: &mut impl Write, success: bool) -> Result<()> {
        let Some(id) = self.abort.take() else {
            return Ok(());
        };
        let response = match success {
            true => json!({"id": id, "type": "response", "command": "abort", "success": true}),
            false => json!({
                "id": id, "type": "response", "command": "abort", "success": false,
                "error": "The turn did not stop; start a new prompt to continue.",
            }),
        };
        self.write(out, &response)
    }

    fn write(&self, out: &mut impl Write, record: &Value) -> Result<()> {
        writeln!(out, "{record}")?;
        out.flush()?;
        Ok(())
    }

    /// Emit Pi events and keep what the app asks back later.
    fn emit(&mut self, events: &[Value], out: &mut impl Write) -> Result<()> {
        for event in events {
            match event["type"].as_str() {
                Some("message_start") => {
                    self.messages.push(event["message"].clone());
                    if event["message"]["role"] == "user" {
                        self.user_messages += 1;
                    }
                }
                Some("message_end") => {
                    if event["message"]["role"] == "assistant" {
                        self.assistant_messages += 1;
                        self.count_usage(&event["message"]["usage"]);
                        self.last_text = event["message"]["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|block| block["type"] == "text")
                            .filter_map(|block| block["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                    }
                    self.messages.push(event["message"].clone());
                }
                Some("tool_execution_start") => self.tool_calls += 1,
                Some("tool_execution_end") => self.tool_results += 1,
                Some("agent_end") => {
                    self.busy = false;
                    if let Some(cost) = event["costUsd"].as_f64() {
                        self.cost = cost;
                    }
                }
                Some("agent_settled") => self.busy = false,
                _ => {}
            }
            self.write(out, event)?;
        }
        Ok(())
    }

    fn count_usage(&mut self, usage: &Value) {
        self.input_tokens += usage["input"].as_u64().unwrap_or(0);
        self.output_tokens += usage["output"].as_u64().unwrap_or(0);
        self.cache_read += usage["cacheRead"].as_u64().unwrap_or(0);
        self.cache_write += usage["cacheWrite"].as_u64().unwrap_or(0);
    }

    fn record(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        self.tower.observe(record);
        // A tool asking for permission is the person's decision, not a turn:
        // it goes out as a dialog and comes back as a control response.
        if record["type"] == "control_request" {
            return self.permission_request(record, out);
        }
        if record["type"] == "system"
            && record["subtype"] == "init"
            && let Some(id) = record["session_id"].as_str()
        {
            self.session_id = Some(id.to_string());
            // Kept per folder, so the next launch resumes this conversation.
            let _ = resume::remember(&self.cwd, id);
        }
        if record["type"] == "assistant"
            && !record["parent_tool_use_id"].is_string()
            && !record["agent_id"].is_string()
            && let Some(used) = context_used(&record["message"]["usage"])
        {
            self.context_tokens = used;
        }
        if self.desktop.observe(record) {
            self.publish_lists(out)?;
        }
        let events = self.translator.feed(record);
        // zanagsu: a guess that arrives once the next turn began is the old one.
        if self.busy && record["type"] == "prompt_suggestion" {
            return Ok(());
        }
        if let Some(last) = events.last()
            && last["type"] == "agent_settled"
        {
            self.busy = false;
        }
        self.emit(&events, out)?;
        if record["type"] == "result" {
            self.answer_abort(out, true)?;
            self.publish_usage(true, out)?;
        }
        // A mode picked mid-turn drops the process only once the turn is out.
        if !self.busy && self.mode_dirty {
            self.mode_dirty = false;
            self.restart();
        }
        Ok(())
    }

    fn command(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let id = command["id"].clone();
        let kind = command["type"].as_str().unwrap_or_default();
        match kind {
            "prompt" => self.prompt(command, id, out),
            "abort" => {
                if !self.busy {
                    return self.write(
                        out,
                        &json!({"id": id, "type": "response", "command": "abort", "success": true}),
                    );
                }
                self.abort = Some(id.as_str().unwrap_or_default().to_string());
                self.interrupt();
                Ok(())
            }
            "get_state" => self.respond(
                out,
                id,
                "get_state",
                self.state(),
                true,
            ),
            "get_messages" => self.respond(
                out,
                id,
                "get_messages",
                json!({"messages": self.messages}),
                true,
            ),
            // `gentle:desktop` is what the app's gate reads to open the
            // Desktop channel; Claude Code's own slash commands are not listed.
            "get_commands" => self.respond(out, id, "get_commands", desktop::commands(), true),
            "get_available_models" => self.respond(
                out,
                id,
                "get_available_models",
                json!({"models": models::known_models()}),
                true,
            ),
            "get_available_thinking_levels" => self.respond(
                out,
                id,
                "get_available_thinking_levels",
                json!({"levels": models::THINKING_LEVELS}),
                true,
            ),
            "get_session_stats" => self.respond(
                out,
                id,
                "get_session_stats",
                json!({
                    "sessionId": self.session_id,
                    "userMessages": self.user_messages,
                    "assistantMessages": self.assistant_messages,
                    "toolCalls": self.tool_calls,
                    "toolResults": self.tool_results,
                    "totalMessages": self.user_messages + self.assistant_messages,
                    "tokens": {
                        "input": self.input_tokens,
                        "output": self.output_tokens,
                        "cacheRead": self.cache_read,
                        "cacheWrite": self.cache_write,
                        "total": self.input_tokens + self.output_tokens + self.cache_read + self.cache_write,
                    },
                    "cost": self.cost,
                    "contextUsage": {
                        "tokens": self.input_tokens + self.cache_read,
                        "contextWindow": self.context_window,
                        "percent": null,
                        // zanagsu: Claude Code's «N% until auto-compact», from
                        // the last message's context (the sums above are the
                        // whole run's).
                        "autoCompactLeft": crate::catalog::auto_compact_left(
                            self.context_tokens,
                            self.context_window,
                        ),
                    },
                }),
                true,
            ),
            "get_last_assistant_text" => self.respond(
                out,
                id,
                "get_last_assistant_text",
                json!({"text": self.last_text}),
                true,
            ),
            "set_model" => {
                let model = requested_model(command).unwrap_or_else(|| self.model.clone());
                self.model = model;
                // The running session keeps the model it started with, so
                // the process goes; a change of backend included, since the
                // next turn resumes this conversation against the new base URL.
                self.restart();
                self.respond(
                    out,
                    id,
                    "set_model",
                    models::model_object(&self.model),
                    true,
                )
            }
            "set_thinking_level" => {
                if let Some(level) = command["level"].as_str() {
                    self.thinking = level.to_string();
                }
                self.restart();
                self.respond(out, id, "set_thinking_level", Value::Null, true)
            }
            "set_session_name" => {
                self.session_name = command["name"].as_str().map(str::to_string);
                self.respond(out, id, "set_session_name", Value::Null, true)
            }
            "new_session" => {
                self.restart();
                self.session_id = None;
                self.messages.clear();
                // "New session" starts one, even on the next launch.
                resume::forget(&self.cwd);
                self.respond(out, id, "new_session", Value::Null, true)
            }
            // The app's answer to a permission dialog.
            "extension_ui_response" => self.answer_permission(command, out),
            "clear_queue" => self.respond(
                out,
                id,
                "clear_queue",
                json!({"steering": [], "followUp": []}),
                true,
            ),
            "" => self.fail_error(
                out,
                id,
                "parse",
                command["error"].as_str().unwrap_or("Unreadable command"),
            ),
            other => self.fail(out, id, other),
        }
    }

    fn prompt(&mut self, command: &Value, id: Value, out: &mut impl Write) -> Result<()> {
        let message = command["message"].as_str().unwrap_or_default().to_string();
        // The app's own channel: answered here, never sent to Claude Code, and
        // answerable while a turn is running.
        if desktop::is_request(&message) {
            return self.answer_desktop(&message, id, out);
        }
        if self.busy {
            return self.fail_error(
                out,
                id,
                "prompt",
                "Claude Code is still working on the last turn; abort it first.",
            );
        }
        let images = command["images"].as_array().cloned().unwrap_or_default();
        if let Err(error) = self.send_prompt(&message, &images) {
            return self.fail_error(
                out,
                id,
                "prompt",
                &format!("cannot reach Claude Code: {error:#}"),
            );
        }
        self.busy = true;
        self.respond(out, id, "prompt", json!({"disposition": "started"}), true)?;
        let user = json!({
            "role": "user",
            "content": if images.is_empty() {
                Value::String(message.clone())
            } else {
                let mut content = vec![json!({"type": "text", "text": message})];
                for image in &images {
                    content.push(json!({
                        "type": "image",
                        "data": image["data"],
                        "mimeType": image["mimeType"],
                    }));
                }
                Value::Array(content)
            },
        });
        self.emit(
            &[
                json!({"type": "agent_start"}),
                json!({"type": "message_start", "message": user}),
                json!({"type": "message_end", "message": user}),
            ],
            out,
        )
    }

    /// One `/gentle:desktop` request: the outer `prompt` answer the app needs
    /// to stop waiting, then the domain record on the widget it reads.
    fn answer_desktop(&mut self, message: &str, id: Value, out: &mut impl Write) -> Result<()> {
        self.respond(out, id, "prompt", json!({"disposition": "handled"}), true)?;
        let payload = message.trim_start_matches(desktop::PROMPT_COMMAND).trim();
        let record = match serde_json::from_str::<Value>(payload) {
            Ok(request) => {
                let request_id = request["requestId"].as_str().map(str::to_string);
                let answer = match self.permission_answer(&request) {
                    Some(answer) => answer,
                    None => self.desktop.answer(&request),
                };
                // zanagsu: the app drops a `rate_limit` that comes before it
                // has the capabilities, so the plan chip stayed empty until
                // the numbers moved: told again right after them.
                if request["method"] == "capabilities" {
                    self.usage = crate::usage::Watch::default();
                }
                desktop::response(request_id.as_deref(), answer)
            }
            Err(error) => desktop::response(
                None,
                Err(("invalid_request".to_string(), error.to_string())),
            ),
        };
        self.write_widget(out, &record)
    }

    /// The permission methods, which are the bridge's own state: what the
    /// app's mode picker reads and writes. `None` for every other method.
    fn permission_answer(&mut self, request: &Value) -> Option<Result<Value, (String, String)>> {
        let params = &request["params"];
        match request["method"].as_str()? {
            "get_permission_mode" => Some(Ok(json!({
                "mode": permissions::wire_mode(&self.permission_mode),
                "default_mode": self.default_mode,
            }))),
            "set_permission_mode" => {
                let wire = params["mode"].as_str().unwrap_or_default();
                let Some(mode) = permissions::claude_mode(wire) else {
                    return Some(Err((
                        "invalid_request".to_string(),
                        format!("{wire} is not a permission mode"),
                    )));
                };
                let changed = mode != self.permission_mode;
                self.permission_mode = mode.to_string();
                if changed {
                    // The running process keeps the mode it started with; it
                    // goes when the turn in flight is done, if there is one.
                    match self.busy {
                        true => self.mode_dirty = true,
                        false => self.restart(),
                    }
                }
                let persist = params["persist"] == true;
                let persisted = persist && resume::save_mode(mode).is_ok();
                if persisted {
                    self.default_mode = permissions::wire_mode(mode).to_string();
                }
                Some(Ok(json!({
                    "mode": permissions::wire_mode(&self.permission_mode),
                    "default_mode": self.default_mode,
                    "persisted": persisted,
                    "changed": changed,
                })))
            }
            _ => None,
        }
    }

    /// zanagsu: the Tower floor follows the bridge's state (written only
    /// when it changed).
    fn sync_tower(&mut self) {
        let tower = &mut self.tower;
        tower.model = self.model.clone();
        tower.effort = models::effort(&self.thinking).map(str::to_string);
        tower.window = self.context_window;
        tower.name = self.session_name.clone();
        tower.cwd = Some(self.cwd.clone());
        if let Some(id) = &self.session_id {
            tower.session_id = Some(id.clone());
        }
        if self.cost > 0.0 {
            tower.cost = self.cost;
        }
        tower.subagents = self.desktop.subagents()["agents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        tower.publish();
    }

    /// Tell the app its lists moved, so the rail and the jobs chip follow the
    /// work as it happens instead of at the next poll.
    fn publish_lists(&mut self, out: &mut impl Write) -> Result<()> {
        // A message arriving is not a list change: the thread moved, and the
        // app reads that from `get_subagent_thread`.
        let signature = self.desktop.change_marker();
        if signature == self.published {
            return Ok(());
        }
        self.published = signature;
        let agents = self.desktop.subagents();
        let event = self.desktop.event("agents_update", agents);
        self.write_widget(out, &event)?;
        let jobs = self.desktop.jobs();
        let event = self.desktop.event("jobs_update", jobs);
        self.write_widget(out, &event)
    }

    /// zanagsu: tell the app when the plan usage moved, so the composer's
    /// plan chip follows it instead of waiting to be asked: at a turn's end
    /// (`now`: Claude Code's gsr-bar has just written it) and every few
    /// seconds while idle, since other sessions spend the same plan.
    fn publish_usage(&mut self, now: bool, out: &mut impl Write) -> Result<()> {
        let Some(snapshots) = self.usage.changed(now) else {
            return Ok(());
        };
        let data = json!({"source": "response", "snapshots": snapshots});
        let event = self.desktop.event("rate_limit", data);
        self.write_widget(out, &event)
    }

    /// One Desktop record, as the widget the app decodes it from.
    fn write_widget(&mut self, out: &mut impl Write, record: &Value) -> Result<()> {
        self.widget += 1;
        let request = json!({
            "type": "extension_ui_request",
            "id": format!("gsg-desktop-{}", self.widget),
            "method": "setWidget",
            "widgetKey": desktop::WIDGET_KEY,
            "widgetLines": [record.to_string()],
        });
        self.write(out, &request)
    }

    /// One user message on Claude Code's stdin, starting the process first if
    /// it is not running.
    fn send_prompt(&mut self, message: &str, images: &[Value]) -> Result<()> {
        if self.claude.is_none() {
            self.spawn()?;
        }
        let mut content = vec![json!({"type": "text", "text": message})];
        for image in images {
            content.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": image["mimeType"].as_str().unwrap_or("image/png"),
                    "data": image["data"],
                },
            }));
        }
        let record = json!({"type": "user", "message": {"role": "user", "content": content}});
        let claude = self.claude.as_mut().context("Claude Code is not running")?;
        writeln!(claude.stdin, "{record}")
            .and_then(|_| claude.stdin.flush())
            .map_err(|error| {
                // A session that died takes the turn with it: start over.
                if let Some(claude) = self.claude.take() {
                    claude.kill();
                }
                anyhow!(error)
            })
    }

    fn spawn(&mut self) -> Result<()> {
        let program = args::program();
        let mut command = Command::new(&program);
        let entry = catalog::catalog().entry(&self.model);
        self.context_window = entry.context;
        // A model that is not Claude's is Claude Code pointed at another
        // Anthropic-compatible endpoint; its own login is left alone.
        command.envs(entry.env());
        command.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--prompt-suggestions",
            "--permission-mode",
            &self.permission_mode,
            "--model",
            &entry.id,
        ]);
        if let Some(effort) = models::effort(&self.thinking) {
            command.args(["--effort", effort]);
        }
        // Without this Claude Code keeps one fixed mode and never asks; with
        // it, a tool it may not run becomes a dialog in the app.
        if self.prompts_for_permission() {
            command.args(["--permission-prompt-tool", "stdio"]);
        }
        if let Some(session) = &self.session_id {
            command.args(["--resume", session]);
        }
        command.args(&self.extra);
        if let Some(cwd) = &self.options.cwd {
            command.current_dir(cwd);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command
            .spawn()
            .with_context(|| format!("cannot start `{program}`"))?;
        let stdin = child.stdin.take().context("no stdin on Claude Code")?;
        let stdout = child.stdout.take().context("no stdout on Claude Code")?;
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(line.trim()) {
                    Ok(record) => {
                        if sender.send(Incoming::Record(record)).is_err() {
                            return;
                        }
                    }
                    // Diagnostics may be printed on stdout: not a turn.
                    Err(error) => eprintln!("gsg-claude-direct: {error}: {line}"),
                }
            }
            let _ = sender.send(Incoming::ChildGone);
        });
        self.claude = Some(Claude { child, stdin });
        Ok(())
    }

    /// Ask Claude Code to stop the current turn; the session stays up.
    fn interrupt(&mut self) {
        let Some(claude) = self.claude.as_mut() else {
            self.busy = false;
            return;
        };
        let request = json!({
            "type": "control_request",
            "request_id": "gsg-interrupt",
            "request": {"subtype": "interrupt"},
        });
        let _ = writeln!(claude.stdin, "{request}").and_then(|_| claude.stdin.flush());
    }

    /// Drop the process, keeping the conversation: the next turn resumes it.
    fn restart(&mut self) {
        if let Some(claude) = self.claude.take() {
            claude.kill();
        }
        // The asks in flight died with the process.
        self.pending.clear();
        self.questions.clear();
    }

    /// Whether Claude Code asks this bridge before a tool it may not run.
    fn prompts_for_permission(&self) -> bool {
        !matches!(self.permission_mode.as_str(), "bypassPermissions" | "plan")
    }
    /// One `can_use_tool` ask, as the dialog the app shows.
    fn permission_request(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        self.permission_seq += 1;
        let id = format!("gsg-permission-{}", self.permission_seq);
        let Some((pending, dialog)) = permissions::ask(record, &id) else {
            // Any other control request is not a question for the person.
            return Ok(());
        };
        // zanagsu: a question is asked whole, not allowed or denied.
        let request = &record["request"];
        if request["tool_name"] == questions::TOOL {
            let asked = questions::parse(&request["input"]);
            if !asked.is_empty() {
                let mut asking = Asking::new(asked, pending.request_id.clone(), &id);
                let dialog = asking.start();
                let shown = asking.id().to_string();
                self.pending.insert(shown.clone(), pending);
                self.questions.insert(shown, asking);
                return self.write(out, &dialog);
            }
        }
        self.pending.insert(id, pending);
        self.write(out, &dialog)
    }

    /// zanagsu: one step of an `AskUserQuestion`: the next dialog, or the
    /// answers as the tool's own input (`answers`: question → labels): the
    /// `control_response` to send, `None` while a dialog is still on screen.
    fn answer_question(
        &mut self,
        id: &str,
        command: &Value,
        out: &mut impl Write,
    ) -> Result<Option<Value>> {
        let (Some(mut asking), Some(pending)) =
            (self.questions.remove(id), self.pending.remove(id))
        else {
            return Ok(None);
        };
        Ok(Some(match asking.answer(command) {
            questions::Step::Dialog(dialog) => {
                let shown = asking.id().to_string();
                self.pending.insert(shown.clone(), pending);
                self.questions.insert(shown, asking);
                self.write(out, &dialog)?;
                return Ok(None);
            }
            questions::Step::Done(answers) => {
                let mut input = pending.input.clone();
                input["answers"] =
                    Value::Object(questions::answers_map(&asking.questions, &answers));
                let answered = Pending { input, ..pending };
                permissions::answer(&answered, Some(permissions::OPTIONS[0]))
            }
            questions::Step::Cancelled => permissions::answer(&pending, None),
        }))
    }

    /// The app's answer to a permission dialog, back to Claude Code as the
    /// `control_response` it is waiting on.
    fn answer_permission(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        if let Some(id) = command["id"].as_str()
            && self.questions.contains_key(id)
        {
            let Some(answer) = self.answer_question(id, command, out)? else {
                return Ok(());
            };
            let Some(claude) = self.claude.as_mut() else {
                return Ok(());
            };
            return writeln!(claude.stdin, "{answer}")
                .and_then(|_| claude.stdin.flush())
                .map_err(|error| anyhow!(error));
        }
        let Some(pending) = command["id"]
            .as_str()
            .and_then(|id| self.pending.remove(id))
        else {
            return Ok(());
        };
        let choice = match command["cancelled"] == true {
            true => None,
            false => command["value"].as_str(),
        };
        let answer = permissions::answer(&pending, choice);
        let Some(claude) = self.claude.as_mut() else {
            return Ok(());
        };
        writeln!(claude.stdin, "{answer}")
            .and_then(|_| claude.stdin.flush())
            .map_err(|error| anyhow!(error))
    }

    fn state(&self) -> Value {
        json!({
            "model": models::model_object(&self.model),
            "thinkingLevel": self.thinking,
            "isStreaming": self.busy,
            "isCompacting": false,
            "steeringMode": "all",
            "followUpMode": "one-at-a-time",
            "sessionId": self.session_id,
            "sessionName": self.session_name,
            "autoCompactionEnabled": false,
            "messageCount": self.messages.len(),
            "pendingMessageCount": 0,
        })
    }

    fn respond(
        &self,
        out: &mut impl Write,
        id: Value,
        command: &str,
        data: Value,
        success: bool,
    ) -> Result<()> {
        let mut response = json!({
            "id": id, "type": "response", "command": command, "success": success,
        });
        if !data.is_null() {
            response["data"] = data;
        }
        self.write(out, &response)
    }

    /// A command this backend cannot honour, said plainly.
    fn fail(&self, out: &mut impl Write, id: Value, command: &str) -> Result<()> {
        self.fail_error(
            out,
            id,
            command,
            &format!("{command} is not supported by gsg-claude-direct"),
        )
    }

    fn fail_error(
        &self,
        out: &mut impl Write,
        id: Value,
        command: &str,
        error: &str,
    ) -> Result<()> {
        self.write(
            out,
            &json!({"id": id, "type": "response", "command": command, "success": false, "error": error}),
        )
    }
}

/// The model a `set_model` command asks for, as `claude --model` takes it:
/// the app sends `provider` and `modelId`, and either may carry the prefix.
/// zanagsu: the context a Claude Code message used, from its raw `usage`
/// (`input_tokens` plus `cache_read_input_tokens` and
/// `cache_creation_input_tokens`); `None` when it says nothing.
fn context_used(usage: &Value) -> Option<u64> {
    let used: u64 = [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .iter()
    .filter_map(|key| usage[key].as_u64())
    .sum();
    (used > 0).then_some(used)
}

fn requested_model(command: &Value) -> Option<String> {
    let id = command["modelId"].as_str().filter(|id| !id.is_empty())?;
    let provider = command["provider"].as_str().unwrap_or_default();
    let catalog = catalog::catalog();
    let named = match (catalog.find(id), provider) {
        (Some(_), _) | (None, "") => id.to_string(),
        (None, provider) => format!("{provider}/{id}"),
    };
    Some(catalog.resolve(&named))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// zanagsu: «N% until auto-compact» counts the last message's context,
    /// not the run's sums (two 150k turns are 150k used: 10% left of the
    /// 167k threshold, not 0%).
    #[test]
    fn auto_compact_left_counts_the_last_message() {
        let options = Options {
            cwd: Some(std::env::temp_dir().join("gsg-compact-test")),
            ..Options::default()
        };
        let mut bridge = Bridge::new(options, mpsc::channel().0);
        let mut out = Vec::new();
        for id in ["m1", "m2"] {
            let record = json!({"type": "assistant", "message": {"id": id, "role": "assistant",
                "content": [{"type": "text", "text": "ok"}],
                "usage": {"input_tokens": 1000, "cache_read_input_tokens": 145_000,
                    "cache_creation_input_tokens": 4000, "output_tokens": 10}}});
            bridge.record(&record, &mut out).unwrap();
        }
        // A subagent's message is its own context, not the session's.
        let sub = json!({"type": "assistant", "parent_tool_use_id": "tsub", "message": {"id": "s1",
            "role": "assistant", "content": [], "usage": {"input_tokens": 5}}});
        bridge.record(&sub, &mut out).unwrap();
        out.clear();
        bridge
            .command(&json!({"id": "st", "type": "get_session_stats"}), &mut out)
            .unwrap();
        let reply: Value =
            serde_json::from_str(String::from_utf8_lossy(&out).lines().last().unwrap()).unwrap();
        assert_eq!(
            reply["data"]["contextUsage"]["autoCompactLeft"], 10,
            "{reply}"
        );
    }

    /// zanagsu: a direct tab asks every question of an `AskUserQuestion`
    /// (not "allow / deny") and answers with the tool's input plus `answers`.
    #[test]
    fn an_ask_user_question_comes_back_as_its_answers() {
        let line = include_str!("../fixtures/ask-user-question.jsonl")
            .lines()
            .find(|line| line.contains(questions::TOOL))
            .unwrap();
        let record: Value = serde_json::from_str(line).unwrap();
        let input = record["message"]["content"][0]["input"].clone();
        let request = json!({
            "type": "control_request",
            "request_id": "req-1",
            "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": input},
        });
        let options = Options {
            cwd: Some(std::env::temp_dir().join("gsg-ask-test")),
            ..Options::default()
        };
        let mut bridge = Bridge::new(options, mpsc::channel().0);
        let mut out = Vec::new();
        bridge.permission_request(&request, &mut out).unwrap();
        let last = |out: &[u8]| -> Value {
            serde_json::from_str(String::from_utf8_lossy(out).lines().last().unwrap()).unwrap()
        };
        let first = last(&out);
        assert_eq!(
            first["title"],
            "(1/2) Database: Which database should the service use?"
        );
        let mut step = |id: &Value, value: &str, out: &mut Vec<u8>| {
            bridge
                .answer_question(
                    id.as_str().unwrap(),
                    &json!({"type": "extension_ui_response", "id": id, "value": value}),
                    out,
                )
                .unwrap()
        };
        assert!(step(&first["id"], "PostgreSQL — Full SQL server", &mut out).is_none());
        let second = last(&out);
        assert_eq!(second["options"][2], "[ ] Export — CSV and JSON");
        assert!(step(&second["id"], "[ ] Export — CSV and JSON", &mut out).is_none());
        let second = last(&out);
        assert!(step(&second["id"], "[ ] Auth — Login and sessions", &mut out).is_none());
        let second = last(&out);
        let answer = step(&second["id"], "Done", &mut out).expect("the answer");
        assert_eq!(answer["response"]["request_id"], "req-1");
        let decision = &answer["response"]["response"];
        assert_eq!(decision["behavior"], "allow");
        assert_eq!(
            decision["updatedInput"]["answers"],
            json!({
                "Which database should the service use?": "PostgreSQL",
                "Which features should ship first?": "Auth, Export",
            })
        );
        assert_eq!(
            decision["updatedInput"]["questions"][1]["multiSelect"],
            true
        );
    }

    #[test]
    fn a_model_switch_resolves_to_the_id_claude_takes() {
        // The picker's groups are Anthropic and NaN: both spellings arrive.
        let command =
            json!({"type": "set_model", "provider": "Anthropic", "modelId": "claude-haiku-5-5"});
        assert_eq!(
            requested_model(&command).as_deref(),
            Some("claude-haiku-5-5")
        );
        let command =
            json!({"type": "set_model", "provider": "nan", "modelId": "deepseek-v4-flash"});
        assert_eq!(
            requested_model(&command).as_deref(),
            Some("deepseek-v4-flash")
        );
        let command =
            json!({"type": "set_model", "provider": "nan", "modelId": "nan/deepseek-v4-flash"});
        assert_eq!(
            requested_model(&command).as_deref(),
            Some("deepseek-v4-flash")
        );
        // A model the catalog does not list is still Claude Code's to accept.
        let command = json!({"type": "set_model", "provider": "acme", "modelId": "m-1"});
        assert_eq!(requested_model(&command).as_deref(), Some("m-1"));
        assert_eq!(requested_model(&json!({"type": "set_model"})), None);
    }
}
