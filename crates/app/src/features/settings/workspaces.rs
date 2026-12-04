//! The Workspaces section: what closing a workspace's last tab does
//! (`workspace::last_tab`).

use gentle_core::workspaces::LastTabClose;
use gpui_kit::assets::IconName;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{control, section};
use crate::{
    features::workspace::last_tab,
    shared::{language, ui},
};

/// The option's text, as the catalog key of its label.
fn label_key(choice: LastTabClose) -> &'static str {
    match choice {
        LastTabClose::Ask => "settings.general.workspaces.choice_ask",
        LastTabClose::CloseWorkspace => "settings.general.workspaces.choice_close_workspace",
        LastTabClose::KeepOpen => "settings.general.workspaces.choice_keep_open",
    }
}

fn hint_key(choice: LastTabClose) -> &'static str {
    match choice {
        LastTabClose::Ask => "settings.general.workspaces.hint_ask",
        LastTabClose::CloseWorkspace => "settings.general.workspaces.hint_close_workspace",
        LastTabClose::KeepOpen => "settings.general.workspaces.hint_keep_open",
    }
}

impl SettingsView {
    pub(super) fn workspaces_section(&self, cx: &mut Context<Self>) -> Div {
        let choice = last_tab::choice(cx);
        let labels: Vec<String> = LastTabClose::ALL
            .iter()
            .map(|choice| language::text(cx, label_key(*choice)))
            .collect();
        section(
            IconName::LayoutDashboard,
            language::text(cx, "settings.general.workspaces.section"),
        )
        .child(control(
            language::text(cx, "settings.general.workspaces.last_tab_closes"),
            false,
            ui::segmented(
                "workspaces-last-tab",
                &labels,
                LastTabClose::ALL.iter().position(|c| *c == choice),
                cx.listener(|_, index: &usize, _, cx| {
                    last_tab::set_choice(LastTabClose::ALL[*index], cx);
                    cx.notify();
                }),
            ),
        ))
        .child(
            div()
                .pt_2()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, hint_key(choice))),
        )
    }
}
