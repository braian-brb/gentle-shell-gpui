//! Whether the active theme's decorations show: its sky, picture, scene and
//! picture effects behind the panes. Hidden keeps the theme's colors and
//! drops the rest; saved as `themeDecorations` in the app's `settings.json`.

use serde_json::Value;

/// The `themeDecorations` key of the app's settings file.
pub const KEY: &str = "themeDecorations";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeDecorations {
    /// The theme's backdrop draws behind the panes.
    #[default]
    Shown,
    /// Only the theme's colors: no backdrop, and no scene running.
    Hidden,
}

impl ThemeDecorations {
    pub const ALL: [ThemeDecorations; 2] = [ThemeDecorations::Shown, ThemeDecorations::Hidden];

    /// What the settings file calls it.
    fn id(self) -> &'static str {
        match self {
            ThemeDecorations::Shown => "shown",
            ThemeDecorations::Hidden => "hidden",
        }
    }

    /// The saved value: `"hidden"` hides them; anything else, or nothing,
    /// shows them, so a mistyped value never hides what the theme draws.
    pub fn from_json(value: Option<&Value>) -> Self {
        match value.and_then(Value::as_str) {
            Some(text) if text.eq_ignore_ascii_case(ThemeDecorations::Hidden.id()) => {
                ThemeDecorations::Hidden
            }
            _ => ThemeDecorations::Shown,
        }
    }

    pub fn to_json(self) -> Value {
        Value::String(self.id().to_string())
    }

    pub fn shown(self) -> bool {
        self == ThemeDecorations::Shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_hidden_hides_them_and_it_round_trips() {
        assert_eq!(ThemeDecorations::from_json(None), ThemeDecorations::Shown);
        assert_eq!(
            ThemeDecorations::from_json(Some(&json!("Hidden"))),
            ThemeDecorations::Hidden
        );
        // Unknown or mistyped values keep the theme as it was made.
        for value in [json!(false), json!(true), json!("off"), json!(null)] {
            assert_eq!(
                ThemeDecorations::from_json(Some(&value)),
                ThemeDecorations::Shown
            );
        }
        for choice in ThemeDecorations::ALL {
            assert_eq!(ThemeDecorations::from_json(Some(&choice.to_json())), choice);
        }
    }
}
