//! The conversation a tab opens with: the Claude Code session to resume in a
//! folder, and the transcript behind it.
//!
//! The app filters `--session` out for a `claude` profile (it is Pi's own
//! flag), so the bridge keeps the conversation itself: one file in the
//! profile's data folder maps a folder to the session id Claude Code gave it,
//! and `get_messages` reads that session's `jsonl` so the tab draws the
//! history it had.
//!
//! Only reading and writing files here; the mapping is a pure function so it
//! is tested against the real fixture in `fixtures/session-transcript.jsonl`.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};

/// The file that remembers the session of each folder, inside the data dir.
const FILE: &str = "claude-direct/sessions.json";

/// The file that keeps the permission mode a choice in the app saved.
const MODE_FILE: &str = "claude-direct/permission-mode.json";

/// The folder this bridge's state lives in: the app's own data folder when it
/// gave us one (`GENTLE_SHELL_GPUI_DATA_DIR`, which an isolated copy sets),
/// else the app's default one.
fn data_dir() -> Option<PathBuf> {
    match std::env::var_os("GENTLE_SHELL_GPUI_DATA_DIR") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join(".local/share/gentle-shell-gpui")),
    }
}

/// Where the folder-to-session map is kept.
pub fn state_file() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join(FILE))
}

/// The session this folder was left on, if one was and its transcript is
/// still there: resuming a conversation Claude Code no longer has fails at
/// launch, so a missing transcript starts fresh.
pub fn remembered(cwd: &Path) -> Option<String> {
    let file = state_file()?;
    let text = std::fs::read_to_string(&file).ok()?;
    let map: Value = serde_json::from_str(&text).ok()?;
    let session = map[cwd.to_string_lossy().as_ref()].as_str()?.to_string();
    match transcript_path(cwd, &session).is_file() {
        true => Some(session),
        false => None,
    }
}

/// Keep `session` as this folder's conversation; the next launch resumes it.
pub fn remember(cwd: &Path, session: &str) -> Result<()> {
    let Some(file) = state_file() else {
        return Ok(());
    };
    let mut map = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_else(|| json!({}));
    if !map.is_object() {
        map = json!({});
    }
    map[cwd.to_string_lossy().as_ref()] = json!(session);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    std::fs::write(&file, serde_json::to_vec_pretty(&map)?)
        .with_context(|| format!("cannot write {}", file.display()))
}

/// Forget this folder's conversation: "New session" starts one.
pub fn forget(cwd: &Path) {
    let Some(file) = state_file() else { return };
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    let Ok(mut map) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    if let Some(object) = map.as_object_mut() {
        object.remove(cwd.to_string_lossy().as_ref());
        let _ = std::fs::write(&file, serde_json::to_vec_pretty(&map).unwrap_or_default());
    }
}

/// The permission mode to start in when the environment does not pick one:
/// the one the app last chose to keep, else none.
pub fn saved_mode() -> Option<String> {
    let file = data_dir()?.join(MODE_FILE);
    let text = std::fs::read_to_string(file).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value["mode"].as_str().map(str::to_string)
}

/// Keep `mode` as the mode new sessions start in.
pub fn save_mode(mode: &str) -> Result<()> {
    let Some(file) = data_dir().map(|dir| dir.join(MODE_FILE)) else {
        return Ok(());
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    std::fs::write(&file, serde_json::to_vec_pretty(&json!({"mode": mode}))?)
        .with_context(|| format!("cannot write {}", file.display()))
}

/// Where Claude Code keeps a session's transcript: under its projects folder,
/// the working directory with every character it cannot put in a name made a
/// dash (`/home/me/app` → `-home-me-app`).
pub fn transcript_path(cwd: &Path, session: &str) -> PathBuf {
    let encoded: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c,
            false => '-',
        })
        .collect();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".claude/projects")
        .join(encoded)
        .join(format!("{session}.jsonl"))
}

/// The session's messages in Pi's persisted shape, ready for `get_messages`.
/// Missing or unreadable: no history, never a failure.
pub fn load_transcript(cwd: &Path, session: &str) -> Vec<Value> {
    let path = transcript_path(cwd, session);
    let Ok(file) = std::fs::File::open(&path) else {
        return Vec::new();
    };
    let records = std::io::BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok());
    messages_in(records)
}

