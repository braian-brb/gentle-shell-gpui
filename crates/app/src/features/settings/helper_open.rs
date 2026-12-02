//! zanagsu: Configuration › Agents › Helpers: where a click on a helper
//! (the rows over the composer, an Agent step in the chat) opens it.

use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::*;

use super::SettingsView;
use super::layout::section;
use crate::features::session::helper_open::{self, HelperOpen};
use crate::shared::ui;

impl SettingsView {
    pub(super) fn helper_open_section(&self, cx: &mut Context<Self>) -> Div {
        let current = helper_open::choice(cx);
        let labels = HelperOpen::ALL.map(HelperOpen::label);
        section(IconName::Bot, "Helpers")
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
                            .child("Click opens in"),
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
            .child(div().pt_2().text_xs().text_color(ui::faint()).child(
                match current {
                    HelperOpen::Tab => "A click on a helper (the rows over the composer, an Agent step in the chat) opens it as its own tab: its zterm pane when it runs in one, else a read-only chat tab.",
                    HelperOpen::Modal => "A click on a helper opens the Agents window on its Chat; \"Open in tab\" there still makes a tab.",
                },
            ))
            .child(div().text_xs().text_color(ui::faint()).child(
                "Saved in the app's settings.json (helperOpen).",
            ))
    }
}
