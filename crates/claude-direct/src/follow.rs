//! `--follow-pane <N>`: a tab that shows a pane's Claude Code session.
//!
//! Nothing is launched here: the pane already runs Claude Code, so this mode
//! speaks Pi's RPC and reads the session's transcript the pane host names
//! (`PaneHost::events`/`list`): `get_messages` is the history (`resume.rs`,
//! the same reader a resumed tab uses) and every record appended afterwards
//! goes through [`Stream`] into Pi's streaming events, so the desktop shows
//! the turn in course as its own. A prompt is typed into the pane
//! (`PaneHost::send`), an abort presses Esc, and a pane waiting on a
//! permission or a question is a `select` dialog answered through the host.
//!
//! The transcript has no `result` record: a turn ends with a `system`
//! `turn_duration` (or `stop_hook_summary`), or with the pane's state going
//! `done`; either one closes the open message and the turn.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use anyhow::{Context, Result};
use pane_host::{Ask, PaneEvent, PaneHost};
use serde_json::{Value, json};

use crate::args::{self, Options};
use crate::models;
use crate::permissions;
use crate::resume;

/// How often the transcript is checked for new records.
const POLL: Duration = Duration::from_millis(250);

/// What reaches the loop while it runs.
enum Incoming {
    Command(Value),
    /// One event of the pane host.
    State(Box<PaneEvent>),
    /// Our stdin closed: the app is done with this tab.
    Closed,
}

pub fn run(options: Options) -> Result<()> {
    let pane = options
        .follow_pane
        .context("`--follow-pane` is needed in follow mode")?;
    let host = pane_host::from_config(
        options.host.as_deref().unwrap_or(pane_host::zterm::KIND),
        options
            .host_session
            .as_deref()
            .unwrap_or(pane_host::zterm::DEFAULT_SESSION),
    )?;
    Follow::new(options, host, pane).run()
}

pub struct Follow {
    host: Box<dyn PaneHost>,
    pane: u64,
    model: String,
    /// The pane's Claude Code session id, when the host says it.
    claude_session: Option<String>,
    transcript: Option<PathBuf>,
    /// Where the last read of `transcript` stopped, and the bytes of a line
    /// not written whole yet.
    offset: u64,
    pending: Vec<u8>,
    stream: Stream,
    /// The conversation as it was when the tab opened, for `get_messages`.
    messages: Vec<Value>,
    busy: bool,
    /// The ask the pane waits on, with the dialog id the app answers, and the
    /// last one shown (a host repeats it while it waits).
    ask: Option<(String, Ask)>,
    last_ask: Option<Ask>,
    ask_seq: u64,
    last_text: String,
    sender: Sender<Incoming>,
}

impl Follow {
    fn new(options: Options, host: Box<dyn PaneHost>, pane: u64) -> Self {
        let requested = args::model(&options);
        Self {
            model: crate::catalog::catalog().resolve(&requested),
            host,
            pane,
            claude_session: None,
            transcript: None,
            offset: 0,
            pending: Vec::new(),
            stream: Stream::default(),
            messages: Vec::new(),
            busy: false,
            ask: None,
            last_ask: None,
            ask_seq: 0,
            last_text: String::new(),
            sender: mpsc::channel().0,
        }
    }

