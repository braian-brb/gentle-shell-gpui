//! Page composition for Configuration.
//!
//! Navigation selects a category; each page owns its content composition.
//! Interactive state, subscriptions and persistence continue to be handled by
//! the existing feature modules until their ownership can be migrated safely.

mod about;
mod agents;
mod appearance;
mod devices;
mod extensions;
mod general;
mod hotkeys;
mod integrations;
mod keyboard;
mod models;
mod notifications;
mod updates;

use super::{SettingsView, navigation::SettingsPage, snapshot::Snapshot};
use crate::shared::{language, ui};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;

impl SettingsView {
    /// Devices, Notifications, About and Keyboard (so `/hotkeys` opens at
    /// once) show without the configuration snapshot; Updates shows its
    /// changelog and General its bug report and diagnostics meanwhile; the
    /// rest once the configuration files are read (`snapshot`).
    pub(super) fn render_page(
        &self,
        page: SettingsPage,
        snapshot: Option<&Snapshot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Exhaustive dispatch keeps the category and its page in sync.
        // Only the selected page renders, so existing async actions remain
        // scoped to the selected configuration section.
        let sections: Div = match (page, snapshot) {
            (SettingsPage::Devices, _) => devices::render(self, cx),
            (SettingsPage::Notifications, _) => notifications::render(self, cx),
            (SettingsPage::About, _) => about::render(cx),
            (SettingsPage::Keyboard, _) => keyboard::render(self, cx),
            (SettingsPage::Updates, None) => v_flex().gap_3().child(self.changelog_section(cx)),
            (SettingsPage::General, None) => v_flex()
                .gap_3()
                .child(self.bug_report_section(cx))
                .child(self.diagnostics_section(cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(ui::muted())
                        .child(language::text(cx, "settings.reading_config")),
                ),
            (_, None) => return reading_configuration(cx),
            (SettingsPage::General, Some(snapshot)) => general::render(self, snapshot, cx),
            (SettingsPage::Appearance, Some(snapshot)) => appearance::render(self, snapshot, cx),
            (SettingsPage::Agents, Some(snapshot)) => agents::render(self, snapshot, cx),
            (SettingsPage::Models, Some(snapshot)) => models::render(self, snapshot, cx),
            (SettingsPage::Integrations, Some(snapshot)) => {
                integrations::render(self, snapshot, cx)
            }
            (SettingsPage::Updates, Some(snapshot)) => updates::render(self, snapshot, cx),
            (SettingsPage::Extensions, Some(snapshot)) => extensions::render(self, snapshot, cx),
        };
        ui::appear("settings-content", sections.p_4()).into_any_element()
    }
}

/// While the configuration files are read.
fn reading_configuration(cx: &App) -> AnyElement {
    h_flex()
        .p_6()
        .gap_2()
        .justify_center()
        .text_sm()
        .text_color(ui::muted())
        .child(Spinner::new().small().color(ui::accent()))
        .child(language::text(cx, "settings.reading"))
        .into_any_element()
}