/// Claude Code's transcript records as Pi messages: the session's own
/// messages only (a subagent's sidechain is not the conversation) and in the
/// order they were written. (A followed pane reads its file through its own
/// tail instead, once: `follow.rs`.)
#[cfg(test)]
pub fn load_file(path: &Path) -> Vec<Value> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let records = std::io::BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok());
    messages_in(records)
}

pub fn messages_in(records: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    for record in records {
        append(&mut messages, &record);
    }
    messages
}

/// zanagsu: one more record of the transcript into its messages, as
/// [`messages_in`] reads them: a followed pane keeps its conversation whole
/// as it grows (`get_messages`), reading each record once.
pub(crate) fn append(messages: &mut Vec<Value>, record: &Value) {
    if record["isSidechain"] == true || record["isMeta"] == true {
        return;
    }
    // zanagsu: every message keeps its record's time (Unix ms), and
    // Claude Code's `turn_duration` marks the last one as its turn's end,
    // so the chat shows when each prompt went and how long its reply took.
    let at = record["timestamp"]
        .as_str()
        .and_then(crate::desktop::iso_ms);
    if record["type"] == "system" && record["subtype"] == "turn_duration" {
        if let Some(last) = messages.last_mut() {
            last["turnDurationMs"] = record["durationMs"].clone();
            if let Some(at) = at {
                last["turnEndAt"] = json!(at);
            }
        }
        return;
    }
    let before = messages.len();
    push_messages(record, messages);
    if let Some(at) = at {
        for message in messages.iter_mut().skip(before) {
            if !message["timestamp"].is_u64() {
                message["timestamp"] = json!(at);
            }
        }
    }
}

fn push_messages(record: &Value, messages: &mut Vec<Value>) {
    match record["type"].as_str() {
        Some("user") => user_message(record, messages),
        // A message the person sent while Claude Code was working is filed
        // as an attachment: the history shows it as their message, in its
        // place (zanagsu).
        Some("attachment") => {
            if let Some(prompt) = queued_command(record).or_else(|| queued_notice(record)) {
                user_message(&prompt, messages);
            }
        }
        Some("assistant") => assistant_message(record, messages),
        _ => {}
    }
}

/// The person's message as Claude Code files it when they sent it mid-turn: an
/// `attachment` of type `queued_command`, not a `user` record. Turned into the
/// record the history and the chat already read, so it shows where it went, as
/// their message and with its images. A `task-notification` waits in the same
/// shape and is no message of theirs (it is a system row), and a mode other
/// than a prompt (`task-notification`, …) is left alone as well.
pub(crate) fn queued_command(record: &Value) -> Option<Value> {
    let attachment = &record["attachment"];
    if record["type"] != "attachment" || attachment["type"] != "queued_command" {
        return None;
    }
    let mode = attachment["commandMode"].as_str().unwrap_or_default();
    if mode == "task-notification" {
        return None;
    }
    let content = match &attachment["prompt"] {
        Value::String(text) if !text.trim().is_empty() => json!(text),
        Value::Array(_) => attachment["prompt"].clone(),
        _ => return None,
    };
    // zanagsu: a notification queued under another mode (a Monitor's event)
    // is still no message of the person's.
    if text_starts_tagged(&content)
        || attachment["origin"]["kind"]
            .as_str()
            .is_some_and(|k| k != "human")
    {
        return None;
    }
    Some(json!({
        "type": "user",
        "origin": {"kind": "human"},
        "message": {"role": "user", "content": content},
        "timestamp": attachment["timestamp"],
    }))
}

/// zanagsu: a notification Claude Code queued under a mode other than
/// `task-notification` (a Monitor's event taken into a turn) as the record
/// `not_the_person` reads, so the chat draws its small `notice` row instead of
/// dropping it (`queued_command` leaves it out: it is no message of the
/// person's).
pub(crate) fn queued_notice(record: &Value) -> Option<Value> {
    let attachment = &record["attachment"];
    if record["type"] != "attachment"
        || attachment["type"] != "queued_command"
        || attachment["commandMode"] == "task-notification"
    {
        return None;
    }
    let content = &attachment["prompt"];
    let kind = match attachment["origin"]["kind"].as_str() {
        Some(kind) if kind != "human" => kind,
        _ if text_starts_tagged(content) => "task-notification",
        _ => return None,
    };
    Some(json!({
        "type": "user",
        "origin": {"kind": kind},
        "message": {"role": "user", "content": content},
        "timestamp": record["timestamp"],
    }))
}

