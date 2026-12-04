//! The Agent UI section: how readily the agent shows generative UI
//! (`gentle_ui`), the app's own setting (`genui::mode`).

use gentle_core::genui::mode::Mode;
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::SettingsView;
use super::layout::section;
use crate::{
    features::genui,
    shared::{language, ui},
};

/// What the mode is called, as the catalog key of its label.
fn label_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Proactive => "settings.agents.agent_ui.choice_proactive",
        Mode::WhenAsked => "settings.agents.agent_ui.choice_when_asked",
        Mode::Off => "settings.agents.agent_ui.choice_off",
    }
}

/// What each mode does, as the catalog key of its hint.
fn hint_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Proactive => "settings.agents.agent_ui.hint_proactive",
        Mode::WhenAsked => "settings.agents.agent_ui.hint_when_asked",
        Mode::Off => "settings.agents.agent_ui.hint_off",
    }
}

impl SettingsView {
    pub(super) fn agent_ui_section(&self, cx: &mut Context<Self>) -> Div {
        let mode = genui::mode::mode(cx);
        let labels: Vec<String> = Mode::ALL
            .iter()
            .map(|choice| language::text(cx, label_key(*choice)))
            .collect();
        section(
            IconName::Shapes,
            language::text(cx, "settings.agents.agent_ui.section"),
        )
        .child(
            v_flex()
                .pt_1()
                .gap_1p5()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(rems(120. / 16.))
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(ui::muted())
                                .child(language::text(cx, "settings.agents.agent_ui.shows")),
                        )
                        .child(ui::segmented(
                            "agent-ui-mode",
                            &labels,
                            Mode::ALL.iter().position(|m| *m == mode),
                            cx.listener(|_, index: &usize, _, cx| {
                                genui::mode::set_mode(Mode::ALL[*index], cx);
                                cx.notify();
                            }),
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, hint_key(mode))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, "settings.agents.agent_ui.saved")),
                ),
        )
    }
}
