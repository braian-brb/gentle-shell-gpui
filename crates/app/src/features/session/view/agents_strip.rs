//! zanagsu: the agents strip over the composer, like Claude Code's list over
//! its prompt: while a helper runs, one row for the session (`main`) and
//! one per helper (background jobs stay in the Agents window: see
//! `STRIP_JOBS`), each with its state dot, its
//! name, one line of what it does now, and on the right its time and output
//! tokens, ticking every second. A finished one stays a few seconds, then
//! goes. With the composer empty, ↓ walks into it, Enter (or a click) opens
//! that helper's chat (a job's output), Esc or ↑ from the top goes back.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::features::session::SessionView;
use crate::features::session::agents::{now_ms, status_color};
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

#[derive(Clone)]
pub(in crate::features::session) struct StripRow {
    target: StripTarget,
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
        let recent = |ended: Option<u64>| ended.is_some_and(|end| now.saturating_sub(end) < LINGER_MS);
        let mut rows = Vec::new();
        if self.desktop.subagents_ready() {
            for agent in self.desktop.subagents() {
                let active = gentle_core::activity::is_active_status(&agent.status);
                if !active && !recent(agent.ended_at) {
                    continue;
                }
                rows.push(StripRow {
                    target: StripTarget::Agent(agent.id.clone()),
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

    /// Keeps the clocks moving while the strip shows.
    fn tick_strip(&mut self, cx: &mut Context<Self>) {
        if self.strip_ticker.is_some() {
            return;
        }
        self.strip_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        let keep = !this.strip_rows().is_empty();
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
        let rows = self.strip_rows();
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
            let right = match (row.elapsed_ms, row.tokens) {
                (Some(ms), Some(t)) => {
                    format!("{} · ↓ {} tokens", ui::format_duration(ms), format_tokens(t))
                }
                (Some(ms), None) => ui::format_duration(ms),
                (None, Some(t)) => format!("↓ {} tokens", format_tokens(t)),
                (None, None) => String::new(),
            };
            let dot = div()
                .flex_none()
                .size(rems(7. / 16.))
                .rounded_full()
                .map(|d| {
                    if row.active || !matches!(row.target, StripTarget::Main) {
                        d.bg(row.color)
                    } else {
                        d.border_1().border_color(ui::muted())
                    }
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
                        this.open_strip_target(target.clone(), window, cx);
                    }))
                    .child(dot)
                    .child(
                        div()
                            .flex_none()
                            .text_color(if row.active || selected { ui::fg() } else { ui::muted() })
                            .when(row.active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(row.name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if row.active { ui::fg() } else { ui::muted() })
                            .child(row.now),
                    )
                    .child(div().flex_none().text_color(ui::muted()).child(right)),
            );
        }
        Some(list.into_any_element())
    }

    fn open_strip_target(&mut self, target: StripTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.strip_cursor = None;
        match target {
            StripTarget::Main => {
                let focus = self.composer.focus_handle(cx);
                window.focus(&focus, cx);
            }
            StripTarget::Agent(id) => self.open_helper(id, cx),
            StripTarget::Job(id) => self.show_job(&id, cx),
        }
        cx.notify();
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
        if keystroke.modifiers.modified() || !self.composer.focus_handle(cx).contains_focused(window, cx) {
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
        let rows = self.strip_rows();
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
                let target = rows[c.min(last)].target.clone();
                self.open_strip_target(target, window, cx);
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
