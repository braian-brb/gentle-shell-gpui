//! Desktop theme, window appearance and terminal appearance (read only).

use gpui_kit::assets::IconName;
use gpui_kit::component::v_flex;
use gpui_kit::*;

use super::super::{
    SettingsView,
    layout::{or_dash, row, section},
    snapshot::Snapshot,
};
use crate::shared::{language, ui};

pub(super) fn render(
    view: &SettingsView,
    snapshot: &Snapshot,
    cx: &mut Context<SettingsView>,
) -> Div {
    let default_theme = language::text(cx, "settings.appearance.terminal.default");
    let banner = snapshot
        .banner
        .as_ref()
        .map(|banner| super::super::snapshot::describe_banner(banner, cx))
        .unwrap_or_else(|| language::text(cx, "settings.appearance.terminal.banner_default"));
    v_flex()
        .gap_3()
        .child(view.interface_section(cx))
        .child(view.language_section(cx))
        .child(view.input_style_section(cx))
        .child(view.todo_style_section(cx))
        .child(
            div()
                .id("theme-drop")
                .rounded_xl()
                .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(ui::surface_hover()))
                .on_drop(
                    cx.listener(|this, paths: &ExternalPaths, _, cx| this.theme_drop(paths, cx)),
                )
                .child(view.theme_section(cx)),
        )
        .child(
            section(
                IconName::SquareTerminal,
                language::text(cx, "settings.appearance.terminal.section"),
            )
            .child(row(
                language::text(cx, "settings.appearance.terminal.theme"),
                or_dash(&snapshot.theme, &default_theme),
            ))
            .child(row(
                language::text(cx, "settings.appearance.terminal.banner"),
                banner,
            ))
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(ui::faint())
                    .child(language::text(cx, "settings.appearance.terminal.note")),
            ),
        )
}