    fn run(mut self) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        self.sender = sender.clone();
        self.spawn_stdin_reader(sender.clone());
        self.spawn_event_reader(sender);
        // The pane's transcript right away, so the tab opens with its history.
        self.seed_from_list();
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        loop {
            match receiver.recv_timeout(POLL) {
                Ok(Incoming::Command(command)) => self.command(&command, &mut out)?,
                Ok(Incoming::State(event)) => self.on_event(&event, &mut out)?,
                Ok(Incoming::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.tail(&mut out)?;
        }
        Ok(())
    }

    fn spawn_stdin_reader(&self, sender: Sender<Incoming>) {
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in std::io::BufRead::lines(stdin.lock()) {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let incoming = match serde_json::from_str::<Value>(line.trim()) {
                    Ok(command) => Incoming::Command(command),
                    Err(error) => Incoming::Command(json!({
                        "type": "parse",
                        "error": format!("Failed to parse command: {error}"),
                    })),
                };
                if sender.send(incoming).is_err() {
                    return;
                }
            }
            let _ = sender.send(Incoming::Closed);
        });
    }

    /// The host's events while it lives; a host that ends is opened again.
    fn spawn_event_reader(&self, sender: Sender<Incoming>) {
        let host_kind = self.host.kind();
        let session = self.host.session().to_string();
        let pane = self.pane;
        std::thread::spawn(move || {
            let mut backoff = Duration::from_millis(200);
            loop {
                let host = match pane_host::from_config(host_kind, &session) {
                    Ok(host) => host,
                    Err(_) => return,
                };
                let mut events = match host.events(&[pane]) {
                    Ok(events) => events,
                    Err(_) => {
                        std::thread::sleep(backoff);
                        backoff = (backoff * 2).min(Duration::from_secs(5));
                        continue;
                    }
                };
                while let Some(Ok(event)) = events.next_event() {
                    if sender.send(Incoming::State(Box::new(event))).is_err() {
                        return;
                    }
                }
                drop(events);
                backoff = Duration::from_millis(200);
                std::thread::sleep(backoff);
            }
        });
    }

    /// The pane as the host lists it now: the transcript to read before the
    /// events start arriving.
    fn seed_from_list(&mut self) {
        let Ok(panes) = self.host.list() else {
            return;
        };
        if let Some(info) = panes.into_iter().find(|info| info.id == self.pane) {
            self.follow_transcript(info.transcript, info.session_id);
        }
    }

    fn write(&self, out: &mut impl Write, record: &Value) -> Result<()> {
        writeln!(out, "{record}")?;
        out.flush()?;
        Ok(())
    }

    fn emit(&mut self, events: &[Value], out: &mut impl Write) -> Result<()> {
        for event in events {
            if event["type"] == "message_end" && event["message"]["role"] == "assistant" {
                self.last_text = event["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            self.write(out, event)?;
        }
        Ok(())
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

    fn command(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let id = command["id"].clone();
        match command["type"].as_str().unwrap_or_default() {
            "prompt" => self.prompt(command, id, out),
            "abort" => self.abort(id, out),
            "get_messages" => {
                let messages = self.messages.clone();
                self.respond(out, id, "get_messages", json!({"messages": messages}), true)
            }
            // No desktop channel: what the app asks for there has no answer in
            // a pane followed from outside, and its prompts belong to the pane.
            "get_commands" => self.respond(out, id, "get_commands", json!({"commands": []}), true),
            "get_state" => self.respond(out, id, "get_state", self.state_object(), true),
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
            // Counters belong to the pane's own session; the tab shows none
            // rather than numbers it does not have.
            "get_session_stats" => self.respond(
                out,
                id,
                "get_session_stats",
                json!({
                    "sessionId": self.claude_session,
                    "userMessages": 0,
                    "assistantMessages": 0,
                    "toolCalls": 0,
                    "toolResults": 0,
                    "totalMessages": self.messages.len(),
                    "tokens": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0},
                    "cost": 0.0,
                    "contextUsage": {"tokens": 0, "contextWindow": 200_000, "percent": null},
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
            // The pane's own model and thinking are Claude Code's: the app's
            // pickers stop at saying yes instead of pretending to change them.
            "set_model" => {
                if let Some(model) = command["modelId"].as_str().filter(|id| !id.is_empty()) {
                    self.model = model.to_string();
                }
                let object = models::model_object(&self.model);
                self.respond(out, id, "set_model", object, true)
            }
            "set_thinking_level" | "set_session_name" | "clear_queue" => self.respond(
                out,
                id,
                command["type"].as_str().unwrap_or_default(),
                Value::Null,
                true,
            ),
            "new_session" => self.fail_error(
                out,
                id,
                "new_session",
                "This tab follows a zterm pane: start a new session in the terminal.",
            ),
            // The app's answer to an ask dialog.
            "extension_ui_response" => self.answer_ask(command, out),
            "" => self.fail_error(
                out,
                id,
                "parse",
                command["error"].as_str().unwrap_or("Unreadable command"),
            ),
            other => self.fail_error(
                out,
                id,
                other,
                &format!("{other} is not supported by a followed pane"),
            ),
        }
    }

    fn prompt(&mut self, command: &Value, id: Value, out: &mut impl Write) -> Result<()> {
        let message = command["message"].as_str().unwrap_or_default().to_string();
        // The desktop channel of a normal tab is not here, but a stray request
        // must never be typed into the pane.
        if message.starts_with(crate::desktop::PROMPT_COMMAND) {
            return self.respond(out, id, "prompt", json!({"disposition": "handled"}), true);
        }
        if self.busy {
            return self.fail_error(
                out,
                id,
                "prompt",
                "The pane is still working on the last turn; abort it first.",
            );
        }
        // No local echo: the transcript writes the user's message and that is
        // what the chat shows (a second one would double it).
        match self.host.send(self.pane, &message, true) {
            Ok(()) => {}
            Err(error) => return self.fail_error(out, id, "prompt", &format!("{error:#}")),
        }
        self.busy = true;
        self.respond(out, id, "prompt", json!({"disposition": "started"}), true)?;
        self.emit(&[json!({"type": "agent_start"})], out)
    }

    fn abort(&mut self, id: Value, out: &mut impl Write) -> Result<()> {
        if self.busy {
            // Esc in the pane is Claude Code's own interrupt.
            if let Err(error) = self.host.keys(self.pane, &["esc"]) {
                return self.fail_error(out, id, "abort", &format!("{error:#}"));
            }
            self.busy = false;
            self.emit(
                &[
                    json!({"type": "agent_end", "messages": [], "willRetry": false, "costUsd": 0.0}),
                    json!({"type": "agent_settled", "aborted": true}),
                ],
                out,
            )?;
        }
        self.respond(out, id, "abort", Value::Null, true)
    }

    /// One event of the pane: its new state and, when the host says so, the
    /// transcript it is writing (a `/clear` or a compaction opens another).
    fn on_event(&mut self, event: &PaneEvent, out: &mut impl Write) -> Result<()> {
        if event.ev != "state" {
            return Ok(());
        }
        let info = &event.info;
        self.follow_transcript(info.transcript.clone(), info.session_id.clone());
        match event.state() {
            Some("working") => {
                if !self.busy {
                    self.busy = true;
                    self.emit(&[json!({"type": "agent_start"})], out)?;
                }
            }
            Some("ask") => {
                self.busy = true;
                if let Some(ask) = event.ask.clone() {
                    self.show_ask(ask, out)?;
                }
            }
            Some("done" | "idle") => self.close_turn(out, false)?,
            _ => {}
        }
        Ok(())
    }

    /// Read the transcript from the start when the pane names another one.
    fn follow_transcript(&mut self, transcript: Option<String>, session_id: Option<String>) {
        if session_id.is_some() {
            self.claude_session = session_id;
        }
        let Some(transcript) = transcript else {
            return;
        };
        let path = PathBuf::from(transcript);
        if self.transcript.as_deref() == Some(path.as_path()) {
            return;
        }
        self.messages = resume::load_file(&path);
        self.offset = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        self.transcript = Some(path);
        self.pending.clear();
        self.stream = Stream::default();
    }

    /// Copy what the transcript grew since the last read; a line written in
    /// two pieces waits for its end.
    fn tail(&mut self, out: &mut impl Write) -> Result<()> {
        let Some(path) = self.transcript.clone() else {
            return Ok(());
        };
        let Ok(mut file) = std::fs::File::open(&path) else {
            return Ok(());
        };
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        if len < self.offset {
            // Rewritten or truncated: start over, it is another conversation.
            self.offset = 0;
            self.pending.clear();
        }
        if len == self.offset {
            return Ok(());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        self.pending.extend_from_slice(&bytes);
        let complete = match self.pending.iter().rposition(|byte| *byte == b'\n') {
            Some(end) => self.pending.drain(..=end).collect::<Vec<u8>>(),
            None => return Ok(()),
        };
        let text = String::from_utf8_lossy(&complete);
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let Ok(record) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            self.record(&record, out)?;
        }
        Ok(())
    }

    fn record(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        // A session's own records end its turn; a subagent's sidechain is
        // another thread and never the chat's.
        if record["type"] == "system"
            && matches!(
                record["subtype"].as_str(),
                Some("turn_duration" | "stop_hook_summary")
            )
        {
            return self.close_turn(out, false);
        }
        let events = self.stream.feed(record);
        self.emit(&events, out)
    }

    /// The turn is over: the open message closes and the tab goes quiet.
    fn close_turn(&mut self, out: &mut impl Write, aborted: bool) -> Result<()> {
        let mut events = self.stream.close();
        if self.busy {
            self.busy = false;
            events.push(
                json!({"type": "agent_end", "messages": [], "willRetry": false, "costUsd": 0.0}),
            );
            events.push(json!({"type": "agent_settled", "aborted": aborted}));
        }
        self.emit(&events, out)
    }

    /// The pane's ask as the dialog the app answers, once per ask.
    fn show_ask(&mut self, ask: Ask, out: &mut impl Write) -> Result<()> {
        if self.last_ask.as_ref() == Some(&ask) {
            return Ok(());
        }
        self.ask_seq += 1;
        let id = format!("gsg-ask-{}", self.ask_seq);
        let dialog = match ask.kind.as_str() {
            "question" => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "select",
                "title": ask.text,
                "options": ask.options,
            }),
            "plan" => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "select",
                "title": ask.text,
                "options": PLAN_OPTIONS,
            }),
            "input" => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "input",
                "title": ask.text,
            }),
            // `permission`: the same three answers a Claude Code ask has.
            _ => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "select",
                "title": title(&ask),
                "options": permissions::OPTIONS,
            }),
        };
        self.last_ask = Some(ask.clone());
        self.ask = Some((id, ask));
        self.write(out, &dialog)
    }

    /// The app's answer, as the pane's own answer (`accept`, `session`,
    /// `decline` or the number of an option).
    fn answer_ask(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let Some((id, ask)) = self.ask.clone() else {
            return Ok(());
        };
        if command["id"].as_str() != Some(id.as_str()) {
            return Ok(());
        }
        self.ask = None;
        let (choice, text) = decision(&ask, command);
        // A host may not be able to answer: the dialog says nothing happened
        // and the person answers in the terminal instead.
        if let Err(error) = self
            .host
            .answer(self.pane, choice.as_deref(), text.as_deref())
        {
            return self.write(
                out,
                &json!({
                    "type": "extension_ui_request",
                    "id": format!("{id}-error"),
                    "method": "notify",
                    "message": format!("Could not answer the pane: {error:#}"),
                    "notifyType": "error",
                }),
            );
        }
        Ok(())
    }

    fn state_object(&self) -> Value {
        json!({
            "model": models::model_object(&self.model),
            "thinkingLevel": "off",
            "isStreaming": self.busy,
            "isCompacting": false,
            "steeringMode": "all",
            "followUpMode": "one-at-a-time",
            "sessionId": self.claude_session,
            "sessionName": Value::Null,
            "autoCompactionEnabled": false,
            "messageCount": self.messages.len(),
            "pendingMessageCount": 0,
        })
    }
}

