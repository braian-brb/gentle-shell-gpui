//! zanagsu: where a click on a helper opens it (Configuration › Agents):
//! its own tab (default) or the Agents window. Saved in the app's
//! `settings.json` (`helperOpen`).

use gpui_kit::{App, Global};
use serde_json::Value;

const SETTINGS_KEY: &str = "helperOpen";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelperOpen {
    #[default]
    Tab,
    Modal,
}

impl HelperOpen {
    pub const ALL: [HelperOpen; 2] = [HelperOpen::Tab, HelperOpen::Modal];

    pub fn label(self, cx: &App) -> String {
        crate::shared::language::text(
            cx,
            match self {
                HelperOpen::Tab => "settings.helper_open.tab",
                HelperOpen::Modal => "settings.helper_open.modal",
            },
        )
    }

    fn to_json(self) -> Value {
        Value::from(match self {
            HelperOpen::Tab => "tab",
            HelperOpen::Modal => "modal",
        })
    }

    fn from_json(value: &Value) -> Self {
        match value.as_str() {
            Some("modal") => HelperOpen::Modal,
            _ => HelperOpen::Tab,
        }
    }
}

struct HelperOpenChoice(HelperOpen);

impl Global for HelperOpenChoice {}

pub fn init(cx: &mut App) {
    let saved = crate::shared::themes::store_path()
        .and_then(|path| crate::shared::themes::read_key(&path, SETTINGS_KEY))
        .map(|value| HelperOpen::from_json(&value))
        .unwrap_or_default();
    cx.set_global(HelperOpenChoice(saved));
}

/// Without `init` (tests) a helper opens in the Agents window, as before.
pub fn choice(cx: &App) -> HelperOpen {
    cx.try_global::<HelperOpenChoice>()
        .map_or(HelperOpen::Modal, |c| c.0)
}

pub fn set_choice(choice: HelperOpen, cx: &mut App) {
    cx.set_global(HelperOpenChoice(choice));
    if let Some(path) = crate::shared::themes::store_path()
        && let Err(err) = crate::shared::themes::write_key(&path, SETTINGS_KEY, choice.to_json())
    {
        eprintln!("gentle-shell-gpui: could not save where helpers open: {err}");
    }
}

/// zanagsu: whether the zterm pane named `pane` runs the helper whose Agent
/// description is `description`. zterm-sigue.sh names a subagent's tab
/// `ag <description>`; a bare description also counts. Without this the
/// helper tab's own row had no dot and every row of the strip opened the
/// first child pane (recording 03/12 16:41).
pub fn pane_runs_helper(pane: &str, description: &str) -> bool {
    !description.is_empty()
        && (pane == description || pane.strip_prefix("ag ") == Some(description))
}

#[cfg(test)]
mod tests {
    use super::pane_runs_helper;

    #[test]
    fn a_helper_tab_is_found_by_its_description_with_or_without_the_ag_prefix() {
        let desc = "Desktop jobs row + autocompact";
        assert!(pane_runs_helper("ag Desktop jobs row + autocompact", desc));
        assert!(pane_runs_helper(desc, desc));
        assert!(!pane_runs_helper(
            "ag CC mod: background jobs on rule",
            desc
        ));
        assert!(!pane_runs_helper("ag ", ""));
    }
}
