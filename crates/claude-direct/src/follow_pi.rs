//! `--follow-pane <N> --follow-format pi`: a tab that shows a pane's Pi (gs)
//! session.
//!
//! The sibling of `follow.rs` for a pane that runs Pi instead of Claude Code.
//! Pi's session file (`~/.gentle-shell/agent/sessions/--<cwd>--/<date>_<id>.jsonl`,
//! which the pane host names as its transcript: zanagsu.dots
//! `extensions/zterm-status.ts`) already holds Pi's own messages, the shape
//! the desktop's RPC speaks, so nothing is translated: `get_messages` is the
//! branch the file ends on, and every `message` entry appended afterwards goes
//! out as Pi's streaming events (`message_start`/`message_update`/
//! `message_end`, `tool_execution_start`/`_end`). The file is only read: no
//! second Pi ever opens it.
//!
//! The rest is `follow.rs`'s: the stdin and pane-event readers, the [`Tail`]
//! of the file, a prompt typed into the pane (`PaneHost::send`), an abort as
//! Esc, the turn opened and closed by the pane's state, and the pane's ask as
//! a dialog answered through the host.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Context, Result};
use pane_host::{Ask, PaneEvent, PaneHost};
use serde_json::{Value, json};

use crate::args::Options;
use crate::follow::{Follow, Incoming, POLL, Tail};
use crate::{desktop, models};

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
    FollowPi::new(host, pane).run()
}

pub struct FollowPi {
    host: Box<dyn PaneHost>,
    pane: u64,
    session_id: Option<String>,
    transcript: Option<PathBuf>,
    tail: Tail,
    /// The conversation as it was when the tab opened, for `get_messages`.
    messages: Vec<Value>,
    model: Value,
    /// The session's thinking level, when it recorded one.
    thinking: Option<String>,
    /// The model and level the app was last told, so a change (a `/model`,
    /// a `/thinking`, another session) goes out once.
    shown: (Value, Option<String>),
    busy: bool,
    /// The ask the pane waits on, with the dialog id the app answers.
    ask: Option<(String, Ask)>,
    last_ask: Option<Ask>,
    ask_seq: u64,
    last_text: String,
    /// Prompts this bridge typed while the turn ran: Pi steers them in when
    /// its turn allows, so until their `user` message lands they are the
    /// app's `N queued` line.
    queued: Vec<String>,
}

impl FollowPi {
    fn new(host: Box<dyn PaneHost>, pane: u64) -> Self {
        Self {
            host,
            pane,
            session_id: None,
            transcript: None,
            tail: Tail::default(),
            messages: Vec::new(),
            model: Value::Null,
            thinking: None,
            shown: (Value::Null, None),
            busy: false,
            ask: None,
            last_ask: None,
            ask_seq: 0,
            last_text: String::new(),
            queued: Vec::new(),
        }
    }

    fn run(mut self) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        Follow::spawn_stdin_reader(sender.clone());
        Follow::spawn_event_reader(
            self.host.kind(),
            self.host.session().to_string(),
            self.pane,
            sender,
        );
        self.seed_from_list();
        self.shown = (self.model_object(), self.thinking.clone());
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        loop {
            match receiver.recv_timeout(POLL) {
                Ok(Incoming::Command(command)) => self.command(&command, &mut out)?,
                Ok(Incoming::State(event)) => {
                    if super::follow::pane_gone(&*self.host, self.pane, &event) {
                        super::follow::withdraw_ask(&mut self.ask, &mut out)?;
                        break;
                    }
                    self.on_event(&event, &mut out)?
                }
                Ok(Incoming::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Incoming::Suggestion(..)) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.tail(&mut out)?;
        }
        Ok(())
    }

