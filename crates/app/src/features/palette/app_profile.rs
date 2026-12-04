//! zanagsu: the palette's app profile rows (ZANAGSU.md): a Claude Code tab
//! and switching to another app profile.

use gpui_kit::assets::IconName;

use crate::features::app_profile;

use super::{PaletteAction, Row};

pub(super) fn rows() -> Vec<Row> {
    let row = |icon, title: String, detail: String, action| Row {
        icon,
        title,
        meta: String::new(),
        detail,
        group: "Gentle Shell".to_string(),
        action,
        pending: false,
        workspace: None,
        current: false,
    };
    let active = app_profile::active().name;
    let mut rows = vec![row(
        IconName::SquareTerminal,
        "New Claude Code tab".into(),
        format!("claude in a terminal in the same folder ({CLAUDE_KEYS})"),
        PaletteAction::NewClaudeTab,
    )];
    rows.extend(
        app_profile::available()
            .into_iter()
            .filter(|name| *name != active)
            .map(|name| {
                row(
                    IconName::RefreshCw,
                    format!("Switch app profile: {name}"),
                    format!("Reopen the app with its {name} data (now {active})"),
                    PaletteAction::SwitchAppProfile(name),
                )
            }),
    );
    rows
}

const CLAUDE_KEYS: &str = if cfg!(target_os = "macos") {
    "⌥⌘C"
} else {
    "Ctrl+Alt+C"
};
