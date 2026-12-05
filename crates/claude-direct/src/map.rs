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
// zanagsu: a loaded tool (`tool_reference`) reads as a line, an error drops
// its `<tool_use_error>` tags, and JSON text (MCP results) reads as text.
pub(crate) fn result_content(content: &Value) -> Vec<Value> {
    let text = |text: &str| json!({"type": "text", "text": readable(text)});
    match content {
        Value::String(body) => vec![text(body)],
        other => other
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| match part["type"].as_str() {
                Some("text") => Some(text(part["text"].as_str().unwrap_or_default())),
                Some("tool_reference") => Some(json!({
                    "type": "text",
                    "text": format!("Loaded {}", part["tool_name"].as_str().unwrap_or("a tool")),
                })),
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

/// A result's text as a card shows it: without Claude Code's error tags,
/// and a JSON body (most MCP tools answer `{"result": "..."}` or a bare
/// object) as its `result`/`message` text or indented JSON.
fn readable(text: &str) -> String {
    let trimmed = text.trim();
    let bare = trimmed
        .strip_prefix("<tool_use_error>")
        .and_then(|rest| rest.strip_suffix("</tool_use_error>"));
    if let Some(bare) = bare {
        return bare.trim().to_string();
    }
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return text.to_string();
    }
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return text.to_string();
    };
    let said = ["result", "message", "text"]
        .iter()
        .find_map(|key| value[*key].as_str().filter(|said| !said.trim().is_empty()));
    match said {
        Some(said) => said.to_string(),
        None => serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.to_string()),
    }
}

/// The `details` a tool's end carries: its arguments, plus for an edit the
/// diff the app's edit card draws (Pi's `+12 text` / `-3 text` lines), from
/// the patch Claude Code recorded or else the strings the call swapped.
pub(crate) fn tool_details(name: &str, args: &Value, record: &Value) -> Value {
    let mut details = args.clone();
    if !matches!(name, "Edit" | "MultiEdit") || !details.is_object() {
        return details;
    }
    let outcome = if record["toolUseResult"].is_object() {
        &record["toolUseResult"]
    } else {
        &record["tool_use_result"]
    };
    let mut lines = Vec::new();
    for hunk in outcome["structuredPatch"].as_array().into_iter().flatten() {
        let (mut old, mut new) = (
            hunk["oldStart"].as_u64().unwrap_or(1),
            hunk["newStart"].as_u64().unwrap_or(1),
        );
        for line in hunk["lines"].as_array().into_iter().flatten() {
            let line = line.as_str().unwrap_or_default();
            let (sign, text) = line.split_at(line.len().min(1));
            match sign {
                "-" => {
                    lines.push(format!("-{old} {text}"));
                    old += 1;
                }
                "+" => {
                    lines.push(format!("+{new} {text}"));
                    new += 1;
                }
                _ => {
                    lines.push(format!(" {new} {text}"));
                    old += 1;
                    new += 1;
                }
            }
        }
    }
    if lines.is_empty() {
        let edits = match args["edits"].as_array() {
            Some(edits) => edits.clone(),
            None => vec![args.clone()],
        };
        for edit in &edits {
            let side = |key: &str, sign: char| {
                edit[key]
                    .as_str()
                    .unwrap_or_default()
                    .lines()
                    .map(|line| format!("{sign} {line}"))
                    .collect::<Vec<_>>()
            };
            lines.extend(side("old_string", '-'));
            lines.extend(side("new_string", '+'));
        }
    }
    if !lines.is_empty() {
        details["diff"] = Value::String(lines.join("\n"));
    }
    details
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
    /// The whole message under construction, by message id: a run without
    /// `stream_event`s has only these records, and they still have to reach
    /// the app.
    whole: Option<(String, Vec<Value>)>,
    /// Messages already streamed, so the whole record that follows is not
    /// sent a second time.
    streamed: Vec<String>,
}

