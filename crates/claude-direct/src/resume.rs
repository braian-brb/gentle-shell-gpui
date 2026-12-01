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
/// order they were written.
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
    let mut messages = Vec::new();
    for record in records {
        if record["isSidechain"] == true || record["isMeta"] == true {
            continue;
        }
        match record["type"].as_str() {
            Some("user") => user_message(&record, &mut messages),
            Some("assistant") => assistant_message(&record, &mut messages),
            _ => {}
        }
    }
    messages
}

pub(crate) fn user_message(record: &Value, messages: &mut Vec<Value>) {
    let content = &record["message"]["content"];
    // A user record carrying tool results is the session's tools answering,
    // not the person typing.
    if let Some(blocks) = content.as_array() {
        let mut results = Vec::new();
        let mut text = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some("tool_result") => results.push(tool_result(block)),
                Some("text") => {
                    if let Some(value) = block["text"].as_str().filter(|t| !t.is_empty()) {
                        text.push(json!({"type": "text", "text": value}));
                    }
                }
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

fn tool_result(block: &Value) -> Value {
    let content = match &block["content"] {
        Value::String(text) => vec![json!({"type": "text", "text": text})],
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => block["text"]
                    .as_str()
                    .map(|text| json!({"type": "text", "text": text})),
                Some("image") => Some(json!({
                    "type": "image",
                    "data": block["source"]["data"],
                    "mimeType": block["source"]["media_type"],
                })),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    json!({
        "role": "toolResult",
        "toolCallId": block["tool_use_id"],
        "content": content,
        "isError": block["is_error"] == true,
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
    fn a_sessions_transcript_lives_under_its_encoded_folder() {
        let path = transcript_path(Path::new("/home/me/my.app"), "abc");
        assert!(
            path.ends_with(".claude/projects/-home-me-my-app/abc.jsonl"),
            "{}",
            path.display()
        );
    }
}
