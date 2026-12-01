//! Claude Code's session transcript (`<session>.jsonl`) as the desktop chat
//! shows it (ZANAGSU.md, patch 14).
//!
//! One record per line, appended as the agent works: `type` `user` or
//! `assistant` with `message.content` blocks (`text`, `tool_use`,
//! `tool_result`). Other kinds of record (summaries, meta, sidechains) are
//! not the conversation and are skipped, as is a line cut in half. The
//! records become Pi-shaped messages ([`messages_in`]) so
//! [`crate::transcript::Transcript`] draws them with the same user bubbles,
//! Markdown answers and tool cards as an agent pane.
//!
//! [`Tailer`] reads a file that grows without re-reading what it already
//! read: it keeps a byte offset and the half line it could not parse yet.
//! Pure: the caller reads the bytes (flaky reads are not a rule to test).

use std::collections::HashMap;

use serde_json::{Value, json};

/// A transcript record's kind is one of these; anything else is noise.
fn is_conversation(record: &Value) -> bool {
    record["isSidechain"] != true && record["isMeta"] != true
}

/// Claude Code's records as Pi messages, in the order they were written.
/// Broken JSON, blank lines and other kinds of record are skipped.
pub fn messages_from_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<Value> {
    let records = lines
        .into_iter()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok());
    messages_in(records)
}

/// [`messages_from_lines`] from already parsed records.
pub fn messages_in(records: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let mut messages = Vec::new();
    for record in records {
        if !is_conversation(&record) {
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

fn user_message(record: &Value, messages: &mut Vec<Value>) {
    let content = &record["message"]["content"];
    // A user record carrying tool results is the session's tools answering,
    // not the person typing.
    if let Some(blocks) = content.as_array() {
        let mut text = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some("tool_result") => messages.push(tool_result(block)),
                Some("text") => {
                    if let Some(value) = block["text"].as_str().filter(|t| !t.is_empty()) {
                        text.push(json!({"type": "text", "text": value}));
                    }
                }
                _ => {}
            }
        }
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
    let Some(blocks) = record["message"]["content"].as_array() else {
        return;
    };
    let mut content = Vec::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => {
                if let Some(text) = block["text"].as_str().filter(|t| !t.is_empty()) {
                    content.push(json!({"type": "text", "text": text}));
                }
            }
            Some("thinking") => {
                if let Some(text) = block["thinking"].as_str().filter(|t| !t.is_empty()) {
                    content.push(json!({"type": "thinking", "thinking": text}));
                }
            }
            Some("tool_use") => content.push(json!({
                "type": "toolCall",
                "id": block["id"],
                "name": block["name"],
                "arguments": block["input"].clone(),
            })),
            _ => {}
        }
    }
    if !content.is_empty() {
        messages.push(json!({"role": "assistant", "content": content}));
    }
}

/// Reads a transcript that grows: each call takes the bytes written since
/// the last one, and a line that is not finished yet waits for the rest.
#[derive(Default)]
pub struct Tailer {
    /// Bytes already parsed (up to the last complete line).
    pub offset: u64,
    /// The tail of the last chunk, without its newline yet.
    partial: String,
    /// Tool calls seen so far, by id, for a result that answers one.
    calls: HashMap<String, ()>,
    /// Every message read so far, oldest first.
    pub messages: Vec<Value>,
}

impl Tailer {
    /// Take what a read of the file from `offset` returned; the new
    /// messages, or none when the chunk held no complete line.
    pub fn feed(&mut self, chunk: &str) -> &[Value] {
        let from = self.messages.len();
        self.partial.push_str(chunk);
        let mut consumed = 0;
        while let Some(end) = self.partial[consumed..].find('\n') {
            let line = self.partial[consumed..consumed + end].to_string();
            consumed += end + 1;
            let mut records = messages_in(std::iter::once(match serde_json::from_str(&line) {
                Ok(record) => record,
                Err(_) => continue,
            }));
            for record in &records {
                if record["role"] == "assistant" {
                    for block in record["content"].as_array().into_iter().flatten() {
                        if let Some(id) = block["id"].as_str() {
                            self.calls.insert(id.to_string(), ());
                        }
                    }
                }
            }
            self.messages.append(&mut records);
        }
        if consumed > 0 {
            self.partial.drain(..consumed);
            self.offset += consumed as u64;
        }
        &self.messages[from..]
    }

    /// Drop everything (the transcript was replaced, not appended to).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The messages as the chat draws them.
    pub fn transcript(&self) -> crate::transcript::Transcript {
        let mut transcript = crate::transcript::Transcript::default();
        transcript.load_messages(&self.messages);
        transcript
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Item;

    const EXAMPLE: &str = concat!(
        r#"{"type":"summary","summary":"earlier"}"#,
        "\n",
        r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"meta line"}}"#,
        "\n",
        r#"{"type":"user","message":{"role":"user","content":"arreglá el rail"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Voy: **mirando** el rail."},{"type":"tool_use","id":"t1","name":"read","input":{"path":"crates/app/src/zterm_link.rs"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"fn rail() {}"}]}}"#,
        "\n",
        r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":"sidechain"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"role":"assistant","content":"#,
    );

    #[test]
    fn a_transcript_becomes_the_chats_items() {
        let tailer = {
            let mut tailer = Tailer::default();
            // The example ends in a line cut in half: it waits.
            tailer.feed(EXAMPLE);
            tailer
        };
        assert_eq!(tailer.messages.len(), 3);
        let transcript = tailer.transcript();
        assert!(
            matches!(&transcript.items[0], Item::User { text, .. } if text == "arreglá el rail")
        );
        assert!(
            matches!(&transcript.items[1], Item::Assistant { blocks, .. } if blocks.len() == 2)
        );
        assert!(
            matches!(&transcript.items[2], Item::Tool { name, status, output, .. }
                if name == "read" && *status == crate::transcript::ToolStatus::Done
                    && output == "fn rail() {}")
        );
    }

    #[test]
    fn the_broken_line_is_skipped() {
        let mut tailer = Tailer::default();
        let text = concat!(
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"uno\"}}\n",
            "{\"type\":\"user\",\"mess\n",
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"dos\"}}\n",
        );
        tailer.feed(text);
        let texts: Vec<&str> = tailer
            .messages
            .iter()
            .filter_map(|m| m["content"].as_str())
            .collect();
        assert_eq!(texts, ["uno", "dos"]);
    }

    #[test]
    fn an_append_is_read_without_the_rest() {
        let mut tailer = Tailer::default();
        let first = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"uno\"}}\n";
        tailer.feed(first);
        assert_eq!(tailer.offset, first.len() as u64);
        // The assistant line arrives in two chunks: nothing until it ends.
        let (a, b) = (
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"hola\"}]}",
            "}\n",
        );
        assert!(tailer.feed(a).is_empty());
        assert_eq!(tailer.messages.len(), 1);
        let new = tailer.feed(b);
        assert_eq!(new.len(), 1);
        assert!(matches!(
            &tailer.transcript().items[1],
            Item::Assistant { .. }
        ));
        // A reset (another file) forgets everything.
        tailer.reset();
        assert!(tailer.messages.is_empty());
        assert_eq!(tailer.offset, 0);
    }
}
