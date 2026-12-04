//! zanagsu: the pane host's spaces and tabs as the sidebar (ZANAGSU.md,
//! patch 14).
//!
//! A profile with a `pane_host` (zterm today) gets that host's own rail
//! instead of the desktop's workspaces: one item per space (its number, the
//! glyph and colour of its agent's state), and under it its tabs and panes.
//! Choosing a space, a tab or a pane shows that pane here through
//! `open_zterm_pane` — a desktop terminal running the host's attach command,
//! the one already showing it when there is one, or an agent tab that follows
//! a Claude Code pane's transcript. `+` opens a space or a tab in the host and
//! `×` closes a pane there, so both sides stay the same session. Without a
//! `pane_host` (the `raw` profile) nothing of this is drawn.

use super::menu::ZtermRename;
use super::*;
use crate::features::app_profile;
use crate::features::terminal::TerminalView;
use crate::features::zterm_link::{self, chat_ready, pane_name};
use pane_host::PaneInfo;

/// A pane's agent in its state's colour, like zterm's rail.
fn state_color(state: Option<&str>) -> Hsla {
    match state {
        Some("working") => ui::accent(),
        Some("ask") => ui::warning(),
        Some("done") => ui::success(),
        _ => ui::muted(),
    }
}

/// A pane working or waiting on you, the way a desktop agent tab shows it:
/// the spinner while it works, the amber dot while it asks.
fn state_slot(row: &PaneInfo, reduce_motion: bool) -> Option<Div> {
    let state = row.state.as_deref();
    sidebars::expanded_agent_status(
        state == Some("working"),
        state == Some("ask"),
        reduce_motion,
    )
}

/// Whether any of `rows` is working and any asks, over all its panes.
fn group_state<'a>(rows: impl Iterator<Item = &'a PaneInfo>) -> (bool, bool) {
    rows.fold((false, false), |(working, ask), row| {
        match row.state.as_deref() {
            Some("working") => (true, ask),
            Some("ask") => (working, true),
            _ => (working, ask),
        }
    })
}

/// A space's agents the way a desktop workspace shows them: the spinner
/// while any of its panes works, the amber dot when one asks and none is.
fn group_state_slot<'a>(
    rows: impl Iterator<Item = &'a PaneInfo>,
    reduce_motion: bool,
) -> Option<Div> {
    let (working, ask) = group_state(rows);
    sidebars::expanded_agent_status(working, ask && !working, reduce_motion)
}

/// A row's mark: its agent's glyph in its state's colour.
fn mark(row: Option<&PaneInfo>) -> (Option<char>, Hsla) {
    let agent = row
        .and_then(|r| r.agent.as_deref())
        .map(zterm_link::agent_glyph);
    (agent, state_color(row.and_then(|r| r.state.as_deref())))
}

/// zanagsu: a hot reload drops the workspace; the link parks what the
/// person did with the mirror for the next build (`Link::park`).
impl Drop for Workspace {
    fn drop(&mut self) {
        // #90: where each follow tab is, for the next build to put it back.
        let host_of: HashMap<PaneId, u64> = self
            .zterm_link
            .panes
            .iter()
            .map(|(host, pane)| (*pane, *host))
            .collect();
        let mut slots = HashMap::new();
        for (s, space) in self.spaces.iter().enumerate() {
            for (t, tab) in space.tabs.iter().enumerate() {
                for leaf in tab.leaves() {
                    if let Some(host) = host_of.get(&leaf)
                        && self.panes.get(&leaf).is_some_and(|pane| pane.follow)
                    {
                        slots.insert(*host, (s, t));
                    }
                }
            }
        }
        self.zterm_link.follow_slots = slots;
        // #90: and the one in front, for the next build to show it again.
        self.zterm_link.front = self.zterm_front();
        self.zterm_link.park();
    }
}

