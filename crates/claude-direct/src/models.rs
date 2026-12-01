//! The models and thinking levels this bridge reports to the app.

use serde_json::{Value, json};

/// Models Claude Code is asked for, with the window this app shows.
const MODELS: [(&str, &str, u64); 3] = [
    ("claude-opus-5-5", "Claude Opus 5.5", 200_000),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5", 200_000),
    ("claude-haiku-5-5", "Claude Haiku 5.5", 1_000_000),
];

pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";

/// Every level the app may offer, lowest first.
pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Pi's model object for `id`, named as given when the table doesn't know it.
pub fn model_object(id: &str) -> Value {
    let known = MODELS.iter().find(|(known, _, _)| *known == id);
    let (name, window) = match known {
        Some((_, name, window)) => (*name, *window),
        None => (id, 200_000),
    };
    json!({
        "id": id,
        "name": name,
        "api": "anthropic-messages",
        "provider": "anthropic",
        "baseUrl": "https://api.anthropic.com",
        "reasoning": true,
        "input": ["text", "image"],
        "contextWindow": window,
        "maxTokens": 32_000,
        "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0}
    })
}

/// The context window this app shows for `id`.
pub fn context_window(id: &str) -> u64 {
    MODELS
        .iter()
        .find(|(known, _, _)| *known == id)
        .map(|(_, _, window)| *window)
        .unwrap_or(200_000)
}

/// Every model Claude Code can be asked for.
pub fn known_models() -> Vec<Value> {
    MODELS.iter().map(|(id, _, _)| model_object(id)).collect()
}

/// Claude Code's `--effort` for a Pi thinking level; `off` and `minimal`
/// leave thinking to Claude Code's own default.
pub fn effort(level: &str) -> Option<&'static str> {
    match level {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}