    fn seed_from_list(&mut self) {
        let Ok(panes) = self.host.list() else {
            return;
        };
        match panes.into_iter().find(|info| info.id == self.pane) {
            Some(info) => {
                self.follow_transcript(info.transcript, info.session_id);
                // zanagsu: a session with nothing written yet names no model:
                // the one it was started with, else Pi's default.
                if self.model.is_null() {
                    self.model = start_model(self.host.launch_model(self.pane));
                }
            }
            // zanagsu: the pane is gone already: nothing to follow.
            None => std::process::exit(0),
        }
    }

    /// Read the session from the start when the pane names another one (a
    /// `/new`, a `/resume`).
    fn follow_transcript(&mut self, transcript: Option<String>, session_id: Option<String>) {
        if session_id.is_some() {
            self.session_id = session_id;
        }
        let Some(transcript) = transcript else {
            return;
        };
        let path = PathBuf::from(transcript);
        if self.transcript.as_deref() == Some(path.as_path()) {
            return;
        }
        let entries = entries_of(&path);
        self.messages = branch_messages(&entries);
        // zanagsu: a file with no model yet keeps the one the pane started with.
        let model = last_model(&entries);
        if !model.is_null() || self.model.is_null() {
            self.model = model;
        }
        self.thinking = last_thinking(&entries);
        self.tail.skip(&path);
        self.transcript = Some(path);
    }

    fn write(&self, out: &mut impl Write, record: &Value) -> Result<()> {
        writeln!(out, "{record}")?;
        out.flush()?;
        Ok(())
    }

    fn emit(&mut self, events: &[Value], out: &mut impl Write) -> Result<()> {
        for event in events {
            if event["type"] == "message_end" && event["message"]["role"] == "assistant" {
                let text = text_of(&event["message"]);
                if !text.is_empty() {
                    self.last_text = text;
                }
            }
            self.write(out, event)?;
        }
        Ok(())
    }

    fn respond(&self, out: &mut impl Write, id: Value, command: &str, data: Value) -> Result<()> {
        let mut response =
            json!({"id": id, "type": "response", "command": command, "success": true});
        if !data.is_null() {
            response["data"] = data;
        }
        self.write(out, &response)
    }

    fn fail(&self, out: &mut impl Write, id: Value, command: &str, error: &str) -> Result<()> {
        self.write(
            out,
            &json!({"id": id, "type": "response", "command": command, "success": false, "error": error}),
        )
    }