impl Workspace {
    /// Watch the profile's zterm session, if it names one.
    pub(super) fn zterm_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = app_profile::active().pane_host else {
            return;
        };
        self.zterm_link.start(&config);
        // zanagsu (#14): the link's threads ring when they reported
        // something, and the tick runs then; the timer is only the net for
        // what waits here (a focus to send, a tab to show), 50 ms while
        // something does and 1 s otherwise.
        let mut woken = self.zterm_link.woken();
        self.zterm_link.poll = Some(cx.spawn_in(window, async move |this, cx| {
            let mut wait = Duration::from_millis(50);
            loop {
                let timer = cx.background_executor().timer(wait);
                match woken.clone() {
                    Some(ring) => {
                        let rang = smol::future::or(async { ring.recv().await.is_ok() }, async {
                            timer.await;
                            true
                        })
                        .await;
                        if !rang {
                            woken = None;
                        }
                    }
                    None => timer.await,
                }
                let Ok(()) = this.update_in(cx, |this, window, cx| {
                    this.zterm_link.user_nav = false;
                    this.zterm_adopt_kept(window, cx);
                    this.zterm_save_if_moved(cx);
                    if this.zterm_link.poll_once() {
                        this.zterm_build_waiting(window, cx);
                        // zanagsu: what zterm refused (Alt+C, Alt+A) is said,
                        // not dropped.
                        for said in this.zterm_link.take_failures() {
                            window.push_notification(Notification::warning(said), cx);
                        }
                        this.zterm_open_awaited(window, cx);
                        this.zterm_gone(window, cx);
                        this.zterm_unfollowed(window, cx);
                        this.zterm_autoopen(window, cx);
                        this.zterm_promote(window, cx);
                        cx.notify();
                    }
                    this.zterm_host_focus(window, cx);
                    this.zterm_commands(window, cx);
                    this.zterm_send_shown();
                    this.zterm_dump();
                    wait = this.zterm_tick_wait();
                }) else {
                    break;
                };
            }
        }));
    }

    /// zanagsu (#14): how long the tick may sleep with no ring from the
    /// link: short while something here waits on time or on the screen.
    fn zterm_tick_wait(&self) -> Duration {
        let link = &self.zterm_link;
        let waiting = link.want_focus.is_some()
            || link.host_focus.is_some()
            || link.user_nav
            || !link.kept_terminals.is_empty()
            || !link.listed()
            || std::env::var_os("GSG_LINK_CMD").is_some();
        Duration::from_millis(if waiting { 50 } else { 1000 })
    }

    /// zanagsu: the terminals a hot reload left attached to the host's panes
    /// are the restored tabs holding their keep key: they are built (the
    /// parked terminal is taken back, nothing new runs) and are those panes'
    /// terminals again, so nothing attaches a second one.
    fn zterm_adopt_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // #77: a tab with a terminal attached to a host pane is built only
        // once the host listed (`ensure_tab_built`): until then nothing is
        // taken, or the terminals not found are lost. The tick of the first
        // list adopts them before `zterm_promote` and `zterm_autoopen` look
        // (`zterm_build_waiting`).
        if self.zterm_link.kept_terminals.is_empty() || !self.zterm_link.listed() {
            return;
        }
        let kept = std::mem::take(&mut self.zterm_link.kept_terminals);
        for (number, key) in kept {
            let unbuilt = self.spaces.iter().enumerate().find_map(|(s, space)| {
                space
                    .tabs
                    .iter()
                    .position(|tab| {
                        tab.state.unbuilt().is_some_and(|saved| {
                            saved
                                .layout
                                .leaves()
                                .iter()
                                .any(|pane| pane.keep.as_deref() == Some(key.as_str()))
                        })
                    })
                    .map(|t| (s, t))
            });
            if let Some((space, tab)) = unbuilt {
                self.ensure_tab_built(space, tab, window, cx);
            }
            let found = self.panes.iter().find_map(|(id, pane)| {
                let view = pane.item.view.clone().downcast::<TerminalView>().ok()?;
                (view.read(cx).keep_key() == Some(key.as_str())).then_some(*id)
            });
            if let Some(id) = found {
                self.zterm_link.terminals.insert(number, id);
                self.zterm_link.terminal_keys.insert(number, key);
            }
        }
    }

    /// zanagsu (#77): the shown tab waited for the host's first list (it
    /// holds a terminal attached to a host pane): now it is built, or
    /// dropped when the pane is not the one saved.
    fn zterm_build_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.zterm_link.listed() {
            return;
        }
        // The terminals a hot reload parked, now that they can be built.
        self.zterm_adopt_kept(window, cx);
        let Some(active) = self.space().map(|space| space.active) else {
            return;
        };
        if self.tab().is_some_and(|tab| !tab.is_built()) {
            self.activate(active, window, cx);
        }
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

    // ---- the top strip ---------------------------------------------------

    /// The tab of `space` the desktop is showing: the focused tab's pane,
    /// when it follows or is attached to one of the host's panes.
    /// zanagsu/e2e-sync.sh: with `GSG_LINK_DUMP=<file>`, what the rail and
    /// the strip draw (each pane's space, tab, name, agent and state, the
    /// chosen space and the pane on screen) is written there whenever it
    /// changes, so a headless test compares it with `zterm ls`.
    fn zterm_dump(&mut self) {
        let Some(path) = std::env::var_os("GSG_LINK_DUMP") else {
            return;
        };
        let focused = self.focused_pane();
        let shown = focused.and_then(|focused| {
            self.zterm_link
                .panes
                .iter()
                .chain(self.zterm_link.terminals.iter())
                .find(|(_, pane)| **pane == focused)
                .map(|(number, _)| *number)
        });
        let rows: Vec<serde_json::Value> = self
            .zterm_link
            .rows()
            .iter()
            .map(|row| {
                serde_json::json!({
                    "pane": row.id, "space": row.space, "space_name": row.space_name,
                    "tab": row.tab, "name": crate::features::zterm_link::pane_name(row),
                    "agent": row.agent, "state": row.state,
                    "transcript": row.transcript,
                    "follow": self.zterm_link.panes.contains_key(&row.id),
                })
            })
            .collect();
        let dump = serde_json::json!({
            "selected": self.zterm_link.current_space(),
            "shown": shown,
            "rows": rows,
        })
        .to_string();
        if self.zterm_link.last_dump.as_deref() == Some(dump.as_str()) {
            return;
        }
        let tmp = std::path::PathBuf::from(&path).with_extension("tmp");
        if std::fs::write(&tmp, &dump).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
        self.zterm_link.last_dump = Some(dump);
    }

    /// zanagsu: the pane on screen here, when it is one of the host's.
    fn zterm_shown(&self) -> Option<u64> {
        let focused = self.focused_pane()?;
        self.zterm_link
            .panes
            .iter()
            .chain(self.zterm_link.terminals.iter())
            .find(|(_, pane)| **pane == focused)
            .map(|(number, _)| *number)
    }

    /// zanagsu: the pane the person chose here (a key, a click on the rail
    /// or the strip) is on screen: zterm's window shows it too, without
    /// taking the keyboard. Never for what changes by itself (startup, a
    /// pane zterm closed, a focus that came from zterm).
    fn zterm_send_shown(&mut self) {
        let Some((pane, at)) = self.zterm_link.want_focus else {
            return;
        };
        if at.elapsed() > Duration::from_secs(3) {
            self.zterm_link.want_focus = None;
        } else if self.zterm_shown() == Some(pane) {
            self.zterm_link.want_focus = None;
            self.zterm_link.focus(pane);
        }
    }

    /// zanagsu: the host focused a pane by itself (its window, `zterm
    /// focus`): show it here too, unless it is on screen already.
    fn zterm_host_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((pane, at)) = self.zterm_link.host_focus else {
            return;
        };
        if self.zterm_shown() == Some(pane) {
            self.zterm_link.host_focus = None;
            return;
        }
        // A tab zterm just made is listed a moment after its focus: wait.
        let Some(row) = self
            .zterm_link
            .rows()
            .iter()
            .find(|r| r.id == pane)
            .cloned()
        else {
            if at.elapsed() > Duration::from_secs(3) {
                self.zterm_link.host_focus = None;
            }
            return;
        };
        // Following never makes a terminal of its own (a pile of attached
        // tabs, each one a size owner of the pane in zterm): a pane with no
        // chat and no tab here waits for its agent (a `claude` starting) and
        // then only marks its space on the rail.
        if !chat_ready(&row) && !self.zterm_link.shows(row.id) {
            if at.elapsed() < Duration::from_secs(3) {
                return;
            }
            self.zterm_link.host_focus = None;
            self.zterm_link.select_space(row.space);
            self.zterm_link.open.insert(row.space);
            cx.notify();
            return;
        }
        self.zterm_link.host_focus = None;
        self.zterm_link.user_nav = false;
        self.open_zterm_pane(&row, window, cx);
        cx.notify();
    }

    /// zanagsu: Alt+Shift+N / Alt+Shift+R: the rename field for the space
    /// the rail shows / the host's tab on screen, with its name.
    pub(super) fn zterm_start_rename(
        &mut self,
        tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.zterm_mirror() {
            return;
        }
        let Some(space) = self.zterm_link.current_space() else {
            return;
        };
        let target = if tab {
            let row = self
                .zterm_shown()
                .and_then(|pane| self.zterm_link.rows().iter().find(|r| r.id == pane))
                .or_else(|| self.zterm_link.space_row(space))
                .cloned();
            row.map(|row| (ZtermRename::Tab(row.id), zterm_tab_name(&row)))
        } else {
            self.zterm_link
                .space_row(space)
                .map(|row| (ZtermRename::Space(space), row.space_name.clone()))
        };
        if let Some((target, name)) = target {
            self.start_zterm_rename(target, name, window, cx);
        }
    }

    /// zanagsu: rename the space the rail shows in the host.
    pub(in crate::features) fn zterm_rename_space(&mut self, name: &str) -> bool {
        let Some(space) = self.zterm_link.current_space() else {
            return false;
        };
        self.zterm_link.rename_space(space, name);
        self.zterm_link.refresh_now();
        true
    }

    /// zanagsu: rename the host's tab shown here (its pane's label).
    pub(in crate::features) fn zterm_rename_tab(&mut self, name: &str) -> bool {
        let Some(pane) = self.zterm_shown() else {
            return false;
        };
        self.zterm_link.rename_tab(pane, name);
        self.zterm_link.refresh_now();
        true
    }

    /// zanagsu/e2e-sync.sh: with `GSG_LINK_CMD=<file>`, each line of that
    /// file is run as the rename UI would (`rename-space NAME` for the space
    /// the rail shows, `rename-tab NAME` for the tab on screen), then the
    /// file is removed. A test hook: a headless run has no mouse for the menu.
    fn zterm_commands(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = std::env::var_os("GSG_LINK_CMD") else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let _ = std::fs::remove_file(&path);
        for line in text.lines() {
            let (cmd, name) = line.split_once(' ').unwrap_or((line, ""));
            match cmd {
                "rename-space" => _ = self.zterm_rename_space(name),
                "rename-tab" => _ = self.zterm_rename_tab(name),
                _ => {}
            }
        }
        cx.notify();
    }

    fn zterm_shown_tab(&self, space: u64) -> Option<u64> {
        let focused = self.focused_pane()?;
        let number = self
            .zterm_link
            .panes
            .iter()
            .chain(self.zterm_link.terminals.iter())
            .find(|(_, pane)| **pane == focused)
            .map(|(number, _)| *number)?;
        self.zterm_link
            .rows()
            .iter()
            .find(|row| row.id == number && row.space == space)
            .map(|row| row.tab)
    }

    /// The top strip in mirror mode: the tabs of the space the rail chose, as
    /// zterm's own strip — one per tab with its agent's glyph in its state's
    /// colour and its name, the one on screen marked. A click shows that tab
    /// here (reusing the desktop tab already following it), `+` opens a tab in
    /// the space and a `×` on hover closes it, both in the host.
    pub(in crate::features) fn render_zterm_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut strip = h_flex().id("horizontal-tab-strip").gap(px(2.)).min_w_0();
        let Some(space) = self.zterm_link.current_space() else {
            return strip.into_any_element();
        };
        let active = self.zterm_shown_tab(space);
        // zanagsu: a rename of the host's space or tab draws its field here.
        if self
            .workspace_rename
            .as_ref()
            .is_some_and(|rename| rename.zterm.is_some())
        {
            strip = strip.child(
                div()
                    .w(rems(220. / 16.))
                    .flex_none()
                    .child(self.workspace_rename_input(cx)),
            );
        }
        for tab in self.zterm_link.space_tabs(space, active) {
            strip = strip.child(self.zterm_top_tab(space, tab, cx));
        }
        strip
            .children(self.zterm_tower_tab(cx))
            .child(
                div()
                    .id("zterm-new-tab")
                    .flex_none()
                    .ml(px(2.))
                    .size(rems(20. / 16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(rems(5. / 16.))
                    .cursor_pointer()
                    .text_color(ui::muted())
                    .hover(|d| d.bg(ui::surface_hover()).text_color(ui::fg()))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(!self.popups_open(), |d| {
                        d.tooltip(|window, cx| {
                            Tooltip::new(crate::shared::language::text(
                                cx,
                                "workspace.zterm.new_tab",
                            ))
                            .build(window, cx)
                        })
                    })
                    .child(Icon::new(IconName::Plus).xsmall())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.zterm_new_tab(space);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// Gentle Tower's tab in the strip, while it is open: it is the desktop's
    /// own (zterm has no such tab), so without this nothing showed where it
    /// was, how to come back to it or how to close it. A click shows it, the
    /// `×` on hover closes it.
    fn zterm_tower_tab(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self
            .panes
            .iter()
            .find(|(_, pane)| pane.item.kind == PaneKind::Tower)
            .map(|(id, _)| *id)?;
        let active = self.focused_pane() == Some(id);
        Some(
            h_flex()
                .id("zterm-tower-tab")
                .group("zterm-tower-tab")
                .flex_none()
                .h(rems(view::TITLE_ITEM / 16.))
                .pl(rems(10. / 16.))
                .pr(rems(4. / 16.))
                .gap(rems(7. / 16.))
                .items_center()
                .rounded(rems(8. / 16.))
                .border_1()
                .text_size(rems(12.5 / 16.))
                .cursor_pointer()
                .occlude()
                .when(active, |d| {
                    d.bg(ui::popover_bg().opacity(0.92))
                        .border_color(ui::border())
                        .shadow_sm()
                        .text_color(ui::fg())
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |d| {
                    d.border_color(gpui_kit::transparent_black())
                        .text_color(ui::muted())
                        .hover(|s| s.bg(ui::surface_hover().opacity(0.6)).text_color(ui::fg()))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Icon::new(IconName::Building2).xsmall())
                .child("Tower")
                .child(
                    div()
                        .id("zterm-tower-tab-close")
                        .flex_none()
                        .size(rems(1.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(rems(5. / 16.))
                        .text_color(ui::faint())
                        .invisible()
                        .group_hover("zterm-tower-tab", |s| s.visible())
                        .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                        .child(Icon::new(IconName::X).xsmall())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_pane(id, window, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.reveal_pane(id, window, cx);
                }))
                .into_any_element(),
        )
    }

    /// One tab of the top strip: its agent's glyph in its state's colour, its
    /// name and, on hover, the `×` that closes it in the host.
    fn zterm_top_tab(
        &self,
        space: u64,
        tab: zterm_link::SpaceTab<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let number = tab.tab;
        let active = tab.active;
        let r = tab.row.clone();
        let (glyph, color) = mark(Some(&r));
        let state = r.state.as_deref();
        // Like a native tab: the orbit round its edge while it works; an ask
        // keeps the amber dot.
        let orbit = (state == Some("working"))
            .then(|| ui::tab_work_orbit(rems(8. / 16.), cx.reduce_motion()));
        let slot = (state == Some("ask"))
            .then(|| state_slot(&r, cx.reduce_motion()))
            .flatten();
        let name: SharedString = pane_name(&r).to_string().into();
        let tip: SharedString = format!("tab {number} · {name}").into();
        h_flex()
            .id(("zterm-top-tab", number))
            .group("zterm-top-tab")
            .relative()
            .min_w_0()
            .h(rems(view::TITLE_ITEM / 16.))
            .pl(rems(10. / 16.))
            .pr(rems(4. / 16.))
            .gap(rems(7. / 16.))
            .items_center()
            .rounded(rems(8. / 16.))
            .border_1()
            .text_size(rems(12.5 / 16.))
            .cursor_pointer()
            .occlude()
            .when(active, |d| {
                d.bg(ui::popover_bg().opacity(0.92))
                    .border_color(ui::border())
                    .shadow_sm()
                    .text_color(ui::fg())
            })
            .when(!active, |d| {
                d.border_color(gpui_kit::transparent_black())
                    .text_color(ui::muted())
                    .hover(|s| s.bg(ui::surface_hover().opacity(0.6)).text_color(ui::fg()))
            })
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // zanagsu: right click renames the tab in the host (zterm's own
            // «Renombrar pestaña»), with the field in the strip.
            .on_mouse_down(MouseButton::Right, {
                let pane = r.id;
                let label = zterm_tab_name(&r);
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.start_zterm_rename(ZtermRename::Tab(pane), label.clone(), window, cx);
                })
            })
            .children(glyph.map(|glyph| {
                div()
                    .flex_none()
                    .text_size(rems(12. / 16.))
                    .line_height(relative(1.))
                    .text_color(color)
                    .child(glyph.to_string())
            }))
            .child(
                div()
                    .min_w_0()
                    .max_w(rems(180. / 16.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(name),
            )
            .children(slot)
            .children(orbit)
            .child(
                div()
                    .id(("zterm-top-tab-close", number))
                    .flex_none()
                    .size(rems(1.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(rems(5. / 16.))
                    .text_color(ui::faint())
                    .invisible()
                    .group_hover("zterm-top-tab", |s| s.visible())
                    .hover(|s| s.bg(ui::surface_hover()).text_color(ui::fg()))
                    .child(Icon::new(IconName::X).xsmall())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.zterm_close_tab(space, number, window, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.zterm_link.user_moved();
                this.open_zterm_pane(&r, window, cx);
            }))
            .into_any_element()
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
        let state = group_state_slot(
            self.zterm_link
                .rows()
                .iter()
                .filter(|row| row.space == space),
            cx.reduce_motion(),
        );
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
                    // A space's agents carry on the space's row: the
                    // spinner while one of its panes works, the amber dot
                    // when one asks and none is.
                    .children(state)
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
        rows: &[&PaneInfo],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.zterm_link.tab_row(space, tab).cloned();
        let (glyph, color) = mark(row.as_ref());
        let name = row
            .as_ref()
            .map(|r| pane_name(r).to_string())
            .unwrap_or_default();
        let tip: SharedString = format!(
            "{space} · {} · {name}",
            crate::shared::language::text(cx, "workspace.zterm.tab")
                .replace("{}", &tab.to_string())
        )
        .into();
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
            .child(
                div().flex_none().child(
                    crate::shared::language::text(cx, "workspace.zterm.tab")
                        .replace("{}", &tab.to_string()),
                ),
            )
            .children(
                glyph.map(|glyph| div().flex_none().text_color(color).child(glyph.to_string())),
            )
            .children((rows.len() > 1).then(|| {
                div().flex_none().text_color(ui::faint()).child(
                    crate::shared::language::text(cx, "workspace.zterm.panes")
                        .replace("{}", &rows.len().to_string()),
                )
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(row) = row.as_ref() {
                    this.zterm_link.user_moved();
                    this.open_zterm_pane(row, window, cx);
                }
            }))
            .into_any_element()
    }

    /// One pane: its agent's dot, its name, its branch; a click opens it.
    fn zterm_row(&self, row: &PaneInfo, cx: &mut Context<Self>) -> AnyElement {
        let pane = row.id;
        let name = pane_name(row).to_string();
        let branch = row.branch.clone();
        let agent = row.agent.clone().unwrap_or_default();
        let attached = self.zterm_link.shows(pane);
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
            this.zterm_link.user_moved();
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
            .child(crate::shared::language::text(
                cx,
                "workspace.zterm.new_space",
            ))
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
            .pt(rems(12. / 16.))
            .pb(rems(12. / 16.))
            .gap(rems(sidebars::RAIL_CHIP_GAP / 16.));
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
        // One chip per space, nothing else: its tabs are the strip on top, and
        // new spaces and tabs come from the shortcuts and menus.
        for (space, space_name, tabs) in self.zterm_link.groups() {
            list = list.child(self.zterm_space_tile(space, &space_name, &tabs, cx));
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
            .into_any_element()
    }

    /// A space's chip, like zterm's rail: its orchestrator big in the middle,
    /// its number in the corner, its panes' heaviest state on the border, the
    /// one that asks as a bubble and the others (agents and shells) hanging
    /// below; a click shows the space (its tabs on the strip, its pane here).
    fn zterm_space_tile(
        &self,
        space: u64,
        name: &str,
        tabs: &[(u64, Vec<&PaneInfo>)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Its panes in tab order; the orchestrator is its first agent that no
        // other pane opened, else its first agent, else its first shell.
        let rows: Vec<&PaneInfo> = tabs
            .iter()
            .flat_map(|(_, rows)| rows.iter().copied())
            .collect();
        let agents: Vec<sidebars::RailAgent> = rows.iter().map(|r| rail_agent(r)).collect();
        let lead = rows
            .iter()
            .position(|r| r.agent.is_some() && r.parent.is_none())
            .or_else(|| sidebars::rail_lead(&agents));
        let current = self.zterm_link.current_space() == Some(space);
        let panes = rows.len();
        let mut tip = match panes {
            1 => format!(
                "{space} {name} · {}",
                crate::shared::language::text(cx, "workspace.zterm.one_pane")
            ),
            n => format!(
                "{space} {name} · {}",
                crate::shared::language::text(cx, "workspace.zterm.panes")
                    .replace("{}", &n.to_string())
            ),
        };
        if let Some(agent) = lead.and_then(|i| rows[i].agent.as_deref()) {
            tip.push_str(&format!(" · {agent}"));
        }
        let tip: SharedString = tip.into();
        let chip = sidebars::rail_chip(space, current, &agents, lead, cx.reduce_motion());
        h_flex()
            .id(("zterm-compact-space", space))
            .relative()
            .flex_none()
            .w_full()
            .h(rems(sidebars::RAIL_CHIP_H / 16.))
            // Left of centre, so the bubble on its corner fits the rail.
            .pl(rems(5. / 16.))
            .cursor_pointer()
            .child(chip)
            .when(current, |d| d.child(sidebars::current_bar()))
            .when(!self.popups_open(), |d| {
                d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.zterm_link.user_moved();
                this.zterm_show_space(space, window, cx);
            }))
            .into_any_element()
    }

    /// zanagsu: zterm's space `index` in rail order, shown like a click on its
    /// chip: marked current and its pane opened here.
    pub(super) fn zterm_goto_space(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(space) = self.zterm_link.groups().get(index).map(|g| g.0) else {
            return;
        };
        self.zterm_show_space(space, window, cx);
    }

    /// zanagsu: the next (`1`) or previous (`-1`) of zterm's spaces in rail
    /// order, wrapping around.
    pub(super) fn zterm_step_space(
        &mut self,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spaces: Vec<u64> = self.zterm_link.groups().iter().map(|g| g.0).collect();
        if spaces.is_empty() {
            return;
        }
        let now = self.zterm_link.current_space();
        let at = spaces.iter().position(|s| Some(*s) == now).unwrap_or(0);
        let to = (at as isize + step).rem_euclid(spaces.len() as isize) as usize;
        self.zterm_show_space(spaces[to], window, cx);
    }

    /// zanagsu: the host pane desktop pane `id` shows (follows or is attached to).
    fn zterm_number_of(&self, id: crate::shared::pane::PaneId) -> Option<u64> {
        self.zterm_link
            .panes
            .iter()
            .chain(self.zterm_link.terminals.iter())
            .find(|(_, pane)| **pane == id)
            .map(|(number, _)| *number)
    }

    /// zanagsu: the space after `space` in rail order (the one before when it
    /// is the last), to show once `space` closes, like zterm.
    fn zterm_neighbor_space(&self, space: u64) -> Option<u64> {
        let spaces: Vec<u64> = self.zterm_link.groups().iter().map(|g| g.0).collect();
        let at = spaces.iter().position(|s| *s == space)?;
        spaces
            .get(at + 1)
            .or_else(|| at.checked_sub(1).and_then(|i| spaces.get(i)))
            .copied()
    }

    /// zanagsu: after closing something of `space`: show it again while it
    /// has panes, else `fallback` (its neighbor), so focus lands on a pane
    /// the rail marks instead of whichever desktop tab was left.
    fn zterm_show_after_close(
        &mut self,
        space: u64,
        fallback: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still = self.zterm_link.rows().iter().any(|row| row.space == space);
        if let Some(to) = if still { Some(space) } else { fallback } {
            self.zterm_show_space(to, window, cx);
        }
        cx.notify();
    }

    /// zanagsu: Alt+W / Alt+Q / Alt+Shift+X with the sidebar mirroring zterm:
    /// close the shown space in the host (every pane of it) and show the next
    /// one. `false` when not mirroring (the desktop's own workspace then).
    pub(super) fn zterm_close_space(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.zterm_mirror() {
            return false;
        }
        let Some(space) = self.zterm_link.current_space() else {
            return true;
        };
        let next = self.zterm_neighbor_space(space);
        let panes: Vec<u64> = self
            .zterm_link
            .rows()
            .iter()
            .filter(|row| row.space == space)
            .map(|row| row.id)
            .collect();
        self.zterm_close_panes(
            panes,
            move |this, window, cx| this.zterm_show_after_close(space, next, window, cx),
            window,
            cx,
        );
        true
    }

    /// zanagsu: Alt+Shift+W (and the desktop's close-tab) on a tab that shows
    /// a host pane: close that pane's tab in the host. `false` otherwise.
    pub(super) fn zterm_close_shown_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self.zterm_focused_row() else {
            return false;
        };
        let next = self.zterm_neighbor_space(row.space);
        let panes = self.zterm_tab_panes(row.space, row.tab);
        let space = row.space;
        self.zterm_close_panes(
            panes,
            move |this, window, cx| this.zterm_show_after_close(space, next, window, cx),
            window,
            cx,
        );
        true
    }

    /// zanagsu: Alt+X (and the desktop's close-pane) on a host pane: close it
    /// in the host. `false` otherwise.
    pub(super) fn zterm_close_focused(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self.zterm_focused_row() else {
            return false;
        };
        let next = self.zterm_neighbor_space(row.space);
        let space = row.space;
        self.zterm_close_panes(
            vec![row.id],
            move |this, window, cx| this.zterm_show_after_close(space, next, window, cx),
            window,
            cx,
        );
        true
    }

    /// zanagsu: the host's row of the focused desktop pane, when mirroring.
    fn zterm_focused_row(&self) -> Option<PaneInfo> {
        if !self.zterm_mirror() {
            return None;
        }
        let number = self.zterm_number_of(self.focused_pane()?)?;
        self.zterm_link
            .rows()
            .iter()
            .find(|row| row.id == number)
            .cloned()
    }

    /// zanagsu: Alt+1..9 with the sidebar mirroring zterm: tab `index` of the
    /// shown space, like zterm's strip. `false` when not mirroring.
    pub(super) fn zterm_goto_tab(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.zterm_mirror() {
            return false;
        }
        let Some(space) = self.zterm_link.current_space() else {
            return true;
        };
        let row = self
            .zterm_link
            .space_tabs(space, None)
            .get(index)
            .map(|tab| tab.row.clone());
        if let Some(row) = row {
            self.open_zterm_pane(&row, window, cx);
            cx.notify();
        }
        true
    }

    /// zanagsu: Alt+F / Alt+S with the sidebar mirroring zterm: the next
    /// (`1`) or previous (`-1`) tab of the shown space, wrapping around.
    pub(super) fn zterm_step_tab(
        &mut self,
        step: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.zterm_link.user_moved();
        if !self.zterm_mirror() {
            return false;
        }
        let Some(space) = self.zterm_link.current_space() else {
            return true;
        };
        let shown = self.zterm_shown_tab(space);
        let tabs: Vec<u64> = self
            .zterm_link
            .space_tabs(space, None)
            .iter()
            .map(|t| t.tab)
            .collect();
        if tabs.is_empty() {
            return true;
        }
        let at = tabs.iter().position(|t| Some(*t) == shown).unwrap_or(0);
        let to = (at as isize + step).rem_euclid(tabs.len() as isize) as usize;
        self.zterm_goto_tab(to, window, cx)
    }

    /// Space `space` marked current and its pane opened here.
    fn zterm_show_space(&mut self, space: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.zterm_link.select_space(space);
        if let Some(row) = self.zterm_link.space_row(space).cloned() {
            self.open_zterm_pane(&row, window, cx);
        }
        cx.notify();
    }

    // ---- the hooks -------------------------------------------------------

    /// Show pane `row.id` of the host here. This is the one place the sidebar
    /// opens a pane: a Claude Code or Pi (gs) pane with a transcript opens as
    /// an agent tab following it, every other pane as the terminal attached to it.
    fn open_zterm_pane(&mut self, row: &PaneInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.zterm_link.select_space(row.space);
        // zanagsu: a pane the person chose here goes to the host once shown.
        if std::mem::take(&mut self.zterm_link.user_nav) {
            self.zterm_link.want_focus = Some((row.id, std::time::Instant::now()));
        }
        let cwd = PathBuf::from(&row.cwd);
        let cwd = if cwd.is_dir() { cwd } else { self.root() };
        if chat_ready(row) {
            self.zterm_follow(row, cwd, true, window, cx);
            return;
        }
        self.zterm_attach(row.id, cwd, window, cx);
    }

    /// zanagsu: a pane shown as its terminal whose agent is there now (it
    /// started after the tab opened, or its transcript was named late) turns
    /// into its chat: the follow tab opens and the terminal closes. A terminal
    /// the person asked for over the chat (⌘⇧U) stays.
    fn zterm_promote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes = &self.panes;
        self.zterm_link
            .terminals
            .retain(|_, id| panes.contains_key(id));
        let terminals = &self.zterm_link.terminals;
        self.zterm_link
            .manual
            .retain(|number| terminals.contains_key(number));
        let ready: Vec<(PaneInfo, crate::shared::pane::PaneId)> = self
            .zterm_link
            .rows()
            .iter()
            .filter(|row| chat_ready(row) && !self.zterm_link.manual.contains(&row.id))
            .filter_map(|row| {
                let id = self.zterm_link.terminals.get(&row.id).copied()?;
                Some((row.clone(), id))
            })
            .collect();
        if ready.is_empty() {
            return;
        }
        let focused = self.focused_pane();
        for (row, terminal) in ready {
            let cwd = self
                .panes
                .get(&terminal)
                .map(|pane| pane.cwd.clone())
                .unwrap_or_else(|| self.root());
            self.zterm_follow(&row, cwd, true, window, cx);
            self.zterm_link.terminals.remove(&row.id);
            if self.panes.contains_key(&terminal) {
                self.close_pane_now(terminal, window, cx);
            }
        }
        // The person keeps looking where they were, unless that was one of
        // the terminals just turned into its chat (the chat is shown then).
        if let Some(focused) = focused
            && self.panes.contains_key(&focused)
        {
            self.reveal_pane(focused, window, cx);
        }
    }

    /// Show pane `row.id`'s Claude Code session as a normal agent tab that
    /// follows it: the tab already showing it, or a new one, whose agent is the
    /// bridge in follow mode (it reads the pane's transcript and follows it).
    fn zterm_follow(
        &mut self,
        row: &PaneInfo,
        cwd: PathBuf,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.zterm_link.panes.get(&row.id).copied()
            && self.panes.contains_key(&id)
        {
            self.reveal_pane(id, window, cx);
            return;
        }
        let session = self.zterm_link.session().unwrap_or("default").to_string();
        let host = self.zterm_link.kind().to_string();
        // The profile decides, when the tab is opened, whether its composer
        // shares its draft with the pane's input box.
        // Pi's input box is not Claude Code's `›` line the draft is read from.
        let pi = zterm_link::runs_pi(row);
        let share_draft = app_profile::active().share_draft && !pi;
        let id = self.new_agent_pane(cwd, None, None, false, window, cx);
        if let Some(view) = self.panes.get(&id).and_then(|p| p.session.clone()) {
            view.update(cx, |view, cx| {
                view.set_zterm_follow(crate::features::session::ZtermFollow {
                    host,
                    pane: row.id,
                    session,
                    share_draft,
                    pi,
                });
                // The pane's own name, from the first frame.
                view.set_restored_title(Some(pane_name(row).to_string()));
                view.ensure_started(window, cx);
            });
        }
        // Not a file, and not restored from a saved layout: the sidebar opens
        // it again.
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.path = None;
            pane.follow = true;
        }
        self.zterm_link.panes.insert(row.id, id);
        // #90: back where it was before a hot reload.
        match self.zterm_link.follow_slots.remove(&row.id) {
            Some((space, index)) if space < self.spaces.len() => {
                self.insert_pane_tab(space, index, id, window, cx)
            }
            _ => self.push_pane_tab(id, true, window, cx),
        }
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
        let Some((cwd, kind, session)) = self
            .panes
            .get(&id)
            .map(|pane| (pane.cwd.clone(), pane.item.kind, pane.session.clone()))
        else {
            return;
        };
        // A tab that follows a pane: the terminal attached to it.
        if session.is_some_and(|session| session.read(cx).zterm_follow().is_some()) {
            let number = self
                .zterm_link
                .panes
                .iter()
                .find(|(_, desktop)| **desktop == id)
                .map(|(number, _)| *number);
            if let Some(number) = number {
                self.zterm_link.manual.insert(number);
                self.zterm_attach(number, cwd, window, cx);
            }
            return;
        }
        if kind != PaneKind::Terminal {
            return;
        }
        // The host pane this terminal shows, if it shows one.
        let Some(number) = self
            .zterm_link
            .terminals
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
            .find(|row| row.id == number)
            .cloned()
        else {
            return;
        };
        self.zterm_link.manual.remove(&number);
        self.open_zterm_pane(&row, window, cx);
    }

    /// Show pane `pane` of the host here: the terminal already attached to it,
    /// or a new one running the host's attach command.
    fn zterm_attach(
        &mut self,
        pane: u64,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.zterm_link.terminals.get(&pane).copied()
            && self.panes.contains_key(&id)
        {
            self.reveal_pane(id, window, cx);
            return;
        }
        let Some(argv) = self.zterm_link.attach_command(pane) else {
            return;
        };
        zterm_link::set_next_program(argv);
        self.open_tab(PaneKind::Terminal, cwd, None, None, window, cx);
        if let Some(id) = self.tab().and_then(|tab| tab.focused()) {
            self.zterm_link.terminals.insert(pane, id);
            let key = self
                .panes
                .get(&id)
                .and_then(|p| p.item.view.clone().downcast::<TerminalView>().ok())
                .and_then(|view| view.read(cx).keep_key().map(str::to_string));
            if let Some(key) = key {
                self.zterm_link.terminal_keys.insert(pane, key);
            }
        }
        cx.notify();
    }

    /// A new tab in `space` of the host, in this workspace's folder.
    fn zterm_new_tab(&mut self, space: u64) {
        let cwd = self.root().display().to_string();
        self.zterm_link.create_tab(Some(space), &cwd, None);
        self.zterm_link.refresh_now();
    }

    /// A new space in the host, in this workspace's folder.
    fn zterm_new_space(&mut self) {
        let cwd = self.root().display().to_string();
        self.zterm_link.create_space(&cwd);
        self.zterm_link.refresh_now();
    }

    /// zanagsu: Alt+C with the sidebar mirroring zterm: a new space in the
    /// host, in `cwd`, like zterm's own Alt+C; its pane opens here once the
    /// host lists it (`zterm_open_awaited`).
    pub(super) fn zterm_new_space_in(&mut self, cwd: &Path) {
        let known = self.zterm_link.rows().iter().map(|row| row.space).collect();
        self.zterm_link.awaiting_space = Some((known, std::time::Instant::now()));
        self.zterm_link.create_space(&cwd.display().to_string());
        self.zterm_link.refresh_now();
    }

    /// The space Alt+C asked for, once listed: shown, and its pane opened.
    fn zterm_open_awaited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .zterm_link
            .awaiting_tab
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() > Duration::from_secs(15))
        {
            self.zterm_link.awaiting_tab = None;
        }
        if let Some((space, known, _)) = self.zterm_link.awaiting_tab.as_ref()
            && let Some(row) = self
                .zterm_link
                .rows()
                .iter()
                .find(|row| row.space == *space && !known.contains(&row.id))
                .cloned()
        {
            self.zterm_link.awaiting_tab = None;
            // Alt+A asked for it: the person's pick, zterm's focus goes too.
            self.zterm_link.user_moved();
            self.open_zterm_pane(&row, window, cx);
        }
        if self
            .zterm_link
            .awaiting_space
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(15))
        {
            self.zterm_link.awaiting_space = None;
        }
        let Some((known, _)) = self.zterm_link.awaiting_space.as_ref() else {
            return;
        };
        let Some(row) = self
            .zterm_link
            .rows()
            .iter()
            .find(|row| !known.contains(&row.space))
            .cloned()
        else {
            return;
        };
        self.zterm_link.awaiting_space = None;
        self.zterm_link.open.insert(row.space);
        // Alt+C asked for it: the person's pick, zterm's focus goes too.
        self.zterm_link.user_moved();
        self.open_zterm_pane(&row, window, cx);
    }

    /// zanagsu (#38): no number of a host pane that is gone is kept here
    /// (closed chat, terminal, ⌘⇧U, follow): zterm hands a number out again
    /// (a restart numbers the restored panes from the highest one saved), and
    /// a new pane with an old number was never opened by itself (it was a
    /// closed chat) or showed the old pane's tab. The follow tab itself goes
    /// with its bridge, which exits when its pane closes.
    fn zterm_gone(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if !self.zterm_link.listed() {
            return;
        }
        let listed: std::collections::HashSet<u64> =
            self.zterm_link.rows().iter().map(|row| row.id).collect();
        let link = &mut self.zterm_link;
        // #44: a follow tab whose pane moved to another number lets go of
        // its old one: its bridge exits (it finds its session there too) and
        // the pane opens again under its new number, so the tab never shows
        // the chat that took the old number. Not dismissed: it moved.
        // Only panes with a session or a transcript take part: a folder is no
        // identity (a shell beside the Claude Code shares it), and a pane
        // listed without one for a moment (a restart, a `/clear`) keeps the
        // key it had.
        let keys: HashMap<u64, String> = link
            .rows()
            .iter()
            .filter_map(|row| Some((row.id, crate::features::zterm_link::identity_key(row)?)))
            .collect();
        for moved in crate::features::zterm_link::moved_follows(&link.follow_keys, &keys) {
            link.panes.remove(&moved);
        }
        link.follow_keys = link
            .panes
            .keys()
            .filter_map(|pane| {
                Some((
                    *pane,
                    keys.get(pane)
                        .or_else(|| link.follow_keys.get(pane))?
                        .clone(),
                ))
            })
            .collect();
        link.panes.retain(|pane, _| listed.contains(pane));
        link.terminals.retain(|pane, _| listed.contains(pane));
        link.terminal_keys.retain(|pane, _| listed.contains(pane));
        link.dismissed.retain(|pane| listed.contains(pane));
        link.manual.retain(|pane| listed.contains(pane));
    }

    /// zanagsu/e2e-sync.sh: a follow tab whose desktop pane is gone (the
    /// person closed it, the app kept itself) is not opened by itself again:
    /// the pane ids die, the host's panes are not left behind.
    fn zterm_unfollowed(&mut self, _: &mut Window, _: &mut Context<Self>) {
        let dead: Vec<u64> = self
            .zterm_link
            .panes
            .iter()
            .filter(|(_, id)| !self.panes.contains_key(id))
            .map(|(pane, _)| *pane)
            .collect();
        for pane in dead {
            self.zterm_link.panes.remove(&pane);
            self.zterm_link.dismissed.insert(pane);
        }
    }

    /// zanagsu/e2e-sync.sh: a tab the host made by itself (a task run from
    ///     a zterm shell, a window's clone) opens here as its chat within
    /// the same moment, without taking the person's screen: the tab the chat
    /// sits in stays, the chat appears in the sidebar and the rail as zterm
    /// lists the pane. Panes the person sent away are not opened again.
    fn zterm_autoopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rows: Vec<PaneInfo> = self
            .zterm_link
            .rows()
            .iter()
            .filter(|row| zterm_link::chat_ready(row))
            .filter(|row| !self.zterm_link.shows(row.id))
            .filter(|row| !self.zterm_link.dismissed.contains(&row.id))
            .cloned()
            .collect();
        if rows.is_empty() {
            return;
        }
        // #90: tabs that had a place go back to it in order, so each lands
        // between the same neighbours; the rest go to the end after them.
        let slots = &self.zterm_link.follow_slots;
        rows.sort_by_key(|row| {
            slots
                .get(&row.id)
                .copied()
                .unwrap_or((usize::MAX, usize::MAX))
        });
        let person = self.focused_pane();
        for row in rows {
            let cwd = PathBuf::from(&row.cwd);
            let cwd = if cwd.is_dir() { cwd } else { self.root() };
            self.zterm_follow_of_row(&row, cwd, window, cx);
        }
        // #76: the follow tab that was in front when the app last ran.
        let front = self
            .zterm_link
            .front
            .take()
            .and_then(|host| self.zterm_link.panes.get(&host).copied());
        if let Some(front) = front.filter(|pane| self.panes.contains_key(pane)) {
            self.reveal_pane(front, window, cx);
            return;
        }
        // The person keeps looking where they were.
        if let Some(person) = person
            && self.panes.contains_key(&person)
        {
            self.reveal_pane(person, window, cx);
        }
    }

    /// The parts of `zterm_follow` a pane that only shows up in a row gets:
    /// no reveal, the walk open itself.
    fn zterm_follow_of_row(
        &mut self,
        row: &PaneInfo,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.zterm_link.panes.get(&row.id).copied()
            && self.panes.contains_key(&id)
        {
            return;
        }
        self.zterm_follow(row, cwd, false, window, cx);
    }

    /// The host's panes of tab `tab` of `space`.
    fn zterm_tab_panes(&self, space: u64, tab: u64) -> Vec<u64> {
        self.zterm_link
            .rows()
            .iter()
            .filter(|row| row.space == space && row.tab == tab)
            .map(|row| row.id)
            .collect()
    }

    /// Close tab `tab` of `space` in the host (every pane of it), and the
    /// desktop panes showing them.
    fn zterm_close_tab(
        &mut self,
        space: u64,
        tab: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panes = self.zterm_tab_panes(space, tab);
        self.zterm_close_panes(panes, |_, _, _| {}, window, cx);
    }

    /// Close pane `pane` in the host, and the desktop panes showing it.
    fn zterm_close(&mut self, pane: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.zterm_close_panes(vec![pane], |_, _, _| {}, window, cx);
    }

    /// Close the host's panes `numbers` there and here, then run `after`.
    /// zanagsu (#47): when a desktop pane showing one has an agent working
    /// or waiting (or unsaved edits), "Stop and close?" comes first and
    /// nothing goes to the host unless the person confirms. Before, zterm
    /// had already killed the agent when the question came up, and Cancel
    /// left tabs here of panes zterm had closed.
    fn zterm_close_panes(
        &mut self,
        numbers: Vec<u64>,
        after: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown: Vec<crate::shared::pane::PaneId> = numbers
            .iter()
            .flat_map(|n| {
                [
                    self.zterm_link.panes.get(n),
                    self.zterm_link.terminals.get(n),
                ]
            })
            .flatten()
            .copied()
            .filter(|id| self.panes.contains_key(id))
            .collect();
        let unsaved = self.unsaved_titles(shown.iter().copied(), cx);
        let busy = self.busy_titles(shown.iter().copied());
        let close = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            for pane in &numbers {
                this.zterm_close_now(*pane, window, cx);
            }
            after(this, window, cx);
        };
        if unsaved.is_empty() && busy.is_empty() {
            close(self, window, cx);
        } else {
            self.confirm_close(unsaved, busy, window, cx, close);
        }
    }

    /// Close pane `pane` in the host and the desktop panes showing it, the
    /// person having confirmed already.
    fn zterm_close_now(&mut self, pane: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.zterm_link.close(pane);
        for id in [
            self.zterm_link.panes.remove(&pane),
            self.zterm_link.terminals.remove(&pane),
        ]
        .into_iter()
        .flatten()
        {
            if self.panes.contains_key(&id) {
                self.close_pane_now(id, window, cx);
            }
        }
        self.zterm_link.refresh_now();
        cx.notify();
    }
}

