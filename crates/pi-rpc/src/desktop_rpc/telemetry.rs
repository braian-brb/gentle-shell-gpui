//! `get_telemetry` and `set_telemetry`: the anonymous-usage-telemetry
//! preference, read and written through gentle-ai, the owner of telemetry.
//! Both answers carry the same payload, with `toggle` and `locked` derived
//! by the server; this client never interprets `source` or `reason`.

use super::{DesktopRpcError, decode_data};
use serde::Deserialize;
use serde_json::{Value, json};

wire_enum! {
    /// The user's preference as the server derived it. `unset` is a fresh
    /// install that has no state yet.
    TelemetryToggle, "toggle" {
        On => "on",
        Off => "off",
        Unset => "unset",
    }
}

/// The decoded `get_telemetry` data, the `set_telemetry` answer and the
/// `telemetry_changed` payload. `enabled` is whether data is sent right now;
/// `toggle` and `locked` are the fields a UI follows. `source` and `reason`
/// are the owner's free text, passed through for display only.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Telemetry {
    pub enabled: bool,
    pub source: String,
    pub reason: String,
    pub toggle: TelemetryToggle,
    pub locked: bool,
}

impl Telemetry {
    pub(super) fn from_data(data: &Value) -> Result<Self, DesktopRpcError> {
        decode_data(data)
    }
}

/// The `set_telemetry` params: exactly `{ enabled }`.
pub(super) fn set_telemetry_params(enabled: bool) -> Value {
    json!({ "enabled": enabled })
}
