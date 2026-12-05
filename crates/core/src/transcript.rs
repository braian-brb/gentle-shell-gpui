//! Conversation state rebuilt from Pi session events. Pure data: the view
//! layer renders it and owns no protocol knowledge.

use serde_json::Value;

pub mod steps;

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    Thinking(String),
    /// A tool call announced by the model; the matching [`Item::Tool`] shows it.
    ToolCall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

/// An image in a user message or a tool's result (a page screenshot),
/// still base64-encoded as Pi stores it.
#[derive(Debug, Clone, PartialEq)]
pub struct UserImage {
    pub mime_type: String,
    pub data: std::sync::Arc<str>,
    /// [`image_key`] of `data`, computed once: the view's decode-cache key.
    pub key: u64,
}

impl UserImage {
    pub fn new(mime_type: impl Into<String>, data: std::sync::Arc<str>) -> Self {
        Self {
            mime_type: mime_type.into(),
            key: image_key(&data),
            data,
        }
    }

    /// Pi's `ImageContent` block: `{"type":"image","data":…,"mimeType":…}`.
    fn parse(block: &Value) -> Option<Self> {
        if block["type"] != "image" {
            return None;
        }
        let data = block["data"].as_str()?;
        Some(Self::new(
            block["mimeType"].as_str().unwrap_or_default(),
            data.into(),
        ))
    }
}

/// A stable identity for base64 image data within this process.
pub fn image_key(data: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

/// One entry of a conversation: what you or the model wrote, a tool call
/// with its result, a `!command`, a notice or an extension message.
#[derive(Debug, Clone)]
pub enum Item {
    User {
        text: String,
        images: Vec<UserImage>,
    },
    Assistant {
        blocks: Vec<Block>,
        streaming: bool,
        error: Option<String>,
    },
    Tool {
        call_id: String,
        name: String,
        args: Value,
        status: ToolStatus,
        output: String,
        /// Pictures in the result (`browser` screenshots), shown in the card.
        images: Vec<UserImage>,
        details: Value,
        duration_ms: Option<u64>,
    },
    /// A `!command` run through RPC `bash`.
    Shell {
        command: String,
        output: String,
        exit_code: Option<i64>,
        running: bool,
    },
    Notice {
        level: NoticeLevel,
        text: String,
    },
    /// A visible extension message, e.g. `gentle-agents.result` (a helper's
    /// answer); `details` is the extension's display data.
    Custom {
        kind: String,
        text: String,
        details: Value,
    },
    /// What an extension command (`/gentle:doctor`) reported through
    /// `notify`, gathered into one result.
    CommandOutput {
        command: String,
        notices: Vec<(NoticeLevel, String)>,
    },
}

/// Whether a step starts open, from its kind and status: a failed tool
/// step does (its error is why you'd look at it), every other collapsible
/// step starts folded to its quiet one-line row. `None` for items that
/// never fold this way — `Shell` (what you ran yourself) keeps its output
/// visible, the generative-UI tool and its event cards are rendered by the
/// genui views as their own live cards (content, not collapsible steps),
/// and the other items are not steps.
pub fn step_open_by_default(item: &Item) -> Option<bool> {
    match item {
        Item::Tool { name, .. } if name == crate::genui::TOOL => None,
        Item::Tool { images, .. } => {
            // zanagsu: a failed step folds too; its line says why.
            Some(!images.is_empty())
        }
        Item::Custom { kind, .. } if kind == crate::genui::EVENT_MESSAGE => None,
        Item::Custom { .. } => Some(false),
        _ => None,
    }
}

/// Whether an assistant message shows anything to the user: text beyond
/// whitespace, thinking while `thinking` shows, an error — or it is still
/// streaming ("Working…"). A finished message that only announced tool
/// calls (or only thought, with thinking hidden) shows nothing: it renders
/// no row, and a run of steps flows across it as if it weren't there.
pub fn assistant_visible(item: &Item, thinking: bool) -> bool {
    match item {
        Item::Assistant {
            blocks,
            streaming,
            error,
        } => {
            *streaming
                || error.is_some()
                || blocks.iter().any(|b| match b {
                    Block::Text(text) => !text.trim().is_empty(),
                    Block::Thinking(text) => thinking && !text.trim().is_empty(),
                    Block::ToolCall => false,
                })
        }
        _ => true,
    }
}

/// Whether a step shows its quiet one-line row instead of its card: its
/// default ([`step_open_by_default`]) flipped once by the user's click
/// (`toggled`). Items that never fold this way always show their card.
pub fn step_folded(item: &Item, toggled: bool) -> bool {
    step_open_by_default(item).is_some_and(|open| open == toggled)
}

/// Token usage reported while the latest assistant message streams.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost: f64,
}

/// zanagsu: when a turn ended and how long it took, drawn once under its reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnEnd {
    /// Unix ms.
    pub at_ms: i64,
    pub took_ms: Option<u64>,
}

/// zanagsu: a turn still open: its first item and when it started (Unix ms).
#[derive(Debug, Clone, Copy)]
struct OpenTurn {
    first: usize,
    start: Option<i64>,
    has_user: bool,
}

/// zanagsu: a message's own time as Unix ms: Pi's number or an ISO string.
pub fn message_ms(message: &Value) -> Option<i64> {
    match &message["timestamp"] {
        Value::Number(n) => n.as_i64().filter(|ms| *ms > 0),
        Value::String(text) => crate::usage::time::parse_iso_ms(text),
        _ => None,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub struct Transcript {
    pub items: Vec<Item>,
    /// zanagsu: when each user message (by item index) was sent, Unix ms.
    pub user_at: std::collections::HashMap<usize, i64>,
    /// zanagsu: finished turns, keyed by the item their footer goes under.
    pub turn_ends: std::collections::HashMap<usize, TurnEnd>,
    open_turn: Option<OpenTurn>,
    /// Index into `items` of the assistant message being streamed.
    streaming: Option<usize>,
    /// Item whose message came marked `"live": true` (a followed pane's
    /// screen shown before its record): its text draws while it streams.
    live_item: Option<usize>,
    /// zanagsu: the assistant message a followed pane's bridge ended with the
    /// screen's text (`"kept": true`, the turn closed before its record): the
    /// record that lands later replaces it in place (`"replacesKept": true`).
    kept_item: Option<usize>,
    /// zanagsu: the id the streaming message started with, when it had one:
    /// a `message_end` naming another id is not this message's end.
    streaming_id: Option<String>,
    pub running: bool,
    pub last_usage: Option<Usage>,
    /// Changes not yet taken by the view: see [`Transcript::take_dirty`].
    dirty: Option<Dirty>,
    /// `!command` shells still running.
    running_shells: usize,
    /// Tool items still [`ToolStatus::Running`].
    running_tools: usize,
}

impl Default for Transcript {
    /// A fresh transcript reports itself replaced, so views drop what they
    /// derived from the previous one.
    fn default() -> Self {
        Self {
            items: Vec::new(),
            user_at: Default::default(),
            turn_ends: Default::default(),
            open_turn: None,
            streaming: None,
            live_item: None,
            kept_item: None,
            streaming_id: None,
            running: false,
            last_usage: None,
            dirty: Some(Dirty {
                from: 0,
                reset: true,
            }),
            running_shells: 0,
            running_tools: 0,
        }
    }
}

/// What changed in `items` since the view last looked: every item at
/// `from` or later may differ (or be new); earlier items are untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dirty {
    pub from: usize,
    /// The whole list was replaced; indices no longer name the same items.
    pub reset: bool,
}

/// What an applied event changed, for side effects the view performs.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub settled: bool,
    /// A tool finished that may have changed the working tree.
    pub files_touched: bool,
}