/// zanagsu: a subagent's thread as its own tab: the pane host's pane it runs
/// in (a pane whose `parent` is the pane this agent tab follows), else a new
/// read-only chat pane of the agent tab that asked for it (see `panes.rs`).
pub(super) fn open_zterm_pane_of(
    this: &mut Workspace,
    row: &PaneInfo,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    this.zterm_link.user_moved();
    this.open_zterm_pane(row, window, cx)
}

/// zanagsu: what the tab rename field starts with: the tab's own name.
fn zterm_tab_name(row: &PaneInfo) -> String {
    match row.label.is_empty() {
        true => pane_name(row).to_string(),
        false => row.label.clone(),
    }
}

/// A pane as the rail's chips draw it: its agent's kind and state.
fn rail_agent(row: &PaneInfo) -> sidebars::RailAgent {
    use sidebars::{RailState as St, RailWho as Who};
    let who = match row.agent.as_deref() {
        None => Who::Shell,
        Some(_) if zterm_link::runs_pi(row) => Who::Pi,
        Some(_) => Who::Claude,
    };
    let st = match row.state.as_deref() {
        Some("ask") => St::Ask,
        Some("error" | "err" | "failed") => St::Err,
        Some("working") => St::Work,
        Some("done") => St::Done,
        _ => St::Idle,
    };
    sidebars::RailAgent { who, st }
}

