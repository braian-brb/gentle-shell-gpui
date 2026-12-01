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
    messages: Vec<Value>,
    last_text: String,
    session_name: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    cache_read: u64,
    cache_write: u64,
    cost: f64,
    context_window: u64,
    user_messages: u64,
    assistant_messages: u64,
    tool_calls: u64,
    tool_results: u64,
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
        loop {
            let outcome = match bridge.next(&receiver) {
                Step::Command(command) => bridge.command(&command, &mut out),
                Step::Record(record) => bridge.record(&record, &mut out),
                Step::ChildGone => bridge.child_gone(&mut out),
                Step::AbortExpired => bridge.abort_expired(&mut out),
                Step::Closed => {
                    // A prompt already sent still gets its whole turn out.
                    bridge.closed = true;
                    if !bridge.busy {
                        break;
                    }
                    continue;
                }
            };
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
            thinking: "off".to_string(),
            default_mode,
            mode_dirty: false,
            permission_mode,
            pending: HashMap::new(),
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
            messages: history,
            last_text: String::new(),
            session_name: None,
            input_tokens: 0,
            output_tokens: 0,
            cache_read: 0,
            cache_write: 0,
            cost: 0.0,
            context_window: 200_000,
            user_messages: 0,
            assistant_messages: 0,
            tool_calls: 0,
            tool_results: 0,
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
            match receiver.recv() {
                Ok(incoming) => incoming,
                Err(_) => return Step::Closed,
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
        if self.desktop.observe(record) {
            self.publish_lists(out)?;
        }
        let events = self.translator.feed(record);
        if let Some(last) = events.last()
            && last["type"] == "agent_settled"
        {
            self.busy = false;
        }
        self.emit(&events, out)?;
        if record["type"] == "result" {
            self.answer_abort(out, true)?;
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
            "get_commands" => self.respond(
                out,
                id,
                "get_commands",
                json!({"commands": [{
                    "name": "gentle:desktop",
                    "description": "Gentle Desktop RPC channel",
                    "source": "builtin",
                }]}),
                true,
            ),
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
            "extension_ui_response" => self.answer_permission(command),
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
        self.pending.insert(id, pending);
        self.write(out, &dialog)
    }

    /// The app's answer to a permission dialog, back to Claude Code as the
    /// `control_response` it is waiting on.
    fn answer_permission(&mut self, command: &Value) -> Result<()> {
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
