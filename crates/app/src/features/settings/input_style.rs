//! Input style and conversation width for Configuration → Appearance: how
//! every agent tab's composer looks and how wide the conversation gets. The
//! choices live in `session::input_style` and `session::chat_width`.

use gentle_core::chat_width::ChatWidth;
use gentle_core::input_style::InputStyle;
use gpui_kit::assets::IconName;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{section, setting};
use crate::features::session::{chat_width, input_style};
use crate::shared::{language, ui};

/// What each style is called, as the catalog key of its label.
fn label_key(style: InputStyle) -> &'static str {
    match style {
        InputStyle::Card => "settings.appearance.composer.choice_card",
        InputStyle::Bar => "settings.appearance.composer.choice_bar",
        InputStyle::Prompt => "settings.appearance.composer.choice_prompt",
        InputStyle::Pill => "settings.appearance.composer.choice_pill",
        InputStyle::Soft => "settings.appearance.composer.choice_soft",
    }
}

/// One line under the choice, as the catalog key of its summary.
fn summary_key(style: InputStyle) -> &'static str {
    match style {
        InputStyle::Card => "settings.appearance.composer.summary_card",
        InputStyle::Bar => "settings.appearance.composer.summary_bar",
        InputStyle::Prompt => "settings.appearance.composer.summary_prompt",
        InputStyle::Pill => "settings.appearance.composer.summary_pill",
        InputStyle::Soft => "settings.appearance.composer.summary_soft",
    }
}

impl SettingsView {
    pub(super) fn input_style_section(&self, cx: &mut Context<Self>) -> Div {
        let current = input_style::style(cx);
        let labels: Vec<String> = InputStyle::ALL
            .iter()
            .map(|style| language::text(cx, label_key(*style)))
            .collect();
        section(
            IconName::MessageSquare,
            language::text(cx, "settings.appearance.composer.section"),
        )
        .child(setting(
            language::text(cx, "settings.appearance.composer.input_style"),
            Some(language::text(cx, summary_key(current)).into()),
            ui::segmented(
                "input-style",
                &labels,
                InputStyle::ALL.iter().position(|s| *s == current),
                cx.listener(|_, index: &usize, _, cx| {
                    input_style::set_style(InputStyle::ALL[*index], cx);
                    cx.notify();
                }),
            ),
        ))
        .child(self.chat_width_row(cx))
    }

    /// Conversation width: the centered reading column, or the pane's.
    fn chat_width_row(&self, cx: &mut Context<Self>) -> Div {
        let current = chat_width::width(cx);
        let labels = [
            language::text(cx, "settings.appearance.composer.width_reading"),
            language::text(cx, "settings.appearance.composer.width_full"),
        ];
        let summary = match current {
            ChatWidth::Reading => "settings.appearance.composer.width_summary_reading",
            ChatWidth::Full => "settings.appearance.composer.width_summary_full",
        };
        setting(
            language::text(cx, "settings.appearance.composer.width"),
            Some(language::text(cx, summary).into()),
            ui::segmented(
                "chat-width",
                &labels,
                ChatWidth::ALL.iter().position(|w| *w == current),
                cx.listener(|_, index: &usize, _, cx| {
                    chat_width::set_width(ChatWidth::ALL[*index], cx);
                    cx.notify();
                }),
            ),
        )
        .child(self.chat_width_row(cx)) // zanagsu
    }
}

// zanagsu: Chat width, on its own row of the Composer section.
impl SettingsView {
    fn chat_width_row(&self, cx: &mut Context<Self>) -> Div {
        use crate::features::session::chat_width;
        let current = chat_width::width();
        let labels: Vec<String> = chat_width::CHOICES
            .iter()
            .map(|w| match w {
                Some(w) => format!("{}", *w as u32),
                None => language::text(cx, "settings.appearance.composer.chat_width_full"),
            })
            .collect();
        h_flex()
            .pt_3()
            .gap_3()
            .items_center()
            .child(
                div()
                    .w(rems(120. / 16.))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(ui::muted())
                    .child(language::text(
                        cx,
                        "settings.appearance.composer.chat_width",
                    )),
            )
            .child(ui::segmented(
                "chat-width",
                &labels,
                chat_width::CHOICES.iter().position(|w| *w == current),
                cx.listener(|_, index: &usize, _, cx| {
                    chat_width::set_width(chat_width::CHOICES[*index], cx);
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(
                        cx,
                        "settings.appearance.composer.chat_width_hint",
                    )),
            )
    }
}