    fn command(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let id = command["id"].clone();
        let kind = command["type"].as_str().unwrap_or_default();
        match kind {
            "prompt" | "steer" | "follow_up" => self.prompt(command, id, out),
            "abort" => self.abort(id, out),
            "get_messages" => {
                // A tool call still waiting on its result (a dialog, a long
                // command) is the turn under way: as history it would draw
                // as failed, so it goes out as the live turn instead.
                let split = unfinished_from(&self.messages).unwrap_or(self.messages.len());
                let (done, live) = self.messages.split_at(split);
                let (done, live) = (done.to_vec(), live.to_vec());
                self.respond(out, id, "get_messages", json!({"messages": done}))?;
                if !live.is_empty() {
                    self.open_turn(out)?;
                    let events: Vec<Value> = live.iter().flat_map(live_events).collect();
                    self.emit(&events, out)?;
                }
                Ok(())
            }
            "get_commands" => self.respond(out, id, "get_commands", json!({"commands": []})),
            "get_state" => self.respond(out, id, "get_state", self.state_object()),
            "get_available_models" => self.respond(
                out,
                id,
                "get_available_models",
                json!({"models": models::known_models()}),
            ),
            "get_available_thinking_levels" => self.respond(
                out,
                id,
                "get_available_thinking_levels",
                json!({"levels": models::THINKING_LEVELS}),
            ),
            "get_last_assistant_text" => {
                let text = self.last_text.clone();
                self.respond(out, id, kind, json!({"text": text}))
            }
            // The pane's model and thinking are its Pi's own: the choice is
            // typed there (`/model provider/id`, `/thinking level`) and the
            // tab shows what the session file then records, not the choice.
            "set_model" => {
                let requested = command["modelId"].as_str().unwrap_or_default();
                if requested.is_empty() {
                    return self.fail(out, id, kind, "set_model names no model");
                }
                let provider = crate::catalog::catalog()
                    .find(requested)
                    .map(|entry| entry.provider_id.clone())
                    .or_else(|| command["provider"].as_str().map(str::to_lowercase))
                    .filter(|provider| !provider.is_empty());
                let reference = match provider {
                    Some(provider) => format!("{provider}/{requested}"),
                    None => requested.to_string(),
                };
                if let Err(error) = self
                    .host
                    .send(self.pane, &format!("/model {reference}"), true)
                {
                    return self.fail(out, id, kind, &format!("{error:#}"));
                }
                let data = self.model_object();
                self.respond(out, id, kind, data)
            }
            "set_thinking_level" => {
                let level = command["level"].as_str().unwrap_or_default();
                if level.is_empty() {
                    return self.fail(out, id, kind, "set_thinking_level names no level");
                }
                if let Err(error) = self
                    .host
                    .send(self.pane, &format!("/thinking {level}"), true)
                {
                    return self.fail(out, id, kind, &format!("{error:#}"));
                }
                self.respond(out, id, kind, Value::Null)
            }
            "set_session_name" | "clear_queue" => self.respond(out, id, kind, Value::Null),
            "new_session" => self.fail(
                out,
                id,
                kind,
                "This tab follows a zterm pane: start a new session in the terminal.",
            ),
            "extension_ui_response" => self.answer_ask(command, out),
            "" => self.fail(
                out,
                id,
                "parse",
                command["error"].as_str().unwrap_or("Unreadable command"),
            ),
            other => self.fail(
                out,
                id,
                other,
                &format!("{other} is not supported by a followed pane"),
            ),
        }
    }

    /// Typed into the pane with Enter; the session file writes the user's
    /// message and that is what the chat shows (no local echo). Mid-turn, Pi
    /// takes typed input as a steer of the turn in course.
    fn prompt(&mut self, command: &Value, id: Value, out: &mut impl Write) -> Result<()> {
        let message = command["message"].as_str().unwrap_or_default().to_string();
        let kind = command["type"].as_str().unwrap_or("prompt").to_string();
        if desktop::is_request(&message) {
            return self.fail(out, id, &kind, "A followed Pi pane has no Desktop channel.");
        }
        if let Err(error) = self.host.send(self.pane, &message, true) {
            return self.fail(out, id, &kind, &format!("{error:#}"));
        }
        if self.busy {
            self.queued.push(message);
            self.publish_queue(out)?;
            return self.respond(out, id, &kind, json!({"disposition": "queued"}));
        }
        self.busy = true;
        self.respond(out, id, &kind, json!({"disposition": "started"}))?;
        self.emit(&[json!({"type": "agent_start"})], out)
    }

    fn abort(&mut self, id: Value, out: &mut impl Write) -> Result<()> {
        if self.busy {
            // Esc in the pane is Pi's own interrupt.
            if let Err(error) = self.host.keys(self.pane, &["esc"]) {
                return self.fail(out, id, "abort", &format!("{error:#}"));
            }
            self.close_turn(out, true)?;
        }
        self.respond(out, id, "abort", Value::Null)
    }

