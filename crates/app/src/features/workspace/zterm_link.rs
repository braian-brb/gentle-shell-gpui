//! zanagsu: zterm's spaces and tabs as the sidebar (ZANAGSU.md, patch 14).
//!
//! A profile with `zterm_session` gets zterm's own rail instead of the
//! desktop's workspaces: one item per space (its number, the glyph and colour
//! of its agent's state), and under it its tabs and panes. Choosing a space,
//! a tab or a pane shows that pane here through `open_zterm_pane` — today a
//! desktop terminal running `zterm pane-attach PANE`, the one already showing
//! it when there is one. `+` opens a space or a tab in zterm and `×` closes a
//! pane there, so both sides stay the same session. Without `zterm_session`
//! (the `raw` profile) nothing of this is drawn.

use super::*;
use crate::features::app_profile;
use crate::features::zterm_chat::{ZtermChatEvent, ZtermChatView};
use crate::features::zterm_link::{self, Row};

/// A pane's agent in its state's colour, like zterm's rail.
fn state_color(state: Option<&str>) -> Hsla {
    match state {
        Some("working") => ui::accent(),
        Some("ask") => ui::warning(),
        Some("done") => ui::success(),
        _ => ui::muted(),
    }
}

/// A row's mark: its agent's glyph in its state's colour.
fn mark(row: Option<&Row>) -> (Option<char>, Hsla) {
    let agent = row
        .and_then(|r| r.agent.as_deref())
        .map(zterm_link::agent_glyph);
    (agent, state_color(row.and_then(|r| r.state.as_deref())))
}

// The compact rail's tiles, the same size as the workspace ones.
const TILE: f32 = 28.;
const TILE_ROW: f32 = 24.;
const SPACE_GAP: f32 = 6.;
/// The id of a compact tile's hover group, for its `×`.
const TILE_GROUP: &str = "zterm-tile";

