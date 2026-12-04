//! Claude Code's permission asks, as the dialogs the app answers.
//!
//! Launched with `--permission-prompt-tool stdio`, Claude Code stops before a
//! tool it may not run and asks over the control protocol: one
//! `control_request` with `subtype: can_use_tool` on stdout, and it waits for
//! `control_response` on stdin (this is what the Claude Agent SDK's
//! `canUseTool` callback does). Two pure functions turn that into a Pi
//! `select` dialog and back, so the mapping is testable against the real
//! fixture in `fixtures/permission-request.json`.

use serde_json::{Value, json};

/// The options the dialog offers, in order. The app answers a `select` with
/// the chosen option's text (`pi-rpc/src/lib.rs`, `respond_ui`), so these
/// strings are what comes back.
pub const OPTIONS: [&str; 3] = ["Allow once", "Always allow in this session", "Deny"];

/// How long a title may get before it stops being one line.
const TITLE_LIMIT: usize = 140;

/// A permission ask Claude Code is waiting on.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    /// Claude Code's `request_id`, echoed on the answer.
    pub request_id: String,
    /// The input the tool was called with, returned on an allow.
    pub input: Value,
    /// The rules Claude Code itself suggests for "always" (`setMode`,
    /// `addRules`, …), applied as they come.
    pub suggestions: Value,
}

/// One `control_request` for a tool, as the dialog the app shows and the ask
/// to answer later. `None` for every other record.
pub fn ask(record: &Value, id: &str) -> Option<(Pending, Value)> {
    let request = &record["request"];
    if record["type"] != "control_request" || request["subtype"] != "can_use_tool" {
        return None;
    }
    let pending = Pending {
        request_id: record["request_id"].as_str()?.to_string(),
        input: request["input"].clone(),
        suggestions: request["permission_suggestions"].clone(),
    };
    let dialog = json!({
        "type": "extension_ui_request",
        "id": id,
        "method": "select",
        "title": title(request),
        "options": OPTIONS,
    });
    Some((pending, dialog))
}

/// The `control_response` for the dialog's answer. Nothing (`None`: the app
/// dismissed it) denies too, which is what happens when the tab closes.
pub fn answer(pending: &Pending, choice: Option<&str>) -> Value {
    let response = match choice {
        Some(option) if option == OPTIONS[0] => allow(pending, false),
        Some(option) if option == OPTIONS[1] => allow(pending, true),
        _ => json!({
            "behavior": "deny",
            "message": "The user denied this tool call.",
        }),
    };
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": pending.request_id,
            "response": response,
        },
    })
}

fn allow(pending: &Pending, keep: bool) -> Value {
    let mut decision = json!({"behavior": "allow", "updatedInput": pending.input});
    if keep
        && pending
            .suggestions
            .as_array()
            .is_some_and(|rules| !rules.is_empty())
    {
        decision["updatedPermissions"] = pending.suggestions.clone();
    }
    decision
}

/// Pi's permission mode as Claude Code's `--permission-mode`. `None` for a
/// name the wire does not define.
pub fn claude_mode(wire: &str) -> Option<&'static str> {
    match wire {
        "normal" => Some("default"),
        "auto" => Some("acceptEdits"),
        "plan" => Some("plan"),
        "claude-auto" => Some("auto"),
        "yolo" | "super-yolo" => Some("bypassPermissions"),
        _ => None,
    }
}

/// Claude Code's mode as the Desktop wire names it.
pub fn wire_mode(claude: &str) -> &'static str {
    match claude {
        "acceptEdits" => "auto",
        "plan" => "plan",
        "auto" => "claude-auto",
        "bypassPermissions" => "yolo",
        _ => "normal",
    }
}

/// The one line naming the tool and what it would touch.
fn title(request: &Value) -> String {
    let tool = request["tool_name"].as_str().unwrap_or("A tool");
    let input = &request["input"];
    let detail = subject(tool, input)
        .or_else(|| request["description"].as_str().map(str::to_string))
        .unwrap_or_default();
    let line = match detail.is_empty() {
        true => format!("{tool} wants permission"),
        false => format!("{tool}: {detail}"),
    };
    truncate(&line, TITLE_LIMIT)
}

