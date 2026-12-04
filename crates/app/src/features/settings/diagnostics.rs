//! The Diagnostics section: record what the app uses while a problem
//! happens, then show the file to attach to an issue; and the crash log,
//! once the app has left one.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::section;
use crate::{
    features::diagnostics,
    shared::{language, ui},
};

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl SettingsView {
    pub(super) fn diagnostics_section(&self, cx: &mut Context<Self>) -> Div {
        let running = diagnostics::recording(cx).map(file_name);
        let latest = diagnostics::latest();
        let crash_log = diagnostics::crash::path().filter(|path| path.is_file());
        let status = match (&running, &latest) {
            (Some(name), _) => h_flex()
                .gap_2()
                .text_color(ui::warning())
                .child(ui::pulse(div().size_2().rounded_full().bg(ui::warning())))
                .child(format!(
                    "{} {name}",
                    language::text(cx, "settings.general.diagnostics.recording_to")
                )),
            (None, Some(path)) => h_flex().text_color(ui::muted()).child(format!(
                "{} {}",
                language::text(cx, "settings.general.diagnostics.last_recording"),
                file_name(path)
            )),
            (None, None) => h_flex()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.general.diagnostics.none")),
        };
        let primary = if running.is_some() {
            Button::new("diagnostics-stop")
                .primary()
                .small()
                .icon(Icon::new(IconName::Square))
                .label(language::text(cx, "settings.general.diagnostics.stop"))
                .on_click(cx.listener(|_, _, _, cx| {
                    diagnostics::stop_recording(cx);
                    if let Some(path) = diagnostics::latest() {
                        cx.reveal_path(&path);
                    }
                    cx.notify();
                }))
        } else {
            Button::new("diagnostics-start")
                .ghost()
                .small()
                .icon(Icon::new(IconName::Play))
                .label(language::text(cx, "settings.general.diagnostics.start"))
                .on_click(cx.listener(|_, _, window, cx| {
                    if let Err(error) = diagnostics::start_recording(cx) {
                        window.push_notification(Notification::warning(error), cx);
                    }
                    cx.notify();
                }))
        };
        section(
            IconName::Activity,
            language::text(cx, "settings.general.diagnostics.section"),
        )
        .child(
            v_flex()
                .gap_2()
                .text_xs()
                .child(div().text_color(ui::faint()).child(language::text(
                    cx,
                    "settings.general.diagnostics.description",
                )))
                .child(status)
                .child(h_flex().gap_2().flex_wrap().child(primary).when_some(
                    latest.filter(|_| running.is_none()),
                    |row, path| {
                        row.child(
                            Button::new("diagnostics-show")
                                .ghost()
                                .small()
                                .icon(Icon::new(IconName::FolderOpen))
                                .label(language::text(cx, "settings.general.diagnostics.show_last"))
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        )
                    },
                ))
                .when_some(crash_log, |column, path| {
                    column
                        .child(div().text_color(ui::faint()).child(
                            "If the app closed by itself, its crash log says what failed: \
                             attach it too. Read it first, the error may quote text from \
                             the app.",
                        ))
                        .child(
                            h_flex().child(
                                Button::new("diagnostics-crash-log")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::FileText))
                                    .label("Show crash log")
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            ),
                        )
                }),
        )
    }
}
