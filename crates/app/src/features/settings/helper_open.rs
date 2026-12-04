//! zanagsu: Configuration › Agents › Helpers: where a click on a helper
//! (the rows over the composer, an Agent step in the chat) opens it.

use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::*;

use super::SettingsView;
use super::layout::section;
use crate::features::session::helper_open::{self, HelperOpen};
use crate::shared::{language, ui};

impl SettingsView {
    pub(super) fn helper_open_section(&self, cx: &mut Context<Self>) -> Div {
        let current = helper_open::choice(cx);
        let labels = HelperOpen::ALL.map(|choice| choice.label(cx));
        section(
            IconName::Bot,
            language::text(cx, "session.activity.helpers"),
        )
        .child(
            h_flex()
                .pt_2()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .w(rems(120. / 16.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "settings.helper_open.click_opens_in")),
                )
                .child(ui::segmented(
                    "helper-open",
                    &labels,
                    HelperOpen::ALL.iter().position(|c| *c == current),
                    cx.listener(|_, index: &usize, _, cx| {
                        helper_open::set_choice(HelperOpen::ALL[*index], cx);
                        cx.notify();
                    }),
                )),
        )
        .child(
            div()
                .pt_2()
                .text_xs()
                .text_color(ui::faint())
                .child(match current {
                    HelperOpen::Tab => language::text(cx, "settings.helper_open.tab_detail"),
                    HelperOpen::Modal => language::text(cx, "settings.helper_open.modal_detail"),
                }),
        )
        .child(
            div()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.helper_open.saved_in")),
        )
    }
}
