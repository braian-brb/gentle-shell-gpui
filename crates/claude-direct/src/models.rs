//! The models and thinking levels this bridge reports to the app.
//!
//! The model list has a module of its own (`catalog.rs`, fed by the user's
//! config file); this only adds what the app asks for around it.

use serde_json::Value;

/// The model a tab starts with when the app names none.
pub fn default_model() -> String {
    crate::catalog::default_model()
}

/// Every level the app may offer, lowest first.
pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Pi's model object for `id`, with the backend it rides on.
pub fn model_object(id: &str) -> Value {
    crate::catalog::catalog().entry(id).object()
}

/// Every model Claude Code can be asked for, grouped by provider as the file
/// lists them.
pub fn known_models() -> Vec<Value> {
    crate::catalog::catalog().objects()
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
