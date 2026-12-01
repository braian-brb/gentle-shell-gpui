//! Claude Code's `stream-json` records turned into Pi's RPC events.
//!
//! One direction only, no I/O: [`Translator::feed`] takes one Claude Code
//! record and returns the Pi events it becomes, so the mapping is testable
//! against the real fixtures in `fixtures/`.

use std::collections::HashMap;

use serde_json::{Value, json};

/// One assistant content block being streamed.
#[derive(Default, Clone)]
struct Block {
    kind: String,
    text: String,
    thinking: String,
    json: String,
    id: String,
    name: String,
}

impl Block {
    /// The block as the finished message carries it.
    fn value(&self) -> Value {
        match self.kind.as_str() {
            "text" => json!({"type": "text", "text": self.text}),
            "thinking" => json!({"type": "thinking", "thinking": self.thinking}),
            "tool_use" => json!({
                "type": "toolCall",
                "id": self.id,
                "name": self.name,
                "arguments": arguments(&self.json),
            }),
            _ => Value::Null,
        }
    }
}

/// Tool arguments arrive as a streamed JSON string.
fn arguments(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or_else(|_| json!({}))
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

/// Claude Code's `stop_reason` as Pi names it.
fn stop_reason(reason: &str) -> &'static str {
    match reason {
        "tool_use" => "toolUse",
        "max_tokens" => "length",
        "refusal" => "error",
        _ => "stop",
    }
}

/// A tool result's blocks in Pi's shape: text stays text, and a screenshot
/// Claude Code returns (base64 with a media type) becomes the image block the
/// app already draws for a Pi tool result.
fn result_content(content: &Value) -> Vec<Value> {
    match content {
        Value::String(text) => vec![json!({"type": "text", "text": text})],
        other => other
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => Some(json!({"type": "text", "text": part["text"]})),
                Some("image") => {
                    let source = &part["source"];
                    Some(json!({
                        "type": "image",
                        "data": part["data"].as_str().or_else(|| source["data"].as_str()),
                        "mimeType": part["mimeType"]
                            .as_str()
                            .or_else(|| source["media_type"].as_str())
                            .unwrap_or("image/png"),
                    }))
                }
                _ => None,
            })
            .collect(),
    }
}

/// Accumulates one assistant message from the deltas and closes it, and turns
/// tool results into tool ends. One per tab.
#[derive(Default)]
pub struct Translator {
    blocks: Vec<Block>,
    streaming: bool,
    usage: Value,
    stop: Option<String>,
    /// Tool name and arguments by `tool_use` id, for the result that closes it.
    tools: HashMap<String, (String, Value)>,
}

impl Translator {
    /// Pi's events for one Claude Code record (none for records this backend
    /// has nothing to say about).
    pub fn feed(&mut self, record: &Value) -> Vec<Value> {
        match record["type"].as_str() {
            Some("stream_event") => self.stream_event(&record["event"]),
            Some("user") => self.tool_results(&record["message"]["content"]),
            Some("result") => self.result(record),
            _ => Vec::new(),
        }
    }