impl Workspace {
    /// zanagsu: Alt+A with the sidebar mirroring zterm. The agent or shell
    /// lives in zterm, so both sides show it: from a shell, an agent of the
    /// shown space in the shell's folder, else a new tab there running the
    /// profile's agent (Claude Code with `alt_a_model`/`alt_a_effort`); from
    /// an agent, a shell of the space in its folder, else any of its shells,
    /// else a new one. `kind` and `cwd`: the focused tab's, used when it is
    /// not one of zterm's panes. `false` when zterm lists nothing yet (down,
    /// or not read): Alt+A then does what it does without the mirror.
    pub(super) fn zterm_swap_agent_terminal(
        &mut self,
        kind: Option<PaneKind>,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let focused = self.zterm_focused_row();
        // zanagsu (#84): the space of the pane on screen when it is one of
        // zterm's, not the one the rail chose last (another space's chat may
        // be the one in front).
        let Some(space) = focused
            .as_ref()
            .map(|row| row.space)
            .or_else(|| self.zterm_link.current_space())
        else {
            return false;
        };
        let (want_agent, cwd) = match &focused {
            Some(row) => (row.agent.is_none(), PathBuf::from(&row.cwd)),
            None => (kind != Some(PaneKind::Agent), cwd),
        };
        let dir = super::zterm_keys::same_dir(&cwd);
        // Alt+A opens Claude Code: a Pi (gs) agent is not one to go to then.
        let claude_only = app_profile::active().alt_a.agent().is_some();
        let rows: Vec<&PaneInfo> = self
            .zterm_link
            .rows()
            .iter()
            .filter(|row| row.space == space && row.agent.is_some() == want_agent)
            .filter(|row| !(want_agent && claude_only && zterm_link::runs_pi(row)))
            .filter(|row| focused.as_ref().is_none_or(|f| f.id != row.id))
            .collect();
        let pick = rows
            .iter()
            .find(|row| super::zterm_keys::same_dir(Path::new(&row.cwd)) == dir)
            .or_else(|| if want_agent { None } else { rows.first() })
            .map(|row| (*row).clone());
        if let Some(row) = pick {
            self.open_zterm_pane(&row, window, cx);
            return true;
        }
        let run = want_agent.then(alt_a_command);
        let known = self.zterm_link.rows().iter().map(|row| row.id).collect();
        self.zterm_link.awaiting_tab = Some((space, known, std::time::Instant::now()));
        let cwd = if cwd.is_dir() { cwd } else { self.root() };
        self.zterm_link
            .create_tab(Some(space), &cwd.display().to_string(), run.as_deref());
        self.zterm_link.refresh_now();
        cx.notify();
        true
    }
}

