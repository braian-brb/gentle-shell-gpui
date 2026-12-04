//! zanagsu: the subscription usage this bridge reports to the app
//! (`get_subscription_usage` and the `rate_limit` event), read the way zterm's
//! bottom bar reads it — from files other programs already keep fresh, never
//! from a provider API:
//!
//! - `~/.cache/zanagsu/claude-usage.json`: what Claude Code sees, written by
//!   the gsr-bar mod on every API response (gs snapshot shape).
//! - `~/.gentle-shell/agent/cache/usage-snapshot.json`: Gentle Shell's
//!   snapshot (`claude-bridge`/`anthropic` and `nan`).
//! - `~/.cache/zterm/claude-usage.json`: zterm's raw `/api/oauth/usage` answer,
//!   fetched every 5 minutes; the only one with Fable's weekly window.
//!
//! For Claude the newest of the three wins the 5-hour and weekly windows;
//! Fable comes from zterm's answer. A window past its reset counts as 0%.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const FIVE_HOURS: u64 = 5 * 3600;
const WEEK: u64 = 7 * 86_400;
/// Older than this, a provider's numbers are reported as `stale`.
const STALE_MS: u64 = 15 * 60 * 1000;

/// How often an idle bridge looks at the files again: other sessions spend
/// the same plan, so the numbers move while this tab does nothing.
pub const WATCH: Duration = Duration::from_secs(5);

/// What was last told to the app (`rate_limit`), so only a change is an event.
#[derive(Default)]
pub struct Watch {
    looked: Option<Instant>,
    published: String,
}

impl Watch {
    /// The providers when their numbers moved since the last time; `now`
    /// skips the wait between two looks (a turn just ended).
    pub fn changed(&mut self, now: bool) -> Option<Vec<Value>> {
        if !now && self.looked.is_some_and(|at| at.elapsed() < WATCH) {
            return None;
        }
        self.looked = Some(Instant::now());
        let snapshots = providers();
        // A source rewritten with the same numbers is not news.
        let mut bare = snapshots.clone();
        for provider in &mut bare {
            if let Some(fields) = provider.as_object_mut() {
                fields.remove("fetchedAt");
            }
        }
        let signature = Value::Array(bare).to_string();
        if snapshots.is_empty() || signature == self.published {
            return None;
        }
        self.published = signature;
        Some(snapshots)
    }
}

#[derive(Clone, Copy)]
struct Window {
    percent: f64,
    reset_at: Option<u64>,
}

