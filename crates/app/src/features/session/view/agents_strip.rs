//! zanagsu: the agents strip over the composer, like Claude Code's list over
//! its prompt: while a helper runs, one row for the session (`main`) and
//! one per helper (background jobs stay in the Agents window: see
//! `STRIP_JOBS`), each with its state dot, its
//! name, one line of what it does now, and on the right its time and output
//! tokens, ticking every second. A finished one stays a few seconds, then
//! goes. With the composer empty, ↓ walks into it, Enter (or a click) opens
//! that helper's chat (a job's output), Esc or ↑ from the top goes back.
//!
//! A helper tab (the zterm pane a helper runs in, opened from a row) shows
//! the same strip, its `main`'s rows, so it can go back to `main` or on to
//! another helper without the tab bar. As in zterm, the tab's own row has
//! the filled dot and bold name; the others a ring.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::features::session::agents::{now_ms, status_color};
use crate::features::session::helper_open;
use crate::shared::language;
use crate::shared::ui;
use gentle_core::transcript::format_tokens;

/// How long a finished helper or job keeps its row.
const LINGER_MS: u64 = 5_000;

/// zanagsu: Claude Code's list under the reply shows only `main` and its
/// subagents, not background Bash jobs; the desktop shows the same. The
/// jobs keep their place in the Agents window's Jobs tab.
const STRIP_JOBS: bool = false;

#[derive(Clone)]
pub(in crate::features::session) enum StripTarget {
    Main,
    Agent(String),
    Job(String),
}

/// zanagsu: the agent tab a helper tab belongs to, and the helper's label
/// (its zterm tab name), set by the window.
#[derive(Clone)]
pub(crate) struct StripHost {
    pub view: WeakEntity<SessionView>,
    pub label: String,
}

#[derive(Clone)]
pub(in crate::features::session) struct StripRow {
    target: StripTarget,
    /// This tab's own row.
    current: bool,
    /// A helper's Agent description: the label of the zterm pane it runs in.
    label: Option<String>,
    active: bool,
    color: Hsla,
    name: String,
    now: String,
    elapsed_ms: Option<u64>,
    tokens: Option<u64>,
}

impl SessionView {
    /// The strip's rows; empty while no helper or job runs or just ended.
    pub(in crate::features::session) fn strip_rows(&self) -> Vec<StripRow> {
        let now = now_ms();
        let recent =
            |ended: Option<u64>| ended.is_some_and(|end| now.saturating_sub(end) < LINGER_MS);
        let mut rows = Vec::new();
        if self.desktop.subagents_ready() {
            for agent in self.desktop.subagents() {
                let active = gentle_core::activity::is_active_status(&agent.status);
                if !active && !recent(agent.ended_at) {
                    continue;
                }
                rows.push(StripRow {
                    target: StripTarget::Agent(agent.id.clone()),
                    current: false,
                    label: agent.description.clone(),
                    active,
                    color: status_color(&agent.status),
                    name: agent.agent.clone(),
                    now: agent
                        .now
                        .clone()
                        .or_else(|| agent.active_tool.clone())
                        .unwrap_or_else(|| agent.status.clone()),
                    elapsed_ms: agent
                        .started_at
                        .map(|start| agent.ended_at.unwrap_or(now).saturating_sub(start)),
                    tokens: agent.usage.output.filter(|t| *t > 0),
                });
            }
        }
        if STRIP_JOBS && self.desktop.jobs_ready() {
            for job in self.desktop.jobs() {
                let active = job.ended_at.is_none() && job.status == "running";
                if !active && !recent(job.ended_at) {
                    continue;
                }
                rows.push(StripRow {
                    target: StripTarget::Job(job.id.clone()),
                    current: false,
                    label: None,
                    active,
                    color: status_color(&job.status),
                    name: "bash".into(),
                    now: gentle_core::text::first_line(&job.label, 120),
                    elapsed_ms: Some(job.ended_at.unwrap_or(now).saturating_sub(job.started_at)),
                    tokens: None,
                });
            }
        }
        if rows.is_empty() {
            return rows;
        }
        let running = self.is_running();
        rows.insert(
            0,
            StripRow {
                target: StripTarget::Main,
                current: false,
                label: None,
                active: running,
                color: if running { ui::warning() } else { ui::muted() },
                name: "main".into(),
                now: String::new(),
                elapsed_ms: if running {
                    self.live.turn.map(|t| t.elapsed().as_millis() as u64)
                } else {
                    None
                },
                tokens: None,
            },
        );
        rows
    }

    /// The `main` tab this helper tab belongs to, while it is still open.
    fn strip_host_view(&self) -> Option<Entity<SessionView>> {
        self.strip_host
            .as_ref()
            .and_then(|host| host.view.upgrade())
    }

