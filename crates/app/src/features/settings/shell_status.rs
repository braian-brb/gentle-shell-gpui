//! Gentle Shell's own status (`get_status`): the facts `/gentle:status`
//! prints for this project (persona, the `gentle-ai` dev-binary override,
//! managed assets, model routing) and whether it warns, shown in General ›
//! Gentle Shell. Read from the active agent tab's Shell when it advertises
//! the method; any other Shell shows no status, as before.

use pi_rpc::desktop_rpc::{
    AssetStatus, DesktopMethod, DevBinaryState, ModelConfigPresence, RoutingState, ShellStatus,
    StatusSeverity,
};

use super::SettingsView;
use crate::features::session::{ReadFailure, ReadOutcome, ReadRequest, ReadSupport, ReadTicket};
use gpui_kit::Context;

/// The status last answered, and the read in flight.
#[derive(Default)]
pub(super) struct ShellStatusRead {
    pub(super) status: Option<ShellStatus>,
    pending: Option<ReadTicket>,
    /// Asked while the tab was still starting (or its Shell restarted
    /// before answering): asked again once the tab decides.
    awaiting: bool,
}

impl SettingsView {
    /// Ask the active agent tab's Gentle Shell for its status. A Shell that
    /// does not advertise `get_status` is never asked, and nothing shows.
    pub(super) fn ask_shell_status(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.shell_status.pending.is_some() {
            return;
        }
        match session.read(cx).read_support(DesktopMethod::GetStatus) {
            ReadSupport::Rpc => {}
            ReadSupport::NotReady => {
                self.shell_status.awaiting = true;
                return;
            }
            ReadSupport::Legacy => {
                self.shell_status.awaiting = false;
                self.shell_status.status = None;
                return;
            }
        }
        self.shell_status.awaiting = false;
        if let Ok(ticket) = session.update(cx, |session, cx| session.read(ReadRequest::Status, cx))
        {
            self.shell_status.pending = Some(ticket);
        }
    }