/// What Claude Code files as the person's message around a slash command:
/// the call (`<command-name>/model</command-name>…`) and, in the next record,
/// what it printed (`<local-command-stdout>…`). Neither is something the
/// person typed, so the chat shows them as one `notice` row
/// (`/model · Set model to Fable 5.2…`) instead of two bubbles of tags.
pub(crate) enum Command {
    Call(String),
    Output(String),
    /// A command record with nothing to show (an empty output, the caveat).
    Nothing,
}

pub(crate) fn command(record: &Value) -> Option<Command> {
    let text = record["message"]["content"].as_str()?.trim();
    if text.starts_with("<command-name>") || text.starts_with("<command-message>") {
        let name = tag(text, "command-name")?;
        let args = tag(text, "command-args").unwrap_or_default();
        return Some(Command::Call(one_line(&format!("{name} {args}"))));
    }
    if text.starts_with("<local-command-caveat>") {
        return Some(Command::Nothing);
    }
    let output = ["local-command-stdout", "local-command-stderr"]
        .iter()
        .find(|name| text.starts_with(&format!("<{name}>")))
        .and_then(|name| tag(text, name))?;
    let line = one_line(&plain(output));
    Some(match line.is_empty() {
        true => Command::Nothing,
        false => Command::Output(line),
    })
}

/// A command's row, marked so the output that follows joins it.
pub(crate) fn command_notice(line: &str) -> Value {
    json!({"role": "notice", "content": line, "command": true})
}

/// The row of a command's output: joined to its call when that is the row
/// before it, on its own otherwise.
pub(crate) fn output_notice(call: Option<&str>, output: &str) -> Value {
    let line = match call {
        Some(call) => format!("{call} · {output}"),
        None => output.to_string(),
    };
    json!({"role": "notice", "content": line})
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = text.split_once(&format!("<{name}>"))?.1;
    Some(rest.rsplit_once(&format!("</{name}>"))?.0.trim())
}

/// Terminal output as text: no colour escapes, no markdown backticks.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // `ESC [ … letter`: skip to the letter that ends it.
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            '`' => {}
            c => out.push(c),
        }
    }
    out
}

/// The first line that says something, cut at 200 characters; `…` when
/// there was more.
fn one_line(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(first) = lines.next() else {
        return String::new();
    };
    match (first.char_indices().nth(200), lines.next()) {
        (Some((index, _)), _) => format!("{}…", &first[..index]),
        (None, Some(_)) => format!("{first} …"),
        (None, None) => first.to_string(),
    }
}

/// zanagsu: a `user` record another part of Claude Code wrote: its
/// `origin.kind` names one (`task-notification`, `peer`, …), or it is a
/// `<task-notification>` (a Monitor's event, a job's end) whatever its
/// origin says. Never the person's bubble.
pub(crate) fn not_the_person(record: &Value) -> bool {
    text_starts_tagged(&record["message"]["content"])
        || record["origin"]["kind"]
            .as_str()
            .is_some_and(|kind| kind != "human")
}

fn text_starts_tagged(content: &Value) -> bool {
    let tagged = |text: &str| text.trim_start().starts_with("<task-notification>");
    match content {
        Value::String(text) => tagged(text),
        Value::Array(blocks) => blocks
            .iter()
            .any(|block| block["type"] == "text" && block["text"].as_str().is_some_and(tagged)),
        _ => false,
    }
}