    /// The rows this tab draws, its own marked: a helper tab borrows its
    /// `main`'s (its row is the helper whose description is the tab's zterm
    /// label, else the only helper); any other tab its own, `main` first.
    pub(in crate::features::session) fn strip_view_rows(&self, cx: &App) -> Vec<StripRow> {
        let Some(host) = self.strip_host_view() else {
            let mut rows = self.strip_rows();
            if let Some(main) = rows.first_mut() {
                main.current = true;
            }
            return rows;
        };
        let label = self.strip_host.as_ref().map(|h| h.label.as_str());
        let mut rows = host.read(cx).strip_rows();
        let is_agent = |r: &StripRow| matches!(r.target, StripTarget::Agent(_));
        let mine = rows
            .iter()
            .position(|r| {
                is_agent(r)
                    && label
                        .zip(r.label.as_deref())
                        .is_some_and(|(pane, desc)| helper_open::pane_runs_helper(pane, desc))
            })
            .or_else(|| match rows.iter().filter(|r| is_agent(r)).count() {
                1 => rows.iter().position(is_agent),
                _ => None,
            });
        for (ix, row) in rows.iter_mut().enumerate() {
            row.current = Some(ix) == mine;
        }
        rows
    }

    /// zanagsu: the window tells a helper tab which agent tab it belongs to
    /// (`None`: none, or that tab is closed). The composer then says who it
    /// writes to, as zterm's does.
    pub fn set_strip_host(
        &mut self,
        host: Option<(WeakEntity<SessionView>, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = match (&self.strip_host, &host) {
            (None, None) => true,
            (Some(old), Some((view, label))) => old.view == *view && old.label == *label,
            _ => false,
        };
        if same {
            return;
        }
        self.strip_host = host.map(|(view, label)| StripHost { view, label });
        let placeholder = self.composer_placeholder(cx);
        self.composer
            .update(cx, |c, cx| c.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    /// The composer's placeholder: Claude Code's suggestion, else who a
    /// helper tab writes to, else the default.
    pub(in crate::features::session) fn composer_placeholder(&self, cx: &App) -> String {
        if let Some(suggestion) = &self.suggestion {
            return suggestion.clone();
        }
        match &self.strip_host {
            Some(_) => language::text(cx, "session.composer.placeholder.helper")
                .replace("{}", &self.strip_helper_name(cx)),
            None => language::text(cx, "session.tab.placeholder"),
        }
    }

    /// zanagsu: Claude Code's guess at the next prompt, greyed in the empty
    /// composer (Tab takes it, `suggestion_key`).
    pub(in crate::features::session) fn set_suggestion(
        &mut self,
        suggestion: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.suggestion == suggestion {
            return;
        }
        // A placeholder shows only in the empty box, so it can stay set.
        self.suggestion = suggestion;
        let placeholder = self.composer_placeholder(cx);
        self.composer
            .update(cx, |c, cx| c.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    /// Tab in the empty composer fills it with the suggestion, caret at the
    /// end (not sent); otherwise Tab is the composer's.
    pub(in crate::features::session) fn suggestion_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if keystroke.key != "tab"
            || keystroke.modifiers.modified()
            || !self.composer.focus_handle(cx).is_focused(window)
            || !self.composer.read(cx).value().is_empty()
        {
            return false;
        }
        let Some(text) = self.suggestion.clone() else {
            return false;
        };
        self.set_suggestion(None, window, cx);
        let end = text.len();
        self.composer.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.set_selected_range(end..end, cx);
        });
        true
    }

    /// The helper this tab shows, by its agent's name (`general-purpose`),
    /// else its label.
    pub(in crate::features::session) fn strip_helper_name(&self, cx: &App) -> String {
        self.strip_view_rows(cx)
            .into_iter()
            .find(|r| r.current)
            .map(|r| r.name)
            .or_else(|| self.strip_host.as_ref().map(|h| h.label.clone()))
            .unwrap_or_default()
    }

    /// The badge over a helper tab's composer: its label.
    pub(in crate::features::session) fn strip_host_label(&self) -> Option<&str> {
        self.strip_host
            .as_ref()
            .map(|h| h.label.as_str())
            .filter(|l| !l.is_empty())
    }

    /// Keeps the clocks moving while the strip shows.
    fn tick_strip(&mut self, cx: &mut Context<Self>) {
        if self.strip_ticker.is_some() {
            return;
        }
        self.strip_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                // perf3 48: on the shared frame grid, with the indicators.
                cx.background_executor()
                    .timer(super::live::grid_wait(Duration::from_secs(1)))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        let keep = !this.strip_view_rows(cx).is_empty();
                        if !keep {
                            this.strip_ticker = None;
                            this.strip_cursor = None;
                        }
                        cx.notify();
                        keep
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }

    pub(super) fn render_agents_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.strip_view_rows(cx);
        if rows.is_empty() {
            return None;
        }
        self.tick_strip(cx);
        let cursor = self.strip_cursor.map(|c| c.min(rows.len() - 1));
        let mut list = v_flex()
            .debug_selector(|| "agents-strip".into())
            .w_full()
            .px_2()
            .py_1()
            .gap_0p5()
            .text_size(rems(13. / 16.));
        for (ix, row) in rows.into_iter().enumerate() {
            let selected = cursor == Some(ix);
            let target = row.target.clone();
            let current = row.current;
            let right = match (row.elapsed_ms, row.tokens) {
                (Some(ms), Some(t)) => {
                    format!(
                        "{} · ↓ {} tokens",
                        ui::format_duration(ms),
                        format_tokens(t)
                    )
                }
                (Some(ms), None) => ui::format_duration(ms),
                (None, Some(t)) => format!("↓ {} tokens", format_tokens(t)),
                (None, None) => String::new(),
            };
            let dot = div()
                .flex_none()
                .size(rems(7. / 16.))
                .rounded_full()
                // As zterm: this tab's row filled, the others a ring, in
                // their state's color while they run.
                .map(|d| match (row.current, row.active) {
                    (true, true) => d.bg(row.color),
                    (true, false) => d.bg(ui::fg()),
                    (false, true) => d.border_1().border_color(row.color),
                    (false, false) => d.border_1().border_color(ui::muted()),
                });
            list = list.child(
                h_flex()
                    .id(("agents-strip-row", ix))
                    .debug_selector(move || format!("agents-strip-row-{ix}"))
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(ui::surface()))
                    .hover(|d| d.bg(ui::surface().opacity(0.6)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_strip_target(target.clone(), current, window, cx);
                    }))
                    .child(dot)
                    .child(
                        div()
                            .flex_none()
                            .text_color(if row.current || selected {
                                ui::fg()
                            } else {
                                ui::muted()
                            })
                            .when(row.current, |d| d.font_weight(FontWeight::BOLD))
                            .child(row.name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if row.current { ui::fg() } else { ui::muted() })
                            .child(row.now),
                    )
                    .child(div().flex_none().text_color(ui::muted()).child(right)),
            );
        }
        Some(list.into_any_element())
    }

    /// A row picked: this tab's own goes back to typing; in a helper tab the
    /// others are its `main`'s to open (`main` itself shows that tab).
    fn open_strip_target(
        &mut self,
        target: StripTarget,
        current: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.strip_cursor = None;
        cx.notify();
        if current {
            let focus = self.composer.focus_handle(cx);
            window.focus(&focus, cx);
            return;
        }
        if let Some(host) = self.strip_host_view() {
            // What `main` shows in its own tab (a job's output, the Agents
            // window) needs that tab on screen; a helper's own tab doesn't.
            let in_main = match &target {
                StripTarget::Main | StripTarget::Job(_) => true,
                StripTarget::Agent(_) => matches!(
                    crate::features::session::helper_open::choice(cx),
                    crate::features::session::helper_open::HelperOpen::Modal
                ),
            };
            host.update(cx, |host, cx| {
                match target {
                    StripTarget::Main => {}
                    StripTarget::Agent(id) => host.open_helper(id, cx),
                    StripTarget::Job(id) => host.show_job(&id, cx),
                }
                if in_main {
                    cx.emit(crate::features::session::SessionEvent::Reveal);
                }
            });
            return;
        }
        match target {
            StripTarget::Main => {}
            StripTarget::Agent(id) => self.open_helper(id, cx),
            StripTarget::Job(id) => self.show_job(&id, cx),
        }
    }

    /// ↓ / ↑ / Enter / Esc over the strip while the composer is empty.
    /// Called from the tab's keystroke interceptor, before prompt history;
    /// `true` when the strip took the key.
    pub(in crate::features::session) fn strip_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if keystroke.modifiers.modified()
            || !self.composer.focus_handle(cx).contains_focused(window, cx)
        {
            return false;
        }
        let key = keystroke.key.as_str();
        if self.strip_cursor.is_none() && key != "down" {
            return false;
        }
        if !self.composer.read(cx).value().is_empty() {
            self.strip_cursor = None;
            return false;
        }
        let rows = self.strip_view_rows(cx);
        if rows.is_empty() {
            self.strip_cursor = None;
            return false;
        }
        let last = rows.len() - 1;
        match (key, self.strip_cursor) {
            ("down", None) => self.strip_cursor = Some(0),
            ("down", Some(c)) => self.strip_cursor = Some((c + 1).min(last)),
            ("up", Some(0)) | ("escape", Some(_)) => self.strip_cursor = None,
            ("up", Some(c)) => self.strip_cursor = Some(c.min(last) - 1),
            ("enter", Some(c)) => {
                let row = &rows[c.min(last)];
                self.open_strip_target(row.target.clone(), row.current, window, cx);
                return true;
            }
            _ => {
                // Any other key goes back to typing.
                self.strip_cursor = None;
                cx.notify();
                return false;
            }
        }
        cx.notify();
        true
    }
}
