//! Interface language for Configuration › Appearance: which language the app's
//! own text is drawn in. The choice lives in `shared::language`.
//!
//! The selector shows every language named in its own language, in the order
//! `gentle_core::locale::LANGUAGES` lists them: English first, then the
//! additional languages, Spanish first among them.

use gentle_core::locale::LANGUAGES;
use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::*;

use super::SettingsView;
use super::layout::section;
use crate::shared::{language, ui};

impl SettingsView {
    pub(super) fn language_section(&self, cx: &mut Context<Self>) -> Div {
        let current = language::code(cx);
        let labels: Vec<&'static str> = LANGUAGES.iter().map(|each| each.name()).collect();
        section(
            IconName::Globe,
            language::text(cx, "settings.language.section"),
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
                        .child(language::text(cx, "settings.language.title")),
                )
                .child(ui::segmented(
                    "interface-language",
                    &labels,
                    LANGUAGES.iter().position(|each| each.code() == current),
                    cx.listener(|_, index: &usize, _, cx| {
                        language::set_language(LANGUAGES[*index].code(), cx);
                        cx.notify();
                    }),
                )),
        )
        .child(
            div()
                .pt_2()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.language.description")),
        )
    }
}