/// What a new Alt+A agent runs in zterm: Claude Code with the profile's
/// model and effort, or gs when the profile's Alt+A agent is Pi.
fn alt_a_command() -> String {
    let Some(agent) = app_profile::active().alt_a.agent() else {
        return "gs".to_string();
    };
    let mut cmd = "claude".to_string();
    if let Some(model) = agent.model {
        cmd.push_str(&format!(" --model {model}"));
    }
    if let Some(effort) = agent.effort {
        cmd.push_str(&format!(" --effort {effort}"));
    }
    cmd
}

impl Workspace {
    /// zanagsu: each helper tab (a followed zterm pane with a parent) learns
    /// the agent tab of its parent pane, so its strip shows that tab's rows
    /// and can go back to it. Cheap: a tab only redraws when its link changes.
    pub(super) fn sync_strip_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session_of = |pane: &crate::shared::pane::PaneId| {
            self.panes.get(pane).and_then(|p| p.session.clone())
        };
        let mut links = Vec::new();
        for (number, pane) in &self.zterm_link.panes {
            let Some(view) = session_of(pane) else {
                continue;
            };
            let row = self.zterm_link.rows().iter().find(|row| row.id == *number);
            let host = row
                .and_then(|row| row.parent)
                .and_then(|parent| self.zterm_link.panes.get(&parent))
                .and_then(session_of)
                .map(|host| {
                    (
                        host.downgrade(),
                        row.map(zterm_tab_name).unwrap_or_default(),
                    )
                });
            links.push((view, host));
        }
        for (view, host) in links {
            view.update(cx, |view, cx| view.set_strip_host(host, window, cx));
        }
    }
}
