//! zanagsu: how wide an agent tab's conversation column is (Configuration ›
//! Appearance › Composer › Chat width), saved in the app's `settings.json`
//! as `chat_width`: a number (px at the default text size; the composer is
//! 40 narrower) or `"full"` (the whole pane). Edit it by hand for any width.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::{App, Context, Global, Length, Subscription, relative, rems};

pub const SETTINGS_KEY: &str = "chat_width";

/// The choices Configuration offers; `None` is the whole pane.
pub const CHOICES: [Option<f32>; 4] = [Some(760.), Some(960.), Some(1200.), None];
const DEFAULT: Option<f32> = Some(960.);
/// The composer sits this much inside the column (its side padding).
const COMPOSER_INSET: f32 = 40.;

/// 0 means the whole pane. Kept outside the global so the free layout
/// functions that draw a row can read it without a context.
static WIDTH: AtomicU32 = AtomicU32::new(960);

struct ChatWidthChoice;

impl Global for ChatWidthChoice {}

fn from_json(value: Option<&serde_json::Value>) -> Option<f32> {
    match value {
        Some(serde_json::Value::String(s)) if s == "full" => None,
        Some(v) => v
            .as_f64()
            .map(|n| (n as f32).clamp(480., 8000.))
            .or(DEFAULT),
        None => DEFAULT,
    }
}

fn store(width: Option<f32>) {
    WIDTH.store(width.map_or(0, |w| w as u32), Ordering::Relaxed);
}

/// Read the saved width.
pub fn init(cx: &mut App) {
    let saved = crate::shared::themes::store_path()
        .and_then(|path| crate::shared::themes::read_key(&path, SETTINGS_KEY));
    store(from_json(saved.as_ref()));
    cx.set_global(ChatWidthChoice);
}

/// The column's width in px at the default text size; `None` is the whole pane.
pub fn width() -> Option<f32> {
    match WIDTH.load(Ordering::Relaxed) {
        0 => None,
        w => Some(w as f32),
    }
}

/// The composer's widest width, as `width`.
pub fn composer_width() -> Option<f32> {
    width().map(|w| (w - COMPOSER_INSET).max(0.))
}

fn as_length(width: Option<f32>) -> Length {
    match width {
        Some(w) => rems(w / 16.).into(),
        None => relative(1.).into(),
    }
}

/// `max_w` for the conversation column.
pub fn column_max() -> Length {
    as_length(width())
}

/// `max_w` for the composer and the cards beside it.
pub fn composer_max() -> Length {
    as_length(composer_width())
}

/// Redraw `T` when the width changes: panes are cached views.
pub fn follow<T: 'static>(cx: &mut Context<T>) -> Subscription {
    cx.observe_global::<ChatWidthChoice>(|_, cx| cx.notify())
}

/// Choose and save the width.
pub fn set_width(width: Option<f32>, cx: &mut App) {
    store(width);
    cx.set_global(ChatWidthChoice);
    let value = width.map_or_else(|| "full".into(), |w| serde_json::json!(w as u32));
    if let Some(path) = crate::shared::themes::store_path()
        && let Err(err) = crate::shared::themes::write_key(&path, SETTINGS_KEY, value)
    {
        eprintln!("gentle-shell-gpui: could not save the chat width: {err}");
    }
}
