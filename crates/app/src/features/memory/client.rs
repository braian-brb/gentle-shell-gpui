//! Engram's local HTTP API: where it listens, blocking GETs and the two
//! queries the browser needs. Runs on the background executor.

use std::time::Duration;

use gentle_core::engram::{Observation, encode, parse_observations, recent_page};

/// The text an error the screen shows is made of. These requests run on the
/// background executor, where there is no `&App` to read the interface
/// language from, so the screen builds them before handing the job over.
pub(super) struct Words {
    pub(super) not_running: String,
    pub(super) answered: String,
    pub(super) without_json: String,
}

/// `ENGRAM_URL`, else `ENGRAM_PORT` on loopback, else Engram's default port.
fn base_url() -> String {
    if let Ok(url) = std::env::var("ENGRAM_URL")
        && !url.trim().is_empty()
    {
        return url.trim_end_matches('/').to_string();
    }
    let port = std::env::var("ENGRAM_PORT")
        .ok()
        .filter(|p| p.parse::<u16>().is_ok())
        .unwrap_or_else(|| "7437".into());
    format!("http://127.0.0.1:{port}")
}

fn get(path: &str, words: &Words) -> Result<serde_json::Value, String> {
    let agent: ureq::Agent = crate::shared::http::config()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .into();
    let mut request = agent.get(format!("{}{path}", base_url()));
    if let Ok(token) = std::env::var("ENGRAM_HTTP_TOKEN")
        && !token.is_empty()
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request.call().map_err(|_| words.not_running.clone())?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| format!("{} {status} {}", words.answered, words.without_json))?;
    if !(200..300).contains(&status) {
        return Err(json["error"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} {status}", words.answered)));
    }
    Ok(json)
}

/// The project Engram assigns to `cwd` (`GET /project/current`).
pub(super) fn current_project(cwd: &std::path::Path, words: &Words) -> Option<String> {
    let json = get(
        &format!("/project/current?cwd={}", encode(&cwd.to_string_lossy())),
        words,
    )
    .ok()?;
    json["project"]
        .as_str()
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// The `shown` newest observations for an empty search, else `/search`'s best
/// matches, and whether Engram holds more to browse. Neither route takes an
/// offset; `/search` also stops at Engram's result cap, so only the empty
/// search browses further (by asking again for more).
pub(super) fn load(
    project: Option<&str>,
    query: &str,
    shown: usize,
    words: &Words,
) -> Result<(Vec<Observation>, bool), String> {
    let scope = match project {
        Some(p) => format!("project={}", encode(p)),
        None => "all_projects=true".into(),
    };
    let recent = query.trim().is_empty();
    let path = if recent {
        format!("/observations/recent?{scope}&limit={}", shown + 1)
    } else {
        format!("/search?q={}&{scope}&limit=40", encode(query.trim()))
    };
    match get(&path, words) {
        Ok(value) if recent => Ok(recent_page(parse_observations(value), shown)),
        Ok(value) => Ok((parse_observations(value), false)),
        // A project Engram has never seen simply has no memories yet.
        Err(error) if project.is_some() && error.contains("not found") => Ok((Vec::new(), false)),
        Err(error) => Err(error),
    }
}

/// One observation (`GET /observations/{id}`), for a memory the session
/// status points at that the loaded page doesn't hold.
pub(super) fn observation(id: i64, words: &Words) -> Option<Observation> {
    serde_json::from_value(get(&format!("/observations/{id}"), words).ok()?).ok()
}
