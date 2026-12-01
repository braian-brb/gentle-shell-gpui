//! zanagsu: a zterm pane's Claude Code session as a native chat (ZANAGSU.md,
//! patch 14).
//!
//! `zterm ls` says where a claude pane's transcript is; this pane reads that
//! `.jsonl` as Claude Code appends to it ([`gentle_core::claude_transcript`])
//! and draws it with the desktop chat's pieces: the user bubble, the
//! assistant's Markdown and one card per tool. The header shows the agent's
//! state (what `zterm events` reports) and the way back to the terminal
//! attached to the same pane; the composer writes into the pane with
//! `zterm send PANE TEXT --submit`, so both sides are the same session.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

use gentle_core::claude_transcript::Tailer;
use gentle_core::transcript::{Block, Item, ToolStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::zterm_link;
use crate::shared::ui;

/// What the chat asks the workspace for.
#[derive(Clone, PartialEq)]
pub enum ZtermChatEvent {
    /// Show the terminal attached to the same pane instead.
    ShowTerminal,
}

/// The pane's agent in its state's colour, like zterm's rail.
fn state_color(state: Option<&str>) -> Hsla {
    match state {
        Some("working") => ui::accent(),
        Some("ask") => ui::warning(),
        Some("done") => ui::success(),
        _ => ui::muted(),
    }
}

fn tool_icon(name: &str) -> IconName {
    match name {
        "Bash" | "BashOutput" | "KillShell" => IconName::CodeXml,
        "Read" => IconName::FileText,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => IconName::FilePen,
        "Grep" | "Glob" | "Search" => IconName::Search,
        "LS" => IconName::Folder,
        "TodoWrite" => IconName::ListTodo,
        "Task" => IconName::Users,
        "WebFetch" | "WebSearch" => IconName::Globe,
        _ => IconName::Wrench,
    }
}

/// The one line a tool's arguments take: its command, its path, its query.
fn tool_summary(args: &serde_json::Value) -> String {
    for key in ["command", "file_path", "path", "pattern", "query", "url"] {
        if let Some(text) = args[key].as_str().filter(|text| !text.is_empty()) {
            return text.lines().next().unwrap_or_default().to_string();
        }
    }
    String::new()
}

/// A tool's arguments as the card shows them under its summary.
fn tool_input(args: &serde_json::Value) -> String {
    match args {
        serde_json::Value::Object(map) if !map.is_empty() => {
            serde_json::to_string_pretty(args).unwrap_or_default()
        }
        _ => String::new(),
    }
}

pub struct ZtermChatView {
    pane: u64,
    session: String,
    path: PathBuf,
    title: String,
    agent: Option<String>,
    state: Option<String>,
    tailer: Tailer,
    items: Vec<Item>,
    composer: Entity<InputState>,
    focus: FocusHandle,
    _tail: Task<()>,
    _composer: Subscription,
}

impl EventEmitter<ZtermChatEvent> for ZtermChatView {}

impl Focusable for ZtermChatView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ZtermChatView {
    pub fn new(
        pane: u64,
        session: &str,
        path: PathBuf,
        title: String,
        agent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer =
            cx.new(|cx| InputState::new(window, cx).placeholder("Send to this Claude Code pane…"));
        let _composer = cx.subscribe_in(
            &composer,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } = event
                {
                    this.send(window, cx);
                }
            },
        );
        let mut this = Self {
            pane,
            session: session.to_string(),
            path,
            title,
            agent,
            state: None,
            tailer: Tailer::default(),
            items: Vec::new(),
            composer,
            focus: cx.focus_handle(),
            _tail: Task::ready(()),
            _composer,
        };
        this.poll();
        this._tail = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.poll() {
                        cx.notify();
                    }
                }) else {
                    break;
                };
            }
        });
        this
    }

    /// The pane's tab label: the agent's mark, its title and its state.
    pub fn title(&self) -> SharedString {
        match self.state.as_deref() {
            Some(state) => format!("{} · {state}", self.title).into(),
            None => self.title.clone().into(),
        }
    }

    /// This pane's number in zterm.
    pub fn pane(&self) -> u64 {
        self.pane
    }

    /// The agent's state, from `zterm events`.
    pub fn set_state(&mut self, state: Option<String>, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }

    /// Read what was appended to the transcript since the last read.
    fn poll(&mut self) -> bool {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return false;
        };
        // A shorter file is another transcript: read it whole.
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.tailer.offset {
            self.tailer.reset();
        }
        if file.seek(SeekFrom::Start(self.tailer.offset)).is_err() {
            return false;
        }
        let mut chunk = String::new();
        if file.read_to_string(&mut chunk).is_err() {
            return false;
        }
        if chunk.is_empty() {
            return false;
        }
        self.tailer.feed(&chunk);
        self.items = self.tailer.transcript().items;
        true
    }

    /// Write the composer's text into the pane, Enter included.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        zterm_link::send(&self.session, self.pane, &text);
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    /// The strip over the conversation: the agent, its state and the way to
    /// the terminal.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let (glyph, name) = match self.agent.as_deref() {
            Some(agent) => (
                zterm_link::agent_glyph(agent).to_string(),
                agent.to_string(),
            ),
            None => (String::new(), String::new()),
        };
        h_flex()
            .id("zterm-chat-header")
            .flex_none()
            .w_full()
            .px_4()
            .py_2()
            .gap_2()
            .items_center()
            .children((!glyph.is_empty()).then(|| {
                div()
                    .text_color(state_color(self.state.as_deref()))
                    .child(glyph)
            }))
            .child(div().flex_none().text_sm().text_color(ui::fg()).child(name))
            .child(
                div()
                    .flex_1()
                    .text_size(ui::code_rems(11.))
                    .text_color(state_color(self.state.as_deref()))
                    .child(self.state.clone().unwrap_or_else(|| "idle".to_string())),
            )
            .child(
                Button::new("zterm-chat-terminal")
                    .small()
                    .outline()
                    .icon(IconName::SquareTerminal)
                    .label("Terminal")
                    .tooltip("Show the terminal attached to this pane")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(ZtermChatEvent::ShowTerminal);
                    })),
            )
            .into_any_element()
    }

    /// One item of the conversation, drawn as the desktop chat draws it.
    fn item_view(&self, ix: usize, item: &Item) -> AnyElement {
        match item {
            Item::User { text, images } => v_flex()
                .w_full()
                .min_w_0()
                .items_end()
                .child(
                    v_flex()
                        .min_w_0()
                        .max_w(rems(560. / 16.))
                        .gap_1()
                        .px_4()
                        .py_2p5()
                        .rounded_2xl()
                        .bg(ui::raised())
                        .text_size(rems(14. / 16.))
                        .text_color(ui::fg())
                        .child(
                            TextView::markdown(("zterm-user", ix), text.clone())
                                .selectable(true)
                                .style(ui::prose_style()),
                        )
                        .children((!images.is_empty()).then(|| {
                            div()
                                .text_size(ui::code_rems(11.))
                                .text_color(ui::muted())
                                .child(format!("{} image(s)", images.len()))
                        })),
                )
                .into_any_element(),
            Item::Assistant { blocks, .. } => {
                let prose: Vec<(usize, String)> = blocks
                    .iter()
                    .enumerate()
                    .filter_map(|(n, block)| match block {
                        Block::Text(text) if !text.trim().is_empty() => Some((n, text.clone())),
                        _ => None,
                    })
                    .collect();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .text_size(rems(14. / 16.))
                    .text_color(ui::fg())
                    .children(prose.into_iter().map(|(n, text)| {
                        TextView::markdown(("zterm-assistant", ix * 64 + n), text)
                            .selectable(true)
                            .style(ui::prose_style())
                    }))
                    .into_any_element()
            }
            Item::Tool {
                name,
                args,
                status,
                output,
                ..
            } => {
                let tint = match status {
                    ToolStatus::Failed => ui::danger(),
                    _ => ui::muted(),
                };
                let summary = tool_summary(args);
                let input = tool_input(args);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(ui::well())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(Icon::new(tool_icon(name)).xsmall().text_color(tint))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(ui::code_rems(12.))
                                    .text_color(ui::fg())
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(ui::code_rems(11.))
                                    .text_color(ui::muted())
                                    .child(summary),
                            ),
                    )
                    .when(!input.trim().is_empty(), |card| {
                        card.child(
                            div()
                                .max_h(rems(160. / 16.))
                                .overflow_hidden()
                                .font_family(ui::mono())
                                .text_size(ui::code_rems(11.))
                                .text_color(ui::muted())
                                .child(input),
                        )
                    })
                    .when(!output.trim().is_empty(), |card| {
                        card.child(
                            div()
                                .max_h(rems(240. / 16.))
                                .overflow_hidden()
                                .font_family(ui::mono())
                                .text_size(ui::code_rems(11.))
                                .text_color(tint)
                                .child(output.clone()),
                        )
                    })
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn conversation(&self) -> AnyElement {
        let mut list = v_flex()
            .id("zterm-chat-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px_4()
            .py_3()
            .gap_3();
        if self.items.is_empty() {
            list = list.child(
                div()
                    .text_size(ui::code_rems(12.))
                    .text_color(ui::muted())
                    .child("Waiting for this pane's first message…"),
            );
        }
        for (ix, item) in self.items.iter().enumerate() {
            list = list.child(self.item_view(ix, item));
        }
        list.into_any_element()
    }

    fn composer_row(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("zterm-chat-composer")
            .flex_none()
            .w_full()
            .gap_2()
            .items_end()
            .px_4()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.composer).appearance(false)),
            )
            .child(
                Button::new("zterm-chat-send")
                    .small()
                    .primary()
                    .icon(IconName::ArrowUp)
                    .label("Send")
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
            .into_any_element()
    }
}

impl Render for ZtermChatView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::shared::diagnostics::render("ZtermChatView");
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .child(self.header(cx))
            .child(self.conversation())
            .child(self.composer_row(cx))
    }
}
