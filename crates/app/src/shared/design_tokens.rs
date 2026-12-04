//! `docs/design-tokens.svg`, built from the palette the app paints with: each
//! Gentle Shell theme embedded in the catalog through `ui::Palette::new`,
//! laid out by `gentle_core::design_board`. The test fails while the
//! committed board differs from what the code resolves today.

use gentle_core::design_board::{self, Board, GlassValues, Surfaces, Swatch, ThemeTokens, Tokens};
use gpui_kit::Hsla;

use crate::shared::themes::{self, Glass, Source, Theme};
use crate::shared::ui::Palette;

/// The glass the board is resolved at: the macOS and Windows defaults
/// (`Glass::DEFAULT` there; Linux starts nearly solid), fixed so the board
/// is the same whichever OS generates it.
const GLASS: Glass = Glass {
    transparency: 0.6,
    blur: 0.,
    opacity: 0.,
};

const REGENERATE: &str =
    "UPDATE_DESIGN_TOKENS=1 cargo test -p gentle-shell-gpui --bin gentle-shell-gpui design_tokens";

const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/design-tokens.svg");

fn swatch(c: Hsla) -> Swatch {
    let c = gpui_kit::Rgba::from(c);
    Swatch::from_unit(c.r, c.g, c.b, c.a)
}

/// `theme`'s tokens, each read from the `Palette` field its `ui` function
/// returns.
fn theme_tokens(theme: &Theme) -> ThemeTokens {
    let p = Palette::new(theme, GLASS);
    ThemeTokens {
        name: theme.name.clone(),
        light: p.light,
        surfaces: if theme.oled {
            Surfaces::Oled
        } else if theme.solid {
            Surfaces::Solid
        } else {
            Surfaces::Glass
        },
        backdrop: theme.bg,
        window: swatch(p.window_bg),
        tokens: Tokens {
            fg: swatch(p.fg),
            muted: swatch(p.muted),
            faint: swatch(p.faint),
            accent: swatch(p.accent),
            on_accent: swatch(p.on_accent),
            petal: swatch(p.accent),
            petal_active: swatch(p.accent_active),
            champagne: swatch(p.champagne),
            info: swatch(p.info),
            success: swatch(p.success),
            danger: swatch(p.danger),
            warning: swatch(p.warning),
            purple: swatch(p.purple),
            teal: swatch(p.teal),
            panel: swatch(p.panel),
            surface: swatch(p.surface),
            surface_hover: swatch(p.surface_hover),
            raised: swatch(p.raised),
            well: swatch(p.well),
            screen_bg: swatch(p.screen),
            popover_bg: swatch(p.popover),
            backdrop: swatch(p.backdrop),
            border: swatch(p.border),
            border_strong: swatch(p.border_strong),
            input: swatch(p.input),
        },
    }
}

/// The board for the embedded Gentle Shell themes, in catalog order.
fn board_svg() -> String {
    let themes = themes::load_catalog(Vec::new(), Vec::new())
        .iter()
        .filter(|t| t.source == Source::Gentle)
        .map(theme_tokens)
        .collect();
    design_board::svg(&Board {
        glass: GlassValues {
            transparency: GLASS.transparency,
            blur: GLASS.blur,
            opacity: GLASS.opacity,
        },
        glass_note: "the macOS and Windows defaults; Linux starts at 0.15".to_string(),
        regenerate: REGENERATE.to_string(),
        themes,
    })
}

mod tests {
    use super::*;

    #[test]
    fn board_is_current() {
        let fresh = board_svg();
        if std::env::var_os("UPDATE_DESIGN_TOKENS").is_some() {
            std::fs::write(PATH, &fresh).expect("write docs/design-tokens.svg");
            return;
        }
        // A Windows checkout may turn the file's line endings into CRLF.
        let committed = std::fs::read_to_string(PATH)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            committed == fresh,
            "docs/design-tokens.svg is stale (the palette or the board changed). Regenerate it with:\n  {REGENERATE}"
        );
    }

    /// The board shows the glass people get out of the box; on Linux the
    /// default is lower on purpose, so only the other systems can check it.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn board_glass_is_the_default() {
        assert_eq!(GLASS, Glass::DEFAULT);
    }
}