/// One source's Claude windows and when it read them.
#[derive(Clone, Copy)]
struct Claude {
    fetched_at: u64,
    five: Option<Window>,
    week: Option<Window>,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A file's modification time and size: same stamp, same contents.
type Stamp = Option<(SystemTime, u64)>;

/// zanagsu #49: what `compute` made of `path` the last time, while the file's
/// modification time and size stay the same (the pattern of
/// `settings_model_1m`). `providers()` runs every `WATCH` per bridge and
/// `~/.claude.json` alone is ~1,7 MB: reading and parsing the four files
/// each time was most of an idle bridge's CPU. A missing file is asked again.
fn stamped<T: Clone>(
    slot: &Mutex<Option<(PathBuf, Stamp, T)>>,
    path: PathBuf,
    compute: impl FnOnce(&Path) -> T,
) -> T {
    let stamp: Stamp = std::fs::metadata(&path)
        .ok()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
    let mut seen = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((was_path, was, value)) = seen.as_ref()
        && *was_path == path
        && *was == stamp
        && stamp.is_some()
    {
        return value.clone();
    }
    let value = compute(&path);
    *seen = Some((path, stamp, value.clone()));
    value
}

/// `2026-12-02T06:20:00.586689+00:00` (or `…Z`) as Unix ms.
fn iso(text: &str) -> Option<u64> {
    crate::desktop::iso_ms(text.trim_end_matches("+00:00"))
}

/// The entries of a gs-shaped snapshot (`[{provider, fetchedAt, limits}]`).
fn snapshot(path: &Path) -> Vec<Value> {
    read(path)
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// Claude's 5h and week windows from a gs-shaped entry.
fn claude_from_entry(entry: &Value) -> Option<Claude> {
    let fetched_at = entry["fetchedAt"].as_u64()?;
    let windows: Vec<&Value> = entry["limits"]
        .as_array()?
        .iter()
        .filter_map(|l| l["windows"].as_array())
        .flatten()
        .collect();
    let find = |label: &str| {
        windows.iter().find(|w| w["label"] == label).and_then(|w| {
            Some(Window {
                percent: w["usedPercent"].as_f64()?,
                reset_at: w["resetAt"].as_u64(),
            })
        })
    };
    Some(Claude {
        fetched_at,
        five: find("5h"),
        week: find("week"),
    })
}

/// Claude's windows from zterm's raw answer, plus Fable's weekly one.
fn claude_from_zterm() -> Option<(Claude, Option<Window>)> {
    type Seen = Mutex<Option<(PathBuf, Stamp, Option<(Claude, Option<Window>)>)>>;
    static SEEN: Seen = Mutex::new(None);
    stamped(
        &SEEN,
        home().join(".cache/zterm/claude-usage.json"),
        zterm_file,
    )
}

fn zterm_file(path: &Path) -> Option<(Claude, Option<Window>)> {
    let fetched_at = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    let v = read(path)?;
    let window = |w: &Value| {
        Some(Window {
            percent: w["utilization"].as_f64()?,
            reset_at: w["resets_at"].as_str().and_then(iso),
        })
    };
    let fable = v["limits"].as_array().into_iter().flatten().find_map(|l| {
        let name = l["scope"]["model"]["display_name"].as_str()?;
        name.eq_ignore_ascii_case("fable").then_some(())?;
        Some(Window {
            percent: l["percent"].as_f64()?,
            reset_at: l["resets_at"].as_str().and_then(iso),
        })
    });
    Some((
        Claude {
            fetched_at,
            five: window(&v["five_hour"]),
            week: window(&v["seven_day"]),
        },
        fable,
    ))
}

/// `claude_max` + `default_claude_max_5x` → `Max 5x`, from Claude Code's
/// account in `~/.claude.json`, as zterm names it.
fn claude_plan() -> Option<String> {
    static SEEN: Mutex<Option<(PathBuf, Stamp, Option<String>)>> = Mutex::new(None);
    stamped(&SEEN, home().join(".claude.json"), plan_file)
}

fn plan_file(path: &Path) -> Option<String> {
    let v = read(path)?;
    let account = &v["oauthAccount"];
    let raw = account["organizationType"].as_str()?;
    let base = raw.trim_start_matches("claude_").replace('_', " ");
    let mut chars = base.chars();
    let name: String = chars
        .next()
        .map(|f| f.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    let tier = account["organizationRateLimitTier"].as_str().unwrap_or("");
    let mult = tier.rsplit('_').next().filter(|m| {
        m.strip_suffix('x')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    Some(match mult {
        Some(m) => format!("{name} {m}"),
        None => name,
    })
}

fn wire_window(label: &str, seconds: u64, window: Window, now: u64) -> Value {
    // Past its reset the window renewed, even if the source is old.
    let (percent, reset) = match window.reset_at {
        Some(at) if at <= now => (0.0, None),
        at => (window.percent, at),
    };
    json!({
        "label": label,
        "usedPercent": percent,
        "windowSeconds": seconds,
        "resetAt": reset,
    })
}

fn status(fetched_at: u64, now: u64) -> &'static str {
    if now.saturating_sub(fetched_at) > STALE_MS {
        "stale"
    } else {
        "ok"
    }
}

/// Every provider this bridge can report, in the protocol's `providers` shape.
pub fn providers() -> Vec<Value> {
    let now = now_ms();
    type Seen = Mutex<Option<(PathBuf, Stamp, Vec<Value>)>>;
    static CC: Seen = Mutex::new(None);
    static GS: Seen = Mutex::new(None);
    let cc = stamped(
        &CC,
        home().join(".cache/zanagsu/claude-usage.json"),
        snapshot,
    );
    let gs = stamped(
        &GS,
        home().join(".gentle-shell/agent/cache/usage-snapshot.json"),
        snapshot,
    );
    let zterm = claude_from_zterm();

    let mut claude: Option<Claude> = None;
    let candidates = cc
        .iter()
        .chain(&gs)
        .filter(|e| {
            matches!(
                e["provider"].as_str(),
                Some("claude-code" | "claude-bridge" | "anthropic")
            )
        })
        .filter_map(claude_from_entry)
        .chain(zterm.map(|(c, _)| c));
    for c in candidates {
        if claude.is_none_or(|best| best.fetched_at < c.fetched_at) {
            claude = Some(c);
        }
    }

    let mut out = Vec::new();
    if let Some(c) = claude {
        let mut windows = Vec::new();
        if let Some(w) = c.five {
            windows.push(wire_window("5h", FIVE_HOURS, w, now));
        }
        if let Some(w) = c.week {
            windows.push(wire_window("week", WEEK, w, now));
        }
        // No declared length, so the card names it instead of reading it
        // as the all-models weekly window.
        if let Some(w) = zterm.and_then(|(_, fable)| fable) {
            windows.push(wire_window("Fable · weekly", 0, w, now));
        }
        let reached = windows
            .iter()
            .any(|w| w["usedPercent"].as_f64().unwrap_or(0.0) >= 100.0);
        out.push(json!({
            "provider": "anthropic",
            "status": status(c.fetched_at, now),
            "fetchedAt": c.fetched_at,
            "plan": claude_plan(),
            "limits": [{"name": "claude", "limitReached": reached, "windows": windows}],
        }));
    }
    // NaN (the catalog's other provider) as Gentle Shell keeps it.
    if let Some(nan) = gs.iter().find(|e| e["provider"] == "nan") {
        let fetched_at = nan["fetchedAt"].as_u64().unwrap_or(0);
        let mut nan = nan.clone();
        nan["status"] = json!(status(fetched_at, now));
        out.push(nan);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_with_offset() {
        assert_eq!(
            iso("2026-12-02T06:20:00.000+00:00"),
            iso("2026-12-02T06:20:00.000Z")
        );
        assert!(iso("2026-12-02T06:20:00.586689+00:00").is_some());
    }

    #[test]
    fn past_reset_counts_as_zero() {
        let w = Window {
            percent: 80.0,
            reset_at: Some(10),
        };
        let v = wire_window("5h", FIVE_HOURS, w, 20);
        assert_eq!(v["usedPercent"], 0.0);
        assert!(v["resetAt"].is_null());
    }
}

/// `cargo test -p claude-direct real_usage -- --ignored --nocapture`: what
/// this machine's files report right now.
#[cfg(test)]
#[test]
#[ignore]
fn real_usage() {
    println!("{}", serde_json::to_string_pretty(&providers()).unwrap());
}

/// zanagsu #49: 100 looks with the stamp against 100 that read the four
/// files every time (as before #49), with this machine's real files.
#[test]
#[ignore]
fn providers_stamp_bench() {
    let t = Instant::now();
    for _ in 0..100 {
        snapshot(&home().join(".cache/zanagsu/claude-usage.json"));
        snapshot(&home().join(".gentle-shell/agent/cache/usage-snapshot.json"));
        zterm_file(&home().join(".cache/zterm/claude-usage.json"));
        plan_file(&home().join(".claude.json"));
    }
    let before = t.elapsed();
    let t = Instant::now();
    for _ in 0..100 {
        providers();
    }
    println!(
        "100 looks: re-reading {before:?}, with the stamp {:?}",
        t.elapsed()
    );
}