    /// The tab changed: ask once it is ready, or take the answer once it
    /// arrived. A refusal (`status_unavailable`) or failure shows nothing.
    pub(super) fn shell_status_changed(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.shell_status.pending else {
            if self.shell_status.awaiting {
                self.ask_shell_status(cx);
            }
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        let Some(outcome) = session.update(cx, |session, _| session.take_read(ticket)) else {
            return;
        };
        self.shell_status.pending = None;
        match outcome {
            ReadOutcome::Status(status) => self.shell_status.status = Some(status),
            ReadOutcome::Failed(ReadFailure::Dropped) => self.shell_status.awaiting = true,
            _ => self.shell_status.status = None,
        }
        cx.notify();
    }
}

/// Whether the status warns, as `/gentle:status` would.
pub(super) fn warns(status: &ShellStatus) -> bool {
    status.severity == StatusSeverity::Warning
}

/// The status rows, in `/gentle:status`'s order. `text` is the interface
/// language's text for a key.
pub(super) fn status_rows(
    status: &ShellStatus,
    text: &dyn Fn(&'static str) -> String,
) -> Vec<(String, String)> {
    let dev_binary = match (status.dev_binary.state, &status.dev_binary.sha256_prefix) {
        (DevBinaryState::Inactive, _) => text("settings.general.status.dev_not_overridden"),
        (DevBinaryState::Active, Some(prefix)) => format!(
            "{} (sha256 {prefix}…)",
            text("settings.general.status.dev_override")
        ),
        (DevBinaryState::Active, None) => text("settings.general.status.dev_override"),
        (DevBinaryState::Invalid, _) => text("settings.general.status.dev_unusable"),
    };
    let models = format!(
        "models.json {} · routing {}",
        match status.model_config.global {
            ModelConfigPresence::Present => text("settings.general.status.present"),
            ModelConfigPresence::Missing => text("settings.general.status.missing"),
        },
        match status.model_config.routing {
            RoutingState::Valid => text("settings.general.status.valid"),
            RoutingState::Invalid => text("settings.general.status.invalid"),
            RoutingState::Missing => text("settings.general.status.not_saved"),
        }
    );
    vec![
        (
            text("settings.general.status.persona"),
            status.persona.clone(),
        ),
        (text("settings.general.status.dev_binary"), dev_binary),
        (
            text("settings.general.status.delegation_assets"),
            assets("delegation", &status.assets.delegation, text),
        ),
        (
            text("settings.general.status.review_assets"),
            assets("review", &status.assets.review, text),
        ),
        (text("settings.general.status.models"), models),
    ]
}

/// One owner's assets: what drifted (and how to refresh it), what the user
/// replaced, and agents that shadow the package's.
fn assets(owner: &str, asset: &AssetStatus, text: &dyn Fn(&'static str) -> String) -> String {
    let mut parts = Vec::new();
    if asset.stale > 0 {
        parts.push(format!(
            "{} {} (/gentle:install-{owner} --force)",
            asset.stale,
            text("settings.general.status.stale")
        ));
    }
    if asset.user_overrides > 0 {
        parts.push(format!(
            "{} {}",
            asset.user_overrides,
            text("settings.general.status.replaced")
        ));
    }
    if asset.active_agent_overrides > 0 {
        parts.push(format!(
            "{} {}",
            asset.active_agent_overrides,
            text("settings.general.status.shadowed")
        ));
    }
    if parts.is_empty() {
        text("settings.general.status.up_to_date")
    } else {
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use pi_rpc::desktop_rpc::{DesktopRecord, SCHEMA, ShellStatus, decode_payload};

    use super::{status_rows, warns};

    /// The text every row is drawn with in English.
    fn english() -> impl Fn(&'static str) -> String {
        let catalog = gentle_core::locale::Catalog::builtin();
        move |key| catalog.text("en", key).to_string()
    }

    /// Decode through the adapter's own parser, on the real wire shape.
    fn status(data: serde_json::Value) -> ShellStatus {
        let line = serde_json::json!({
            "schema": SCHEMA, "kind": "response", "requestId": "desktop-95", "ok": true, "data": data,
        })
        .to_string();
        match decode_payload(&line).unwrap() {
            DesktopRecord::Response(response) => response.status().unwrap(),
            other => panic!("expected a response, got {other:?}"),
        }
    }

    #[test]
    fn the_spec_example_reads_as_healthy() {
        let status = status(serde_json::json!({
            "package": "active",
            "odd": "active",
            "persona": "gentleman",
            "devBinary": { "state": "inactive", "sha256Prefix": null },
            "assets": {
                "delegation": { "stale": 0, "userOverrides": 1, "activeAgentOverrides": 0 },
                "review": { "stale": 0, "userOverrides": 0, "activeAgentOverrides": 0 }
            },
            "modelConfig": { "global": "present", "routing": "valid" },
            "severity": "info"
        }));
        assert!(!warns(&status));
        assert_eq!(
            status_rows(&status, &english()),
            [
                ("Persona".to_string(), "gentleman".to_string()),
                ("Dev binary".to_string(), "not overridden".to_string()),
                (
                    "Delegation assets".to_string(),
                    "1 replaced by you".to_string()
                ),
                ("Review assets".to_string(), "up to date".to_string()),
                (
                    "Models".to_string(),
                    "models.json present · routing valid".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_warning_names_what_drifted() {
        let status = status(serde_json::json!({
            "package": "active", "odd": "active", "persona": "neutral",
            "devBinary": { "state": "active", "sha256Prefix": "0123456789abcdef" },
            "assets": {
                "delegation": { "stale": 2, "userOverrides": 0, "activeAgentOverrides": 0 },
                "review": { "stale": 0, "userOverrides": 0, "activeAgentOverrides": 1 }
            },
            "modelConfig": { "global": "missing", "routing": "invalid" },
            "severity": "warning"
        }));
        assert!(warns(&status));
        let rows = status_rows(&status, &english());
        assert_eq!(rows[1].1, "override in use (sha256 0123456789abcdef…)");
        assert_eq!(rows[2].1, "2 stale (/gentle:install-delegation --force)");
        assert_eq!(rows[3].1, "1 shadowed by your agents");
        assert_eq!(rows[4].1, "models.json missing · routing invalid");
    }
}