/// What this call acts on, in the tool's own words.
fn subject(tool: &str, input: &Value) -> Option<String> {
    let field = |name: &str| {
        input[name]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    match tool {
        "Bash" | "BashOutput" => field("command"),
        "Read" | "Write" | "Edit" | "NotebookEdit" => field("file_path"),
        "WebFetch" | "WebSearch" => field("url").or_else(|| field("query")),
        _ => None,
    }
}

fn truncate(line: &str, limit: usize) -> String {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(limit) {
        Some((index, _)) => format!("{}…", &line[..index]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One ask captured from the real `claude` (2.1.333) launched with
    /// `--permission-mode default --permission-prompt-tool stdio`.
    fn captured() -> Value {
        serde_json::from_str(include_str!("../fixtures/permission-request.json")).unwrap()
    }

    #[test]
    fn the_real_ask_becomes_a_dialog_with_the_three_options() {
        let (pending, dialog) = ask(&captured(), "gsg-permission-1").unwrap();
        assert_eq!(pending.request_id, "b5caae70-3d92-4749-9ff6-8a62465f2c0f");
        assert_eq!(dialog["type"], "extension_ui_request");
        assert_eq!(dialog["id"], "gsg-permission-1");
        assert_eq!(dialog["method"], "select");
        assert_eq!(dialog["options"], json!(OPTIONS));
        assert_eq!(
            dialog["title"],
            "Write: /tmp/gp2r6d4u/tmp.khn8xoUG6T/hello.txt"
        );
    }

    #[test]
    fn allow_once_returns_the_call_as_it_was_asked() {
        let (pending, _) = ask(&captured(), "u1").unwrap();
        let answer = answer(&pending, Some(OPTIONS[0]));
        assert_eq!(answer["type"], "control_response");
        assert_eq!(answer["response"]["subtype"], "success");
        assert_eq!(
            answer["response"]["request_id"],
            "b5caae70-3d92-4749-9ff6-8a62465f2c0f"
        );
        let decision = &answer["response"]["response"];
        assert_eq!(decision["behavior"], "allow");
        assert_eq!(decision["updatedInput"]["content"], "hi");
        assert!(decision.get("updatedPermissions").is_none());
    }

    #[test]
    fn always_keeps_the_rules_claude_code_suggested() {
        let (pending, _) = ask(&captured(), "u1").unwrap();
        let answer = answer(&pending, Some(OPTIONS[1]));
        assert_eq!(
            answer["response"]["response"]["updatedPermissions"],
            json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}])
        );
    }

    #[test]
    fn deny_and_a_dismissed_dialog_both_refuse() {
        let (pending, _) = ask(&captured(), "u1").unwrap();
        for choice in [Some(OPTIONS[2]), None] {
            let answer = answer(&pending, choice);
            assert_eq!(answer["response"]["response"]["behavior"], "deny");
            assert_eq!(answer["response"]["subtype"], "success");
        }
    }

    #[test]
    fn the_two_mode_vocabularies_map_both_ways() {
        assert_eq!(claude_mode("normal"), Some("default"));
        assert_eq!(claude_mode("auto"), Some("acceptEdits"));
        assert_eq!(claude_mode("super-yolo"), Some("bypassPermissions"));
        assert_eq!(claude_mode("whatever"), None);
        assert_eq!(wire_mode("default"), "normal");
        assert_eq!(wire_mode("acceptEdits"), "auto");
        assert_eq!(wire_mode("bypassPermissions"), "yolo");
    }

    #[test]
    fn other_records_are_not_asks() {
        assert!(ask(&json!({"type": "assistant"}), "u1").is_none());
        assert!(
            ask(
                &json!({"type": "control_request", "request_id": "1", "request": {"subtype": "interrupt"}}),
                "u1"
            )
            .is_none()
        );
    }

    #[test]
    fn a_long_command_stays_one_line() {
        let record = json!({
            "type": "control_request",
            "request_id": "r",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": {"command": format!("echo {}", "x".repeat(300))},
            },
        });
        let (_, dialog) = ask(&record, "u1").unwrap();
        let title = dialog["title"].as_str().unwrap();
        assert!(title.starts_with("Bash: echo xxx"), "{title}");
        assert!(title.ends_with('…'));
        assert!(title.chars().count() <= TITLE_LIMIT + 1);
    }
}
