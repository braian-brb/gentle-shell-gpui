//! zanagsu: live reload (ZANAGSU.md), like zterm's window. Once a second the
//! app looks at its own binary; when a build replaces it (and it stays put
//! for a second, so the linker is done) the workspaces are saved by the quit
//! hook, a detached helper waits for this process to exit and opens the new
//! binary in the same profile. On Hyprland the new window lands where this
//! one was (`hyprctl eval hl.exec_cmd` with a workspace rule). Linux, not `raw`.
//!
//! An agent this process runs (a Pi or Claude direct tab mid-turn) would die
//! with it, so the reload waits for those turns to end, but not forever: past
//! the cap (10 min, `GS_RELOAD_CAP_SECS`) it reloads anyway (the conversation
//! comes back, the turn is lost). Tabs that follow a zterm pane don't count:
//! their agent lives in zterm's server and survives. Meanwhile the title bar
//! shows a pill ("New build · reloading" / "Reload pending · N working ·
//! Xm"); a click reloads now. Every step goes to
//! `$XDG_RUNTIME_DIR/gentle-shell-gpui-reload.log` (stderr is /dev/null when
//! Hyprland launches it).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use super::*;
use crate::features::app_profile;

/// How long a new build waits for the turns of this process's agents (s).
static CAP_SECS: AtomicU64 = AtomicU64::new(10 * 60);

/// What the title bar pill shows.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Pending { since: Instant, busy: usize },
    Reloading,
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Idle);
static FORCE: AtomicBool = AtomicBool::new(false);