pub(crate) fn user_message(record: &Value, messages: &mut Vec<Value>) {
    // zanagsu: a record another part of Claude Code wrote (`origin.kind` is
    // `task-notification`, `peer`, …) is not the person typing. Opening a
    // tab reads the history through here, so it is the same small `notice`
    // row the live stream draws, never a bubble of tags.
    if not_the_person(record) {
        if let Some(line) = crate::follow::system_line(&record["message"]["content"]) {
            messages.push(json!({"role": "notice", "content": line}));
        }
        return;
    }
    // zanagsu: a compaction's summary is Claude Code's, written as a user
    // record only its transcript view shows: the same one small row the live
    // stream draws, never the person's bubble with the whole summary in it.
    if record["isCompactSummary"] == true || record["isVisibleInTranscriptOnly"] == true {
        return messages.push(json!({"role": "notice", "content": "Conversation compacted"}));
    }
    match command(record) {
        Some(Command::Call(line)) => return messages.push(command_notice(&line)),
        Some(Command::Output(output)) => {
            let call = messages
                .pop_if(|last| last["command"] == true)
                .and_then(|last| last["content"].as_str().map(str::to_string));
            return messages.push(output_notice(call.as_deref(), &output));
        }
        Some(Command::Nothing) => return,
        None => {}
    }
    let content = &record["message"]["content"];
    // A user record carrying tool results is the session's tools answering,
    // not the person typing.
    if let Some(blocks) = content.as_array() {
        let mut results = Vec::new();
        let mut text = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some("tool_result") => results.push(tool_result(block, record, messages)),
                Some("text") => {
                    if let Some(value) = block["text"].as_str().filter(|t| !t.is_empty()) {
                        text.push(json!({"type": "text", "text": value}));
                    }
                }
                // An image the person pasted: shown as in any other message.
                Some("image") => text.push(json!({
                    "type": "image",
                    "data": block["source"]["data"],
                    "mimeType": block["source"]["media_type"],
                })),
                _ => {}
            }
        }
        messages.extend(results);
        if !text.is_empty() {
            messages.push(json!({"role": "user", "content": text}));
        }
        return;
    }
    if let Some(text) = content.as_str().filter(|text| !text.is_empty()) {
        messages.push(json!({"role": "user", "content": text}));
    }
}

// zanagsu: the live chat's result shape (map.rs), an edit's diff included.
fn tool_result(block: &Value, record: &Value, messages: &[Value]) -> Value {
    let id = &block["tool_use_id"];
    let call = messages
        .iter()
        .rev()
        .flat_map(|message| message["content"].as_array().into_iter().flatten())
        .find(|part| part["type"] == "toolCall" && part["id"] == *id);
    let details = call
        .map(|call| {
            crate::map::tool_details(
                call["name"].as_str().unwrap_or_default(),
                &call["arguments"],
                record,
            )
        })
        .unwrap_or(Value::Null);
    json!({
        "role": "toolResult",
        "toolCallId": id,
        "content": crate::map::result_content(&block["content"]),
        "isError": block["is_error"] == true,
        "details": details,
    })
}

fn assistant_message(record: &Value, messages: &mut Vec<Value>) {
    let message = &record["message"];
    let blocks: Vec<Value> = message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match block["type"].as_str() {
            Some("text") => Some(json!({"type": "text", "text": block["text"]})),
            Some("thinking") => Some(json!({
                "type": "thinking",
                "thinking": block["thinking"],
            })),
            Some("tool_use") => Some(json!({
                "type": "toolCall",
                "id": block["id"],
                "name": block["name"],
                "arguments": block["input"],
            })),
            _ => None,
        })
        .collect();
    if blocks.is_empty() {
        return;
    }
    let mut value = json!({"role": "assistant", "content": blocks});
    if let Some(usage) = usage(&message["usage"]) {
        value["usage"] = usage;
    }
    messages.push(value);
}