impl Transcript {
    /// Take the changes since the last call (`None`: nothing changed).
    /// The assistant message being streamed, if any.
    /// Whether item `ix` is a live-marked message (see `live_item`).
    pub fn is_live_item(&self, ix: usize) -> bool {
        self.live_item == Some(ix)
    }

    pub fn streaming_item(&self) -> Option<usize> {
        self.streaming
    }

    pub fn take_dirty(&mut self) -> Option<Dirty> {
        self.dirty.take()
    }

    /// Report every item changed, without replacing them: what the view
    /// derives from them must be derived again (thinking shown or hidden).
    pub fn touch_all(&mut self) {
        self.touch(0);
    }

    /// Whether a `!command` shell is still running.
    pub fn shells_running(&self) -> bool {
        self.running_shells > 0
    }

    /// How many tool calls are still running.
    pub fn running_tools(&self) -> usize {
        self.running_tools
    }

    /// Item `ix` changed (or was added).
    fn touch(&mut self, ix: usize) {
        match &mut self.dirty {
            Some(dirty) => dirty.from = dirty.from.min(ix),
            None => {
                self.dirty = Some(Dirty {
                    from: ix,
                    reset: false,
                })
            }
        }
    }

    fn push(&mut self, item: Item) {
        self.touch(self.items.len());
        self.items.push(item);
    }