impl Workspace {
    /// Watch the profile's zterm session, if it names one.
    pub(super) fn zterm_start(&mut self, cx: &mut Context<Self>) {
        let session = app_profile::active().zterm_session;
        let Some(session) = session else { return };
        self.zterm_link.start(&session);
        self.zterm_link.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.zterm_link.poll_once() {
                        this.zterm_sync_chat_states(cx);
                        cx.notify();
                    }
                }) else {
                    break;
                };
            }
        }));
    }

    /// Whether the sidebar shows zterm's spaces instead of the desktop's.
    pub(in crate::features) fn zterm_mirror(&self) -> bool {
        self.zterm_link.session().is_some()
    }

    /// The one line to show when zterm's session is not there.
    fn zterm_error(&self) -> Option<AnyElement> {
        let error = self.zterm_link.error()?;
        Some(
            div()
                .px_2()
                .py(rems(2. / 16.))
                .text_size(ui::code_rems(11.))
                .text_color(ui::muted())
                .child(error.to_string())
                .into_any_element(),
        )
    }

    // ---- the expanded sidebar -------------------------------------------

    /// The whole navigator as zterm's: spaces, their tabs and their panes.
    pub(in crate::features) fn render_zterm_accordion(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex()
            .id("zterm-accordion")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .gap_px();
        if let Some(error) = self.zterm_error() {
            return v_flex().size_full().pt_2().child(error).into_any_element();
        }
        for (space, space_name, tabs) in self.zterm_link.groups() {
            let open = self.zterm_link.space_open(space);
            list = list.child(self.zterm_space_row(space, &space_name, open, cx));
            if !open {
                continue;
            }
            // The indent guide: a tree's, under the space's chevron.
            let mut guide = v_flex()
                .flex_none()
                .ml(rems(10. / 16.))
                .pl(rems(4. / 16.))
                .border_l_1()
                .border_color(ui::border().opacity(0.6))
                .gap_px();
            for (tab, rows) in &tabs {
                guide = guide.child(self.zterm_tab_row(space, *tab, rows, cx));
                for row in rows {
                    guide = guide.child(self.zterm_row(row, cx));
                }
            }
            list = list.child(guide);
        }
        v_flex()
            .size_full()
            .pt_2()
            .child(list)
            .child(self.zterm_new_space_row(cx))
            .into_any_element()
    }

    /// A space: its number, its name, its agent's mark; a click folds it.
    fn zterm_space_row(
        &self,
        space: u64,
        name: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, color) = mark(self.zterm_link.space_row(space));
        let tip: SharedString = format!("{space} {name}").into();
        h_flex()
            .id(("zterm-space", space))
            .relative()
            .flex_none()
            .w_full()
            .h(rems(26. / 16.))
            .pl(rems(2. / 16.))
            .pr_2()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(open, |d| d.bg(ui::raised()))
            .hover(|d| d.bg(ui::surface_hover()))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(
                h_flex()
                    .id(("zterm-space-chevron", space))
                    .flex_none()
                    .h_full()
                    .px_1()
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall()
                        .text_color(ui::faint()),
                    ),
            )
            .child(
                h_flex()
                    .id(("zterm-space-select", space))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .font_family(ui::mono())
                            .text_size(ui::code_rems(11.))
                            .text_color(if open { ui::fg() } else { ui::muted() })
                            .child(space.to_string()),
                    )
                    .children(glyph.map(|glyph| {
                        div()
                            .flex_none()
                            .text_size(ui::code_rems(12.))
                            .text_color(color)
                            .child(glyph.to_string())
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(ui::code_rems(11.))
                            .text_color(ui::fg())
                            .child(name.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.zterm_link.toggle_space(space);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id(("zterm-space-plus", space))
                    .flex_none()
                    .px(rems(2. / 16.))
                    .text_color(ui::muted())
                    .hover(|d| d.text_color(ui::fg()))
                    .child("+")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.zterm_new_tab(space);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// A tab of a space: its number and its agent's mark.
    fn zterm_tab_row(
        &self,
        space: u64,
        tab: u64,
        rows: &[&Row],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.zterm_link.tab_row(space, tab).cloned();
        let (glyph, color) = mark(row.as_ref());
        let name = row
            .as_ref()
            .map(|r| r.name().to_string())
            .unwrap_or_default();
        let tip: SharedString = format!("{space} · tab {tab} · {name}").into();
        h_flex()
            .id(SharedString::from(format!("zterm-tab-{space}-{tab}")))
            .flex_none()
            .w_full()
            .cursor_pointer()
            .py(rems(1. / 16.))
            .gap(rems(4. / 16.))
            .items_center()
            .rounded_sm()
            .hover(|d| d.bg(ui::surface_hover()))
            .font_family(ui::mono())
            .text_size(ui::code_rems(10.))
            .text_color(ui::muted())
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(div().flex_none().child(format!("tab {tab}")))
            .children(
                glyph.map(|glyph| div().flex_none().text_color(color).child(glyph.to_string())),
            )
            .children((rows.len() > 1).then(|| {
                div()
                    .flex_none()
                    .text_color(ui::faint())
                    .child(format!("{} panes", rows.len()))
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(row) = row.as_ref() {
                    this.open_zterm_pane(row, window, cx);
                }
            }))
            .into_any_element()
    }

    /// One pane: its agent's dot, its name, its branch; a click opens it.
    fn zterm_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let pane = row.pane;
        let name = row.name().to_string();
        let branch = row.branch.clone();
        let agent = row.agent.clone().unwrap_or_default();
        let attached = self.zterm_link.panes.contains_key(&pane);
        let state = row.state.clone();
        let r = row.clone();
        let mut line = h_flex()
            .id(("zterm-pane", pane))
            .w_full()
            .pl(rems(18. / 16.))
            .pr_1()
            .py(rems(1. / 16.))
            .gap(rems(6. / 16.))
            .items_center()
            .rounded_sm()
            .cursor_pointer()
            .text_size(ui::code_rems(11.))
            .hover(|d| d.bg(ui::surface_hover()))
            .when(attached, |d| d.text_color(ui::fg()))
            .child(
                div()
                    .flex_none()
                    .size(rems(5. / 16.))
                    .rounded_full()
                    .bg(state_color(state.as_deref())),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .when(attached, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(name),
            );
        if !agent.is_empty() {
            line = line.child(
                div()
                    .flex_none()
                    .text_color(state_color(state.as_deref()))
                    .child(agent),
            );
        }
        if !branch.is_empty() {
            line = line.child(
                div()
                    .flex_none()
                    .max_w(rems(110. / 16.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_color(ui::muted())
                    .child(branch),
            );
        }
        line.child(
            div()
                .id(("zterm-pane-close", pane))
                .flex_none()
                .px(rems(2. / 16.))
                .text_color(ui::muted())
                .hover(|d| d.text_color(ui::danger()))
                .child("×")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.zterm_close(pane, window, cx);
                })),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_zterm_pane(&r, window, cx);
        }))
        .into_any_element()
    }

    /// The section's `+`: a new space in zterm, in this workspace's folder.
    fn zterm_new_space_row(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("zterm-new-space")
            .flex_none()
            .w_full()
            .px_2()
            .py(rems(3. / 16.))
            .gap_1p5()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .text_size(ui::code_rems(11.))
            .text_color(ui::muted())
            .hover(|d| d.bg(ui::surface_hover()).text_color(ui::fg()))
            .child(Icon::new(IconName::Plus).xsmall())
            .child("New space in zterm")
            .on_click(cx.listener(|this, _, _, cx| {
                this.zterm_new_space();
                cx.notify();
            }))
            .into_any_element()
    }

    // ---- the compact rail ------------------------------------------------

    /// The folded sidebar as zterm's rail: a tile per space, its tabs and
    /// panes under it.
    pub(in crate::features) fn render_compact_zterm(
        &self,
        can_expand: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = v_flex()
            .id("compact-zterm")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .w_full()
            .items_center()
            .px(rems(2. / 16.))
            .gap_1();
        if let Some(error) = self.zterm_error() {
            return v_flex()
                .size_full()
                .items_center()
                .gap_1()
                .py_2()
                .children(can_expand.then(|| self.sidebar_compact_button(true, cx)))
                .child(error)
                .into_any_element();
        }
        for (space, space_name, tabs) in self.zterm_link.groups() {
            list = list.child(self.zterm_space_tile(space, &space_name, &tabs, cx));
            if !self.zterm_link.space_open(space) {
                continue;
            }
            for (tab, rows) in &tabs {
                if rows.len() > 1 {
                    for (i, row) in rows.iter().enumerate() {
                        list = list.child(self.zterm_pane_tile(i as u64 + 1, row, cx));
                    }
                    continue;
                }
                if let Some(row) = rows.first() {
                    list = list.child(self.zterm_pane_tile(*tab, row, cx));
                }
            }
            list = list.child(self.zterm_plus_tile(space, cx));
        }
        v_flex()
            .size_full()
            .items_center()
            .gap_1()
            .py_2()
            .when(can_expand, |d| {
                d.child(self.sidebar_compact_button(true, cx))
            })
            .child(list)
            .child(self.zterm_new_space_tile(cx))
            .into_any_element()
    }

    /// A space's tile: its number, the mark of its agent; a click opens the
    /// space's pane and folds it open.
    fn zterm_space_tile(
        &self,
        space: u64,
        name: &str,
        tabs: &[(u64, Vec<&Row>)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.zterm_link.space_row(space).cloned();
        let (glyph, color) = mark(row.as_ref());
        let open = self.zterm_link.space_open(space);
        let panes: usize = tabs.iter().map(|(_, rows)| rows.len()).sum();
        let asks = tabs
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .any(|r| r.state.as_deref() == Some("ask"));
        let tip: SharedString = match panes {
            1 => format!("{space} {name} · 1 pane").into(),
            n => format!("{space} {name} · {n} panes").into(),
        };
        h_flex()
            .id(("zterm-compact-space", space))
            .relative()
            .mt(rems(SPACE_GAP / 16.))
            .flex_none()
            .w(rems(TILE / 16.))
            .h(rems(TILE / 16.))
            .justify_center()
            .items_center()
            .gap_px()
            .rounded_md()
            .bg(if open {
                ui::raised()
            } else {
                ui::surface_hover().opacity(0.5)
            })
            .hover(|d| d.bg(ui::surface_hover()))
            .cursor_pointer()
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .child(
                div()
                    .font_family(ui::mono())
                    .text_xs()
                    .text_color(if open { ui::fg() } else { ui::muted() })
                    .child(space.to_string()),
            )
            .children(glyph.map(|glyph| {
                div()
                    .text_size(rems(11. / 16.))
                    .text_color(color)
                    .child(glyph.to_string())
            }))
            .when(asks, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(rems(2. / 16.))
                        .right(rems(3. / 16.))
                        .size(rems(4. / 16.))
                        .rounded_full()
                        .bg(ui::warning()),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.zterm_link.toggle_space(space);
                if this.zterm_link.space_open(space)
                    && let Some(row) = this.zterm_link.space_row(space).cloned()
                {
                    this.open_zterm_pane(&row, window, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// A tab's tile (or one of its panes'): the agent's mark, its number, and
    /// a `×` on hover that closes it in zterm.
    fn zterm_pane_tile(&self, number: u64, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let pane = row.pane;
        let (glyph, color) = mark(Some(row));
        let attached = self.zterm_link.panes.contains_key(&pane);
        let name = row.name().to_string();
        let tip: SharedString = format!("{name} · pane {pane}").into();
        let r = row.clone();
        h_flex()
            .id(("zterm-compact-pane", pane))
            .group(TILE_GROUP)
            .relative()
            .mt_px()
            .flex_none()
            .w(rems(TILE / 16.))
            .h(rems(TILE_ROW / 16.))
            .justify_center()
            .items_center()
            .gap_px()
            .rounded_md()
            .when(attached, |d| d.bg(ui::raised()))
            .hover(|d| d.bg(ui::surface_hover()))
            .cursor_pointer()
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .children(glyph.map(|glyph| {
                div()
                    .text_size(rems(11. / 16.))
                    .text_color(color)
                    .child(glyph.to_string())
            }))
            .child(
                div()
                    .font_family(ui::mono())
                    .text_xs()
                    .text_color(color)
                    .child(number.to_string()),
            )
            .child(
                div()
                    .id(("zterm-compact-close", pane))
                    .absolute()
                    .top_0()
                    .right_0()
                    .px(rems(1. / 16.))
                    .text_size(rems(9. / 16.))
                    .text_color(ui::muted())
                    .opacity(0.)
                    .group_hover(TILE_GROUP, |d| d.opacity(1.))
                    .hover(|d| d.text_color(ui::danger()))
                    .child("×")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.zterm_close(pane, window, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_zterm_pane(&r, window, cx);
            }))
            .into_any_element()
    }

    /// A space's `+`: a new tab there in zterm.
    fn zterm_plus_tile(&self, space: u64, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id(("zterm-compact-tab-plus", space))
            .mt_px()
            .flex_none()
            .w(rems(TILE / 16.))
            .h(rems(TILE_ROW / 16.))
            .justify_center()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|d| d.bg(ui::surface_hover()))
            .when(!self.popups_open(), |d| {
                d.tooltip(|window, cx| Tooltip::new("New tab in zterm").build(window, cx))
            })
            .child(Icon::new(IconName::Plus).small().text_color(ui::muted()))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.zterm_new_tab(space);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The rail's foot: a new space in zterm.
    fn zterm_new_space_tile(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("zterm-compact-new-space")
            .flex_none()
            .w(rems(TILE / 16.))
            .h(rems(TILE_ROW / 16.))
            .justify_center()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|d| d.bg(ui::surface_hover()))
            .when(!self.popups_open(), |d| {
                d.tooltip(|window, cx| Tooltip::new("New space in zterm").build(window, cx))
            })
            .child(
                Icon::new(IconName::FolderPlus)
                    .small()
                    .text_color(ui::muted()),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.zterm_new_space();
                cx.notify();
            }))
            .into_any_element()
    }

    // ---- the hooks -------------------------------------------------------

    /// Show pane `row.pane` of zterm here. This is the one place the sidebar
    /// opens a pane: a Claude Code pane with a transcript opens as a native
    /// chat, every other pane as the terminal attached to it.
    fn open_zterm_pane(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = PathBuf::from(&row.cwd);
        let cwd = if cwd.is_dir() { cwd } else { self.root() };
        if row.chat_ready() {
            self.zterm_chat(row, cwd, window, cx);
            return;
        }
        self.zterm_attach(row.pane, cwd, window, cx);
    }

    /// Show pane `row.pane`'s Claude Code session as a native chat: the pane
    /// already showing it, or a new one reading the transcript it names.
    fn zterm_chat(&mut self, row: &Row, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let existing = self.panes.iter().find_map(|(id, pane)| {
            let chat = pane.item.view.clone().downcast::<ZtermChatView>().ok()?;
            (chat.read(cx).pane() == row.pane).then_some(*id)
        });
        if let Some(id) = existing
            && self.panes.contains_key(&id)
        {
            self.reveal_pane(id, window, cx);
            return;
        }
        let Some(path) = row.transcript.clone() else {
            return;
        };
        let session = self.zterm_link.session().unwrap_or("default").to_string();
        let view = cx.new(|cx| {
            ZtermChatView::new(
                row.pane,
                &session,
                PathBuf::from(path),
                row.name().to_string(),
                row.agent.clone(),
                window,
                cx,
            )
        });
        if let Some(state) = row.state.clone() {
            view.update(cx, |view, cx| view.set_state(Some(state), cx));
        }
        let focus = view.read(cx).focus_handle(cx);
        let title = {
            let view = view.clone();
            Rc::new(move |cx: &App| view.read(cx).title())
        };
        let item = PaneItem {
            kind: PaneKind::ZtermChat,
            view: view.clone().into(),
            focus,
            title,
            unsaved: None,
        };
        let id = self.file_pane(item, cwd.clone(), cx);
        // Not a file: its folder is the pane's cwd, and it is not restored
        // from a saved layout (it is opened again from the sidebar).
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.path = None;
            pane.cwd = cwd.clone();
        }
        let subscription = cx.subscribe_in(
            &view,
            window,
            move |this, view, event: &ZtermChatEvent, window, cx| {
                if *event != ZtermChatEvent::ShowTerminal {
                    return;
                }
                let pane = view.read(cx).pane();
                this.zterm_attach(pane, cwd.clone(), window, cx);
            },
        );
        if let Some(pane) = self.panes.get_mut(&id) {
            pane._subscriptions.push(subscription);
        }
        self.zterm_link.panes.insert(row.pane, id);
        self.push_pane_tab(id, window, cx);
    }

    /// zanagsu: ⌘⇧U -- the other side of a zterm pane: from its chat to the
    /// terminal attached to it, from that terminal back to the chat.
    pub(super) fn on_toggle_zterm_chat(
        &mut self,
        _: &ToggleZtermChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.focused_pane() else {
            return;
        };
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let cwd = pane.cwd.clone();
        if let Ok(chat) = pane.item.view.clone().downcast::<ZtermChatView>() {
            let number = chat.read(cx).pane();
            self.zterm_attach(number, cwd, window, cx);
            return;
        }
        if pane.item.kind != PaneKind::Terminal {
            return;
        }
        // The zterm pane this terminal shows, if it shows one.
        let Some(number) = self
            .zterm_link
            .panes
            .iter()
            .find(|(_, desktop)| **desktop == id)
            .map(|(number, _)| *number)
        else {
            return;
        };
        let Some(row) = self
            .zterm_link
            .rows()
            .iter()
            .find(|row| row.pane == number)
            .cloned()
        else {
            return;
        };
        if row.chat_ready() {
            self.zterm_chat(&row, cwd, window, cx);
        }
    }

    /// The state a zterm pane's chat shows in its header, from `zterm
    /// events`: pushed to every chat pane when the link reads news.
    fn zterm_sync_chat_states(&mut self, cx: &mut Context<Self>) {
        for pane in self.panes.values_mut() {
            let Ok(chat) = pane.item.view.clone().downcast::<ZtermChatView>() else {
                continue;
            };
            let number = chat.read(cx).pane();
            let state = self
                .zterm_link
                .rows()
                .iter()
                .find(|row| row.pane == number)
                .and_then(|row| row.state.clone());
            chat.update(cx, |chat, cx| chat.set_state(state, cx));
        }
    }

    /// Show pane `pane` of zterm here: the desktop pane already showing it,
    /// or a new terminal running `zterm pane-attach`.
    fn zterm_attach(
        &mut self,
        pane: u64,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.zterm_link.panes.get(&pane).copied()
            && self.panes.contains_key(&id)
        {
            self.reveal_pane(id, window, cx);
            return;
        }
        let session = self.zterm_link.session().unwrap_or("default").to_string();
        zterm_link::set_next_program(zterm_link::attach_argv(&session, pane));
        self.open_tab(PaneKind::Terminal, cwd, None, None, window, cx);
        if let Some(id) = self.tab().and_then(|tab| tab.focused()) {
            self.zterm_link.panes.insert(pane, id);
        }
        cx.notify();
    }

    /// `zterm tab new --space N`, in this workspace's folder.
    fn zterm_new_tab(&mut self, space: u64) {
        let session = self.zterm_link.session().unwrap_or("default");
        let cwd = self.root().display().to_string();
        let args = vec![
            "tab".to_string(),
            "new".to_string(),
            "--space".to_string(),
            space.to_string(),
            "--cwd".to_string(),
            cwd,
        ];
        zterm_link::command(session, &args);
        self.zterm_link.refresh_now();
    }

    /// `zterm space new`, in this workspace's folder.
    fn zterm_new_space(&mut self) {
        let session = self.zterm_link.session().unwrap_or("default");
        let cwd = self.root().display().to_string();
        let args = vec![
            "space".to_string(),
            "new".to_string(),
            "--cwd".to_string(),
            cwd,
        ];
        zterm_link::command(session, &args);
        self.zterm_link.refresh_now();
    }

    /// Close pane `pane` in zterm, and the desktop pane showing it.
    fn zterm_close(&mut self, pane: u64, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.zterm_link.session().unwrap_or("default");
        let args = vec!["close".to_string(), pane.to_string()];
        zterm_link::command(session, &args);
        if let Some(id) = self.zterm_link.panes.remove(&pane)
            && self.panes.contains_key(&id)
        {
            self.close_pane(id, window, cx);
        }
        self.zterm_link.refresh_now();
        cx.notify();
    }
}
