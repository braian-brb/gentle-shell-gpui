//! One declaration for each binding and its user-facing shortcut row.
//! Context-specific bindings stay with their owning features.

use crate::shared::language;
use gentle_core::keymap::shortcut_text_key;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Shortcut {
    pub group: &'static str,
    pub label: &'static str,
    pub keys: &'static str,
}

impl Shortcut {
    pub fn display(self) -> String {
        let mut rest = self.keys;
        let mut parts = Vec::new();
        while let Some((modifier, key)) = rest.split_once('-') {
            let name = match modifier {
                "cmd" => "Cmd",
                "ctrl" => "Ctrl",
                "shift" => "Shift",
                "alt" => "Alt",
                _ => break,
            };
            parts.push(name.to_owned());
            rest = key;
        }
        parts.push(match rest {
            "escape" => "Esc".into(),
            "backspace" => "Backspace".into(),
            "delete" => "Delete".into(),
            "insert" => "Insert".into(),
            "enter" => "Enter".into(),
            "tab" => "Tab".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "pageup" => "Page Up".into(),
            "pagedown" => "Page Down".into(),
            key => key.to_ascii_uppercase(),
        });
        parts.join("+")
    }

    /// Its title in the interface language; the English `label` is the
    /// shortcut's name in code and the fallback.
    pub fn title(self, cx: &gpui_kit::App) -> String {
        language::text_or(cx, &shortcut_text_key(self.label), self.label)
    }

    /// Whether every word of `query` is in the row (its group, its English
    /// label, the `title` it is shown under, its keys), ignoring case: a
    /// search in either language finds it.
    pub fn matches_titled(self, title: &str, query: &str) -> bool {
        let text = format!(
            "{} {} {} {} {}",
            self.group,
            self.label,
            title,
            self.keys,
            self.display()
        )
        .to_lowercase();
        query
            .split_whitespace()
            .all(|word| text.contains(&word.to_lowercase()))
    }
}

/// Generate the actual bindings and the searchable catalog from the same
/// key expressions. An empty label hides an alternative spelling of a key.
macro_rules! define_shortcuts {
    ($bind:ident, $catalog:ident; $(
        $(#[$attr:meta])*
        ($group:literal, $label:literal, $key:expr, $action:expr, $context:expr)
    ),* $(,)?) => {
        pub(crate) fn $bind(cx: &mut gpui_kit::App) {
            cx.bind_keys([
                $(
                    $(#[$attr])*
                    gpui_kit::KeyBinding::new($key, $action, $context),
                )*
            ]);
        }

        pub(crate) fn $catalog() -> Vec<$crate::app::shortcuts::Shortcut> {
            [
                $(
                    $(#[$attr])*
                    $crate::app::shortcuts::Shortcut {
                        group: $group,
                        label: $label,
                        keys: $key,
                    },
                )*
            ]
            .into_iter()
            .filter(|shortcut| !shortcut.label.is_empty())
            .collect()
        }
    };
}

pub(crate) use define_shortcuts;

pub(crate) fn catalog() -> Vec<Shortcut> {
    let mut rows = super::shortcut_catalog();
    rows.extend(crate::features::files::tree_shortcuts());
    rows.extend(crate::features::files::FileView::shortcut_catalog());
    rows.extend(crate::features::canvas::shortcut_catalog());
    rows.extend(crate::features::terminal::shortcut_catalog());
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_search_use_the_actual_platform_binding() {
        let rows = catalog();
        let row = rows
            .iter()
            .find(|row| row.label == "New agent tab")
            .unwrap();
        assert_eq!(
            row.display(),
            if cfg!(target_os = "macos") {
                "Cmd+T"
            } else {
                "Ctrl+T"
            }
        );
        assert!(row.matches_titled(row.label, "agent tab"));
        assert!(row.matches_titled(row.label, &row.display()));
        assert!(!row.matches_titled(row.label, "no-such-shortcut"));
        let minus = rows.iter().find(|row| row.label == "Zoom out").unwrap();
        assert!(minus.display().ends_with("+-"));
        let next_space = rows
            .iter()
            .find(|row| row.label == "Next workspace")
            .unwrap();
        assert_eq!(
            next_space.display(),
            if cfg!(target_os = "macos") {
                "Ctrl+Cmd+]"
            } else {
                "Ctrl+Alt+Page Down"
            }
        );
        assert!(rows.iter().any(|row| row.group == "File explorer"));
        assert!(rows.iter().any(|row| row.group == "Canvas"));
    }

    /// Every shortcut row has a title in each language, found by a key made
    /// from its English label (which stays the fallback), and no two labels
    /// share a key.
    #[test]
    fn every_shortcut_title_exists_in_both_languages() {
        let texts = gentle_core::locale::Catalog::builtin();
        let mut keys = std::collections::BTreeMap::new();
        for row in catalog() {
            let key = shortcut_text_key(row.label);
            assert_eq!(texts.lookup("en", &key), Some(row.label), "{key}");
            assert!(
                texts.lookup("es", &key).is_some_and(|t| !t.is_empty()),
                "`{key}` has no Spanish title"
            );
            assert_eq!(keys.insert(key, row.label).unwrap_or(row.label), row.label);
        }
        let key = shortcut_text_key("Dismiss, or press twice to stop the response");
        assert_eq!(
            texts.lookup("es", &key),
            Some("Descartar, o pulsa dos veces para detener la respuesta")
        );
    }

    /// A search finds a row by its English label and by its title.
    #[test]
    fn a_search_matches_the_title_and_the_english_label() {
        let rows = catalog();
        let row = rows.iter().find(|r| r.label == "Save file").unwrap();
        assert!(row.matches_titled("Guardar archivo", "guardar"));
        assert!(row.matches_titled("Guardar archivo", "save"));
        assert!(!row.matches_titled("Guardar archivo", "cerrar"));
    }
}