    pub fn apply(&mut self, event: &Value) -> Effects {
        let mut effects = Effects::default();
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return effects;
        };
        match kind {
            "agent_start" => {
                self.running = true;
                if self.open_turn.is_none() {
                    // A prompt echoed just before the turn opened is its start.
                    let last_user = self
                        .items
                        .len()
                        .checked_sub(1)
                        .filter(|ix| matches!(self.items[*ix], Item::User { .. }));
                    self.open_turn = Some(match last_user {
                        Some(ix) => OpenTurn {
                            first: ix,
                            start: self.user_at.get(&ix).copied(),
                            has_user: true,
                        },
                        None => OpenTurn {
                            first: self.items.len(),
                            start: Some(now_ms()),
                            has_user: false,
                        },
                    });
                }
            }
            "agent_settled" => {
                self.running = false;
                if let Some(turn) = self.open_turn.take() {
                    let at = now_ms();
                    let took = event["durationMs"]
                        .as_u64()
                        .or_else(|| turn.start.map(|start| (at - start).max(0) as u64));
                    self.end_turn(turn.first, at, took);
                }
                self.close_stream();
                // Pi ends every tool, even on abort; one left running would
                // spin forever.
                self.settle_tools();
                effects.settled = true;
            }
            // zanagsu: a followed pane's turn ended before Claude Code wrote
            // its duration: the turn's footer takes it now.
            "turn_duration" => {
                if self.open_turn.is_none()
                    && let Some(took) = event["durationMs"].as_u64()
                    && let Some(anchor) = self.turn_ends.keys().max().copied()
                    && let Some(end) = self.turn_ends.get_mut(&anchor)
                {
                    end.took_ms = Some(took);
                    self.touch(anchor);
                }
            }
            "message_start" => {
                self.message_start(&event["message"]);
                // zanagsu: a live prompt with no time of its own is now.
                if event["message"]["role"] == "user"
                    && let Some(ix) = self.items.len().checked_sub(1)
                    && matches!(self.items[ix], Item::User { .. })
                {
                    let at = *self.user_at.entry(ix).or_insert_with(now_ms);
                    if let Some(turn) = &mut self.open_turn
                        && !turn.has_user
                    {
                        turn.has_user = true;
                        turn.start = Some(at);
                    }
                }
            }
            "message_update" => {
                // Streaming updates often carry an empty usage; keep the
                // previous numbers until one reports output (or `message_end`).
                if let Some(usage) = parse_usage(&event["usage"]).filter(|u| u.output > 0) {
                    self.last_usage = Some(usage);
                }
                self.message_update(&event["assistantMessageEvent"]);
            }
            "message_end" => self.message_end(&event["message"]),
            "tool_execution_start" => {
                self.running_tools += 1;
                // zanagsu: Claude Code's tools as the cards know them.
                let (name, args) =
                    crate::tools::claude_call(&str_field(event, "toolName"), &event["args"]);
                self.push(Item::Tool {
                    call_id: str_field(event, "toolCallId"),
                    name,
                    args,
                    status: ToolStatus::Running,
                    output: String::new(),
                    images: Vec::new(),
                    details: Value::Null,
                    duration_ms: None,
                })
            }
            "tool_execution_update" => {
                let id = str_field(event, "toolCallId");
                if let Some((
                    ix,
                    Item::Tool {
                        name,
                        output,
                        details,
                        ..
                    },
                )) = self.tool_mut(&id)
                {
                    let partial = content_text(&event["partialResult"]["content"]);
                    let mut changed = *output != partial;
                    *output = partial;
                    // A gentle_ui review waiting for the user's decisions
                    // shows its surface while the call runs.
                    let shown = &event["partialResult"]["details"];
                    if name == crate::genui::TOOL && !shown.is_null() && *details != *shown {
                        *details = shown.clone();
                        changed = true;
                    }
                    if changed {
                        self.touch(ix);
                    }
                }
            }
            "tool_execution_end" => {
                let id = str_field(event, "toolCallId");
                let failed = event["isError"].as_bool().unwrap_or(false);
                if let Some((
                    ix,
                    Item::Tool {
                        name,
                        status,
                        output,
                        images,
                        details,
                        duration_ms,
                        ..
                    },
                )) = self.tool_mut(&id)
                {
                    let was_running = *status == ToolStatus::Running;
                    *status = if failed {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Done
                    };
                    *output = content_text(&event["result"]["content"]);
                    *images = content_images(&event["result"]["content"]);
                    *details = event["result"]["details"].clone();
                    *duration_ms = event["durationMs"].as_u64();
                    effects.files_touched = matches!(name.as_str(), "edit" | "write" | "bash");
                    if was_running {
                        self.running_tools = self.running_tools.saturating_sub(1);
                    }
                    self.touch(ix);
                }
            }
            "auto_retry_start" => self.notice(
                NoticeLevel::Warning,
                format!(
                    "Retrying ({}/{}): {}",
                    event["attempt"].as_u64().unwrap_or(0),
                    event["maxAttempts"].as_u64().unwrap_or(0),
                    event["errorMessage"].as_str().unwrap_or("provider error")
                ),
            ),
            "auto_retry_end" if event["success"] == false => self.notice(
                NoticeLevel::Error,
                event["finalError"]
                    .as_str()
                    .unwrap_or("Retries exhausted")
                    .to_string(),
            ),
            "compaction_start" => self.notice(NoticeLevel::Info, "Compacting context…".into()),
            "compaction_end" => {
                if let Some(error) = event["errorMessage"].as_str() {
                    let error = error.strip_prefix("Compaction failed: ").unwrap_or(error);
                    self.notice(NoticeLevel::Error, format!("Compaction failed: {error}"));
                } else if event["aborted"] == true {
                    self.notice(NoticeLevel::Info, "Compaction cancelled".into());
                } else if let Some(before) = event["result"]["tokensBefore"].as_u64() {
                    let text = match event["result"]["estimatedTokensAfter"].as_u64() {
                        Some(after) => format!(
                            "Context compacted from {} to ~{}",
                            format_tokens(before),
                            format_tokens(after)
                        ),
                        None => format!("Context compacted from {}", format_tokens(before)),
                    };
                    self.notice(NoticeLevel::Info, text);
                }
            }
            "extension_error" => self.notice(
                NoticeLevel::Error,
                format!(
                    "Extension error ({}): {}",
                    event["event"].as_str().unwrap_or("?"),
                    event["error"].as_str().unwrap_or("")
                ),
            ),
            _ => {}
        }
        effects
    }

    pub fn notice(&mut self, level: NoticeLevel, text: String) {
        self.push(Item::Notice { level, text });
    }

    /// An extension command's gathered `notify` output, as one result.
    pub fn command_output(&mut self, command: String, notices: Vec<(NoticeLevel, String)>) {
        self.push(Item::CommandOutput { command, notices });
    }

    /// Start a `!command` shell item and return its index.
    pub fn start_shell(&mut self, command: String) -> usize {
        self.running_shells += 1;
        self.push(Item::Shell {
            command,
            output: String::new(),
            exit_code: None,
            running: true,
        });
        self.items.len() - 1
    }

    pub fn shell_output(&mut self, index: usize, delta: &str) {
        if let Some(Item::Shell { output, .. }) = self.items.get_mut(index) {
            output.push_str(delta);
            // Trim only past twice the cap so appends stay amortized O(chunk).
            if output.len() > 2 * SHELL_OUTPUT_CAP {
                trim_shell_output(output);
            }
            self.touch(index);
        }
    }

    /// The backend went away mid-turn: nothing is streaming or running
    /// anymore, so nothing should keep animating.
    pub fn interrupt(&mut self) {
        self.running = false;
        self.open_turn = None;
        self.close_stream();
        self.settle_tools();
        for ix in 0..self.items.len() {
            if let Item::Shell { running, .. } = &mut self.items[ix]
                && *running
            {
                *running = false;
                self.touch(ix);
            }
        }
        self.running_shells = 0;
    }

    /// zanagsu: the turn whose items start at `first` ended at `at_ms`: its
    /// footer goes under its last answer that shows (or its last item).
    fn end_turn(&mut self, first: usize, at_ms: i64, took_ms: Option<u64>) {
        let Some(last) = self
            .items
            .len()
            .checked_sub(1)
            .filter(|last| *last >= first)
        else {
            return;
        };
        let anchor = (first..=last)
            .rev()
            .find(|ix| {
                matches!(self.items[*ix], Item::Assistant { .. })
                    && assistant_visible(&self.items[*ix], false)
            })
            .unwrap_or(last);
        self.turn_ends.insert(anchor, TurnEnd { at_ms, took_ms });
        self.touch(anchor);
    }

    /// Mark tools still running as failed.
    fn settle_tools(&mut self) {
        if self.running_tools == 0 {
            return;
        }
        for ix in 0..self.items.len() {
            if let Item::Tool { status, .. } = &mut self.items[ix]
                && *status == ToolStatus::Running
            {
                *status = ToolStatus::Failed;
                self.touch(ix);
            }
        }
        self.running_tools = 0;
    }

    pub fn finish_shell(&mut self, index: usize, code: Option<i64>, final_output: Option<String>) {
        if let Some(Item::Shell {
            output,
            exit_code,
            running,
            ..
        }) = self.items.get_mut(index)
        {
            if *running {
                self.running_shells = self.running_shells.saturating_sub(1);
            }
            *running = false;
            *exit_code = code;
            if let Some(text) = final_output.filter(|_| output.is_empty()) {
                *output = text;
            }
            self.touch(index);
        }
    }

    /// Replace the conversation with persisted messages (`get_messages`).
    pub fn load_messages(&mut self, messages: &[Value]) {
        self.items.clear();
        self.user_at.clear();
        self.turn_ends.clear();
        self.open_turn = None;
        self.streaming = None;
        self.streaming_id = None;
        self.kept_item = None;
        self.running_shells = 0;
        self.running_tools = 0;
        self.dirty = Some(Dirty {
            from: 0,
            reset: true,
        });
        let mut results = std::collections::HashMap::new();
        for message in messages {
            if message["role"] == "toolResult" {
                results.insert(str_field(message, "toolCallId"), message);
            }
        }
        // zanagsu: a call with no result in the conversation's last message
        // is still running (a tab opened while Claude Code waits on a
        // question or a tool), not failed; its live end or the turn's end
        // settles it.
        let last = messages
            .iter()
            .rposition(|m| matches!(m["role"].as_str(), Some("user" | "assistant")));
        // zanagsu: each turn's span (from a prompt to the next), its last
        // time and, from Claude Code's `turn_duration`, how long it took.
        struct Span {
            first: usize,
            start: Option<i64>,
            last_at: Option<i64>,
            took: Option<u64>,
            ended_at: Option<i64>,
        }
        let mut span: Option<Span> = None;
        let close = |this: &mut Self, span: Span| {
            let Some(at) = span.ended_at.or(span.last_at) else {
                return;
            };
            let took = span
                .took
                .or_else(|| span.start.map(|start| (at - start).max(0) as u64));
            this.end_turn(span.first, at, took);
        };
        for (index, message) in messages.iter().enumerate() {
            let at = message_ms(message);
            if message["role"] == "user" {
                if let Some(done) = span.take() {
                    close(self, done);
                }
                span = Some(Span {
                    first: self.items.len(),
                    start: at,
                    last_at: at,
                    took: None,
                    ended_at: None,
                });
            }
            if let Some(span) = &mut span {
                if at.is_some() {
                    span.last_at = at;
                }
                if let Some(took) = message["turnDurationMs"].as_u64() {
                    span.took = Some(took);
                    span.ended_at = message["turnEndAt"].as_i64().or(at);
                }
            }
            match message["role"].as_str() {
                Some("user") => self.message_start(message),
                Some("assistant") => {
                    let trailing = Some(index) == last;
                    self.message_start(message);
                    self.message_end(message);
                    for block in message["content"].as_array().into_iter().flatten() {
                        if block["type"] != "toolCall" {
                            continue;
                        }
                        let id = str_field(block, "id");
                        let result = results.get(&id);
                        let failed = result.is_some_and(|r| r["isError"] == true);
                        // zanagsu: Claude Code's tools as the cards know them.
                        let (name, args) = crate::tools::claude_call(
                            &str_field(block, "name"),
                            &block["arguments"],
                        );
                        self.items.push(Item::Tool {
                            name,
                            args,
                            status: match result {
                                None if trailing => {
                                    self.running_tools += 1;
                                    ToolStatus::Running
                                }
                                None => ToolStatus::Failed,
                                Some(_) if failed => ToolStatus::Failed,
                                Some(_) => ToolStatus::Done,
                            },
                            output: result
                                .map(|r| content_text(&r["content"]))
                                .unwrap_or_default(),
                            images: result
                                .map(|r| content_images(&r["content"]))
                                .unwrap_or_default(),
                            details: result.map(|r| r["details"].clone()).unwrap_or_default(),
                            duration_ms: None,
                            call_id: id,
                        });
                    }
                }
                Some("custom") => self.push_custom(message),
                Some("notice") => self.notice_message(message),
                Some("bashExecution") => self.items.push(Item::Shell {
                    command: str_field(message, "command"),
                    output: str_field(message, "output"),
                    exit_code: message["exitCode"].as_i64(),
                    running: false,
                }),
                _ => {}
            }
        }
        // The last turn is done only when it says so: Claude Code's
        // `turn_duration`, or an answer that stopped on its own.
        if let Some(last) = span {
            let finished = last.took.is_some()
                || messages.last().is_some_and(|m| {
                    m["role"] == "assistant"
                        && matches!(m["stopReason"].as_str(), Some("stop" | "end_turn"))
                });
            if finished {
                close(self, last);
            }
        }
    }

    fn message_start(&mut self, message: &Value) {
        match message["role"].as_str() {
            Some("user") => {
                let (text, images) = match &message["content"] {
                    Value::String(text) => (text.clone(), Vec::new()),
                    Value::Array(blocks) => (
                        content_text(&message["content"]),
                        blocks.iter().filter_map(UserImage::parse).collect(),
                    ),
                    _ => (String::new(), Vec::new()),
                };
                if images.is_empty() && is_agent_wake(&text) {
                    return;
                }
                if let Some(at) = message_ms(message) {
                    self.user_at.insert(self.items.len(), at);
                }
                self.push(Item::User { text, images });
            }
            Some("assistant") => {
                self.close_stream();
                self.streaming_id = message["id"].as_str().map(str::to_string);
                // zanagsu: the record of a message already shown with the
                // screen's text takes its place: a second item doubled the
                // answer (the screen's copy, partial or wrapped, and the
                // record's).
                let kept = self.kept_item.take();
                if message["replacesKept"] == true
                    && let Some(ix) = kept
                    && let Some(Item::Assistant { streaming, .. }) = self.items.get_mut(ix)
                {
                    *streaming = true;
                    self.streaming = Some(ix);
                    if self.live_item == Some(ix) {
                        self.live_item = None;
                    }
                    self.touch(ix);
                    return;
                }
                self.push(Item::Assistant {
                    blocks: parse_blocks(&message["content"]),
                    streaming: true,
                    error: None,
                });
                self.streaming = Some(self.items.len() - 1);
                self.live_item = (message["live"] == true).then(|| self.items.len() - 1);
            }
            _ => {}
        }
    }

    fn message_update(&mut self, update: &Value) {
        let Some(stream_ix) = self.streaming else {
            return;
        };
        let Some(Item::Assistant { blocks, .. }) = self.items.get_mut(stream_ix) else {
            return;
        };
        let index = update["contentIndex"].as_u64().unwrap_or(0) as usize;
        let ensure = |blocks: &mut Vec<Block>, block: Block| {
            while blocks.len() <= index {
                blocks.push(Block::ToolCall);
            }
            blocks[index] = block;
        };
        match update["type"].as_str() {
            Some("text_start") => ensure(blocks, Block::Text(String::new())),
            Some("thinking_start") => ensure(blocks, Block::Thinking(String::new())),
            Some("toolcall_start") => ensure(blocks, Block::ToolCall),
            Some("text_delta") => match blocks.get_mut(index) {
                Some(Block::Text(text)) => text.push_str(update["delta"].as_str().unwrap_or("")),
                _ => ensure(blocks, Block::Text(str_field(update, "delta"))),
            },
            Some("thinking_delta") => match blocks.get_mut(index) {
                Some(Block::Thinking(text)) => {
                    text.push_str(update["delta"].as_str().unwrap_or(""))
                }
                _ => ensure(blocks, Block::Thinking(str_field(update, "delta"))),
            },
            Some("text_end") => ensure(blocks, Block::Text(str_field(update, "content"))),
            Some("thinking_end") => ensure(blocks, Block::Thinking(str_field(update, "content"))),
            _ => {}
        }
        self.touch(stream_ix);
    }

    fn message_end(&mut self, message: &Value) {
        if message["role"] == "custom" {
            self.push_custom(message);
            return;
        }
        if message["role"] == "notice" {
            self.notice_message(message);
            return;
        }
        if message["role"] != "assistant" {
            return;
        }
        // zanagsu: an end that names another message than the one streaming
        // (both with ids) is not its end: applying it put one message's
        // blocks on another.
        if let (Some(open), Some(id)) = (self.streaming_id.as_deref(), message["id"].as_str())
            && open != id
        {
            return;
        }
        let Some(index) = self.streaming.take() else {
            return;
        };
        self.streaming_id = None;
        if message["kept"] == true {
            self.kept_item = Some(index);
        }
        if let Some(Item::Assistant {
            blocks,
            streaming,
            error,
        }) = self.items.get_mut(index)
        {
            *blocks = parse_blocks(&message["content"]);
            *streaming = false;
            *error = match message["stopReason"].as_str() {
                Some("error") => Some(
                    message["errorMessage"]
                        .as_str()
                        .unwrap_or("The provider returned an error")
                        .to_string(),
                ),
                Some("aborted") => Some("Aborted".into()),
                _ => None,
            };
            self.touch(index);
        }
        if let Some(usage) = parse_usage(&message["usage"]) {
            self.last_usage = Some(usage);
        }
    }

    /// A bridge's own one-line status — a followed Claude Code session's
    /// `task-notification`, say — arrives as a message with `role: "notice"`.
    /// It is not the person nor the agent speaking: it draws as the small
    /// `Item::Notice` system row every other status of the tab uses (a line of
    /// text with an icon), never a chat bubble and never a foldable card.
    fn notice_message(&mut self, message: &Value) {
        let text = content_text(&message["content"]);
        if text.trim().is_empty() {
            return;
        }
        self.notice(NoticeLevel::Info, text);
    }

    fn push_custom(&mut self, message: &Value) {
        if message["display"] == false {
            return;
        }
        let text = content_text(&message["content"]);
        if text.trim().is_empty() {
            return;
        }
        self.push(Item::Custom {
            kind: str_field(message, "customType"),
            text,
            details: message["details"].clone(),
        });
    }

    fn close_stream(&mut self) {
        if let Some(index) = self.streaming.take()
            && let Some(Item::Assistant { streaming, .. }) = self.items.get_mut(index)
        {
            *streaming = false;
            self.touch(index);
        }
    }

    fn tool_mut(&mut self, id: &str) -> Option<(usize, &mut Item)> {
        self.items
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, item)| matches!(item, Item::Tool { call_id, .. } if call_id == id))
    }
}