/// The plan ask's two answers: zterm answers a plan by number, never by
/// `accept` (that would change Claude Code's permission mode).
const PLAN_OPTIONS: [&str; 2] = ["Approve plan", "Deny"];

/// The one line naming a permission ask.
fn title(ask: &Ask) -> String {
    let head = match ask.tool.is_empty() {
        true => "Claude Code wants permission".to_string(),
        false => format!("{}: {}", ask.tool, ask.input),
    };
    let line = head.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(140) {
        Some((index, _)) => format!("{}…", &line[..index]),
        None => line,
    }
}

/// What to tell the host for the app's answer: the decision and, for an
/// `input` ask, the text (which takes no decision of its own).
fn decision(ask: &Ask, command: &Value) -> (Option<String>, Option<String>) {
    if command["cancelled"] == true {
        return (Some("decline".to_string()), None);
    }
    let value = command["value"].as_str().unwrap_or_default();
    let choice = match ask.kind.as_str() {
        "permission" => {
            let index = permissions::OPTIONS
                .iter()
                .position(|option| *option == value)
                .unwrap_or(permissions::OPTIONS.len() - 1);
            ["accept", "session", "decline"][index].to_string()
        }
        "question" => {
            let index = ask
                .options
                .iter()
                .position(|option| option == value)
                .map(|index| index + 1)
                .unwrap_or(1);
            index.to_string()
        }
        "plan" => match value {
            "Approve plan" => "1".to_string(),
            _ => "decline".to_string(),
        },
        "input" => return (None, Some(value.to_string())),
        _ => "decline".to_string(),
    };
    (Some(choice), None)
}

