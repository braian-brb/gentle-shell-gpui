//! zanagsu: a local JSONL trace of each prompt's way from the app to the pane
//! (what the message held, what the box read, what was typed, sent or
//! refused), so a lost prompt says which layer dropped it. Always on, never
//! fails: an IO error drops the line. Texts go whole (the log is local).

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

/// Past this the log moves to `prompt-trace.old.jsonl` (one generation kept).
const MAX_BYTES: u64 = 2 * 1024 * 1024;

fn dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".local/state"),
    };
    Some(base.join("gentle-shell-gpui"))
}

/// Append one `{ts_ms, pid, layer, pane, event, ...fields}` line.
pub fn event(layer: &str, pane: u64, event: &str, fields: Value) {
    let _ = write(layer, pane, event, fields);
}

fn write(layer: &str, pane: u64, event: &str, fields: Value) -> Option<()> {
    let dir = dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("prompt-trace.jsonl");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, dir.join("prompt-trace.old.jsonl"));
    }
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut line = Map::new();
    line.insert("ts_ms".into(), json!(ts_ms));
    line.insert("pid".into(), json!(std::process::id()));
    line.insert("layer".into(), json!(layer));
    line.insert("pane".into(), json!(pane));
    line.insert("event".into(), json!(event));
    if let Value::Object(fields) = fields {
        line.extend(fields);
    }
    let mut text = serde_json::to_string(&Value::Object(line)).ok()?;
    text.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    file.write_all(text.as_bytes()).ok()
}
