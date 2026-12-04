//! The design-token board (`docs/design-tokens.svg`): every built-in
//! theme's tokens as swatches over that theme's window, the contrast of its
//! text on the surfaces text sits on, and a strip of components built from
//! the tokens. The app resolves the colors (`ui::Palette::new`); this only
//! lays them out as a self-contained SVG, deterministic to the byte so a
//! test can tell when the committed board is stale.

use std::fmt::Write as _;

use crate::contrast::{AA_TEXT, AA_UI, Rgb, ratio};

/// One resolved color: `0xRRGGBB` and its alpha (0–1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swatch {
    pub rgb: u32,
    pub alpha: f32,
}

impl Swatch {
    /// From channels and alpha in 0–1, each channel rounded to a byte.
    pub fn from_unit(r: f32, g: f32, b: f32, a: f32) -> Self {
        let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u32;
        Self {
            rgb: (byte(r) << 16) | (byte(g) << 8) | byte(b),
            alpha: a.clamp(0., 1.),
        }
    }

    /// The alpha as a whole percent, as the board prints it.
    fn percent(self) -> u32 {
        (self.alpha * 100.).round() as u32
    }

    fn hex(self) -> String {
        format!("#{:06x}", self.rgb)
    }

    /// `#rrggbb`, or `#rrggbb 54%` when translucent.
    pub fn value(self) -> String {
        match self.percent() {
            100 => self.hex(),
            p => format!("{} {p}%", self.hex()),
        }
    }

    /// This color drawn over `below`.
    fn over(self, below: Rgb) -> Rgb {
        Rgb::hex(self.rgb).over(f64::from(self.alpha), below)
    }

    /// SVG paint for `attr` (`fill` or `stroke`), with its opacity when
    /// translucent.
    fn paint(self, attr: &str) -> String {
        match self.percent() {
            100 => format!(r#"{attr}="{}""#, self.hex()),
            _ => format!(
                r#"{attr}="{}" {attr}-opacity="{:.2}""#,
                self.hex(),
                self.alpha
            ),
        }
    }

    /// The same color at `alpha` of its own (a chip's tint).
    fn faded(self, alpha: f32) -> Self {
        Self {
            alpha: self.alpha * alpha,
            ..self
        }
    }
}

/// How a theme's surfaces take the Transparency and Opacity sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surfaces {
    Glass,
    /// `"solid": true`: opaque in the theme's own colors.
    Solid,
    /// True black large surfaces, opaque.
    Oled,
}

impl Surfaces {
    fn name(self) -> &'static str {
        match self {
            Self::Glass => "glass",
            Self::Solid => "solid",
            Self::Oled => "OLED",
        }
    }
}

/// The public tokens of `crate::shared::ui`, named as the functions are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub fg: Swatch,
    pub muted: Swatch,
    pub faint: Swatch,
    pub accent: Swatch,
    pub on_accent: Swatch,
    pub petal: Swatch,
    pub petal_active: Swatch,
    pub champagne: Swatch,
    pub info: Swatch,
    pub success: Swatch,
    pub danger: Swatch,
    pub warning: Swatch,
    pub purple: Swatch,
    pub teal: Swatch,
    pub panel: Swatch,
    pub surface: Swatch,
    pub surface_hover: Swatch,
    pub raised: Swatch,
    pub well: Swatch,
    pub screen_bg: Swatch,
    pub popover_bg: Swatch,
    pub backdrop: Swatch,
    pub border: Swatch,
    pub border_strong: Swatch,
    pub input: Swatch,
}

