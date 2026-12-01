//! zanagsu: zterm's spaces and tabs in the sidebar (ZANAGSU.md, patch 14).
//!
//! The `zterm` section lists the profile's zterm session the way zterm does
//! (spaces, then tabs, then panes) with each agent's state in colour. A row
//! opens a desktop terminal running `zterm pane-attach PANE` for that pane, or
//! brings back the one already showing it. The `+` of a space and of the
//! section open a tab or a space in zterm; a row's `×` closes that pane.

use super::*;
use crate::features::app_profile;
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

impl Workspace {
    /// Watch the profile's zterm session, if it names one.
    pub(super) fn zterm_start(&mut self, cx: &mut Context<Self>) {
        let session = app_profile::active().zterm_session;
        let Some(session) = session else { return };
        self.zterm_link.start(&session);
        self.zterm_link.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.zterm_link.poll_once() {
                        cx.notify();
                    }
                }) else {
                    break;
                };
            }
        }));
    }

    /// The sidebar's `zterm` section: nothing at all without `zterm_session`.
    pub(in super::super) fn render_zterm_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = self.zterm_link.session().map(str::to_string) else {
            return div().into_any_element();
        };
        let mut section = v_flex()
            .id("zterm-section")
            .flex_none()
            .w_full()
            .pt_2()
            .mt_1()
            .gap_px()
            .border_t_1()
            .border_color(ui::border());
        // The header: the name, the session, a new space.
        section = section.child(
            h_flex()
                .w_full()
                .px_2()
                .py(rems(2. / 16.))
                .gap(rems(6. / 16.))
                .items_center()
                .font_family(ui::mono())
                .text_size(ui::code_rems(11.))
                .text_color(ui::muted())
                .child(div().flex_1().child(format!("zterm · {session}")))
                .child(
                    div()
                        .id("zterm-new-space")
                        .cursor_pointer()
                        .text_color(ui::muted())
                        .hover(|d| d.text_color(ui::fg()))
                        .child("+")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let session = this.zterm_link.session().unwrap_or("default");
                            let cwd = this.root().display().to_string();
                            let args = vec![
                                "space".to_string(),
                                "new".to_string(),
                                "--cwd".to_string(),
                                cwd,
                            ];
                            zterm_link::command(session, &args);
                            this.zterm_link.refresh_now();
                        })),
                ),
        );
        // Whatever zterm says, in one line.
        if let Some(error) = self.zterm_link.error() {
            return section
                .child(
                    div()
                        .px_2()
                        .py(rems(2. / 16.))
                        .text_size(ui::code_rems(11.))
                        .text_color(ui::muted())
                        .child(format!("{error}")),
                )
                .into_any_element();
        }
        for (space, space_name, tabs) in self.zterm_link.groups() {
            section = section.child(
                h_flex()
                    .w_full()
                    .px_2()
                    .py(rems(2. / 16.))
                    .gap(rems(6. / 16.))
                    .items_center()
                    .text_size(ui::code_rems(11.))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::fg())
                            .child(format!("{} {space_name}", space)),
                    )
                    .child(
                        div()
                            .id(("zterm-space-plus", space))
                            .cursor_pointer()
                            .text_color(ui::muted())
                            .hover(|d| d.text_color(ui::fg()))
                            .child("+")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let session = this.zterm_link.session().unwrap_or("default");
                                let args = vec![
                                    "tab".to_string(),
                                    "new".to_string(),
                                    "--space".to_string(),
                                    space.to_string(),
                                ];
                                zterm_link::command(session, &args);
                                this.zterm_link.refresh_now();
                            })),
                    ),
            );
            for (_tab, rows) in tabs {
                for row in rows {
                    section = section.child(self.zterm_row(row, cx));
                }
            }
        }
        section.into_any_element()
    }

    /// One pane: its agent's dot, its name, its branch; a click opens it.
    fn zterm_row(&self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let pane = row.pane;
        let name = row.name().to_string();
        let branch = row.branch.clone();
        let agent = row.agent.clone().unwrap_or_default();
        let attached = self.zterm_link.panes.contains_key(&pane);
        let state = row.state.clone();
        let cwd = PathBuf::from(&row.cwd);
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
                    let session = this.zterm_link.session().unwrap_or("default");
                    let args = vec!["close".to_string(), pane.to_string()];
                    zterm_link::command(session, &args);
                    if let Some(id) = this.zterm_link.panes.remove(&pane)
                        && this.panes.contains_key(&id)
                    {
                        this.close_pane(id, window, cx);
                    }
                    this.zterm_link.refresh_now();
                })),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.zterm_attach(pane, cwd.clone(), window, cx);
        }))
        .into_any_element()
    }

    /// Show pane `pane` of zterm here: the desktop pane already showing it, or
    /// a new terminal running `zterm pane-attach`.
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
        let cwd = if cwd.is_dir() { cwd } else { self.root() };
        self.open_tab(PaneKind::Terminal, cwd, None, None, window, cx);
        if let Some(id) = self.tab().and_then(|tab| tab.focused()) {
            self.zterm_link.panes.insert(pane, id);
        }
        cx.notify();
    }
}