    fn on_event(&mut self, event: &PaneEvent, out: &mut impl Write) -> Result<()> {
        if event.ev != "state" {
            return Ok(());
        }
        let info = &event.info;
        self.follow_transcript(info.transcript.clone(), info.session_id.clone());
        // What the file grew before the state changed belongs to the turn.
        self.tail(out)?;
        match event.state() {
            Some("working") => {
                // Pi goes back to working after each answer: a second, identical
                // dialog in the same turn is a new ask, not a repeat. An ask
                // still open was answered in the terminal: its dialog goes.
                super::follow::withdraw_ask(&mut self.ask, out)?;
                self.last_ask = None;
                self.open_turn(out)?;
            }
            Some("ask") => {
                self.open_turn(out)?;
                if let Some(ask) = event.ask.clone() {
                    self.show_ask(ask, out)?;
                }
            }
            Some("done" | "idle") => {
                super::follow::withdraw_ask(&mut self.ask, out)?;
                self.last_ask = None;
                self.close_turn(out, false)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn open_turn(&mut self, out: &mut impl Write) -> Result<()> {
        if !self.busy {
            self.busy = true;
            self.emit(&[json!({"type": "agent_start"})], out)?;
        }
        Ok(())
    }

    fn close_turn(&mut self, out: &mut impl Write, aborted: bool) -> Result<()> {
        if !self.busy {
            return Ok(());
        }
        self.busy = false;
        if !self.queued.is_empty() {
            self.queued.clear();
            self.publish_queue(out)?;
        }
        self.emit(
            &[
                json!({"type": "agent_end", "messages": [], "willRetry": false, "costUsd": 0.0}),
                json!({"type": "agent_settled", "aborted": aborted}),
            ],
            out,
        )
    }

    /// What waits behind the turn, as Pi's own `queue_update`.
    fn publish_queue(&mut self, out: &mut impl Write) -> Result<()> {
        let steering = self.queued.clone();
        self.emit(
            &[json!({"type": "queue_update", "steering": steering, "followUp": []})],
            out,
        )
    }

    fn tail(&mut self, out: &mut impl Write) -> Result<()> {
        let Some(path) = self.transcript.clone() else {
            return Ok(());
        };
        // Unreadable is no growth: Pi may be rewriting it.
        let entries = self.tail.read(&path).unwrap_or_default();
        for entry in &entries {
            if let Some(model) = model_in(entry) {
                self.model = model;
            }
            if entry["type"] == "thinking_level_change" {
                self.thinking = entry["thinkingLevel"].as_str().map(str::to_string);
            }
            if entry["type"] != "message" || entry["message"]["role"] == "system" {
                continue;
            }
            // Pi writes the user's message first: the turn is under way even
            // when the pane's state has not said so yet.
            if entry["message"]["role"] == "user" {
                self.open_turn(out)?;
                let text = text_of(&entry["message"]);
                if let Some(ix) = self
                    .queued
                    .iter()
                    .position(|queued| queued.trim() == text.trim())
                {
                    self.queued.remove(ix);
                    self.publish_queue(out)?;
                }
            }
            let events = live_events(&entry["message"]);
            self.emit(&events, out)?;
        }
        self.publish_model(out)
    }

    /// The model as the app's picker takes it: thinking levels only when
    /// the session recorded one (a fixed `off` would be made up).
    fn model_object(&self) -> Value {
        let mut model = self.model.clone();
        if model.is_object() {
            model["reasoning"] = json!(self.thinking.is_some());
        }
        model
    }

    /// Say a model or thinking level the app has not been told yet.
    fn publish_model(&mut self, out: &mut impl Write) -> Result<()> {
        let now = (self.model_object(), self.thinking.clone());
        if now == self.shown {
            return Ok(());
        }
        if now.0 != self.shown.0 && !now.0.is_null() {
            self.write(out, &json!({"type": "model_changed", "model": now.0}))?;
        }
        if now.1 != self.shown.1
            && let Some(level) = &now.1
        {
            self.write(
                out,
                &json!({"type": "thinking_level_changed", "level": level}),
            )?;
        }
        self.shown = now;
        Ok(())
    }

    /// The pane's ask as the dialog the app answers, once per ask. Pi's own
    /// dialogs are `select`, `confirm` and `input` (zterm-status.ts).
    fn show_ask(&mut self, ask: Ask, out: &mut impl Write) -> Result<()> {
        if self.last_ask.as_ref() == Some(&ask) {
            return Ok(());
        }
        self.ask_seq += 1;
        let id = format!("gsg-ask-{}", self.ask_seq);
        let title = match ask.text.is_empty() {
            true => "Pi is waiting for an answer".to_string(),
            false => ask.text.clone(),
        };
        let dialog = match ask.kind.as_str() {
            "input" | "editor" => json!({
                "type": "extension_ui_request", "id": id, "method": "input", "title": title,
            }),
            _ => json!({
                "type": "extension_ui_request", "id": id, "method": "select", "title": title,
                "options": options_of(&ask),
            }),
        };
        super::follow::withdraw_ask(&mut self.ask, out)?;
        self.last_ask = Some(ask.clone());
        self.ask = Some((id, ask));
        self.write(out, &dialog)
    }

    /// The app's answer as the pane's: the option's number, `decline` for a
    /// cancel, the text for an input.
    fn answer_ask(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let Some((id, ask)) = self.ask.clone() else {
            return Ok(());
        };
        if command["id"].as_str() != Some(id.as_str()) {
            return Ok(());
        }
        self.ask = None;
        let value = command["value"].as_str().unwrap_or_default();
        let (choice, text) = if command["cancelled"] == true {
            (Some("decline".to_string()), None)
        } else if matches!(ask.kind.as_str(), "input" | "editor") {
            (None, Some(value.to_string()))
        } else {
            // A value that is no option never picks the first one: no.
            match options_of(&ask).iter().position(|option| option == value) {
                Some(index) => (Some((index + 1).to_string()), None),
                None => (Some("decline".to_string()), None),
            }
        };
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
            "model": self.model_object(),
            "thinkingLevel": self.thinking.as_deref().unwrap_or("off"),
            "isStreaming": self.busy,
            "isCompacting": false,
            "steeringMode": "all",
            "followUpMode": "one-at-a-time",
            "sessionId": self.session_id,
            "sessionFile": self.transcript.as_ref().map(|path| path.display().to_string()),
            "sessionName": Value::Null,
            "autoCompactionEnabled": false,
            "messageCount": self.messages.len(),
            "pendingMessageCount": 0,
        })
    }
}

/// A `confirm` has no options of its own: yes or no.
fn options_of(ask: &Ask) -> Vec<String> {
    match ask.options.is_empty() {
        true => vec!["Yes".to_string(), "No".to_string()],
        false => ask.options.clone(),
    }
}

/// Every entry of a session file; a line that does not parse is skipped.
fn entries_of(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .collect()
}

/// The messages of the branch the session ends on. Pi's session is a tree
/// (every entry names its `parentId`; `/tree` and a fork leave other
/// branches in the file): from the last entry up to the root, in order.
fn branch_messages(entries: &[Value]) -> Vec<Value> {
    let by_id: HashMap<&str, &Value> = entries
        .iter()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
        .collect();
    let Some(mut entry) = entries.iter().rev().find(|entry| entry["id"].is_string()) else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    loop {
        if chain.len() > entries.len() {
            break; // a cycle would be a broken file; never loop on it
        }
        chain.push(entry);
        match entry["parentId"].as_str().and_then(|id| by_id.get(id)) {
            Some(parent) => entry = parent,
            None => break,
        }
    }
    chain
        .into_iter()
        .rev()
        .filter(|entry| entry["type"] == "message" && entry["message"].is_object())
        // gs files its system prompt as a message: not the conversation.
        .filter(|entry| entry["message"]["role"] != "system")
        .map(|entry| entry["message"].clone())
        .collect()
}

fn model_of(entry: &Value) -> Value {
    let id = entry["modelId"].as_str().unwrap_or_default();
    let mut model = models::model_object(id);
    if let Some(provider) = entry["provider"].as_str() {
        model["provider"] = json!(provider);
    }
    model
}

/// The model an entry says the session runs: a `model_change`, or the
/// provider and model of an assistant reply.
fn model_in(entry: &Value) -> Option<Value> {
    if entry["type"] == "model_change" {
        return Some(model_of(entry));
    }
    let message = &entry["message"];
    if entry["type"] != "message" || message["role"] != "assistant" {
        return None;
    }
    let id = message["model"].as_str().filter(|id| !id.is_empty())?;
    let mut model = models::model_object(id);
    if let Some(provider) = message["provider"].as_str() {
        model["provider"] = json!(provider);
    }
    Some(model)
}

/// zanagsu: the model a Pi that has written nothing yet runs: its
/// `--model provider/id`, else the default of its settings
/// (`~/.gentle-shell/agent/settings.json`).
fn start_model(launched: Option<String>) -> Value {
    let named = launched.or_else(|| {
        let home = std::env::var_os("HOME")?;
        let file = PathBuf::from(home).join(".gentle-shell/agent/settings.json");
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        let model = settings["defaultModel"].as_str()?;
        Some(match settings["defaultProvider"].as_str() {
            Some(provider) => format!("{provider}/{model}"),
            None => model.to_string(),
        })
    });
    let Some(named) = named else {
        return Value::Null;
    };
    let (provider, id) = match named.split_once('/') {
        Some((provider, id)) => (Some(provider), id),
        None => (None, named.as_str()),
    };
    let mut model = models::model_object(id);
    if let Some(provider) = provider {
        model["provider"] = json!(provider);
    }
    model
}

fn last_model(entries: &[Value]) -> Value {
    entries
        .iter()
        .rev()
        .find_map(model_in)
        .unwrap_or(Value::Null)
}

fn last_thinking(entries: &[Value]) -> Option<String> {
    entries
        .iter()
        .rev()
        .find(|entry| entry["type"] == "thinking_level_change")
        .and_then(|entry| entry["thinkingLevel"].as_str())
        .map(str::to_string)
}

fn text_of(message: &Value) -> String {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where the branch's last assistant message starts when one of its tool
/// calls has no result yet.
fn unfinished_from(messages: &[Value]) -> Option<usize> {
    let ix = messages
        .iter()
        .rposition(|message| message["role"] == "assistant")?;
    let calls = messages[ix]["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "toolCall");
    let answered: Vec<&Value> = messages[ix + 1..]
        .iter()
        .filter(|message| message["role"] == "toolResult")
        .map(|message| &message["toolCallId"])
        .collect();
    let mut calls = calls.peekable();
    calls.peek()?;
    calls
        .any(|call| !answered.contains(&&call["id"]))
        .then_some(ix)
}

/// One message the session file grew by, as the events Pi's RPC would have
/// sent for it. The file holds whole messages (no deltas): an assistant
/// message opens empty, streams each block whole and ends as written, and its
/// tool calls start; a tool result ends its call.
fn live_events(message: &Value) -> Vec<Value> {
    match message["role"].as_str() {
        Some("assistant") => assistant_events(message),
        Some("toolResult") => vec![json!({
            "type": "tool_execution_end",
            "toolCallId": message["toolCallId"],
            "toolName": message["toolName"],
            "isError": message["isError"].as_bool().unwrap_or(false),
            "result": {"content": message["content"], "details": message["details"]},
        })],
        Some(_) => vec![
            json!({"type": "message_start", "message": message}),
            json!({"type": "message_end", "message": message}),
        ],
        None => Vec::new(),
    }
}

fn assistant_events(message: &Value) -> Vec<Value> {
    let usage = &message["usage"];
    let mut opening = message.clone();
    opening["content"] = json!([]);
    if let Some(object) = opening.as_object_mut() {
        object.remove("stopReason"); // not stopped yet: it is opening
    }
    let mut events = vec![json!({"type": "message_start", "message": opening})];
    let mut calls = Vec::new();
    let update = |index: usize, kind: &str, fields: Value| {
        let mut event = fields;
        event["type"] = json!(kind);
        event["contentIndex"] = json!(index);
        json!({"type": "message_update", "usage": usage, "assistantMessageEvent": event})
    };
    for (index, block) in message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or_default();
                events.push(update(index, "text_start", json!({})));
                events.push(update(index, "text_delta", json!({"delta": text})));
                events.push(update(index, "text_end", json!({"content": text})));
            }
            Some("thinking") => {
                let text = block["thinking"].as_str().unwrap_or_default();
                events.push(update(index, "thinking_start", json!({})));
                events.push(update(index, "thinking_delta", json!({"delta": text})));
                events.push(update(index, "thinking_end", json!({"content": text})));
            }
            Some("toolCall") => {
                events.push(update(
                    index,
                    "toolcall_start",
                    json!({"id": block["id"], "toolName": block["name"]}),
                ));
                events.push(update(
                    index,
                    "toolcall_delta",
                    json!({"delta": block["arguments"].to_string()}),
                ));
                events.push(update(index, "toolcall_end", json!({"toolCall": block})));
                calls.push(json!({
                    "type": "tool_execution_start",
                    "toolCallId": block["id"],
                    "toolName": block["name"],
                    "args": block["arguments"],
                }));
            }
            _ => {}
        }
    }
    events.push(json!({"type": "message_end", "message": message}));
    events.extend(calls);
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use pane_host::{EventStream, PaneInfo};

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/follow-pi-session.jsonl")
    }

    fn copy(name: &str) -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(fixture(), &path).unwrap();
        path
    }

    struct FakeHost {
        transcript: PathBuf,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl PaneHost for FakeHost {
        fn kind(&self) -> &'static str {
            "fake"
        }
        fn session(&self) -> &str {
            "test"
        }
        fn list(&self) -> Result<Vec<PaneInfo>> {
            Ok(vec![PaneInfo {
                id: 7,
                agent: Some("pi".to_string()),
                state: Some("idle".to_string()),
                transcript: Some(self.transcript.display().to_string()),
                session_id: Some("01a2".to_string()),
                ..PaneInfo::default()
            }])
        }
        fn events(&self, _panes: &[u64]) -> Result<EventStream> {
            anyhow::bail!("no events in a test")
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

    fn follow(path: &Path) -> (FollowPi, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let host = FakeHost {
            transcript: path.to_path_buf(),
            calls: calls.clone(),
        };
        let mut follow = FollowPi::new(Box::new(host), 7);
        follow.seed_from_list();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        // The seed may tell the app the pane's model; it never plays records:
        // the history is history, so only the metadata events may be here.
        let meta = ["model_changed", "thinking_level_changed"];
        let replayed = String::from_utf8_lossy(&out)
            .lines()
            .filter(|line| {
                serde_json::from_str::<Value>(line)
                    .is_ok_and(|v| v["type"].as_str().is_none_or(|kind| !meta.contains(&kind)))
            })
            .count();
        assert_eq!(replayed, 0, "the seed is history, not events: {out:?}");
        (follow, calls)
    }

    fn events_from(out: &[u8]) -> Vec<Value> {
        String::from_utf8_lossy(out)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    fn types(events: &[Value]) -> Vec<String> {
        events
            .iter()
            .map(|event| match event["type"].as_str() {
                Some("message_update") => format!(
                    "update:{}",
                    event["assistantMessageEvent"]["type"]
                        .as_str()
                        .unwrap_or_default()
                ),
                Some(kind) => kind.to_string(),
                None => String::new(),
            })
            .collect()
    }

    #[test]
    fn the_history_is_the_branch_the_session_ends_on() {
        let (follow, _) = follow(&fixture());
        let roles: Vec<&str> = follow
            .messages
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect();
        // The abandoned branch (`b1`) is not the conversation.
        assert_eq!(roles, ["user", "assistant", "toolResult", "assistant"]);
        assert!(
            !follow
                .messages
                .iter()
                .any(|m| text_of(m).contains("abandoned"))
        );
        assert_eq!(follow.model["id"], "deepseek-v4-flash");
        assert_eq!(follow.model["provider"], "nan");
    }

    #[test]
    fn a_live_turn_streams_as_pis_own_events() {
        let path = copy("follow-pi-live.jsonl");
        let (mut follow, _) = follow(&path);
        let lines = [
            r#"{"type":"message","id":"u2","parentId":"a2","timestamp":"t","message":{"role":"user","content":[{"type":"text","text":"and now?"}],"timestamp":1}}"#,
            r#"{"type":"message","id":"a3","parentId":"u2","timestamp":"t","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"toolCall","id":"call_2","name":"bash","arguments":{"command":"ls"}}],"api":"x","provider":"nan","model":"m","usage":{"input":1,"output":2},"stopReason":"toolUse","timestamp":2}}"#,
            r#"{"type":"message","id":"r2","parentId":"a3","timestamp":"t","message":{"role":"toolResult","toolCallId":"call_2","toolName":"bash","content":[{"type":"text","text":"a\nb"}],"isError":false,"timestamp":3}}"#,
        ];
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", lines.join("\n")).unwrap();
        // Half a line waits for its end.
        write!(file, r#"{{"type":"message","id":"a4""#).unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        // zanagsu: the model the live turn tells is metadata, not conversation.
        let events: Vec<_> = events
            .into_iter()
            .filter(|event| {
                !matches!(
                    event["type"].as_str(),
                    Some("model_changed" | "thinking_level_changed")
                )
            })
            .collect();
        assert_eq!(
            types(&events),
            [
                "agent_start",
                "message_start",
                "message_end",
                "message_start",
                "update:thinking_start",
                "update:thinking_delta",
                "update:thinking_end",
                "update:toolcall_start",
                "update:toolcall_delta",
                "update:toolcall_end",
                "message_end",
                "tool_execution_start",
                "tool_execution_end",
            ]
        );
        assert_eq!(events[11]["args"]["command"], "ls");
        assert_eq!(events[12]["result"]["content"][0]["text"], "a\nb");
        assert!(follow.busy);
    }

    #[test]
    fn a_prompt_is_typed_and_the_panes_state_ends_the_turn() {
        let (mut follow, calls) = follow(&fixture());
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "1", "type": "prompt", "message": "hola"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(calls.lock().unwrap().as_slice(), ["send 7 hola true"]);
        let done = PaneEvent {
            ev: "state".to_string(),
            pane: 7,
            info: PaneInfo {
                id: 7,
                state: Some("done".to_string()),
                ..PaneInfo::default()
            },
            ..PaneEvent::default()
        };
        follow.on_event(&done, &mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(
            types(&events),
            ["response", "agent_start", "agent_end", "agent_settled"]
        );
        assert_eq!(events[0]["data"]["disposition"], "started");
        // An abort with nothing running presses nothing.
        follow
            .command(&json!({"id": "2", "type": "abort"}), &mut out)
            .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_ask_is_a_dialog_answered_by_number() {
        let (mut follow, calls) = follow(&fixture());
        let ask = PaneEvent {
            ev: "state".to_string(),
            pane: 7,
            info: PaneInfo {
                id: 7,
                state: Some("ask".to_string()),
                ..PaneInfo::default()
            },
            ask: Some(Ask {
                kind: "select".to_string(),
                text: "Which one?".to_string(),
                options: vec!["red".to_string(), "blue".to_string()],
                ..Ask::default()
            }),
            ..PaneEvent::default()
        };
        let mut out = Vec::new();
        follow.on_event(&ask, &mut out).unwrap();
        let events = events_from(&out);
        let dialog = events.last().unwrap();
        assert_eq!(dialog["method"], "select");
        assert_eq!(dialog["options"], json!(["red", "blue"]));
        let id = dialog["id"].clone();
        follow
            .command(
                &json!({"type": "extension_ui_response", "id": id, "value": "blue"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            ["answer 7 Some(\"2\") None"]
        );
    }
}