impl Tokens {
    /// The tokens in the board's columns, in a fixed order.
    fn groups(&self) -> [(&'static str, Vec<(&'static str, Swatch)>); 4] {
        [
            (
                "TEXT",
                vec![
                    ("fg", self.fg),
                    ("muted", self.muted),
                    ("faint", self.faint),
                    ("accent", self.accent),
                    ("on_accent", self.on_accent),
                    ("petal", self.petal),
                    ("petal_active", self.petal_active),
                    ("champagne", self.champagne),
                ],
            ),
            (
                "STATUS",
                vec![
                    ("info", self.info),
                    ("success", self.success),
                    ("danger", self.danger),
                    ("warning", self.warning),
                    ("purple", self.purple),
                    ("teal", self.teal),
                ],
            ),
            (
                "SURFACES",
                vec![
                    ("panel", self.panel),
                    ("surface", self.surface),
                    ("surface_hover", self.surface_hover),
                    ("raised", self.raised),
                    ("well", self.well),
                    ("screen_bg", self.screen_bg),
                    ("popover_bg", self.popover_bg),
                    ("backdrop", self.backdrop),
                ],
            ),
            (
                "LINES",
                vec![
                    ("border", self.border),
                    ("border_strong", self.border_strong),
                    ("input", self.input),
                ],
            ),
        ]
    }
}

/// One theme as the board draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeTokens {
    pub name: String,
    pub light: bool,
    pub surfaces: Surfaces,
    /// What shows through the glass, standing in for the desktop.
    pub backdrop: u32,
    /// The window's ground (`Palette::window_bg`).
    pub window: Swatch,
    pub tokens: Tokens,
}

/// One text color's contrast on one backing, as composited in the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contrast {
    pub ink: &'static str,
    pub backing: &'static str,
    pub ratio: f64,
    pub target: f64,
}

impl Contrast {
    pub fn passes(&self) -> bool {
        self.ratio >= self.target
    }

    /// The ratio cut (not rounded) to one decimal, so a failing 4.47 never
    /// reads as 4.5.
    fn shown(&self) -> String {
        format!("{:.1}:1", (self.ratio * 10.).floor() / 10.)
    }
}

impl ThemeTokens {
    /// The backings the board checks, composited as the app layers them:
    /// the pane on the window's ground, a card on the pane, the popover
    /// solid.
    fn backings(&self) -> [(&'static str, Rgb); 3] {
        let t = &self.tokens;
        let ground = self.window.over(Rgb::hex(self.backdrop));
        let pane = t.panel.over(ground);
        [
            ("panel", pane),
            ("surface", t.surface.over(pane)),
            ("popover_bg", t.popover_bg.over(pane)),
        ]
    }

    /// `fg`, `muted`, `faint` and `accent` on every backing, with the WCAG
    /// AA target each is held to.
    pub fn contrast(&self) -> Vec<Contrast> {
        let t = &self.tokens;
        let inks = [
            ("fg", t.fg, AA_TEXT),
            ("muted", t.muted, AA_TEXT),
            ("faint", t.faint, AA_UI),
            ("accent", t.accent, AA_TEXT),
        ];
        self.backings()
            .into_iter()
            .flat_map(|(backing, below)| {
                inks.map(|(ink, color, target)| Contrast {
                    ink,
                    backing,
                    ratio: ratio(color.over(below), below),
                    target,
                })
            })
            .collect()
    }
}

/// The Appearance sliders the board was resolved at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassValues {
    pub transparency: f32,
    pub blur: f32,
    pub opacity: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub glass: GlassValues,
    /// Where the glass values come from, after them in the header.
    pub glass_note: String,
    /// The command that rewrites the board.
    pub regenerate: String,
    pub themes: Vec<ThemeTokens>,
}

const WIDTH: u32 = 1000;
const MARGIN: u32 = 20;
const HEADER: u32 = 116;
const BAND: u32 = 522;
const GAP: u32 = 20;
const COLUMN: u32 = 240;
const ROW: u32 = 30;

const STYLE: &str = r#"text{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif;font-size:12px}.m{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:11px}.b{font-weight:600}.h{font-size:11px;font-weight:600;letter-spacing:.06em}.c{text-anchor:middle}.t{font-size:20px}.n{font-size:17px}.s{font-size:11px}"#;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// A `<text>` at a baseline, `class` and paint given, its content escaped.
fn text(out: &mut String, x: u32, y: u32, class: &str, paint: &str, content: &str) {
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(r#" class="{class}""#)
    };
    let _ = writeln!(
        out,
        r#"<text x="{x}" y="{y}"{class} {paint}>{}</text>"#,
        escape(content)
    );
}