/// What Claude Code reported about token use, in Pi's shape.
fn usage(usage: &Value) -> Value {
    let cache_read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
    let cache_write = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    let input = usage["input_tokens"].as_u64().unwrap_or(0);
    let output = usage["output_tokens"].as_u64().unwrap_or(0);
    json!({
        "input": input,
        "output": output,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": input + output + cache_read + cache_write,
        "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0, "total": 0.0}
    })
}

/// One message under construction, from the whole records a transcript
/// carries (no deltas): each block is announced, streamed whole and closed
/// in its own update, so the chat draws the turn as it is written.
#[derive(Default)]
struct Stream {
    id: Option<String>,
    blocks: Vec<Value>,
    open: bool,
    usage: Value,
    index: usize,
    /// Tool name and arguments by `tool_use` id, for the result that closes it.
    tools: HashMap<String, (String, Value)>,
}

impl Stream {
    fn feed(&mut self, record: &Value) -> Vec<Value> {
        if record["isSidechain"] == true || record["isMeta"] == true {
            return Vec::new();
        }
        match record["type"].as_str() {
            Some("user") => self.user(record),
            Some("assistant") => self.assistant(record),
            _ => Vec::new(),
        }
    }

    /// A prompt is the person's message; a record carrying tool results is
    /// the tools answering, not the person typing.
    fn user(&mut self, record: &Value) -> Vec<Value> {
        let content = &record["message"]["content"];
        if content
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_result"))
        {
            return content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "tool_result")
                .map(|block| self.tool_end(block))
                .collect();
        }
        // The history's own reader builds the message, so a prompt looks the
        // same live as it does when the tab opens.
        let mut messages = Vec::new();
        resume::user_message(record, &mut messages);
        let mut events = self.close();
        for message in messages {
            events.push(json!({"type": "message_start", "message": message}));
            events.push(json!({"type": "message_end", "message": message}));
        }
        events
    }

    fn assistant(&mut self, record: &Value) -> Vec<Value> {
        let message = &record["message"];
        let id = message["id"].as_str().unwrap_or_default();
        if id.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        // One API message arrives as one record per block, all under the same
        // id: the first opens the message, the rest add to it.
        if self.id.as_deref() != Some(id) {
            events.extend(self.close());
            self.id = Some(id.to_string());
            self.open = true;
            self.blocks.clear();
            self.index = 0;
            self.usage = usage(&message["usage"]);
            events.push(json!({
                "type": "message_start",
                "message": {"role": "assistant", "content": [], "usage": self.usage},
            }));
        }
        for part in message["content"].as_array().cloned().unwrap_or_default() {
            match part["type"].as_str() {
                Some("text") => {
                    let text = part["text"].as_str().unwrap_or_default().to_string();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let index = self.next_index();
                    events.push(self.update(index, "text_start", json!({})));
                    events.push(self.update(index, "text_delta", json!({"delta": text})));
                    events.push(self.update(index, "text_end", json!({"content": text})));
                    self.blocks.push(json!({"type": "text", "text": text}));
                }
                Some("thinking") => {
                    let text = part["thinking"].as_str().unwrap_or_default().to_string();
                    let index = self.next_index();
                    events.push(self.update(index, "thinking_start", json!({})));
                    events.push(self.update(index, "thinking_delta", json!({"delta": text})));
                    events.push(self.update(index, "thinking_end", json!({"content": text})));
                    self.blocks
                        .push(json!({"type": "thinking", "thinking": text}));
                }
                Some("tool_use") => {
                    let call = part["id"].as_str().unwrap_or_default().to_string();
                    if self
                        .blocks
                        .iter()
                        .any(|block| block["type"] == "toolCall" && block["id"] == call.as_str())
                    {
                        continue;
                    }
                    let name = part["name"].as_str().unwrap_or_default().to_string();
                    let arguments = part["input"].clone();
                    let index = self.next_index();
                    events.push(self.update(
                        index,
                        "toolcall_start",
                        json!({"id": call.clone(), "toolName": name.clone()}),
                    ));
                    events.push(self.update(
                        index,
                        "toolcall_delta",
                        json!({"delta": arguments.to_string()}),
                    ));
                    events.push(self.update(
                        index,
                        "toolcall_end",
                        json!({"toolCall": {"id": call.clone(), "name": name.clone(), "arguments": arguments.clone()}}),
                    ));
                    events.push(json!({
                        "type": "tool_execution_start",
                        "toolCallId": call.clone(),
                        "toolName": name.clone(),
                        "args": arguments.clone(),
                    }));
                    self.tools
                        .insert(call.clone(), (name.clone(), arguments.clone()));
                    self.blocks.push(json!({
                        "type": "toolCall", "id": call, "name": name, "arguments": arguments,
                    }));
                }
                _ => {}
            }
        }
        events
    }

    fn next_index(&mut self) -> usize {
        self.index += 1;
        self.index - 1
    }

    fn update(&self, index: usize, kind: &str, fields: Value) -> Value {
        let mut event = fields;
        if let Some(object) = event.as_object_mut() {
            object.insert("type".to_string(), json!(kind));
            object.insert("contentIndex".to_string(), json!(index));
        }
        json!({"type": "message_update", "usage": self.usage, "assistantMessageEvent": event})
    }

    /// The tool result that closes the call Pi was told started.
    fn tool_end(&mut self, block: &Value) -> Value {
        let id = block["tool_use_id"].as_str().unwrap_or_default();
        let (name, args) = self.tools.remove(id).unwrap_or_default();
        json!({
            "type": "tool_execution_end",
            "toolCallId": id,
            "toolName": name,
            "isError": block["is_error"].as_bool().unwrap_or(false),
            "result": {"content": result_content(&block["content"]), "details": args},
        })
    }

    /// The message ends, with the blocks the records built.
    fn close(&mut self) -> Vec<Value> {
        if !self.open {
            return Vec::new();
        }
        self.open = false;
        self.id = None;
        let content = std::mem::take(&mut self.blocks);
        if content.is_empty() {
            return Vec::new();
        }
        vec![json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": content,
                "usage": self.usage,
                "stopReason": "stop",
            },
        })]
    }
}