    fn stream_event(&mut self, event: &Value) -> Vec<Value> {
        match event["type"].as_str() {
            Some("message_start") => {
                self.blocks.clear();
                self.streaming = true;
                self.stop = None;
                self.usage = usage(&event["message"]["usage"]);
                vec![json!({
                    "type": "message_start",
                    "message": {"role": "assistant", "content": [], "usage": self.usage},
                })]
            }
            Some("content_block_start") => {
                let index = event["index"].as_u64().unwrap_or(0) as usize;
                let block = &event["content_block"];
                let mut started = Block {
                    kind: block["type"].as_str().unwrap_or_default().to_string(),
                    id: block["id"].as_str().unwrap_or_default().to_string(),
                    name: block["name"].as_str().unwrap_or_default().to_string(),
                    ..Block::default()
                };
                if let Some(text) = block["text"].as_str().filter(|text| !text.is_empty()) {
                    started.text = text.to_string();
                }
                if let Some(text) = block["thinking"].as_str().filter(|text| !text.is_empty()) {
                    started.thinking = text.to_string();
                }
                let name = started.name.clone();
                let id = started.id.clone();
                let kind = started.kind.clone();
                *self.block_at(index) = started;
                match kind.as_str() {
                    "text" => vec![self.update(json!({"type": "text_start", "contentIndex": index}))],
                    "thinking" => {
                        vec![self.update(json!({"type": "thinking_start", "contentIndex": index}))]
                    }
                    "tool_use" => vec![self.update(json!({"type": "toolcall_start", "contentIndex": index, "id": id, "toolName": name}),
                    )],
                    _ => Vec::new(),
                }
            }
            Some("content_block_delta") => {
                let index = event["index"].as_u64().unwrap_or(0) as usize;
                let delta = &event["delta"];
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        let text = delta["text"].as_str().unwrap_or_default().to_string();
                        let block = self.block_at(index);
                        if block.kind.is_empty() {
                            block.kind = "text".to_string();
                        }
                        block.text.push_str(&text);
                        vec![self.update(
                            json!({"type": "text_delta", "contentIndex": index, "delta": text}),
                        )]
                    }
                    Some("thinking_delta") => {
                        let text = delta["thinking"].as_str().unwrap_or_default().to_string();
                        let block = self.block_at(index);
                        if block.kind.is_empty() {
                            block.kind = "thinking".to_string();
                        }
                        block.thinking.push_str(&text);
                        vec![self.update(
                            json!({"type": "thinking_delta", "contentIndex": index, "delta": text}),
                        )]
                    }
                    Some("input_json_delta") => {
                        let chunk = delta["partial_json"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string();
                        let block = self.block_at(index);
                        if block.kind.is_empty() {
                            block.kind = "tool_use".to_string();
                        }
                        block.json.push_str(&chunk);
                        vec![self.update(json!({"type": "toolcall_delta", "contentIndex": index, "delta": chunk}),
                        )]
                    }
                    // A thinking block's signature is Claude Code's business.
                    _ => Vec::new(),
                }
            }
            Some("content_block_stop") => {
                let index = event["index"].as_u64().unwrap_or(0) as usize;
                let block = self.blocks.get(index).cloned().unwrap_or_default();
                match block.kind.as_str() {
                    "text" => vec![self.update(json!({"type": "text_end", "contentIndex": index, "content": block.text}),
                    )],
                    "thinking" => vec![self.update(json!({"type": "thinking_end", "contentIndex": index, "content": block.thinking}),
                    )],
                    "tool_use" => {
                        let arguments = arguments(&block.json);
                        self.tools
                            .insert(block.id.clone(), (block.name.clone(), arguments.clone()));
                        vec![
                            self.update(json!({"type": "toolcall_end", "contentIndex": index, "toolCall": {
                                    "id": block.id, "name": block.name, "arguments": arguments,
                                }}),
                            ),
                            json!({
                                "type": "tool_execution_start",
                                "toolCallId": block.id,
                                "toolName": block.name,
                                "args": arguments,
                            }),
                        ]
                    }
                    _ => Vec::new(),
                }
            }
            Some("message_delta") => {
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    self.stop = Some(reason.to_string());
                }
                // The closing delta carries the message's output tokens.
                if event["usage"].is_object() {
                    self.usage = usage(&event["usage"]);
                }
                Vec::new()
            }
            Some("message_stop") => {
                if !self.streaming {
                    return Vec::new();
                }
                self.streaming = false;
                let content: Vec<Value> = self
                    .blocks
                    .iter()
                    .map(Block::value)
                    .filter(|block| !block.is_null())
                    .collect();
                let stop = self.stop.as_deref().map(stop_reason).unwrap_or("toolUse");
                vec![json!({
                    "type": "message_end",
                    "message": {
                        "role": "assistant",
                        "content": content,
                        "usage": self.usage,
                        "stopReason": stop,
                    },
                })]
            }
            _ => Vec::new(),
        }
    }

    /// A `message_update` for a streaming block, with the running usage.
    fn update(&self, event: Value) -> Value {
        json!({"type": "message_update", "usage": self.usage, "assistantMessageEvent": event})
    }

    fn block_at(&mut self, index: usize) -> &mut Block {
        while self.blocks.len() <= index {
            self.blocks.push(Block::default());
        }
        &mut self.blocks[index]
    }

    /// A tool result closes the tool Pi was told started.
    fn tool_results(&mut self, content: &Value) -> Vec<Value> {
        content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "tool_result")
            .map(|block| {
                let id = block["tool_use_id"].as_str().unwrap_or_default();
                let (name, args) = self.tools.remove(id).unwrap_or_default();
                json!({
                    "type": "tool_execution_end",
                    "toolCallId": id,
                    "toolName": name,
                    "isError": block["is_error"].as_bool().unwrap_or(false),
                    "result": {"content": result_content(&block["content"]), "details": args},
                })
            })
            .collect()
    }

    /// The turn is over: Pi's `agent_end` carries the run's cost.
    fn result(&mut self, record: &Value) -> Vec<Value> {
        self.streaming = false;
        let cost = record["total_cost_usd"].as_f64().unwrap_or(0.0);
        let failed = record["is_error"].as_bool().unwrap_or(false);
        let mut events = vec![json!({
            "type": "agent_end",
            "messages": [],
            "willRetry": false,
            "usage": usage(&record["usage"]),
            "costUsd": cost,
            "errorMessage": record["result"].as_str().filter(|_| failed),
        })];
        events.push(json!({"type": "agent_settled", "aborted": false}));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<Value> {
        let text = include_str!("../fixtures/tool-run.jsonl");
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("fixture record"))
            .collect()
    }

    fn mapped() -> Vec<Value> {
        let mut translator = Translator::default();
        let mut events = Vec::new();
        for record in fixture() {
            events.extend(translator.feed(&record));
        }
        events
    }

    fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
        events
            .iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    #[test]
    fn a_real_run_streams_text_thinking_and_tools() {
        let events = mapped();
        assert!(events.len() > 20, "too few events: {}", events.len());

        let texts: String = of_type(&events, "message_update")
            .iter()
            .filter(|event| event["assistantMessageEvent"]["type"] == "text_delta")
            .filter_map(|event| event["assistantMessageEvent"]["delta"].as_str())
            .collect();
        assert!(texts.contains("entradas"), "streamed text: {texts}");

        // This run's thinking is redacted, so only its deltas are checked.
        assert!(
            !of_type(&events, "message_update")
                .iter()
                .filter(|event| event["assistantMessageEvent"]["type"] == "thinking_delta")
                .collect::<Vec<_>>()
                .is_empty()
        );

        let starts = of_type(&events, "tool_execution_start");
        assert!(!starts.is_empty(), "a tool started");
        let bash = starts
            .iter()
            .find(|event| event["toolName"] == "Bash")
            .expect("this run lists files with Bash");
        assert!(bash["args"]["command"].is_string());

        let ends = of_type(&events, "tool_execution_end");
        assert_eq!(ends.len(), starts.len());
        assert_eq!(ends[0]["isError"], false);
        assert!(ends[0]["result"]["content"][0]["text"].is_string());

        // A message ends once, with the blocks the deltas built.
        let messages = of_type(&events, "message_end");
        assert_eq!(messages.len(), 2, "one message per API call");
        let blocks = messages[1]["message"]["content"].as_array().unwrap();
        assert!(blocks.iter().any(|block| block["type"] == "text"));
        assert_eq!(messages[1]["message"]["usage"]["cost"]["total"], 0.0);

        let settled = of_type(&events, "agent_settled");
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0]["aborted"], false);
        let end = of_type(&events, "agent_end");
        assert!(end[0]["costUsd"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn tool_arguments_survive_the_streamed_json() {
        let events = mapped();
        let start = of_type(&events, "tool_execution_start")
            .into_iter()
            .find(|event| event["toolName"] == "Bash")
            .expect("a Bash call");
        assert!(start["args"]["command"].as_str().unwrap().contains("ls"));
        assert!(start["args"]["description"].is_string());
    }

    #[test]
    fn records_this_backend_cares_nothing_about_emit_nothing() {
        let mut translator = Translator::default();
        for record in [
            json!({"type": "system", "subtype": "init", "session_id": "x"}),
            json!({"type": "system", "subtype": "hook_started"}),
            json!({"type": "assistant", "message": {"content": []}}),
            json!({"type": "rate_limit_event"}),
        ] {
            assert!(translator.feed(&record).is_empty(), "{record}");
        }
    }

    #[test]
    fn a_screenshot_in_a_tool_result_stays_an_image() {
        let mut translator = Translator::default();
        translator.feed(&json!({
            "type": "stream_event",
            "event": {"type": "message_start", "message": {"usage": {}}},
        }));
        translator.feed(&json!({
            "type": "stream_event",
            "event": {"type": "content_block_start", "index": 0, "content_block": {
                "type": "tool_use", "id": "t1", "name": "mcp__playwright__browser_take_screenshot",
            }},
        }));
        translator.feed(&json!({
            "type": "stream_event",
            "event": {"type": "content_block_stop", "index": 0},
        }));
        let events = translator.feed(&json!({
            "type": "user",
            "message": {"content": [{
                "type": "tool_result",
                "tool_use_id": "t1",
                "content": [
                    {"type": "text", "text": "Screenshot taken"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "QUJD"}},
                ],
            }]},
        }));
        let content = events[0]["result"]["content"].as_array().unwrap();
        assert_eq!(
            content[0],
            json!({"type": "text", "text": "Screenshot taken"})
        );
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["data"], "QUJD");
        assert_eq!(content[1]["mimeType"], "image/jpeg");
    }

    #[test]
    fn an_interrupted_result_still_closes_the_turn() {
        let mut translator = Translator::default();
        let events = translator.feed(&json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "result": "Interrupted by user",
            "total_cost_usd": 0.25,
        }));
        assert_eq!(events[0]["type"], "agent_end");
        assert_eq!(events[0]["errorMessage"], "Interrupted by user");
        assert_eq!(events[1]["type"], "agent_settled");
    }
}