/// A rounded `<rect>` with the given paint attributes.
fn rect(out: &mut String, (x, y, w, h): (u32, u32, u32, u32), radius: u32, paint: &str) {
    let _ = writeln!(
        out,
        r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{radius}" {paint}/>"#
    );
}

/// The whole board as an SVG document.
pub fn svg(board: &Board) -> String {
    let count = board.themes.len() as u32;
    let height = HEADER + GAP + count * (BAND + GAP);
    let mut out = String::new();
    let _ = writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{height}" viewBox="0 0 {WIDTH} {height}">"#
    );
    let _ = writeln!(out, "<style>{STYLE}</style>");
    rect(&mut out, (0, 0, WIDTH, height), 0, r##"fill="#0f0f12""##);
    header(&mut out, board);
    for (i, theme) in board.themes.iter().enumerate() {
        band(&mut out, theme, HEADER + GAP + i as u32 * (BAND + GAP));
    }
    out.push_str("</svg>\n");
    out
}

fn header(out: &mut String, board: &Board) {
    let g = board.glass;
    let (title, body, code) = (
        r##"class="b t" fill="#f4f4f6""##,
        r##"fill="#b4b4bc""##,
        r##"fill="#8c8c96""##,
    );
    let _ = writeln!(
        out,
        r#"<text x="{MARGIN}" y="34" {title}>Gentle Shell Desktop · design tokens</text>"#
    );
    text(
        out,
        MARGIN,
        58,
        "",
        body,
        &format!(
            "Glass: transparency {:.2}, blur {:.2}, opacity {:.2} ({}). Glass is shown over each theme's own background.",
            g.transparency, g.blur, g.opacity, board.glass_note
        ),
    );
    text(
        out,
        MARGIN,
        80,
        "",
        body,
        "Generated from the palette code (ui::Palette::new) and checked on every pull request, so it depicts the code at this commit. Regenerate with:",
    );
    text(out, MARGIN, 100, "m", code, &board.regenerate);
}

