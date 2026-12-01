//! zanagsu: live reload (ZANAGSU.md), like zterm's window. Once a second the
//! app looks at its own binary; when a build replaces it (and it stays put
//! for a second, so the linker is done, and no pane is working, so no agent
//! dies mid-turn) the workspaces are saved by the quit
//! hook, a detached helper waits for this process to exit and opens the new
//! binary in the same profile. On Hyprland the new window lands where this
//! one was (`hyprctl eval hl.exec_cmd` with a workspace rule). What ran in
//! the terminals and agents is lost; the layout comes back. Linux, not `raw`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use super::*;
use crate::features::app_profile;

impl Workspace {
    pub(super) fn watch_own_binary(&self, cx: &mut Context<Self>) {
        if !cfg!(target_os = "linux") || app_profile::active().name == app_profile::RAW {
            return;
        }
        let Some(exe) = std::env::current_exe().ok().map(live_exe) else {
            return;
        };
        let Some(start) = stamp(&exe) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let mut seen = start;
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
                // An agent mid-turn would die with the app: wait for quiet.
                let busy = this
                    .update(cx, |this, _| this.panes.values().any(|p| p.running))
                    .unwrap_or(false);
                if busy {
                    continue;
                }
                match spawn_reload(&exe) {
                    Ok(()) => {
                        cx.update(|cx| cx.quit());
                    }
                    Err(e) => eprintln!("gentle-shell-gpui: live reload failed: {e}"),
                }
                break;
            }
        })
        .detach();
    }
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
    let cmd = format!(
        "{} {} {}",
        quote(&exe.to_string_lossy()),
        app_profile::FLAG,
        quote(&app_profile::active().name)
    );
    let launch = match hypr_workspace() {
        Some(ws) => {
            let lua = format!("hl.exec_cmd({}, {{ workspace = '{ws} silent' }})", lua_long(&cmd));
            format!("hyprctl eval {} >/dev/null 2>&1 || exec {cmd}", quote(&lua))
        }
        None => format!("exec {cmd}"),
    };
    let pid = std::process::id();
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(format!(
            "i=0; while kill -0 {pid} 2>/dev/null && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; {launch}"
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

/// The Hyprland workspace of this process's window (id, or name for a
/// special one); `None` off Hyprland or when it isn't found.
fn hypr_workspace() -> Option<String> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let out = Command::new("hyprctl").args(["clients", "-j"]).output().ok()?;
    let clients: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let me = std::process::id() as u64;
    let c = clients
        .as_array()?
        .iter()
        .find(|c| c["pid"].as_u64() == Some(me))?;
    let ws = &c["workspace"];
    let ws = match ws["id"].as_i64() {
        Some(id) if id > 0 => id.to_string(),
        _ => ws["name"].as_str()?.to_string(),
    };
    // Into a single-quoted Lua string.
    Some(ws.replace('\\', "\\\\").replace('\'', "\\'"))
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
