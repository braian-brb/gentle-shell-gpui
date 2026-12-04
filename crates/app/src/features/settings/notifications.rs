//! The Notifications section: Gentle Shell's `notifications.json`, shared
//! with the terminal.

use gentle_core::notifications;
use gpui_kit::assets::IconName;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::SettingsView;
use super::layout::{row, section};
use crate::{
    features::alerts,
    shared::{language, ui},
};

/// Key of the copy for each alert's switch.
fn alert_hint_key(alert: notifications::Alert) -> &'static str {
    match alert {
        notifications::Alert::TurnEnded => "settings.notifications.hint_turn_ended",
        notifications::Alert::NeedsYou => "settings.notifications.hint_needs_you",
        notifications::Alert::ContextHigh => "settings.notifications.hint_context_high",
    }
}

/// One Off/On row of the Notifications section.
fn alert_switch(
    id: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    hint: &'static str,
    dim: bool,
    change: impl Fn(bool) -> notifications::Change + 'static,
    cx: &mut Context<SettingsView>,
) -> Div {
    let label: SharedString = label.into();
    let toggle = vec![
        language::text(cx, "settings.toggle.off"),
        language::text(cx, "settings.toggle.on"),
    ];
    v_flex()
        .pt_2()
        .gap_0p5()
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(rems(120. / 16.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(if dim { ui::faint() } else { ui::muted() })
                        .child(label),
                )
                .child(ui::segmented(
                    id,
                    &toggle,
                    Some(usize::from(on)),
                    cx.listener(move |this, index: &usize, _, cx| {
                        this.set_notification(change(*index == 1), cx)
                    }),
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, hint)),
        )
}

/// Feedback for failed notification preference writes.
#[derive(Default)]
pub(super) struct NotificationUiState {
    pub(super) note: Option<String>,
}

impl SettingsView {
    /// Gentle Shell's notification policy, shared with the terminal.
    pub(super) fn notifications_section(&self, cx: &mut Context<Self>) -> Div {
        let policy = self.notification_policy();
        let enabled = policy.enabled();
        let mut card = section(
            IconName::Bell,
            language::text(cx, "settings.notifications.section"),
        )
        .child(row(
            language::text(cx, "settings.notifications.file"),
            policy.file.display().to_string(),
        ))
        .child(row(
            language::text(cx, "settings.notifications.context_threshold"),
            format!(
                "{:.0} % ({})",
                alerts::context_threshold(cx),
                language::text(cx, "settings.notifications.threshold_fixed_by_shell")
            ),
        ))
        .child(alert_switch(
            "alerts-enabled",
            language::text(cx, "settings.notifications.sounds"),
            enabled,
            "settings.notifications.sounds_hint",
            false,
            notifications::Change::Enabled,
            cx,
        ));
        for alert in notifications::Alert::ALL {
            let id = match alert {
                notifications::Alert::TurnEnded => "alert-turn-ended",
                notifications::Alert::NeedsYou => "alert-needs-you",
                notifications::Alert::ContextHigh => "alert-context-high",
            };
            card = card.child(alert_switch(
                id,
                language::text(cx, alert.label_key()),
                policy.sound(alert).is_some(),
                alert_hint_key(alert),
                !enabled,
                move |on| notifications::Change::Event(alert, on),
                cx,
            ));
        }
        let warning = match policy.state {
            notifications::FileState::Invalid => Some("settings.notifications.invalid"),
            notifications::FileState::Unreadable => Some("settings.notifications.unreadable"),
            notifications::FileState::Missing | notifications::FileState::Valid => None,
        };
        card.child(
            div()
                .pt_2()
                .text_xs()
                .text_color(ui::faint())
                .child(language::text(cx, "settings.notifications.note")),
        )
        .when_some(warning, |d, key| {
            d.child(
                div()
                    .text_xs()
                    .text_color(ui::warning())
                    .child(language::text(cx, key)),
            )
        })
        .when_some(self.notifications.note.clone(), |d, text| {
            d.child(div().text_xs().text_color(ui::danger()).child(text))
        })
    }
}