/// A tool result's blocks in Pi's shape.
fn result_content(content: &Value) -> Vec<Value> {
    match content {
        Value::String(text) => vec![json!({"type": "text", "text": text})],
        other => other
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => Some(json!({"type": "text", "text": part["text"]})),
                Some("image") => Some(json!({
                    "type": "image",
                    "data": part["data"].as_str().or_else(|| part["source"]["data"].as_str()),
                    "mimeType": part["mimeType"]
                        .as_str()
                        .or_else(|| part["source"]["media_type"].as_str())
                        .unwrap_or("image/png"),
                })),
                _ => None,
            })
            .collect(),
    }
}

/// Read a transcript file the way the tailer does, for a test's fixture.
#[cfg(test)]
fn records_of(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use pane_host::{EventStream, PaneInfo};

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/follow-transcript.jsonl")
    }

    /// A copy of the fixture in the test's own file, for a test that appends.
    fn copy(name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(fixture(), &path).unwrap();
        path
    }

    /// A host in memory: nobody runs anything, and what the caller did shows
    /// in `calls`.
    #[derive(Default)]
    struct FakeHost {
        transcript: Option<PathBuf>,
        events: Vec<String>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl FakeHost {
        fn watch(transcript: &Path) -> Self {
            Self {
                transcript: Some(transcript.to_path_buf()),
                ..FakeHost::default()
            }
        }

        fn pane(&self) -> PaneInfo {
            PaneInfo {
                id: 7,
                agent: Some("claude".to_string()),
                state: Some("idle".to_string()),
                transcript: self
                    .transcript
                    .as_ref()
                    .map(|path| path.display().to_string()),
                session_id: Some("abc".to_string()),
                ..PaneInfo::default()
            }
        }
    }

    impl PaneHost for FakeHost {
        fn kind(&self) -> &'static str {
            "fake"
        }
        fn session(&self) -> &str {
            "test"
        }
        fn list(&self) -> Result<Vec<PaneInfo>> {
            Ok(vec![self.pane()])
        }
        fn events(&self, _panes: &[u64]) -> Result<EventStream> {
            let mut child = std::process::Command::new("cat")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all((self.events.join("\n") + "\n").as_bytes())?;
            }
            let stdout = child.stdout.take().unwrap();
            Ok(EventStream::from_parts(child, stdout))
        }
        fn send(&self, pane: u64, text: &str, submit: bool) -> Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("send {pane} {text} {submit}"));
            Ok(())
        }
        fn keys(&self, pane: u64, keys: &[&str]) -> Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("keys {pane} {keys:?}"));
            Ok(())
        }
        fn answer(&self, pane: u64, choice: Option<&str>, text: Option<&str>) -> Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("answer {pane} {choice:?} {text:?}"));
            Ok(())
        }
        fn attach_command(&self, pane: u64) -> Vec<String> {
            vec!["attach".to_string(), pane.to_string()]
        }
    }

    /// A follow with its loop off, and what its host was told: the tests
    /// drive it record by record.
    fn follow(host: FakeHost) -> (Follow, Arc<Mutex<Vec<String>>>) {
        let calls = host.calls.clone();
        let boxed: Box<dyn PaneHost> = Box::new(host);
        let mut follow = Follow::new(args::Options::default(), boxed, 7);
        let mut out = Vec::new();
        follow.seed_from_list();
        follow.tail(&mut out).expect("the fixture reads");
        assert!(out.is_empty(), "the seed is history, not events");
        (follow, calls)
    }

    fn events_from(out: &[u8]) -> Vec<Value> {
        String::from_utf8_lossy(out)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
        events
            .iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    #[test]
    fn the_fixture_is_history_and_nothing_else() {
        let messages = resume::load_file(&fixture());
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap_or("?"))
            .collect();
        // One API message arrives as one record per block: the history keeps
        // them as they were written, sidechains and meta records out.
        assert_eq!(
            roles,
            ["user", "assistant", "assistant", "assistant", "toolResult"]
        );
        assert_eq!(messages[0]["content"], "¿Seguís?");
        assert_eq!(messages[4]["toolCallId"], "t1");
        assert!(messages[4]["isError"] == true);
    }

    #[test]
    fn the_tail_reads_only_what_grew_and_waits_for_a_whole_line() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("follow-tail.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        let (mut follow, _) = follow(FakeHost::default());
        follow.transcript = Some(path.clone());
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        assert!(out.is_empty());

        // A line written in two pieces is not read until its end arrives.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let first =
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"par"#;
        file.write_all(first.as_bytes()).unwrap();
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));

        let rest = r#"tial"}],"usage":{}}}"#;
        file.write_all(format!("{rest}\n").as_bytes()).unwrap();
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        let texts: String = of_type(&events, "message_update")
            .iter()
            .filter_map(|event| event["assistantMessageEvent"]["delta"].as_str())
            .collect();
        assert_eq!(texts, "partial");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_live_turn_streams_block_by_block_and_closes_with_its_message() {
        let path = copy("follow-live.jsonl");
        let (mut follow, _) = follow(FakeHost::watch(&path));
        assert_eq!(follow.messages.len(), 5);
        let mut out = Vec::new();

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        // A prompt, one API message written as two records, a tool result,
        // the sidechain a subagent writes and the turn's end.
        let appended = [
            json!({"type": "user", "message": {"role": "user", "content": "hacé algo"}}),
            json!({"type": "assistant", "message": {"id": "m5", "usage": {"input_tokens": 3, "output_tokens": 1}, "content": [{"type": "thinking", "thinking": "pienso"}]}}),
            json!({"type": "assistant", "message": {"id": "m5", "content": [{"type": "text", "text": "listo"}, {"type": "tool_use", "id": "t5", "name": "Bash", "input": {"command": "ls"}}]}}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t5", "content": "a.txt"}]}}),
            json!({"type": "user", "isSidechain": true, "message": {"role": "user", "content": "subagente"}}),
            json!({"type": "system", "subtype": "turn_duration", "durationMs": 10}),
        ];
        for record in appended {
            writeln!(file, "{record}").unwrap();
        }
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);

        // The prompt is the transcript's, the assistant's message opens once.
        assert_eq!(of_type(&events, "message_start").len(), 2, "{events:?}");
        let users = of_type(&events, "message_start")
            .into_iter()
            .filter(|event| event["message"]["role"] == "user")
            .count();
        assert_eq!(users, 1, "once, never the sidechain's");
        // One message per API message, and it ends where the turn does.
        assert_eq!(of_type(&events, "message_end").len(), 2);
        let blocks = of_type(&events, "message_end")[1]["message"]["content"]
            .as_array()
            .unwrap();
        assert_eq!(
            blocks.len(),
            3,
            "thinking, text and the tool call: {blocks:?}"
        );
        assert!(blocks.iter().any(|block| block["type"] == "thinking"));
        assert!(blocks.iter().any(|block| block["type"] == "toolCall"));
        // Each block reached the chat before the message closed.
        let kinds: Vec<&str> = of_type(&events, "message_update")
            .iter()
            .filter_map(|event| event["assistantMessageEvent"]["type"].as_str())
            .collect();
        assert!(kinds.contains(&"thinking_start"), "{kinds:?}");
        assert!(kinds.contains(&"text_start"), "{kinds:?}");
        assert!(kinds.contains(&"toolcall_end"), "{kinds:?}");
        let end = of_type(&events, "tool_execution_end");
        assert_eq!(end.len(), 1);
        assert_eq!(end[0]["toolName"], "Bash");
        assert_eq!(end[0]["result"]["content"][0]["text"], "a.txt");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_panes_state_ends_the_turn_when_the_transcript_does_not() {
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working"}"#).unwrap();
        follow.on_event(&working, &mut out).unwrap();
        assert!(follow.busy);
        let done = pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"done"}"#).unwrap();
        follow.on_event(&done, &mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "agent_start").len(), 1);
        assert_eq!(of_type(&events, "agent_end").len(), 1);
        assert_eq!(of_type(&events, "agent_settled")[0]["aborted"], false);
        assert!(!follow.busy);
    }

    #[test]
    fn a_prompt_is_typed_in_the_pane_and_never_echoed_locally() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "1", "type": "prompt", "message": "arreglá el bug"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["send 7 arreglá el bug true"]
        );
        let events = events_from(&out);
        assert_eq!(of_type(&events, "agent_start").len(), 1);
        // The user's own bubble comes from the transcript, not from here.
        assert!(of_type(&events, "message_start").is_empty());
        assert!(follow.busy);

        // The busy turn refuses a second prompt instead of typing it.
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "2", "type": "prompt", "message": "otra"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert!(String::from_utf8_lossy(&out).contains("\"success\":false"));
    }

    #[test]
    fn an_ask_becomes_a_dialog_and_its_answer_reaches_the_pane() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        // A permission ask: the same three options a Claude Code ask has.
        let ask = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"permission","tool":"Write","input":"/tmp/x.txt"}}"#,
        )
        .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        let dialog = events_from(&out);
        assert_eq!(dialog[0]["method"], "select");
        assert_eq!(dialog[0]["title"], "Write: /tmp/x.txt");
        assert_eq!(dialog[0]["options"], json!(permissions::OPTIONS));
        let id = dialog[0]["id"].as_str().unwrap().to_string();

        follow
            .answer_ask(
                &json!({"type": "extension_ui_response", "id": id, "value": "Always allow in this session"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["answer 7 Some(\"session\") None"]
        );

        // The same ask twice is one dialog.
        let mut out = Vec::new();
        follow.on_event(&ask, &mut out).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn a_question_lists_its_options_and_answers_by_number() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        let ask = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"question","text":"¿Seguimos?","options":["Sí","No"]}}"#,
        )
        .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        let dialog = events_from(&out);
        assert_eq!(dialog[0]["options"], json!(["Sí", "No"]));
        let id = dialog[0]["id"].as_str().unwrap().to_string();
        follow
            .answer_ask(
                &json!({"type": "extension_ui_response", "id": id, "value": "No"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["answer 7 Some(\"2\") None"]
        );
    }

    #[test]
    fn a_host_that_cannot_answer_says_so_instead_of_pretending() {
        struct DeafHost;
        impl PaneHost for DeafHost {
            fn kind(&self) -> &'static str {
                "deaf"
            }
            fn session(&self) -> &str {
                "test"
            }
            fn list(&self) -> Result<Vec<PaneInfo>> {
                Ok(Vec::new())
            }
            fn events(&self, _panes: &[u64]) -> Result<EventStream> {
                Err(anyhow!("no events"))
            }
            fn send(&self, _pane: u64, _text: &str, _submit: bool) -> Result<()> {
                Ok(())
            }
            fn keys(&self, _pane: u64, _keys: &[&str]) -> Result<()> {
                Ok(())
            }
            fn answer(&self, _pane: u64, _choice: Option<&str>, _text: Option<&str>) -> Result<()> {
                Err(anyhow!("cannot answer"))
            }
            fn attach_command(&self, _pane: u64) -> Vec<String> {
                Vec::new()
            }
        }
        let mut follow = Follow::new(args::Options::default(), Box::new(DeafHost), 7);
        let mut out = Vec::new();
        follow.ask = Some((
            "gsg-ask-1".to_string(),
            Ask {
                kind: "permission".to_string(),
                ..Ask::default()
            },
        ));
        follow
            .answer_ask(
                &json!({"type": "extension_ui_response", "id": "gsg-ask-1", "value": "Allow once"}),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        assert_eq!(events[0]["method"], "notify");
        assert!(
            events[0]["message"]
                .as_str()
                .unwrap()
                .contains("cannot answer")
        );
    }

    #[test]
    fn a_followed_tab_never_runs_claude_code() {
        // The mode is selected by the flag, and its history is the file's.
        let options = args::parse(
            ["--mode", "rpc", "--host", "zterm", "--follow-pane", "7"].map(str::to_string),
        );
        assert_eq!(options.follow_pane, Some(7));
        assert_eq!(options.host.as_deref(), Some("zterm"));
        assert!(
            records_of(&fixture()).len() > 5,
            "the fixture has filtered records too"
        );
    }
}
