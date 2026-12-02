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

    pub fn label(self) -> &'static str {
        match self {
            HelperOpen::Tab => "Tab",
            HelperOpen::Modal => "Agents window",
        }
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
