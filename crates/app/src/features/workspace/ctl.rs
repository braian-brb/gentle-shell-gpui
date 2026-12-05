//! zanagsu: control socket for agents (`gentle-shell-gpui ctl …`, see
//! `crate::ctl_cli`). A thread accepts on `$XDG_RUNTIME_DIR/gentle-shell-gpui/
//! ctl.sock`, reads one JSON line per connection, hands it to the UI thread
//! and writes back one JSON line.
//!
//! Hot reload mounts a new workspace in the same process: each mount unlinks
//! the socket and binds a fresh one; the previous thread sees the path now
//! points to another inode (or its workspace is gone) and exits.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use super::*;

type Request = (String, async_channel::Sender<String>);

pub(super) fn start(window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(path) = crate::ctl_cli::socket_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("gentle-shell-gpui: ctl socket {}: {error}", path.display());
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    let (tx, rx) = async_channel::unbounded::<Request>();
    let _ = std::thread::Builder::new()
        .name("gs-ctl".into())
        .spawn(move || serve(listener, path, tx));
    cx.spawn_in(window, async move |this, cx| {
        while let Ok((line, reply)) = rx.recv().await {
            let Ok(out) = this.update_in(cx, |this, window, cx| handle(this, &line, window, cx))
            else {
                let _ = reply.try_send(error("workspace gone"));
                break;
            };
            let _ = reply.try_send(out);
        }
    })
    .detach();
}

fn inode(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.ino())
}

fn serve(listener: UnixListener, path: PathBuf, tx: async_channel::Sender<Request>) {
    let mine = inode(&path);
    loop {
        if tx.is_closed() || inode(&path) != mine {
            return;
        }
        match listener.accept() {
            Ok((stream, _)) => answer(stream, &tx),
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}

fn answer(stream: UnixStream, tx: &async_channel::Sender<Request>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    let _ = BufReader::new(&stream).read_line(&mut line);
    let (reply_tx, reply_rx) = async_channel::bounded(1);
    let out = if tx.send_blocking((line, reply_tx)).is_ok() {
        reply_rx
            .recv_blocking()
            .unwrap_or_else(|_| error("no reply from the UI"))
    } else {
        error("workspace gone")
    };
    let _ = (&stream).write_all(format!("{out}\n").as_bytes());
}

fn error(message: &str) -> String {
    json!({ "ok": false, "error": message }).to_string()
}

fn overlay_name(overlay: &Overlay) -> &'static str {
    match overlay {
        Overlay::Providers(_) => "providers",
        Overlay::Sessions(_) => "sessions",
        Overlay::Fork(_) => "fork",
        Overlay::Palette(_) => "palette",
        Overlay::Explorer(_) => "explorer",
        Overlay::Usage(_) => "usage",
        Overlay::Memory(_) => "memory",
        Overlay::Docs(_) => "docs",
        Overlay::Settings(_) => "settings",
        Overlay::Profiles(_) => "profiles",
        Overlay::Review(_) => "review",
        Overlay::Onboarding(_) => "onboarding",
        Overlay::Welcome(_) => "welcome",
    }
}

fn handle(this: &mut Workspace, line: &str, window: &mut Window, cx: &mut Context<Workspace>) -> String {
    let request: serde_json::Value = match serde_json::from_str(line.trim()) {
        Ok(value) => value,
        Err(e) => return error(&format!("bad request: {e}")),
    };
    let open = this.overlay.as_ref().map(|(overlay, _)| overlay_name(overlay));
    match request["cmd"].as_str() {
        Some("state") => json!({
            "ok": true,
            "overlay": open,
            "spaces": this.spaces.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
            "active": this.current,
        })
        .to_string(),
        // The onboarding's Skip emits `OnboardingEvent::Close`, which lands
        // in `close_overlay` too.
        Some("overlay.close") => {
            if open.is_some() {
                this.close_overlay(window, cx);
            }
            json!({ "ok": true, "closed": open }).to_string()
        }
        // Built by name like a keymap entry and dispatched on the focused
        // element of the workspace window (deferred, so `ok` means queued).
        Some("action") => {
            let Some(name) = request["name"].as_str() else {
                return error("action needs a name");
            };
            match cx.build_action(name, None) {
                Ok(action) => {
                    window.dispatch_action(action, cx);
                    json!({ "ok": true, "action": name }).to_string()
                }
                Err(e) => json!({ "ok": false, "action": name, "error": e.to_string() }).to_string(),
            }
        }
        Some("actions") => {
            let mut names = cx.all_action_names().to_vec();
            names.sort_unstable();
            json!({ "ok": true, "actions": names }).to_string()
        }
        other => error(&format!("unknown cmd {other:?}")),
    }
}