impl Translator {
    /// Pi's events for one Claude Code record (none for records this backend
    /// has nothing to say about).
    pub fn feed(&mut self, record: &Value) -> Vec<Value> {
        match record["type"].as_str() {
            Some("stream_event") => self.stream_event(&record["event"]),
            Some("assistant") => self.message(record),
            // A subagent's tool results are its thread's, not the chat's.
            Some("user")
                if record["parent_tool_use_id"].is_string() || record["agent_id"].is_string() =>
            {
                Vec::new()
            }
            Some("user") => self.tool_results(record),
            Some("result") => {
                let mut events = self.flush();
                events.extend(self.result(record));
                events
            }
            // zanagsu: the next prompt Claude Code guesses (`--prompt-suggestions`),
            // about a second after `result`; the composer shows it greyed.
            Some("prompt_suggestion") => match record["suggestion"].as_str().map(str::trim) {
                Some(text) if !text.is_empty() => {
                    vec![json!({"type": "prompt_suggestion", "suggestion": text})]
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn stream_event(&mut self, event: &Value) -> Vec<Value> {
        match event["type"].as_str() {
            Some("message_start") => {
                let id = event["message"]["id"].as_str().unwrap_or_default();
                if !id.is_empty() {
                    self.streamed.push(id.to_string());
                }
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

    /// A whole `assistant` record: a run driven without `--include-partial-
    /// messages` (or a message whose stream never arrived) still has to reach
    /// the app as one message. A subagent's own messages belong to its thread,
    /// which the desktop channel reads; the chat is the session's.
    fn message(&mut self, record: &Value) -> Vec<Value> {
        // A subagent's own messages belong to its thread, which the desktop
        // channel reads; the chat is the session's.
        if record["parent_tool_use_id"].is_string() || record["agent_id"].is_string() {
            return Vec::new();
        }
        let message = &record["message"];
        let id = message["id"].as_str().unwrap_or_default();
        if !id.is_empty() && self.streamed.iter().any(|streamed| streamed == id) {
            return Vec::new();
        }
        let parts: Vec<Value> = message["content"].as_array().cloned().unwrap_or_default();
        if parts.is_empty() {
            return Vec::new();
        }
        // One API message arrives as one record per content block: the blocks
        // accumulate under the message id and close together.
        let mut events = Vec::new();
        let fresh = self.whole.as_ref().map(|(current, _)| current.as_str()) != Some(id);
        if fresh {
            events.extend(self.flush());
            self.usage = usage(&message["usage"]);
            self.stop = message["stop_reason"].as_str().map(str::to_string);
        }
        // What this record adds, after anything the previous message owed.
        let mut body = Vec::new();
        let mut content = self
            .whole
            .take()
            .map(|(_, content)| content)
            .unwrap_or_default();
        for part in &parts {
            let block = match part["type"].as_str() {
                Some("text") => part["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(|text| json!({"type": "text", "text": text})),
                Some("thinking") => part["thinking"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(|text| json!({"type": "thinking", "thinking": text})),
                Some("tool_use") => {
                    let call = part["id"].as_str().unwrap_or_default().to_string();
                    let name = part["name"].as_str().unwrap_or_default().to_string();
                    let arguments = part["input"].clone();
                    let repeated = content.iter().any(|block: &Value| {
                        block["type"] == "toolCall" && block["id"] == call.as_str()
                    });
                    if repeated {
                        continue;
                    }
                    self.tools
                        .insert(call.clone(), (name.clone(), arguments.clone()));
                    body.push(json!({
                        "type": "tool_execution_start",
                        "toolCallId": call,
                        "toolName": name,
                        "args": arguments,
                    }));
                    Some(json!({
                        "type": "toolCall", "id": call, "name": name, "arguments": arguments,
                    }))
                }
                _ => None,
            };
            let Some(block) = block else {
                continue;
            };
            if content.is_empty() {
                body.insert(
                    0,
                    json!({
                        "type": "message_start",
                        "message": {"role": "assistant", "content": [], "usage": self.usage},
                    }),
                );
            }
            content.push(block);
        }
        self.whole = Some((id.to_string(), content));
        events.extend(body);
        events
    }

    /// Close the message whole records were building, if it has anything in it.
    fn flush(&mut self) -> Vec<Value> {
        let Some((_, content)) = self.whole.take() else {
            return Vec::new();
        };
        if content.is_empty() {
            return Vec::new();
        }
        let stop = self.stop.as_deref().map(stop_reason).unwrap_or("stop");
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

    /// A tool result closes the tool Pi was told started.
    fn tool_results(&mut self, record: &Value) -> Vec<Value> {
        record["message"]["content"]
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
                    "result": {
                        "content": result_content(&block["content"]),
                        "details": tool_details(&name, &args, record),
                    },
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

    /// A run recorded without `stream_event`s: only the whole records, which
    /// still have to reach the app as a message with its tool calls.
    #[test]
    fn a_run_without_partial_messages_still_sends_its_message() {
        let text = include_str!("../fixtures/desktop-run.jsonl");
        let mut translator = Translator::default();
        let mut events = Vec::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let record: Value = serde_json::from_str(line).expect("fixture record");
            events.extend(translator.feed(&record));
        }

        // The session's own messages only: the subagent's stay in its thread.
        // One message per API call in the session's own thread; the
        // subagent's are its thread, not the chat.
        let messages = of_type(&events, "message_end");
        assert_eq!(messages.len(), 3, "{messages:?}");
        let blocks = messages[0]["message"]["content"].as_array().unwrap();
        assert!(
            blocks
                .iter()
                .any(|block| block["type"] == "toolCall" && block["name"] == "Agent"),
            "{blocks:?}"
        );
        assert!(
            messages.iter().any(|message| message["message"]["content"]
                .as_array()
                .is_some_and(|blocks| blocks.iter().any(|block| block["text"] == "done"))),
            "{messages:?}"
        );

        let starts = of_type(&events, "tool_execution_start");
        assert_eq!(starts.len(), 2, "the subagent and the background job");
        assert!(starts.iter().any(|start| start["toolName"] == "Agent"));
        assert!(starts.iter().any(|start| start["toolName"] == "Bash"));

        // The results close them with the name they started under.
        let ends = of_type(&events, "tool_execution_end");
        assert!(ends.iter().all(|end| end["toolName"] != ""));
        assert!(
            of_type(&events, "agent_end")[0]["costUsd"]
                .as_f64()
                .unwrap()
                > 0.0
        );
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

    /// One whole-record call and its result (the shapes a followed pane's
    /// transcript has), mapped: the tool's end event.
    fn call_and_result(name: &str, input: Value, result: Value) -> (Value, Value) {
        let mut translator = Translator::default();
        let started = translator.feed(&json!({
            "type": "assistant",
            "message": {"id": "m1", "content": [
                {"type": "tool_use", "id": "t1", "name": name, "input": input},
            ]},
        }));
        let start = started
            .into_iter()
            .find(|event| event["type"] == "tool_execution_start")
            .expect("a start");
        let mut record = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": result["content"]},
        ]}});
        if result["is_error"] == true {
            record["message"]["content"][0]["is_error"] = json!(true);
        }
        if result["toolUseResult"].is_object() {
            record["toolUseResult"] = result["toolUseResult"].clone();
        }
        let end = translator.feed(&record).remove(0);
        (start, end)
    }

    fn output(end: &Value) -> String {
        end["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn claude_code_tools_reach_the_cards_readable() {
        // Bash: the command and what it is for travel as arguments; the
        // result pairs with its call by id and keeps its name.
        let (start, end) = call_and_result(
            "Bash",
            json!({"command": "ls -la", "description": "List files", "run_in_background": true}),
            json!({"content": "total 0"}),
        );
        assert_eq!(start["args"]["description"], "List files");
        assert_eq!(
            (end["toolName"].as_str(), output(&end).as_str()),
            (Some("Bash"), "total 0")
        );

        // An MCP result that is JSON in text reads as its `result` text.
        let (_, end) = call_and_result(
            "mcp__engram__mem_search",
            json!({"query": "gentle shell", "match_mode": "any"}),
            json!({"content": [{"type": "text", "text": "{\"project\":\"\",\"result\":\"Found 2 memories:\\n\\n[1] #6085\"}"}]}),
        );
        assert_eq!(output(&end), "Found 2 memories:\n\n[1] #6085");

        // One without a `result` reads as indented JSON.
        let (_, end) = call_and_result(
            "mcp__engram__mem_save",
            json!({"title": "x", "content": "y"}),
            json!({"content": [{"type": "text", "text": "{\"candidates\":[{\"id\":6088}]}"}]}),
        );
        assert!(
            output(&end).contains("\n  \"candidates\": ["),
            "{}",
            output(&end)
        );

        // ToolSearch answers with tool references, not text.
        let (_, end) = call_and_result(
            "ToolSearch",
            json!({"query": "select:Monitor"}),
            json!({"content": [{"type": "tool_reference", "tool_name": "Monitor"}]}),
        );
        assert_eq!(output(&end), "Loaded Monitor");

        // A failed call keeps the error flag and drops Claude Code's tags.
        let (_, end) = call_and_result(
            "Read",
            json!({"file_path": "/x/missing.rs"}),
            json!({"content": "<tool_use_error>File does not exist.</tool_use_error>", "is_error": true}),
        );
        assert_eq!(end["isError"], true);
        assert_eq!(output(&end), "File does not exist.");

        // An edit's details carry the diff the edit card draws, numbered from
        // the patch Claude Code recorded.
        let (_, end) = call_and_result(
            "Edit",
            json!({"file_path": "/x/a.md", "old_string": "old", "new_string": "new"}),
            json!({
                "content": "The file /x/a.md has been updated successfully.",
                "toolUseResult": {"structuredPatch": [{
                    "oldStart": 5, "newStart": 5,
                    "lines": [" keep", "-old", "+new"],
                }]},
            }),
        );
        assert_eq!(end["result"]["details"]["diff"], " 5 keep\n-6 old\n+6 new");
        assert_eq!(end["result"]["details"]["file_path"], "/x/a.md");

        // Without the patch, the swapped strings.
        let (_, end) = call_and_result(
            "Edit",
            json!({"file_path": "/x/a.md", "old_string": "a\nb", "new_string": "c"}),
            json!({"content": "ok"}),
        );
        assert_eq!(end["result"]["details"]["diff"], "- a\n- b\n+ c");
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