/// Token use in Pi's shape, so a reopened tab's counters are not zero.
fn usage(usage: &Value) -> Option<Value> {
    if usage.is_null() {
        return None;
    }
    let cache_read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
    let cache_write = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    let input = usage["input_tokens"].as_u64().unwrap_or(0);
    let output = usage["output_tokens"].as_u64().unwrap_or(0);
    Some(json!({
        "input": input,
        "output": output,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": input + output + cache_read + cache_write,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// zanagsu: a job's end read from the history is the notice row the live
    /// stream draws, not a user bubble of `<task-notification>` tags.
    #[test]
    fn a_task_notification_in_the_history_is_a_notice() {
        let messages = messages_in([json!({
            "type": "user",
            "origin": {"kind": "task-notification"},
            "message": {"role": "user", "content": "<task-notification>\n<task-id>j-1</task-id>\n<status>completed</status>\n<summary>Background command \"npm test\" completed (exit code 0)</summary>\n</task-notification>"},
        })]);
        assert_eq!(
            messages,
            vec![json!({
                "role": "notice",
                "content": "Background command \"npm test\" completed (exit code 0)",
            })]
        );
    }

    /// A transcript written by the real `claude` 2.1.333: one prompt, an
    /// assistant tool call, and the tool's answer.
    fn captured() -> Vec<Value> {
        include_str!("../fixtures/session-transcript.jsonl")
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    #[test]
    fn a_real_transcript_reopens_as_the_same_conversation() {
        let messages = messages_in(captured());
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap_or("?"))
            .collect();
        assert_eq!(roles, ["user", "assistant", "assistant", "toolResult"]);
        assert_eq!(
            messages[0]["content"][0]["text"].as_str(),
            Some(
                "Create a file named hello.txt in the current directory containing the word hi. Then reply done."
            )
        );
        let call = &messages[2]["content"][0];
        assert_eq!(call["type"], "toolCall");
        assert_eq!(call["name"], "Write");
        assert_eq!(call["arguments"]["content"], "hi");
        assert_eq!(
            messages[3]["toolCallId"], call["id"],
            "the tool result points at the call it answers"
        );
        assert_eq!(messages[3]["isError"], true);
        assert!(messages[1]["usage"]["input"].as_u64().is_some());
    }

    /// #6: the summary a compaction leaves reopens as the live stream's row.
    #[test]
    fn a_compaction_summary_in_the_history_is_a_notice() {
        let messages = messages_in([
            json!({"type": "user", "isCompactSummary": true, "isVisibleInTranscriptOnly": true, "message": {"role": "user", "content": "This session is being continued... SUMMARY"}}),
            json!({"type": "user", "isVisibleInTranscriptOnly": true, "message": {"role": "user", "content": [{"type": "text", "text": "SUMMARY"}]}}),
        ]);
        let row = json!({"role": "notice", "content": "Conversation compacted"});
        assert_eq!(messages, vec![row.clone(), row]);
    }

    #[test]
    fn subagent_sidechains_and_meta_records_stay_out() {
        let records = vec![
            json!({"type": "user", "isSidechain": true, "message": {"role": "user", "content": "sub"}}),
            json!({"type": "user", "isMeta": true, "message": {"role": "user", "content": "<system>"}}),
            json!({"type": "user", "message": {"role": "user", "content": "hi"}}),
        ];
        let messages = messages_in(records);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"], "hi");
    }

    #[test]
    fn a_slash_command_is_one_notice_row_not_bubbles_of_tags() {
        let user = |content: &str| json!({"type": "user", "message": {"role": "user", "content": content}});
        let messages = messages_in([
            user(
                "<command-name>/model</command-name>\n            <command-message>model</command-message>\n            <command-args></command-args>",
            ),
            user(
                "<local-command-stdout>Set model to `Fable 5.2` and saved\u{1b}[0m</local-command-stdout>",
            ),
            user(
                "<command-name>/effort</command-name>\n<command-message>effort</command-message>\n<command-args>medium</command-args>",
            ),
            user("<local-command-stdout></local-command-stdout>"),
            user(
                "<local-command-stdout>Copied to clipboard\nAlso written to /tmp/x</local-command-stdout>",
            ),
            user("hi <command-name>not one</command-name>"),
        ]);
        let rows: Vec<_> = messages
            .iter()
            .map(|m| (m["role"].as_str().unwrap(), m["content"].as_str().unwrap()))
            .collect();
        assert_eq!(
            rows,
            [
                ("notice", "/model · Set model to Fable 5.2 and saved"),
                ("notice", "/effort medium · Copied to clipboard …"),
                ("user", "hi <command-name>not one</command-name>"),
            ]
        );
    }

    #[test]
    fn a_sessions_transcript_lives_under_its_encoded_folder() {
        let path = transcript_path(Path::new("/home/me/my.app"), "abc");
        assert!(
            path.ends_with(".claude/projects/-home-me-my-app/abc.jsonl"),
            "{}",
            path.display()
        );
    }
}
