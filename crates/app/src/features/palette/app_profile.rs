//! zanagsu: the palette's app profile rows (ZANAGSU.md): a Claude Code tab
//! and switching to another app profile.

use gpui_kit::App;
use gpui_kit::assets::IconName;

use crate::shared::language;

use crate::features::app_profile;

use super::{PaletteAction, Row};

pub(super) fn rows(cx: &App) -> Vec<Row> {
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
        language::text(cx, "palette.app_profile.new_claude_tab"),
        language::text(cx, "palette.app_profile.new_claude_tab_detail").replace("{}", CLAUDE_KEYS),
        PaletteAction::NewClaudeTab,
    )];
    rows.extend(
        app_profile::available()
            .into_iter()
            .filter(|name| *name != active)
            .map(|name| {
                row(
                    IconName::RefreshCw,
                    language::text(cx, "palette.app_profile.switch").replace("{}", &name),
                    language::text(cx, "palette.app_profile.switch_detail")
                        .replacen("{}", &name, 1)
                        .replacen("{}", &active, 1),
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