fn phase() -> Phase {
    *PHASE.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_phase(p: Phase) {
    *PHASE.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

fn cap() -> Duration {
    Duration::from_secs(CAP_SECS.load(Ordering::Relaxed))
}

/// The pill's label and tooltip while a new build waits or loads.
pub(super) fn reload_badge(cx: &App) -> Option<(SharedString, SharedString)> {
    let text = |key: &'static str| crate::shared::language::text(cx, key);
    match phase() {
        Phase::Idle => None,
        Phase::Reloading => Some((
            text("workspace.hot_reload.reloading").into(),
            text("workspace.hot_reload.reloading_tip").into(),
        )),
        Phase::Pending { since, busy } => {
            let left = left_minutes(since);
            Some((
                text("workspace.hot_reload.pending")
                    .replacen("{}", &busy.to_string(), 1)
                    .replacen("{}", &left.to_string(), 1)
                    .into(),
                text("workspace.hot_reload.pending_tip")
                    .replacen("{}", &busy.to_string(), 1)
                    .replacen("{}", &left.to_string(), 1)
                    .into(),
            ))
        }
    }
}

/// What the pill says changes as the minutes and the busy count move: the
/// numbers alone, so the tick that redraws can tell they did.
fn badge_watch() -> Option<(usize, u64)> {
    match phase() {
        Phase::Idle => None,
        Phase::Reloading => Some((0, 0)),
        Phase::Pending { since, busy } => Some((busy, left_minutes(since))),
    }
}

fn left_minutes(since: Instant) -> u64 {
    cap().saturating_sub(since.elapsed()).as_secs().div_ceil(60)
}

/// The pill was clicked: reload on the next tick, busy or not.
pub(super) fn reload_now() {
    FORCE.store(true, Ordering::Release);
}

impl Workspace {
    pub(super) fn watch_own_binary(&self, cx: &mut Context<Self>) {
        // zanagsu: in hot mode the base reloads the app in place (and
        // current_exe is the base): no close/open here.
        if !cfg!(target_os = "linux")
            || cfg!(feature = "hot")
            || app_profile::active().name == app_profile::RAW
        {
            return;
        }
        let Some(exe) = std::env::current_exe().ok().map(live_exe) else {
            return;
        };
        let Some(start) = stamp(&exe) else {
            return;
        };
        if let Some(secs) = std::env::var("GS_RELOAD_CAP_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
        {
            CAP_SECS.store(secs, Ordering::Relaxed);
        }
        log(&format!("watching {}", exe.display()));
        cx.spawn(async move |this, cx| {
            let mut seen = start;
            let mut since: Option<Instant> = None;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Some(now) = stamp(&exe) else {
                    continue; // mid-replace: the file is briefly gone
                };
                if now == start {
                    continue;
                }
                // Changed: wait until it holds still for a tick.
                if now != seen {
                    seen = now;
                    continue;
                }
                let first = since.is_none();
                let since = *since.get_or_insert_with(Instant::now);
                // In-process agents mid-turn die with the app; zterm ones don't.
                let busy = this
                    .update(cx, |this, _| {
                        this.panes
                            .values()
                            .filter(|p| p.running && !p.follow)
                            .count()
                    })
                    .unwrap_or(0);
                let forced = FORCE.swap(false, Ordering::AcqRel);
                if first {
                    log(&format!(
                        "new build on disk; {busy} agent turn(s) running here"
                    ));
                }
                if busy > 0 && !forced && since.elapsed() < cap() {
                    let before = badge_watch();
                    set_phase(Phase::Pending { since, busy });
                    if badge_watch() != before {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }
                    continue;
                }
                let why = if busy == 0 {
                    "no agent turn running here".to_string()
                } else if forced {
                    format!("reload clicked with {busy} turn(s) running")
                } else {
                    format!(
                        "cap of {}s reached with {busy} turn(s) running",
                        cap().as_secs()
                    )
                };
                log(&format!(
                    "reloading after {}s: {why}",
                    since.elapsed().as_secs()
                ));
                set_phase(Phase::Reloading);
                let _ = this.update(cx, |_, cx| cx.notify());
                // A few frames for the pill before the window goes.
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                match spawn_reload(&exe) {
                    Ok(()) => {
                        cx.update(|cx| cx.quit());
                    }
                    Err(e) => {
                        log(&format!("live reload failed: {e}"));
                        set_phase(Phase::Idle);
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }
                }
                break;
            }
        })
        .detach();
    }
}

fn log_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("gentle-shell-gpui-reload.log")
}

/// A timestamped line in the reload log.
fn log(msg: &str) {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = format!(
        "{secs} {} [{}] pid {}: {msg}\n",
        clock(secs),
        app_profile::active().name,
        std::process::id()
    );
    eprint!("gentle-shell-gpui: {line}");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// `HH:MM:SS` local, from `date` (no time zone crate here); rare lines only.
fn clock(secs: u64) -> String {
    Command::new("date")
        .arg(format!("-d@{secs}"))
        .arg("+%T")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// The binary's modification time and size.
fn stamp(exe: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(exe).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// `current_exe()` after the file was replaced reads "… (deleted)".
fn live_exe(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(path) => PathBuf::from(path),
        None => exe,
    }
}

/// A detached `sh` that waits for this pid to exit (so the single-instance
/// guard is free), then opens `exe` in this profile, on Hyprland where this
/// window is.
fn spawn_reload(exe: &Path) -> std::io::Result<()> {
    // Launched by Hyprland, the new app gets the compositor's environment:
    // what picks its config and data goes along (the user's values, not the
    // ones the profile set).
    let env: Vec<String> = [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "GENTLE_SHELL_GPUI_DATA_DIR",
        "GS_RELOAD_CAP_SECS",
    ]
    .iter()
    .filter_map(|k| {
        app_profile::user_var(k).map(|v| format!("{k}={}", quote(&v.to_string_lossy())))
    })
    .collect();
    let cmd = format!(
        "{}{} {} {}",
        if env.is_empty() {
            String::new()
        } else {
            format!("env {} ", env.join(" "))
        },
        quote(&exe.to_string_lossy()),
        app_profile::FLAG,
        quote(&app_profile::active().name)
    );
    let launch = match hypr_rules() {
        Some(rules) => {
            let lua = format!("hl.exec_cmd({}, {rules})", lua_long(&cmd));
            log(&format!("relaunch rules: {rules}"));
            format!("hyprctl eval {} >/dev/null 2>&1 || exec {cmd}", quote(&lua))
        }
        None => format!("exec {cmd}"),
    };
    let pid = std::process::id();
    let log = quote(&log_path().to_string_lossy());
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(format!(
            "i=0; while kill -0 {pid} 2>/dev/null && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; \
             echo \"$(date +%s) $(date +%T) helper: pid {pid} gone after $i ticks, launching\" >> {log}; {launch}"
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command.spawn().map(|_| ())
}

/// The rules (a Lua table for `hl.exec_cmd`) that put the new window where
/// this one is, as zterm's `hot.rs` does: workspace (id, or name for a
/// special one), floating with its size and place, fullscreen, and no focus
/// unless this window had it. `None` off Hyprland or when it isn't found.
fn hypr_rules() -> Option<String> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let json = |what: &str| -> Option<serde_json::Value> {
        let out = Command::new("hyprctl").args([what, "-j"]).output().ok()?;
        serde_json::from_slice(&out.stdout).ok()
    };
    let clients = json("clients")?;
    let me = std::process::id() as u64;
    let c = clients
        .as_array()?
        .iter()
        .find(|c| c["pid"].as_u64() == Some(me))?;
    // `move` is relative to the monitor; `at` is global.
    let origin = json("monitors")
        .and_then(|m| {
            let m = m
                .as_array()?
                .iter()
                .find(|m| m["id"] == c["monitor"])?
                .clone();
            Some((m["x"].as_i64()?, m["y"].as_i64()?))
        })
        .unwrap_or((0, 0));
    rules_for(c, origin)
}

fn rules_for(c: &serde_json::Value, origin: (i64, i64)) -> Option<String> {
    let ws = &c["workspace"];
    let ws = match ws["id"].as_i64() {
        Some(id) if id > 0 => id.to_string(),
        _ => ws["name"].as_str()?.to_string(),
    };
    let lua_str = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    let mut rules = vec![format!("workspace = {}", lua_str(&format!("{ws} silent")))];
    if c["floating"].as_bool() == Some(true) {
        let xy = |k: &str, i: usize| c[k].get(i).and_then(serde_json::Value::as_i64);
        rules.push("float = true".into());
        if let (Some(w), Some(h)) = (xy("size", 0), xy("size", 1)) {
            rules.push(format!("size = '{w} {h}'"));
        }
        if let (Some(x), Some(y)) = (xy("at", 0), xy("at", 1)) {
            rules.push(format!("move = '{} {}'", x - origin.0, y - origin.1));
        }
    }
    if c["fullscreen"].as_i64().is_some_and(|f| f > 0) {
        rules.push("fullscreen = true".into());
    }
    // Only the focused window (first in the history) takes the focus back.
    if c["focusHistoryID"].as_i64() != Some(0) {
        rules.push("no_initial_focus = true".into());
    }
    Some(format!("{{ {} }}", rules.join(", ")))
}

/// `s` as a Lua long string with a level of `=` that doesn't appear in it.
fn lua_long(s: &str) -> String {
    let mut eq = String::new();
    while s.contains(&format!("]{eq}]")) || s.ends_with(&format!("]{eq}")) {
        eq.push('=');
    }
    format!("[{eq}[{s}]{eq}]")
}

/// `s` single-quoted for `sh`.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