fn parse_blocks(content: &Value) -> Vec<Block> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .map(|block| match block["type"].as_str() {
            Some("text") => Block::Text(str_field(block, "text")),
            Some("thinking") => Block::Thinking(str_field(block, "thinking")),
            _ => Block::ToolCall,
        })
        .collect()
}

fn parse_usage(usage: &Value) -> Option<Usage> {
    let input = usage.get("input")?.as_u64()?;
    Some(Usage {
        input,
        output: usage["output"].as_u64().unwrap_or(0),
        cache_read: usage["cacheRead"].as_u64().unwrap_or(0),
        cache_write: usage["cacheWrite"].as_u64().unwrap_or(0),
        cost: usage["cost"]["total"].as_f64().unwrap_or(0.0),
    })
}

/// How much `!command` output a shell item keeps (its tail).
const SHELL_OUTPUT_CAP: usize = 256 * 1024;
/// First line of shell output whose head was dropped.
const SHELL_TRIMMED: &str = "[earlier output trimmed]\n";

/// Keep the last [`SHELL_OUTPUT_CAP`] bytes (on a char boundary), marked.
fn trim_shell_output(output: &mut String) {
    let body = output.strip_prefix(SHELL_TRIMMED).unwrap_or(output);
    let mut cut = output.len() - body.len() + body.len().saturating_sub(SHELL_OUTPUT_CAP);
    while !output.is_char_boundary(cut) {
        cut += 1;
    }
    output.replace_range(..cut, SHELL_TRIMMED);
}

