//! The Water reminder section: on or off, how often, and a preview.

use gentle_core::hydration::{INTERVALS, Reminder};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::SettingsView;
use super::layout::{control, section};
use crate::{
    features::hydration,
    shared::{language, ui},
};

impl SettingsView {
    pub(super) fn hydration_section(&self, cx: &mut Context<Self>) -> Div {
        let reminder = hydration::reminder(cx);
        let toggle = vec![
            language::text(cx, "settings.toggle.off"),
            language::text(cx, "settings.toggle.on"),
        ];
        let every: Vec<String> = INTERVALS
            .iter()
            .map(|minutes| hydration::label(cx, *minutes))
            .collect();
        let set = |change: fn(Reminder, usize) -> Reminder| {
            move |_: &mut Self, index: &usize, _: &mut Window, cx: &mut Context<Self>| {
                hydration::set(change(hydration::reminder(cx), *index), cx);
                cx.notify();
            }
        };
        section(
            IconName::Droplets,
            language::text(cx, "settings.notifications.hydration.section"),
        )
        .child(control(
            language::text(cx, "settings.notifications.hydration.reminder"),
            false,
            ui::segmented(
                "hydration-enabled",
                &toggle,
                Some(usize::from(reminder.enabled)),
                cx.listener(set(|r, index| Reminder {
                    enabled: index == 1,
                    ..r
                })),
            ),
        ))
        .child(control(
            language::text(cx, "settings.notifications.hydration.every"),
            !reminder.enabled,
            ui::segmented(
                "hydration-every",
                &every,
                INTERVALS.iter().position(|m| *m == reminder.every_minutes),
                cx.listener(set(|r, index| Reminder {
                    every_minutes: INTERVALS[index],
                    ..r
                })),
            ),
        ))
        .child(
            v_flex()
                .pt_2()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(ui::faint())
                        .child(language::text(cx, "settings.notifications.hydration.hint")),
                )
                .child(
                    h_flex().child(
                        Button::new("hydration-preview")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Droplets))
                            .label(language::text(
                                cx,
                                "settings.notifications.hydration.show_now",
                            ))
                            .on_click(|_, _, cx| hydration::show(cx)),
                    ),
                ),
        )
    }
}