fn band(out: &mut String, theme: &ThemeTokens, top: u32) {
    let t = &theme.tokens;
    let x = MARGIN;
    let width = WIDTH - 2 * MARGIN;
    let (fg, muted, faint) = (
        t.fg.paint("fill"),
        t.muted.paint("fill"),
        t.faint.paint("fill"),
    );
    let _ = writeln!(out, "<g>");
    // The window: what shows through, then the glass.
    rect(
        out,
        (x, top, width, BAND),
        14,
        &format!(r##"fill="#{:06x}""##, theme.backdrop),
    );
    rect(out, (x, top, width, BAND), 14, &theme.window.paint("fill"));

    let mode = if theme.light { "light" } else { "dark" };
    let mut meta = format!(
        "{mode} · {} · window {}",
        theme.surfaces.name(),
        theme.window.value()
    );
    if theme.window.percent() < 100 {
        let _ = write!(meta, " over #{:06x}", theme.backdrop);
    }
    text(out, x + 20, top + 32, "b n", &fg, &theme.name);
    text(
        out,
        x + 20 + 10 * theme.name.chars().count() as u32 + 16,
        top + 32,
        "",
        &muted,
        &meta,
    );

    for (column, (title, tokens)) in t.groups().iter().enumerate() {
        let cx = x + 20 + column as u32 * COLUMN;
        text(out, cx, top + 60, "h", &faint, title);
        for (row, (name, color)) in tokens.iter().enumerate() {
            let ry = top + 70 + row as u32 * ROW;
            let edge = t.muted.faded(0.35).paint("stroke");
            rect(
                out,
                (cx, ry, 22, 22),
                5,
                &format!("{} {edge}", color.paint("fill")),
            );
            text(out, cx + 30, ry + 9, "b", &fg, name);
            text(out, cx + 30, ry + 22, "m", &muted, &color.value());
        }
    }

    contrast(out, theme, x + 20, top + 334);
    anatomy(out, t, x + 490, top + 334);
    let _ = writeln!(out, "</g>");
}

fn contrast(out: &mut String, theme: &ThemeTokens, x: u32, top: u32) {
    let t = &theme.tokens;
    text(
        out,
        x,
        top + 12,
        "h",
        &t.faint.paint("fill"),
        "CONTRAST · WCAG AA 4.5 (text), 3 (faint)",
    );
    let pairs = theme.contrast();
    for (i, (backing, below)) in theme.backings().into_iter().enumerate() {
        let tx = x + i as u32 * 152;
        let ty = top + 22;
        rect(
            out,
            (tx, ty, 142, 148),
            10,
            &format!(r##"fill="#{:06x}""##, below.to_hex()),
        );
        text(out, tx + 12, ty + 22, "b", &t.muted.paint("fill"), backing);
        let rows = pairs.iter().filter(|p| p.backing == backing);
        for (row, pair) in rows.enumerate() {
            let ink = match pair.ink {
                "fg" => t.fg,
                "muted" => t.muted,
                "faint" => t.faint,
                _ => t.accent,
            };
            let verdict = if pair.passes() { "AA" } else { "below AA" };
            text(
                out,
                tx + 12,
                ty + 50 + row as u32 * 26,
                "",
                &ink.paint("fill"),
                &format!("{} {} {verdict}", pair.ink, pair.shown()),
            );
        }
    }
}

fn anatomy(out: &mut String, t: &Tokens, x: u32, top: u32) {
    text(out, x, top + 12, "h", &t.faint.paint("fill"), "ANATOMY");
    let (fg, muted, faint) = (
        t.fg.paint("fill"),
        t.muted.paint("fill"),
        t.faint.paint("fill"),
    );
    rect(out, (x, top + 22, 450, 148), 10, &t.panel.paint("fill"));
    let cell = |i: u32| x + 10 + i * 110;
    let caption = |out: &mut String, i: u32, y: u32, name: &str| {
        text(out, cell(i) + 50, y, "c", &faint, name);
    };

    // Buttons and fields.
    let y = top + 36;
    let field = (100, 30);
    rect(
        out,
        (cell(0), y, field.0, field.1),
        7,
        &t.accent.paint("fill"),
    );
    text(
        out,
        cell(0) + 50,
        y + 19,
        "c b",
        &t.on_accent.paint("fill"),
        "Primary",
    );
    rect(
        out,
        (cell(1), y, field.0, field.1),
        7,
        &t.surface.paint("fill"),
    );
    text(out, cell(1) + 50, y + 19, "c", &fg, "Secondary");
    rect(
        out,
        (cell(2), y, field.0, field.1),
        7,
        &format!("{} {}", t.well.paint("fill"), t.input.paint("stroke")),
    );
    text(out, cell(2) + 10, y + 19, "", &faint, "Search…");
    rect(
        out,
        (cell(3), y, field.0, field.1),
        7,
        &format!(
            r#"{} {} stroke-width="2""#,
            t.well.paint("fill"),
            t.accent.paint("stroke")
        ),
    );
    text(out, cell(3) + 10, y + 19, "", &fg, "Focused");
    for (i, name) in ["primary", "secondary", "input", "focus ring"]
        .into_iter()
        .enumerate()
    {
        caption(out, i as u32, y + 46, name);
    }

    // Chip, card, user message, code well.
    let y = top + 96;
    let tall = (100, 46);
    rect(
        out,
        (cell(0) + 26, y + 13, 48, 20),
        6,
        &format!(
            "{} {}",
            t.accent.faded(0.12).paint("fill"),
            t.accent.faded(0.22).paint("stroke")
        ),
    );
    text(
        out,
        cell(0) + 50,
        y + 27,
        "c s",
        &t.accent.paint("fill"),
        "chip",
    );
    rect(
        out,
        (cell(1), y, tall.0, tall.1),
        10,
        &format!("{} {}", t.surface.paint("fill"), t.border.paint("stroke")),
    );
    text(out, cell(1) + 10, y + 19, "b", &fg, "Card");
    text(out, cell(1) + 10, y + 35, "", &muted, "muted body");
    rect(
        out,
        (cell(2), y, tall.0, tall.1),
        10,
        &t.raised.paint("fill"),
    );
    text(out, cell(2) + 10, y + 27, "", &fg, "User message");
    rect(
        out,
        (cell(3), y, tall.0, tall.1),
        7,
        &format!("{} {}", t.well.paint("fill"), t.border.paint("stroke")),
    );
    text(
        out,
        cell(3) + 10,
        y + 19,
        "m",
        &t.champagne.paint("fill"),
        "fn main()",
    );
    text(out, cell(3) + 10, y + 35, "m", &fg, "cargo test");
    for (i, name) in ["chip", "card", "raised", "well"].into_iter().enumerate() {
        caption(out, i as u32, y + 62, name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque(rgb: u32) -> Swatch {
        Swatch { rgb, alpha: 1. }
    }

    fn theme(window: Swatch, panel: Swatch) -> ThemeTokens {
        let any = opaque(0x808080);
        ThemeTokens {
            name: "Test <&> 'theme'".into(),
            light: false,
            surfaces: Surfaces::Glass,
            backdrop: 0x000000,
            window,
            tokens: Tokens {
                fg: opaque(0xffffff),
                muted: any,
                faint: any,
                accent: any,
                on_accent: any,
                petal: any,
                petal_active: any,
                champagne: any,
                info: any,
                success: any,
                danger: any,
                warning: any,
                purple: any,
                teal: any,
                panel,
                surface: Swatch { rgb: 0, alpha: 0. },
                surface_hover: any,
                raised: any,
                well: any,
                screen_bg: any,
                popover_bg: opaque(0xffffff),
                backdrop: any,
                border: any,
                border_strong: any,
                input: any,
            },
        }
    }

    #[test]
    fn swatch_rounds_channels_and_prints_alpha_only_when_translucent() {
        let c = Swatch::from_unit(1., 0.5, 0., 1.);
        assert_eq!(c.rgb, 0xff8000);
        assert_eq!(c.value(), "#ff8000");
        let glass = Swatch::from_unit(0.1, 0.1, 0.1, 0.54);
        assert_eq!(glass.value(), "#1a1a1a 54%");
        assert_eq!(
            glass.paint("fill"),
            r##"fill="#1a1a1a" fill-opacity="0.54""##
        );
        // An alpha that rounds to 100 % is painted opaque, as it is printed.
        assert_eq!(
            Swatch::from_unit(0., 0., 0., 0.999).paint("fill"),
            r##"fill="#000000""##
        );
    }

    #[test]
    fn contrast_is_measured_on_the_composited_backing() {
        // A half-white pane on a black window: text sits on mid gray, not
        // on the pane's own white.
        let t = theme(
            opaque(0x000000),
            Swatch {
                rgb: 0xffffff,
                alpha: 0.5,
            },
        );
        let pairs = t.contrast();
        let fg_on_panel = pairs
            .iter()
            .find(|p| p.ink == "fg" && p.backing == "panel")
            .unwrap();
        let gray = Rgb::hex(0xffffff).over(0.5, Rgb::hex(0));
        assert_eq!(fg_on_panel.ratio, ratio(Rgb::hex(0xffffff), gray));
        assert!(fg_on_panel.ratio < 5.);
        // White on the solid white popover: no contrast at all, and failing.
        let fg_on_popover = pairs
            .iter()
            .find(|p| p.ink == "fg" && p.backing == "popover_bg")
            .unwrap();
        assert_eq!(fg_on_popover.ratio, 1.);
        assert!(!fg_on_popover.passes());
        assert_eq!(pairs.len(), 12);
    }

    #[test]
    fn shown_ratio_never_rounds_a_failure_up_to_the_target() {
        let c = Contrast {
            ink: "fg",
            backing: "panel",
            ratio: 4.47,
            target: AA_TEXT,
        };
        assert_eq!(c.shown(), "4.4:1");
        assert!(!c.passes());
    }

    #[test]
    fn theme_names_are_escaped() {
        let board = Board {
            glass: GlassValues {
                transparency: 0.6,
                blur: 0.,
                opacity: 0.,
            },
            glass_note: "defaults".into(),
            regenerate: "make board".into(),
            themes: vec![theme(opaque(0), opaque(0))],
        };
        let svg = svg(&board);
        assert!(svg.contains("Test &lt;&amp;&gt; &apos;theme&apos;"));
        assert!(!svg.contains("<&>"));
        assert!(svg.contains("transparency 0.60, blur 0.00, opacity 0.00"));
    }
}