/// The prompt Gentle Agents sends to wake an idle parent once a background
/// helper's answer is in the session (Claude Bridge only takes user turns).
/// Gentle Shell's own UI hides it; it was never written by the person.
const AGENT_WAKE: &str = "[System-generated Gentle Agents notification, not written by the user] Subagent output was delivered to this session above. Review it and continue.";

/// Whether a user message is that wake: [`AGENT_WAKE`] alone, or followed by
/// its session's identity, ` [gentle-agents wake: <uuid>]`.
fn is_agent_wake(text: &str) -> bool {
    let Some(rest) = text.strip_prefix(AGENT_WAKE) else {
        return false;
    };
    rest.is_empty()
        || rest
            .strip_prefix(" [gentle-agents wake: ")
            .and_then(|r| r.strip_suffix(']'))
            .is_some_and(|nonce| {
                nonce.len() == 36
                    && nonce.char_indices().all(|(i, c)| match i {
                        8 | 13 | 18 | 23 => c == '-',
                        _ => c.is_ascii_hexdigit(),
                    })
            })
}

/// Concatenate the text blocks of a tool result or user message.
pub fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The image blocks of a tool result's `content`.
pub fn content_images(content: &Value) -> Vec<UserImage> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(UserImage::parse)
        .collect()
}

