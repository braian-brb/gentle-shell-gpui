//! Subscription usage requests: one HTTP GET per provider card.

use std::time::Duration;

use gentle_core::usage::subscription::{group_usage_limits, parse_codex_usage, parse_nan_quota};
use serde_json::Value;

use super::credentials::{CardFailure, CardState, Fetch, Words, resolve_config_value};

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const NAN_QUOTA_URL: &str = "https://cloud-api.nan.builders/api/usage/quota";
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

fn http_agent() -> ureq::Agent {
    crate::shared::http::config()
        // Never follow a redirect: the bearer token must not reach another origin.
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(HTTP_TIMEOUT))
        .user_agent("gentle-pi")
        .build()
        .into()
}

fn get_json(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(&str, &str)],
    words: &Words,
) -> Result<(u16, Option<Value>), String> {
    let mut request = agent.get(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = request
        .call()
        .map_err(|error| format!("{} {error}", words.network_error))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Ok((status, None));
    }
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| format!("{} {error}", words.response_read))?;
    let json = serde_json::from_str(&body).map_err(|_| words.response_not_json.clone())?;
    Ok((status, Some(json)))
}

pub(super) fn run_fetch(fetch: Fetch, now: i64, words: &Words) -> CardState {
    let agent = http_agent();
    match fetch {
        Fetch::Codex { token, account_id } => {
            let bearer = format!("Bearer {token}");
            let headers = [
                ("Authorization", bearer.as_str()),
                ("chatgpt-account-id", account_id.as_str()),
                ("originator", "pi"),
            ];
            match get_json(&agent, CODEX_USAGE_URL, &headers, words) {
                Ok((_, Some(json))) => {
                    let usage = parse_codex_usage(&json, now);
                    if usage.limits.is_empty() {
                        CardState::Note("usage.card.codex_no_windows")
                    } else {
                        CardState::Ready(usage)
                    }
                }
                Ok((401 | 403, None)) => CardState::SignIn("usage.card.codex_rejected"),
                Ok((status, None)) => CardState::Failed(CardFailure::Line(format!(
                    "{} {status}).",
                    words.usage_request_failed
                ))),
                Err(error) => CardState::Failed(CardFailure::Line(error)),
            }
        }
        Fetch::Nan { key, env } => {
            let Some(key) = resolve_config_value(&key, &env) else {
                return CardState::Failed(CardFailure::Key("usage.card.nan_key_unresolved"));
            };
            let bearer = format!("Bearer {key}");
            let headers = [
                ("Authorization", bearer.as_str()),
                ("Accept", "application/json"),
                ("Cache-Control", "no-store"),
            ];
            match get_json(&agent, NAN_QUOTA_URL, &headers, words) {
                Ok((_, Some(json))) => {
                    let mut usage = parse_nan_quota(&json, now);
                    if usage.limits.is_empty() {
                        CardState::Failed(CardFailure::Key("usage.card.nan_no_models"))
                    } else {
                        usage.limits = group_usage_limits(&usage.limits);
                        CardState::Ready(usage)
                    }
                }
                Ok((401 | 403, None)) => CardState::SignIn("usage.card.nan_rejected"),
                Ok((status @ 300..=399, None)) => CardState::Failed(CardFailure::Line(format!(
                    "{} {status}).",
                    words.redirect_refused
                ))),
                Ok((status, None)) => CardState::Failed(CardFailure::Line(format!(
                    "{} {status}).",
                    words.quota_request_failed
                ))),
                Err(error) => CardState::Failed(CardFailure::Line(error)),
            }
        }
    }
}