pub fn str_field(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

pub fn format_tokens(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{:.1}k", tokens as f64 / 1e3).replace(".0k", "k"),
        _ => format!("{:.1}M", tokens as f64 / 1e6).replace(".0M", "M"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_agent_wake_is_not_a_user_message() {
        let wake =
            format!("{AGENT_WAKE} [gentle-agents wake: 44edcc0e-0c33-4c24-92ee-0bd7363ce726]");
        let mut t = Transcript::default();
        // Live, as the parent resumes.
        t.apply(&json!({"type":"message_start","message":{"role":"user","content":[{"type":"text","text":wake}]}}));
        t.apply(&json!({"type":"message_start","message":{"role":"user","content":AGENT_WAKE}}));
        assert!(t.items.is_empty());
        // Reloaded, around the helper's answer, which stays.
        t.load_messages(&[
            json!({"role":"custom","customType":"gentle-agents.result","content":"found 3 files","display":true}),
            json!({"role":"user","content":[{"type":"text","text":wake}]}),
        ]);
        assert!(matches!(&t.items[..], [Item::Custom { .. }]));
        // What a person writes, even quoting the wake, is theirs.
        for text in [
            format!("{AGENT_WAKE} why did this show up?"),
            format!("{AGENT_WAKE} [gentle-agents wake: not-a-nonce]"),
            format!("see: {wake}"),
        ] {
            let mut t = Transcript::default();
            t.apply(&json!({"type":"message_start","message":{"role":"user","content":text}}));
            assert_eq!(t.items.len(), 1, "{text}");
        }
    }

    #[test]
    fn a_textless_assistant_message_shows_nothing() {
        let assistant =
            |blocks: Vec<Block>, streaming: bool, error: Option<&str>| Item::Assistant {
                blocks,
                streaming,
                error: error.map(String::from),
            };
        // A message that only announced tool calls shows nothing.
        assert!(!assistant_visible(
            &assistant(vec![Block::ToolCall, Block::ToolCall], false, None),
            true
        ));
        // Whitespace text alone is no content either.
        assert!(!assistant_visible(
            &assistant(vec![Block::Text("  \n\t".into())], false, None),
            true
        ));
        // Text, thinking, an error and a live message all show.
        assert!(assistant_visible(
            &assistant(vec![Block::Text("hi".into())], false, None),
            true
        ));
        assert!(assistant_visible(
            &assistant(vec![Block::Thinking("hmm".into())], false, None),
            true
        ));
        // With thinking hidden, a message that only thought shows nothing;
        // one still streaming shows its working line.
        assert!(!assistant_visible(
            &assistant(vec![Block::Thinking("hmm".into())], false, None),
            false
        ));
        assert!(assistant_visible(
            &assistant(vec![Block::Thinking("hmm".into())], true, None),
            false
        ));
        assert!(assistant_visible(
            &assistant(vec![], false, Some("boom")),
            true
        ));
        assert!(assistant_visible(&assistant(vec![], true, None), true));
        // Anything else always shows.
        assert!(assistant_visible(
            &Item::User {
                text: "hi".into(),
                images: vec![],
            },
            true
        ));
    }

    #[test]
    fn a_step_shows_its_line_until_a_click_unfolds_it() {
        let tool = |status| Item::Tool {
            call_id: "a".into(),
            name: "bash".into(),
            args: json!({}),
            status,
            output: "out".into(),
            images: Vec::new(),
            details: json!({}),
            duration_ms: Some(10),
        };
        // A finished step is folded; a click unfolds it, another folds it.
        assert!(step_folded(&tool(ToolStatus::Done), false));
        assert!(!step_folded(&tool(ToolStatus::Done), true));
        // A failed step starts open; a click folds it.
        assert!(step_folded(&tool(ToolStatus::Failed), false));
        assert!(!step_folded(&tool(ToolStatus::Failed), true));
        // A helper card folds like a finished step.
        let helper = Item::Custom {
            kind: "gentle-agents.result".into(),
            text: "done".into(),
            details: json!({}),
        };
        assert!(step_folded(&helper, false));
        // What never folds stays open whatever the toggle says.
        let shell = Item::Shell {
            command: "ls".into(),
            output: String::new(),
            exit_code: Some(0),
            running: false,
        };
        assert!(!step_folded(&shell, false));
        assert!(!step_folded(&shell, true));
    }

    #[test]
    fn steps_open_by_default_only_when_failed() {
        let tool = |status| Item::Tool {
            call_id: "a".into(),
            name: "bash".into(),
            args: json!({}),
            status,
            output: String::new(),
            images: Vec::new(),
            details: json!({}),
            duration_ms: None,
        };
        // Running and done steps fold to their quiet line.
        assert_eq!(
            step_open_by_default(&tool(ToolStatus::Running)),
            Some(false)
        );
        assert_eq!(step_open_by_default(&tool(ToolStatus::Done)), Some(false));
        // A failed one starts open, so you see why it broke.
        assert_eq!(step_open_by_default(&tool(ToolStatus::Failed)), Some(false));
        // Helper cards fold; what you ran yourself keeps its output, and
        // the generative-UI cards stay as their own live views.
        assert_eq!(
            step_open_by_default(&Item::Custom {
                kind: "gentle-agents.result".into(),
                text: "done".into(),
                details: json!({}),
            }),
            Some(false)
        );
        assert_eq!(
            step_open_by_default(&Item::Tool {
                call_id: "g".into(),
                name: crate::genui::TOOL.into(),
                args: json!({}),
                status: ToolStatus::Done,
                output: String::new(),
                images: Vec::new(),
                details: json!({}),
                duration_ms: None,
            }),
            None
        );
        assert_eq!(
            step_open_by_default(&Item::Custom {
                kind: crate::genui::EVENT_MESSAGE.into(),
                text: String::new(),
                details: json!({}),
            }),
            None
        );
        assert_eq!(
            step_open_by_default(&Item::Shell {
                command: "ls".into(),
                output: String::new(),
                exit_code: Some(0),
                running: false,
            }),
            None
        );
        assert_eq!(
            step_open_by_default(&Item::Notice {
                level: NoticeLevel::Info,
                text: "hi".into(),
            }),
            None
        );
        assert_eq!(
            step_open_by_default(&Item::User {
                text: "hi".into(),
                images: vec![],
            }),
            None
        );
    }

    fn apply_all(t: &mut Transcript, events: &[Value]) -> Vec<Effects> {
        events.iter().map(|e| t.apply(e)).collect()
    }

    #[test]
    fn streaming_text_is_replaced_by_the_final_message() {
        let mut t = Transcript::default();
        apply_all(
            &mut t,
            &[
                json!({"type":"agent_start"}),
                json!({"type":"message_start","message":{"role":"user","content":"hi"}}),
                json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
                json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_start","contentIndex":0}}),
                json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"hmm"}}),
                json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":1}}),
                json!({"type":"message_update","usage":{"input":10,"output":2,"cost":{"total":0.5}},"assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"Hel"}}),
            ],
        );
        let Item::Assistant {
            blocks, streaming, ..
        } = &t.items[1]
        else {
            panic!()
        };
        assert!(*streaming);
        assert_eq!(
            blocks,
            &[Block::Thinking("hmm".into()), Block::Text("Hel".into())]
        );
        assert_eq!(t.last_usage.unwrap().input, 10);

        let effects = apply_all(
            &mut t,
            &[
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[{"type":"thinking","thinking":"hmm."},{"type":"text","text":"Hello"}]}}),
                json!({"type":"agent_settled","aborted":false}),
            ],
        );
        let Item::Assistant {
            blocks,
            streaming,
            error,
        } = &t.items[1]
        else {
            panic!()
        };
        assert!(!*streaming && error.is_none());
        assert_eq!(
            blocks,
            &[Block::Thinking("hmm.".into()), Block::Text("Hello".into())]
        );
        assert!(effects[1].settled && !t.running);
    }

    #[test]
    fn tool_lifecycle_correlates_by_call_id() {
        let mut t = Transcript::default();
        apply_all(
            &mut t,
            &[
                json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{"command":"ls"}}),
                json!({"type":"tool_execution_start","toolCallId":"b","toolName":"read","args":{"path":"x"}}),
                json!({"type":"tool_execution_update","toolCallId":"a","partialResult":{"content":[{"type":"text","text":"par"}]}}),
            ],
        );
        let effects = t.apply(&json!({"type":"tool_execution_end","toolCallId":"a","toolName":"bash","isError":true,"durationMs":12,"result":{"content":[{"type":"text","text":"boom"}]}}));
        assert!(effects.files_touched);
        let Item::Tool {
            status,
            output,
            duration_ms,
            ..
        } = &t.items[0]
        else {
            panic!()
        };
        assert_eq!(
            (*status, output.as_str(), *duration_ms),
            (ToolStatus::Failed, "boom", Some(12))
        );
        let Item::Tool { status, .. } = &t.items[1] else {
            panic!()
        };
        assert_eq!(*status, ToolStatus::Running);
    }

    #[test]
    fn a_waiting_gentle_ui_call_shows_its_partial_details() {
        let mut t = Transcript::default();
        let surface = json!({"id": "r", "version": 1, "kind": "review", "title": "Review", "spec": {"files": []}});
        apply_all(
            &mut t,
            &[
                json!({"type":"tool_execution_start","toolCallId":"a","toolName":"gentle_ui","args":{"action":"show"}}),
                json!({"type":"tool_execution_start","toolCallId":"b","toolName":"bash","args":{"command":"ls"}}),
                json!({"type":"tool_execution_update","toolCallId":"a","partialResult":{"content":[{"type":"text","text":"waiting"}],"details":surface}}),
                json!({"type":"tool_execution_update","toolCallId":"b","partialResult":{"content":[],"details":{"x":1}}}),
            ],
        );
        let Item::Tool {
            status, details, ..
        } = &t.items[0]
        else {
            panic!()
        };
        assert_eq!((*status, details), (ToolStatus::Running, &surface));
        // Other tools keep their details for the end.
        let Item::Tool { details, .. } = &t.items[1] else {
            panic!()
        };
        assert!(details.is_null());
    }

    #[test]
    fn empty_streaming_usage_keeps_the_previous_response() {
        let mut t = Transcript::default();
        // The previous response.
        t.apply(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
        t.apply(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[],"usage":{"input":5,"output":40}}}));

        t.apply(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
        t.apply(&json!({"type":"message_update","usage":{"input":0,"output":0},"assistantMessageEvent":{"type":"text_start","contentIndex":0}}));
        assert_eq!(t.last_usage.map(|u| u.output), Some(40));

        t.apply(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[],"usage":{"input":7,"output":12}}}));
        assert_eq!(t.last_usage.map(|u| (u.input, u.output)), Some((7, 12)));
    }

    #[test]
    fn a_message_end_for_another_id_is_not_the_streaming_messages_end() {
        let mut t = Transcript::default();
        t.apply(
            &json!({"type":"message_start","message":{"role":"assistant","id":"m2","content":[]}}),
        );
        t.apply(&json!({"type":"message_end","message":{"role":"assistant","id":"m1","content":[{"type":"text","text":"old"}]}}));
        let Item::Assistant {
            blocks, streaming, ..
        } = &t.items[0]
        else {
            panic!()
        };
        assert!(
            *streaming && blocks.is_empty(),
            "another message's end applied"
        );
        t.apply(&json!({"type":"message_end","message":{"role":"assistant","id":"m2","content":[{"type":"text","text":"new"}]}}));
        let Item::Assistant {
            blocks, streaming, ..
        } = &t.items[0]
        else {
            panic!()
        };
        assert!(!*streaming && blocks.len() == 1);
        // No id on either side: the streaming message, as before.
        t.apply(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
        t.apply(&json!({"type":"message_end","message":{"role":"assistant","id":"m3","content":[{"type":"text","text":"x"}]}}));
        let Item::Assistant { streaming, .. } = &t.items[1] else {
            panic!()
        };
        assert!(!*streaming);
    }

    #[test]
    fn provider_errors_surface_on_the_message() {
        let mut t = Transcript::default();
        t.apply(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
        t.apply(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"No API key","content":[]}}));
        let Item::Assistant { error, .. } = &t.items[0] else {
            panic!()
        };
        assert_eq!(error.as_deref(), Some("No API key"));
    }

    /// zanagsu: a tab opened while Claude Code waits on an `AskUserQuestion`
    /// showed it as Failed: a call with no result is failed only when a later
    /// message says the turn moved on.
    #[test]
    fn history_leaves_a_trailing_call_running() {
        let mut t = Transcript::default();
        t.load_messages(&[
            json!({"role":"user","content":"go"}),
            json!({"role":"assistant","content":[{"type":"toolCall","id":"old","name":"bash","arguments":{}}]}),
            json!({"role":"user","content":"[Request interrupted by user]"}),
            json!({"role":"assistant","content":[{"type":"toolCall","id":"ask","name":"AskUserQuestion","arguments":{}}]}),
        ]);
        let status = |t: &Transcript, id: &str| {
            t.items.iter().find_map(|item| match item {
                Item::Tool {
                    call_id, status, ..
                } if call_id == id => Some(*status),
                _ => None,
            })
        };
        assert_eq!(status(&t, "old"), Some(ToolStatus::Failed));
        assert_eq!(status(&t, "ask"), Some(ToolStatus::Running));
        t.apply(&json!({"type":"tool_execution_end","toolCallId":"ask","toolName":"AskUserQuestion","isError":false,"result":{"content":[{"type":"text","text":"answered"}]}}));
        assert_eq!(status(&t, "ask"), Some(ToolStatus::Done));
    }

    #[test]
    fn history_pairs_tool_calls_with_results() {
        let mut t = Transcript::default();
        t.load_messages(&[
            json!({"role":"user","content":[{"type":"text","text":"go"},{"type":"image","data":"AAAA","mimeType":"image/png"}]}),
            json!({"role":"assistant","stopReason":"toolUse","content":[{"type":"text","text":"ok"},{"type":"toolCall","id":"c1","name":"edit","arguments":{"path":"a.rs"}}]}),
            json!({"role":"toolResult","toolCallId":"c1","toolName":"edit","isError":false,"content":[{"type":"text","text":"done"}],"details":{"diff":"+x"}}),
        ]);
        assert!(matches!(
            &t.items[0],
            Item::User { text, images } if text == "go"
                && images.len() == 1
                && images[0].mime_type == "image/png"
                && &*images[0].data == "AAAA"
                && images[0].key == image_key("AAAA")
        ));
        assert!(matches!(
            &t.items[1],
            Item::Assistant {
                streaming: false,
                ..
            }
        ));
        let Item::Tool {
            status,
            output,
            details,
            ..
        } = &t.items[2]
        else {
            panic!()
        };
        assert_eq!((*status, output.as_str()), (ToolStatus::Done, "done"));
        assert_eq!(details["diff"], "+x");
    }

    #[test]
    fn visible_custom_messages_become_items() {
        let mut t = Transcript::default();
        t.apply(&json!({"type":"message_end","message":{"role":"custom","customType":"gentle-agents.result","content":"Explorer found 3 files","display":true,"details":{"gentleAgents":{"agent":"explorer","status":"completed"}}}}));
        t.apply(&json!({"type":"message_end","message":{"role":"custom","customType":"gentle-todo-state","content":"hidden","display":false}}));
        assert_eq!(t.items.len(), 1);
        assert!(matches!(&t.items[0], Item::Custom { kind, details, .. }
            if kind == "gentle-agents.result" && details["gentleAgents"]["agent"] == "explorer"));
    }

    #[test]
    fn a_notice_message_is_a_system_row_and_never_a_message() {
        let mut t = Transcript::default();
        t.apply(&json!({"type":"message_end","message":{"role":"notice","content":"Background command \"npm test\" completed (exit code 0)"}}));
        // A blank one is no row at all.
        t.apply(&json!({"type":"message_end","message":{"role":"notice","content":"  "}}));
        assert_eq!(t.items.len(), 1);
        assert!(
            matches!(&t.items[0], Item::Notice { level: NoticeLevel::Info, text }
            if text == "Background command \"npm test\" completed (exit code 0)")
        );
        // Its history reads back the same way.
        t.load_messages(&[json!({"role":"notice","content":"done"})]);
        assert!(matches!(&t.items[0], Item::Notice { text, .. } if text == "done"));
    }

    #[test]
    fn token_formatting() {
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(200_000), "200k");
        assert_eq!(format_tokens(1_500), "1.5k");
        assert_eq!(format_tokens(1_000_000), "1M");
    }

    #[test]
    fn dirty_from_tracks_the_first_changed_item() {
        let mut t = Transcript::default();
        assert_eq!(
            t.take_dirty(),
            Some(Dirty {
                from: 0,
                reset: true
            })
        );
        assert_eq!(t.take_dirty(), None);

        apply_all(
            &mut t,
            &[
                json!({"type":"message_start","message":{"role":"user","content":"hi"}}),
                json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{}}),
                json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
            ],
        );
        let first = Dirty {
            from: 0,
            reset: false,
        };
        assert_eq!(t.take_dirty(), Some(first));

        // Streaming only touches the streamed message.
        t.apply(&json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"x"}}));
        assert_eq!(t.take_dirty().map(|d| d.from), Some(2));

        // A late tool update lowers the mark to the tool; later items stay included.
        t.apply(&json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"y"}}));
        t.apply(&json!({"type":"tool_execution_update","toolCallId":"a","partialResult":{"content":[{"type":"text","text":"out"}]}}));
        assert_eq!(t.take_dirty().map(|d| d.from), Some(1));

        // Unknown events and updates for missing tools change nothing.
        t.apply(&json!({"type":"queue_update"}));
        t.apply(&json!({"type":"tool_execution_update","toolCallId":"zz","partialResult":{}}));
        assert_eq!(t.take_dirty(), None);

        t.notice(NoticeLevel::Info, "n".into());
        assert_eq!(t.take_dirty().map(|d| d.from), Some(3));

        t.load_messages(&[json!({"role":"user","content":"again"})]);
        assert_eq!(
            t.take_dirty(),
            Some(Dirty {
                from: 0,
                reset: true
            })
        );
    }

    #[test]
    fn running_counters_follow_tools_and_shells() {
        let mut t = Transcript::default();
        t.apply(
            &json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{}}),
        );
        t.apply(
            &json!({"type":"tool_execution_start","toolCallId":"b","toolName":"read","args":{}}),
        );
        assert_eq!(t.running_tools(), 2);
        t.apply(
            &json!({"type":"tool_execution_end","toolCallId":"a","toolName":"bash","result":{}}),
        );
        t.apply(
            &json!({"type":"tool_execution_end","toolCallId":"a","toolName":"bash","result":{}}),
        );
        assert_eq!(t.running_tools(), 1);

        let shell = t.start_shell("ls".into());
        assert!(t.shells_running());
        t.finish_shell(shell, Some(0), None);
        t.finish_shell(shell, Some(0), None);
        assert!(!t.shells_running());
    }

    #[test]
    fn interrupt_settles_stream_tools_and_shells() {
        let mut t = Transcript::default();
        apply_all(
            &mut t,
            &[
                json!({"type":"agent_start"}),
                json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{}}),
                json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
            ],
        );
        let shell = t.start_shell("ls".into());
        t.take_dirty();
        t.interrupt();
        assert!(!t.running);
        assert_eq!(t.streaming_item(), None);
        assert_eq!(t.running_tools(), 0);
        assert!(!t.shells_running());
        assert!(matches!(
            t.items[0],
            Item::Tool {
                status: ToolStatus::Failed,
                ..
            }
        ));
        assert!(matches!(t.items[shell], Item::Shell { running: false, .. }));
        assert_eq!(t.take_dirty().map(|d| d.from), Some(0));
    }

    #[test]
    fn settled_turn_fails_tools_left_running() {
        let mut t = Transcript::default();
        t.apply(
            &json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{}}),
        );
        t.apply(&json!({"type":"agent_settled","aborted":true}));
        assert_eq!(t.running_tools(), 0);
        assert!(matches!(
            t.items[0],
            Item::Tool {
                status: ToolStatus::Failed,
                ..
            }
        ));
    }

    #[test]
    fn shell_output_keeps_a_bounded_tail_on_a_char_boundary() {
        let mut t = Transcript::default();
        let shell = t.start_shell("yes".into());
        let chunk = "é".repeat(1000) + "x";
        for _ in 0..1000 {
            t.shell_output(shell, &chunk);
        }
        t.shell_output(shell, "end");
        let Item::Shell { output, .. } = &t.items[shell] else {
            panic!()
        };
        assert!(output.len() <= 2 * SHELL_OUTPUT_CAP + SHELL_TRIMMED.len());
        assert!(output.starts_with(SHELL_TRIMMED));
        assert!(output.ends_with("xend"));
    }

    #[test]
    fn unchanged_partial_update_is_not_dirty() {
        let mut t = Transcript::default();
        let update = json!({"type":"tool_execution_update","toolCallId":"a","partialResult":{"content":[{"type":"text","text":"out"}]}});
        t.apply(
            &json!({"type":"tool_execution_start","toolCallId":"a","toolName":"bash","args":{}}),
        );
        t.apply(&update);
        t.take_dirty();
        t.apply(&update);
        assert_eq!(t.take_dirty(), None);
    }

    #[test]
    fn history_turns_keep_the_prompt_time_and_the_turn_duration() {
        let mut t = Transcript::default();
        t.load_messages(&[
            json!({"role": "user", "content": "hi", "timestamp": 1_000}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "a"}], "timestamp": 3_000}),
            json!({"role": "toolResult", "toolCallId": "x", "content": [], "timestamp": 4_000,
                   "turnDurationMs": 6_000, "turnEndAt": 7_000}),
            json!({"role": "user", "content": "again", "timestamp": 10_000}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "b"}], "timestamp": 12_000}),
        ]);
        assert_eq!(t.user_at.get(&0), Some(&1_000));
        assert_eq!(t.user_at.get(&2), Some(&10_000));
        assert_eq!(
            t.turn_ends.get(&1),
            Some(&TurnEnd {
                at_ms: 7_000,
                took_ms: Some(6_000)
            })
        );
        // The last turn never said it ended: no footer yet.
        assert_eq!(t.turn_ends.len(), 1);
    }

    #[test]
    fn a_kept_message_is_replaced_by_its_late_record_and_takes_a_late_duration() {
        let mut t = Transcript::default();
        t.apply(&json!({"type": "agent_start"}));
        t.apply(&json!({"type": "message_start", "message": {"role": "assistant", "content": [], "live": true}}));
        t.apply(&json!({"type": "message_end", "message": {"role": "assistant", "kept": true, "content": [{"type": "text", "text": "NUM-1 NUM-"}]}}));
        t.apply(&json!({"type": "agent_settled"}));
        t.apply(&json!({"type": "message_start", "message": {"role": "user", "content": "otra"}}));
        // The record lands: the same item, whole; no third item.
        t.apply(&json!({"type": "message_start", "message": {"role": "assistant", "content": [], "replacesKept": true}}));
        t.apply(&json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "NUM-1 NUM-2"}]}}));
        assert_eq!(t.items.len(), 2);
        assert!(
            matches!(&t.items[0], Item::Assistant { blocks, streaming: false, .. } if blocks == &vec![Block::Text("NUM-1 NUM-2".into())])
        );
        // Its duration, late, goes to the turn's footer.
        t.apply(&json!({"type": "turn_duration", "durationMs": 4321}));
        assert_eq!(t.turn_ends.get(&0).map(|end| end.took_ms), Some(Some(4321)));
        // A later answer is an item of its own.
        t.apply(&json!({"type": "message_start", "message": {"role": "assistant", "content": [], "replacesKept": true}}));
        assert_eq!(t.items.len(), 3);
    }

    #[test]
    fn a_live_turn_ends_under_its_answer_with_the_settled_duration() {
        let mut t = Transcript::default();
        t.apply(&json!({"type": "agent_start"}));
        let user = json!({"role": "user", "content": "hi"});
        t.apply(&json!({"type": "message_start", "message": user}));
        t.apply(&json!({"type": "message_end", "message": user}));
        let answer = json!({"role": "assistant", "content": [{"type": "text", "text": "a"}]});
        t.apply(&json!({"type": "message_start", "message": answer}));
        t.apply(&json!({"type": "message_end", "message": answer}));
        assert!(t.user_at.contains_key(&0));
        assert!(t.turn_ends.is_empty());
        t.apply(&json!({"type": "agent_settled", "durationMs": 6_000}));
        assert_eq!(
            t.turn_ends.get(&1).map(|end| end.took_ms),
            Some(Some(6_000))
        );
    }
}
