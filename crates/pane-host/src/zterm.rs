//! `zterm` as a [`PaneHost`]: its CLI, and nothing of zterm anywhere else.
//!
//! The commands are `zterm ls`, `zterm events`, `zterm send`, `zterm keys`,
//! `zterm answer`, `zterm pane-attach`, `zterm tab new`, `zterm space new` and
//! `zterm close` (`zterm --skill` has the shape). The session's `--session`
//! is only passed when it is not the default one, like zterm's own ctl.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Result, anyhow};

use crate::{EventStream, PaneHost, PaneInfo, draft_from_screen, parse_panes};

pub const KIND: &str = "zterm";
/// The session used when a profile names none.
pub const DEFAULT_SESSION: &str = "default";
/// How many times a draft is cleared before the push gives up: Claude Code's
/// own key clears one row of a wrapped draft per press.
const CLEAR_PRESSES: usize = 4;
const CLEAR_ROUNDS: usize = 2;
/// zanagsu: the longest box set_draft empties with backspace (ctrl+u past it).
const BACKSPACE_CLEAR_MAX: usize = 2000;
/// zanagsu: the most characters edit_draft erases with backspace before
/// typing the rest (set_draft past it).
const EDIT_BACKSPACE_MAX: usize = 200;

/// zanagsu: what of `from` goes (from where `from` and `to` part to its end)
/// and what of `to` is typed after it.
fn draft_diff<'a>(from: &'a str, to: &'a str) -> (&'a str, &'a str) {
    let common = from
        .char_indices()
        .zip(to.chars())
        .find(|((_, a), b)| a != b)
        .map_or(from.len().min(to.len()), |((at, _), _)| at);
    // `common` is a char boundary of `from`; equal up to it, so of `to` too.
    (&from[common..], &to[common..])
}
/// zanagsu: Claude Code's key for the end of the draft's line (`end` only
/// goes to the end of the screen row a wrapped draft's cursor sits on).
const END: &str = "ctrl+e";
/// zanagsu: the longest piece of a line typed in one paste: Claude Code folds
/// a paste of more than ~800 characters into a `[Pasted text #N]`.
const PASTE_PIECE: usize = 600;
/// zanagsu #55: `zterm keys`' own pause between keys (its `--delay`).
const KEY_DELAY: u64 = 30;

pub struct ZtermHost {
    bin: String,
    session: String,
    /// zanagsu #1: one ctl connection to the session's server, kept open:
    /// a bridge reads its pane every 40 ms while Claude Code works, and a
    /// `zterm read` process per read was ~90 % of that read's CPU (17.5 %
    /// of a core with 8 working). The server answers any number of `CTL`
    /// frames on one connection. `None` until the first read, and again
    /// after one failed (the server upgraded in place, or went away).
    ctl: std::sync::Mutex<Option<CtlConn>>,
}

/// zanagsu #1: a ctl connection to zterm's server (`proto.rs`: a frame is
/// `[u32 LE len][u8 kind][u64 LE id][data]`, a `CTL` is JSON and its
/// `CTL_REPLY` carries the same id).
struct CtlConn {
    stream: std::os::unix::net::UnixStream,
    next: u64,
    /// Whether the last request left this process whole: past that, the
    /// server may have acted on it even if its answer never came.
    wrote: bool,
}

const CTL: u8 = 12;
const CTL_REPLY: u8 = 109;
/// The longest a read waits on the server, like `zterm`'s own ctl.
const CTL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

impl CtlConn {
    fn open(path: &std::path::Path) -> std::io::Result<Self> {
        let stream = std::os::unix::net::UnixStream::connect(path)?;
        stream.set_read_timeout(Some(CTL_TIMEOUT))?;
        stream.set_write_timeout(Some(CTL_TIMEOUT))?;
        Ok(Self {
            stream,
            next: 1,
            wrote: false,
        })
    }

    /// One request and its reply: `Ok(Err(said))` is the server's own no.
    fn request(
        &mut self,
        req: &serde_json::Value,
    ) -> std::io::Result<std::result::Result<serde_json::Value, String>> {
        use std::io::Write;
        let id = self.next;
        self.next += 1;
        self.wrote = false;
        self.stream.write_all(&ctl_frame(id, &req.to_string()))?;
        self.wrote = true;
        loop {
            let (kind, got, data) = read_frame(&mut self.stream)?;
            if kind != CTL_REPLY || got != id {
                continue;
            }
            let reply: serde_json::Value = serde_json::from_slice(&data)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            if reply["ok"].as_bool() == Some(true) {
                return Ok(Ok(reply));
            }
            // zanagsu #55: said as `zterm` says it on stderr (`{"error",
            // "code"}`): a caller tells an ask's refusal by its `"code":"ask"`.
            let error = reply["error"].as_str().unwrap_or("zterm said no");
            return Ok(Err(serde_json::json!({ "error": error, "code": reply["code"].as_str().unwrap_or("server") }).to_string()));
        }
    }
}

/// A `CTL` frame carrying `data` under `id`.
fn ctl_frame(id: u64, data: &str) -> Vec<u8> {
    let mut frame = Vec::with_capacity(13 + data.len());
    frame.extend_from_slice(&((9 + data.len()) as u32).to_le_bytes());
    frame.push(CTL);
    frame.extend_from_slice(&id.to_le_bytes());
    frame.extend_from_slice(data.as_bytes());
    frame
}

/// One frame off the connection: its kind, its id and its data.
fn read_frame(reader: &mut impl std::io::Read) -> std::io::Result<(u8, u64, Vec<u8>)> {
    let mut len = [0u8; 4];
    reader.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if !(9..=(64 << 20)).contains(&len) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "zterm frame of impossible length",
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let id = u64::from_le_bytes(body[1..9].try_into().unwrap_or_default());
    let kind = body[0];
    body.drain(..9);
    Ok((kind, id, body))
}

/// zanagsu #4: what a frame of an events subscription is.
#[derive(Debug, PartialEq)]
enum EventFrame {
    /// An event: the JSON line `zterm events` would have printed.
    Event(String),
    /// The server refused the subscription (`ok: false`).
    Refused,
    /// Not this subscription's (another kind or id).
    Other,
}

/// The id an events subscription goes under (as `zterm events` sends it).
const EVENTS_ID: u64 = 1;
/// How many times a cut subscription is opened again, 200 ms apart (2 s:
/// an in-place upgrade is back well within it).
const RETRIES: u32 = 10;

fn event_frame(kind: u8, id: u64, data: &[u8]) -> EventFrame {
    if kind != CTL_REPLY || id != EVENTS_ID {
        return EventFrame::Other;
    }
    let value: serde_json::Value = serde_json::from_slice(data).unwrap_or(serde_json::Value::Null);
    if value["ok"].as_bool() == Some(false) {
        return EventFrame::Refused;
    }
    EventFrame::Event(value.to_string())
}

/// zanagsu #4: a connection subscribed with `{"cmd":"events"}`, with no read
/// timeout (it waits for the next event as long as it takes).
fn subscribe(
    path: &std::path::Path,
    req: &str,
) -> std::io::Result<std::io::BufReader<std::os::unix::net::UnixStream>> {
    use std::io::Write;
    let mut stream = std::os::unix::net::UnixStream::connect(path)?;
    stream.set_write_timeout(Some(CTL_TIMEOUT))?;
    stream.write_all(&ctl_frame(EVENTS_ID, req))?;
    Ok(std::io::BufReader::new(stream))
}

/// zanagsu #4: `zterm events` without its process (~0.5 MB of Pss per
/// bridge and one for the rail): the events come over a second connection
/// to the server. A cut connection (the server upgraded in place: `exec`
/// cuts them all) is opened once more; when that fails, or the server
/// refuses the subscription, the `zterm events` process takes over.
struct SocketEvents {
    socket: PathBuf,
    req: String,
    reader: Option<std::io::BufReader<std::os::unix::net::UnixStream>>,
    /// How many times a cut connection is tried again, 200 ms apart.
    tries: u32,
    /// The process to fall back on.
    argv: Vec<String>,
    fallback: Option<EventStream>,
}

impl SocketEvents {
    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        loop {
            if let Some(fallback) = &mut self.fallback {
                return fallback.next_line();
            }
            let Some(reader) = &mut self.reader else {
                if let Some(reader) = self.reconnect() {
                    self.reader = Some(reader);
                    // What `zterm events` prints then (no pane: not an
                    // event); the server sends its picture of now again.
                    return Some(Ok("{\"ev\":\"reconnect\"}".to_string()));
                }
                match spawn_events(&self.argv) {
                    Ok(fallback) => self.fallback = Some(fallback),
                    Err(error) => return Some(Err(std::io::Error::other(error.to_string()))),
                }
                continue;
            };
            match read_frame(reader) {
                Ok((kind, id, data)) => match event_frame(kind, id, &data) {
                    EventFrame::Event(line) => {
                        self.tries = RETRIES;
                        return Some(Ok(line));
                    }
                    EventFrame::Other => {}
                    EventFrame::Refused => {
                        self.reader = None;
                        self.tries = 0;
                    }
                },
                Err(_) => self.reader = None,
            }
        }
    }

    fn reconnect(&mut self) -> Option<std::io::BufReader<std::os::unix::net::UnixStream>> {
        while self.tries > 0 {
            self.tries -= 1;
            std::thread::sleep(std::time::Duration::from_millis(200));
            if let Ok(reader) = subscribe(&self.socket, &self.req) {
                return Some(reader);
            }
        }
        None
    }
}

/// `zterm events` as a process, its stdout read line by line.
fn spawn_events(argv: &[String]) -> Result<EventStream> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("{} gave no events", argv[0]))?;
    Ok(EventStream::from_parts(child, stdout))
}

impl ZtermHost {
    /// The session, with zterm found the way the desktop finds it.
    pub fn new(session: &str) -> Self {
        Self::with_bin(bin(), session)
    }

    /// A given zterm, for a host that is not this computer's (`ZTERM_BIN`,
    /// a test's fake).
    pub fn with_bin(bin: impl Into<String>, session: &str) -> Self {
        Self {
            bin: bin.into(),
            session: session.to_string(),
            ctl: std::sync::Mutex::new(None),
        }
    }

    /// One zterm command, its session included.
    fn argv(&self, args: &[&str]) -> Vec<String> {
        let mut argv = vec![self.bin.clone()];
        argv.extend(args.iter().map(|arg| arg.to_string()));
        if self.session != DEFAULT_SESSION {
            argv.push("--session".to_string());
            argv.push(self.session.clone());
        }
        argv
    }

    /// zanagsu: [`Self::output`] with `text` last, after `--` (and after
    /// the session, which `--` would take as text).
    fn output_text(&self, args: &[&str], text: &str) -> Result<String> {
        let mut argv = self.argv(args);
        argv.push("--".to_string());
        argv.push(text.to_string());
        run_timeout(argv)
    }

    /// Run a command and hand back its stdout; the failure names what zterm
    /// said.
    fn output(&self, args: &[&str]) -> Result<String> {
        self.run(self.argv(args))
    }

    fn run(&self, argv: Vec<String>) -> Result<String> {
        let output = Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
            crate::trace::event(
                "zterm",
                0,
                "ctl_failed",
                serde_json::json!({"args": &argv[1..], "status": output.status.to_string(), "stderr": said}),
            );
            let said = match said.is_empty() {
                true => format!("`{}` exited with {}", argv.join(" "), output.status),
                false => said,
            };
            return Err(anyhow!("{said}"));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// The draft in `pane`'s input box, with the read's own failure kept:
    /// [`PaneHost::draft`] has no room for it.
    fn screen_draft(&self, pane: u64) -> Result<Option<String>> {
        // zanagsu: a read that fails or finds no box goes to the prompt trace,
        // once per change: the app's reader polls the box all the time, and a
        // pane on a dialog would write a line per read.
        let read = self.screen_draft_raw(pane);
        static LAST: std::sync::Mutex<Vec<(u64, u8)>> = std::sync::Mutex::new(Vec::new());
        let kind = match &read {
            Err(_) => 0,
            Ok(None) => 1,
            Ok(Some(_)) => 2,
        };
        if let Ok(mut last) = LAST.lock() {
            match last.iter_mut().find(|(seen, _)| *seen == pane) {
                Some((_, was)) if *was == kind => return read,
                Some((_, was)) => *was = kind,
                None => last.push((pane, kind)),
            }
        }
        match &read {
            Err(error) => crate::trace::event(
                "zterm",
                pane,
                "screen_draft",
                serde_json::json!({"result": "err", "why": "read failed", "error": format!("{error:#}")}),
            ),
            Ok(None) => crate::trace::event(
                "zterm",
                pane,
                "screen_draft",
                serde_json::json!({"result": "none", "why": "no input box on screen"}),
            ),
            Ok(Some(_)) => {}
        }
        read
    }

    fn screen_draft_raw(&self, pane: u64) -> Result<Option<String>> {
        let pane = pane.to_string();
        // zanagsu: `--exact` keeps the cursor row up to the cursor, its
        // trailing spaces too: a draft ending in a space reads with it (#74;
        // plain `--visible` trims every row). A zterm without it (an old
        // client says "unknown option", an old server ignores it) reads as
        // before.
        let screen = match self.ctl_read(&pane, true) {
            Some(screen) => screen?,
            None => match self.output(&["read", pane.as_str(), "--visible", "--exact"]) {
                Ok(screen) => screen,
                Err(_) => self.output(&["read", pane.as_str(), "--visible"])?,
            },
        };
        Ok(draft_from_screen(&screen))
    }

    /// zanagsu #1: `zterm read PANE --visible [--exact]` over the kept ctl
    /// connection, its text trimmed as the command's stdout was. `None`
    /// when the server cannot be reached that way (no socket where this
    /// process looks, a connection cut twice): the caller runs `zterm`.
    fn ctl_read(&self, pane: &str, exact: bool) -> Option<Result<String>> {
        let pane: u64 = pane.parse().ok()?;
        let req = serde_json::json!({
            "cmd": "read",
            "pane": pane,
            "lines": null,
            "visible": true,
            "exact": exact,
            "ansi": false,
        });
        Some(match self.ctl(&req)? {
            Ok(reply) => Ok(reply["text"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string()),
            Err(said) => Err(anyhow!("{said}")),
        })
    }

    /// zanagsu #1: one request over the kept ctl connection. `None` when the
    /// server cannot be reached that way; `Some(Err(said))` is its own no.
    fn ctl(
        &self,
        req: &serde_json::Value,
    ) -> Option<std::result::Result<serde_json::Value, String>> {
        let mut conn = self.ctl.lock().ok()?;
        // A kept connection that broke (the server upgraded in place: `exec`
        // cuts every connection) is opened once more, like zterm's own retry.
        for _ in 0..2 {
            if conn.is_none() {
                *conn = Some(CtlConn::open(&self.socket()).ok()?);
            }
            match conn.as_mut()?.request(req) {
                Ok(answer) => return Some(answer),
                Err(_) => {
                    let wrote = conn.as_ref().is_some_and(|conn| conn.wrote);
                    *conn = None;
                    // A `send` or `keys` that left and got no answer may have
                    // reached the pane: sent again (here or by the command)
                    // it would type twice. Said as `zterm` says it, which
                    // does not retry these two either.
                    if wrote && matches!(req["cmd"].as_str(), Some("send" | "keys")) {
                        let said = serde_json::json!({
                            "error": "the zterm server went away mid-request (the text may or may not have arrived)",
                            "code": "upgrade",
                        });
                        return Some(Err(said.to_string()));
                    }
                }
            }
        }
        None
    }

    /// zanagsu #58: what `zterm ls` prints (one pane's JSON per line), from
    /// a `{"cmd":"ls"}` over the kept ctl connection: no process. `None`
    /// when there is no socket to reach or the server said no; the caller
    /// runs `zterm ls` then.
    fn ctl_ls(&self) -> Option<String> {
        let reply = self.ctl(&serde_json::json!({ "cmd": "ls" }))?.ok()?;
        let panes = reply["panes"].as_array()?;
        Some(
            panes
                .iter()
                .map(|pane| pane.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// zanagsu #55: an order (`send`, `keys`, a rename, `focus`) over the
    /// kept ctl connection: a write and its reply instead of a `zterm`
    /// process (~45 ms from the desktop's rename to zterm). `None` when the
    /// server cannot be reached that way; the caller runs `zterm` then.
    fn ctl_order(&self, req: serde_json::Value) -> Option<Result<serde_json::Value>> {
        Some(self.ctl(&req)?.map_err(|said| anyhow!("{said}")))
    }

    /// zanagsu #55: `zterm keys PANE [--delay MS] KEYS…` over the ctl
    /// connection as the command sends it: all in one write with no pause,
    /// else one key per request `delay` apart (30 ms is the command's own).
    fn press(&self, pane: u64, keys: &[&str], delay: u64) -> Result<()> {
        let batches: Vec<&[&str]> = if delay == 0 {
            vec![keys]
        } else {
            keys.chunks(1).collect()
        };
        for (ix, batch) in batches.iter().enumerate() {
            if ix > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            let req =
                serde_json::json!({ "cmd": "keys", "pane": pane, "keys": batch, "mark": ix == 0 });
            match self.ctl_order(req) {
                Some(answer) => answer?,
                // No socket on the first key: the command does them all. Past
                // it (the server went mid-way), the rest go the same way.
                None => {
                    let number = pane.to_string();
                    let delay = delay.to_string();
                    let mut args = vec!["keys", number.as_str(), "--delay", delay.as_str()];
                    args.extend(keys[ix..].iter().copied());
                    return self.output(&args).map(|_| ());
                }
            };
        }
        Ok(())
    }

    /// The session's socket, where `zterm` itself looks: `--session` when it
    /// is not the default one, else `$ZTERM_SESSION`, else `default`, under
    /// `$XDG_RUNTIME_DIR/zterm` (or `/tmp/zterm-<uid>`).
    fn socket(&self) -> PathBuf {
        let session = match self.session.as_str() {
            DEFAULT_SESSION => std::env::var("ZTERM_SESSION")
                .ok()
                .filter(|session| !session.is_empty())
                .unwrap_or_else(|| DEFAULT_SESSION.to_string()),
            session => session.to_string(),
        };
        let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(dir) => PathBuf::from(dir).join("zterm"),
            None => {
                use std::os::unix::fs::MetadataExt;
                let uid = std::fs::metadata("/proc/self")
                    .map(|meta| meta.uid())
                    .unwrap_or_default();
                PathBuf::from(format!("/tmp/zterm-{uid}"))
            }
        };
        dir.join(format!("{session}.sock"))
    }

    /// zanagsu: the cursor to the end of a box holding `draft`. Claude Code's
    /// `ctrl+e` is the end of the line (its `end`, of the screen row: with the
    /// cursor on a wrapped draft's first row the tail landed mid-text) and
    /// `right` there goes on to the next line; a `right` at the very end does
    /// nothing. Never `down`: in a box recalled from the history it brings
    /// the next entry.
    fn to_end(&self, pane: u64, draft: &str) -> Result<()> {
        // zanagsu: the box is read once more right before the keys: a dialog
        // drawn since the caller's read (a permission ask) would take them,
        // and `send` refuses an ask but `keys` does not.
        let box_now = self.screen_draft(pane)?;
        if !box_now.as_deref().is_some_and(|now| box_holds(now, draft)) {
            return Err(anyhow!(
                "zterm pane {pane} no longer shows the box it was asked to edit; nothing was typed"
            ));
        }
        let mut keys = Vec::new();
        for _ in 1..draft.split('\n').count() {
            keys.extend([END, "right"]);
        }
        keys.push(END);
        self.press(pane, &keys, 0)
    }

    /// zanagsu: `text` typed into the box, never submitted: each line pasted
    /// in pieces Claude Code shows as text (it folds a paste of more than 3
    /// lines or ~800 characters into a `[Pasted text #N]`), with its own key
    /// for a new line between them.
    fn type_text(&self, pane: u64, text: &str) -> Result<()> {
        for (ix, line) in text.split('\n').enumerate() {
            if ix > 0 {
                self.press(pane, &["shift+enter"], KEY_DELAY)?;
            }
            let chars: Vec<char> = line.chars().collect();
            for piece in chars.chunks(PASTE_PIECE) {
                self.send(pane, &piece.iter().collect::<String>(), false)?;
            }
        }
        Ok(())
    }
}

impl PaneHost for ZtermHost {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn session(&self) -> &str {
        &self.session
    }

    fn list(&self) -> Result<Vec<PaneInfo>> {
        // Every pane, shells too: the rail mirrors all of zterm's spaces
        // (`--agents` keeps only the panes an agent runs in).
        let stdout = match self.ctl_ls() {
            Some(stdout) => stdout,
            None => {
                let argv = self.argv(&["ls"]);
                let output = Command::new(&argv[0])
                    .args(&argv[1..])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
                // zanagsu: a session with no panes (zterm just up, or every
                // pane closed) is an empty list, not a missing session: only
                // a failed `zterm ls` (no session, no server) is.
                if !output.status.success() {
                    return Err(anyhow!("no {KIND} session {}", self.session));
                }
                String::from_utf8_lossy(&output.stdout).into_owned()
            }
        };
        let mut panes = parse_panes(&stdout);
        // zanagsu: Claude Code says it is there (its SessionStart hook) seconds
        // after it is on screen: until then its process in the pane says it,
        // so the pane is a chat from the start.
        if panes.iter().any(|pane| pane.agent.is_none()) {
            let started = match foreground_pids(&stdout) {
                // zanagsu (#78): a zterm that names each pane's foreground
                // process: only those are read, not every process's.
                Some(fg) => fg
                    .into_iter()
                    .filter(|(_, pid)| {
                        std::fs::read(format!("/proc/{pid}/cmdline"))
                            .is_ok_and(|cmdline| interactive_claude(&cmdline))
                    })
                    .map(|(pane, _)| pane)
                    .collect(),
                None => {
                    let ids: Vec<u64> = panes.iter().map(|pane| pane.id).collect();
                    started_claudes_cached(&self.session, &ids)
                }
            };
            for pane in &mut panes {
                if pane.agent.is_none() && started.contains(&pane.id) {
                    pane.agent = Some("claude".to_string());
                }
            }
        }
        // zanagsu: a Claude Code pane whose status hook has not named its
        // session yet (started before the hook sent `sid:`/`tp:`, or idle
        // since): Claude Code's own record of the process says it.
        for pane in &mut panes {
            if pane.transcript.is_none()
                && is_claude(pane.agent.as_deref())
                && let Some((session_id, transcript)) = claude_session(pane.id, &self.session)
            {
                pane.session_id.get_or_insert(session_id);
                pane.transcript = Some(transcript);
            }
        }
        Ok(panes)
    }

    fn launch_model(&self, pane: u64) -> Option<String> {
        let pane = pane.to_string();
        // The agent is the oldest process of the pane started with a model.
        let mut pids: Vec<u32> = std::fs::read_dir("/proc")
            .ok()?
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect();
        pids.sort_unstable();
        pids.into_iter().find_map(|pid| {
            let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
            if !runs_in_pane(&environ, &pane, &self.session) {
                return None;
            }
            model_arg(&std::fs::read(format!("/proc/{pid}/cmdline")).ok()?)
        })
    }

    fn events(&self, panes: &[u64]) -> Result<EventStream> {
        let listed = panes
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut args: Vec<&str> = vec!["events"];
        // zanagsu: `--agents` drops the `close` of a pane (it carries no
        // agent), so a bridge following given panes never saw them go; and
        // the rail needs every pane's `rename` and `focus` too: no filter.
        if !listed.is_empty() {
            args.push("--pane");
            args.push(&listed);
        }
        let argv = self.argv(&args);
        // zanagsu #4: over the session's socket when it is there; the
        // process when it is not (no server where this process looks, a
        // test's fake zterm that only speaks the CLI).
        let req =
            serde_json::json!({ "cmd": "events", "panes": panes, "agents": false, "text": false })
                .to_string();
        let socket = self.socket();
        match subscribe(&socket, &req) {
            Ok(reader) => {
                let mut events = SocketEvents {
                    socket,
                    req,
                    reader: Some(reader),
                    tries: RETRIES,
                    argv,
                    fallback: None,
                };
                Ok(EventStream::from_lines(move || events.next_line()))
            }
            Err(_) => spawn_events(&argv),
        }
    }

    fn send(&self, pane: u64, text: &str, submit: bool) -> Result<()> {
        self.send_noted(pane, text, submit).map(|_| ())
    }

    fn send_noted(&self, pane: u64, text: &str, submit: bool) -> Result<Option<&'static str>> {
        let number = pane;
        let pane = pane.to_string();
        let mut args = vec!["send", pane.as_str()];
        if submit {
            args.push("--submit");
        }
        // zanagsu: the text after `--` (and after the session, which `--`
        // would take as text): a draft's tail that is `--submit` pressed
        // Enter on a half-typed box, and any other `--word` failed the push
        // for good ("opción desconocida").
        let req = serde_json::json!({
            "cmd": "send",
            "pane": number,
            "text": text,
            "submit": submit,
            "force": false,
            "wait": false,
            "timeout": 300.0,
        });
        if let Some(reply) = self.ctl_order(req) {
            return reply.map(|reply| send_note(&reply.to_string()));
        }
        let mut argv = self.argv(&args);
        argv.push("--".to_string());
        argv.push(text.to_string());
        self.run(argv).map(|reply| send_note(&reply))
    }

    fn keys(&self, pane: u64, keys: &[&str]) -> Result<()> {
        self.press(pane, keys, KEY_DELAY)
    }

    fn answer(&self, pane: u64, choice: Option<&str>, text: Option<&str>) -> Result<()> {
        let pane = pane.to_string();
        let mut args = vec!["answer", pane.as_str()];
        args.extend(choice);
        if let Some(text) = text {
            args.push("--text");
            args.push(text);
        }
        self.output(&args).map(|_| ())
    }

    fn draft(&self, pane: u64) -> Option<String> {
        self.screen_draft(pane).ok().flatten()
    }

    fn screen(&self, pane: u64) -> Option<String> {
        let pane = pane.to_string();
        match self.ctl_read(&pane, false) {
            Some(screen) => screen.ok(),
            None => self.output(&["read", pane.as_str(), "--visible"]).ok(),
        }
    }

    fn set_draft(&self, pane: u64, text: &str) -> Result<()> {
        // zanagsu: what the box held, what it was asked to hold and what it
        // holds after, in the prompt trace.
        let held = self.screen_draft(pane).ok().flatten();
        let result = self.set_draft_raw(pane, text);
        let left = self.screen_draft(pane).ok().flatten();
        crate::trace::event(
            "zterm",
            pane,
            "set_draft",
            serde_json::json!({
                "held": held,
                "text": text,
                "left": left,
                "error": result.as_ref().err().map(|error| format!("{error:#}")),
            }),
        );
        result
    }

    fn edit_draft(&self, pane: u64, from: &str, to: &str) -> Result<()> {
        // Only the difference is typed: the end typed on, or erased, after the
        // cursor goes to the end of the box (the person may have left it
        // mid-text in zterm). zanagsu: a draft of several lines too: typed
        // again whole on every pause, it flickered and, past 3 lines, Claude
        // Code folded it into a `[Pasted text #N]` nobody could read or edit.
        // zanagsu: also a change that is not at the end (a word fixed a few
        // back, a space the box read lost at a wrap): erased from where the
        // two part, and the rest typed. Before, anything but typing on or
        // erasing at the end went to set_draft, which emptied the box with
        // a kill key and made Claude Code draw its `ctrl+y` hint.
        let (gone, tail) = draft_diff(from, to);
        crate::trace::event(
            "zterm",
            pane,
            "edit_draft",
            serde_json::json!({"from": from, "to": to, "erased": gone, "typed": tail}),
        );
        if gone.is_empty() && tail.is_empty() {
            return Ok(());
        }
        let presses = gone.chars().count();
        // A chip (`[Image #1]`, `[Pasted text #2]`) goes with one backspace:
        // counted by its characters it would erase past it.
        if presses <= EDIT_BACKSPACE_MAX && !gone.contains('[') {
            self.to_end(pane, from)?;
            if presses > 0 {
                let keys = vec!["backspace"; presses];
                self.press(pane, &keys, 0)?;
            }
            if tail.is_empty() {
                return Ok(());
            }
            return self.type_text(pane, tail);
        }
        self.set_draft(pane, to)
    }

    fn attach_command(&self, pane: u64) -> Vec<String> {
        let pane = pane.to_string();
        self.argv(&["pane-attach", pane.as_str()])
    }

    fn create_tab(&self, space: Option<u64>, cwd: &str, run: Option<&str>) -> Result<()> {
        let mut args = vec!["tab".to_string(), "new".to_string()];
        if let Some(space) = space {
            args.push("--space".to_string());
            args.push(space.to_string());
        }
        args.push("--cwd".to_string());
        args.push(cwd.to_string());
        if let Some(run) = run {
            args.push("--run".to_string());
            args.push(run.to_string());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.output(&args).map(|_| ())
    }

    fn create_space(&self, cwd: &str) -> Result<()> {
        self.output(&["space", "new", "--cwd", cwd]).map(|_| ())
    }

    fn close(&self, pane: u64) -> Result<()> {
        let pane = pane.to_string();
        self.output(&["close", pane.as_str()]).map(|_| ())
    }

    fn move_space(&self, space: u64, by: i64) -> Result<()> {
        let space = space.to_string();
        let to = if by > 0 { "down" } else { "up" };
        self.output(&["space", "move", space.as_str(), to])
            .map(|_| ())
    }

    fn rename_space(&self, space: u64, name: &str) -> Result<()> {
        let space = space.to_string();
        // zanagsu #55: the space as the command sends it (its number as text).
        let req = serde_json::json!({ "cmd": "rename_space", "space": space, "name": name.trim() });
        if let Some(reply) = self.ctl_order(req) {
            return reply.map(|_| ());
        }
        // zanagsu: `--` after the session, so a name like `--x` is a name.
        self.output_text(&["space", "rename", space.as_str()], name.trim())
            .map(|_| ())
    }

    fn rename_tab(&self, pane: u64, name: &str) -> Result<()> {
        let req = serde_json::json!({ "cmd": "rename_tab", "pane": pane, "name": name.trim() });
        if let Some(reply) = self.ctl_order(req) {
            return reply.map(|_| ());
        }
        let pane = pane.to_string();
        self.output_text(&["tab", "rename", pane.as_str()], name.trim())
            .map(|_| ())
    }

    fn focus(&self, pane: u64) -> Result<()> {
        if let Some(reply) = self.ctl_order(serde_json::json!({ "cmd": "focus", "pane": pane })) {
            return reply.map(|_| ());
        }
        let pane = pane.to_string();
        run_timeout(self.argv(&["focus", pane.as_str()])).map(|_| ())
    }
}

/// zanagsu: a short command (focus, rename) that must not hang its caller:
/// killed after 3 s. Its output is a line, so the pipes never fill.
fn run_timeout(argv: Vec<String>) -> Result<String> {
    use std::io::Read;
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| anyhow!("cannot run {}: {error}", argv[0]))?;
    // zanagsu #43: the child is waited on, not polled every 5 ms (up to 5 ms
    // on every focus or rename); a watchdog kills it past 3 s. Its pipes are
    // read to their end first (they close when it exits or is killed) and
    // it is reaped only after the watchdog is done: the pid it signals is
    // still this child's, never a reused one.
    let pid = child.id();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        let late = matches!(
            finished.recv_timeout(std::time::Duration::from_secs(3)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        if late {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        late
    });
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut err);
    }
    let _ = done.send(());
    let late = watchdog.join().unwrap_or(false);
    let status = child.wait()?;
    if late {
        return Err(anyhow!("`{}` took more than 3 s", argv.join(" ")));
    }
    if !status.success() {
        let said = err.trim();
        return Err(match said.is_empty() {
            true => anyhow!("`{}` exited with {status}", argv.join(" ")),
            false => anyhow!("{said}"),
        });
    }
    Ok(out.trim().to_string())
}

/// The zterm program: `$ZTERM_BIN`, else `~/.local/bin/zterm` (an app started
/// from the compositor has no `~/.local/bin` on its PATH), else `zterm`.
pub fn bin() -> String {
    if let Some(bin) = std::env::var_os("ZTERM_BIN").filter(|bin| !bin.is_empty()) {
        return bin.to_string_lossy().into_owned();
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin/zterm");
        if local.is_file() {
            return local.to_string_lossy().into_owned();
        }
    }
    KIND.to_string()
}

fn is_claude(agent: Option<&str>) -> bool {
    matches!(agent, Some("claude" | "claude-code" | "cc"))
}

/// Claude Code's config dir: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
fn claude_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(PathBuf::from(std::env::var_os("HOME")?).join(".claude")),
    }
}

/// The session id and transcript of the Claude Code running in zterm pane
/// `pane` of `session`: Claude Code writes `sessions/<pid>.json` for each
/// running process, and the process's environment names its pane.
fn claude_session(pane: u64, session: &str) -> Option<(String, String)> {
    let dir = claude_dir()?;
    let pane = pane.to_string();
    for entry in std::fs::read_dir(dir.join("sessions")).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(pid) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if pid.parse::<u32>().is_err() {
            continue;
        }
        let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else {
            continue;
        };
        if !runs_in_pane(&environ, &pane, session) {
            continue;
        }
        let text = std::fs::read_to_string(&path).ok()?;
        let record: serde_json::Value = serde_json::from_str(&text).ok()?;
        let session_id = record["sessionId"].as_str()?.to_string();
        let cwd = record["cwd"].as_str().unwrap_or_default();
        // zanagsu: a session with no prompt yet has no file: the place
        // Claude Code will write it, so the pane is followed from the start.
        let projects = dir.join("projects");
        let transcript = match transcript_path(&projects, cwd, &session_id) {
            Some(path) => path,
            None if cwd.is_empty() => return None,
            None => projects
                .join(project_folder(cwd))
                .join(format!("{session_id}.jsonl")),
        };
        return Some((session_id, transcript.display().to_string()));
    }
    None
}

/// Whether a process environment (`NUL`-separated) says it runs in zterm
/// pane `pane` of `session` (`ZTERM_SESSION` unset is the default one).
fn runs_in_pane(environ: &[u8], pane: &str, session: &str) -> bool {
    let mut in_pane = false;
    let mut own_session = DEFAULT_SESSION.to_string();
    for var in environ.split(|byte| *byte == 0) {
        let var = String::from_utf8_lossy(var);
        if let Some(value) = var.strip_prefix("ZTERM_PANE=") {
            in_pane = value == pane;
        } else if let Some(value) = var.strip_prefix("ZTERM_SESSION=") {
            own_session = value.to_string();
        }
    }
    in_pane && own_session == session
}

/// zanagsu (#78): each pane's foreground process as `zterm ls` names it
/// (`fg_pid`), or `None` for a zterm that does not (then `/proc` is swept).
fn foreground_pids(ls: &str) -> Option<Vec<(u64, u32)>> {
    let mut named = false;
    let mut out = Vec::new();
    for line in ls.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let (Some(pane), Some(pid)) = (value["pane"].as_u64(), value["fg_pid"].as_u64()) else {
            continue;
        };
        named = true;
        out.push((pane, pid as u32));
    }
    named.then_some(out)
}

/// zanagsu (#78): [`started_claudes`] at most every 2 s per session: the
/// sweep reads every process's `/proc` (235-328 ms measured with ~600) and
/// the rail lists every half second. Swept on every read for 3 s after the
/// panes change (a tab opened to run `claude` is its chat at once); a
/// `claude` typed in an older shell pane of an older zterm turns into its
/// chat up to 2 s later.
fn started_claudes_cached(session: &str, panes: &[u64]) -> std::collections::HashSet<u64> {
    use std::time::{Duration, Instant};
    struct Swept {
        at: Instant,
        found: std::collections::HashSet<u64>,
        panes: Vec<u64>,
        changed: Instant,
    }
    static CACHE: std::sync::Mutex<Option<HashMap<String, Swept>>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|poison| poison.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    let changed = match cache.get(session) {
        Some(swept) if swept.panes == panes => swept.changed,
        _ => now,
    };
    if let Some(swept) = cache.get(session)
        && swept.panes == panes
        && changed.elapsed() > Duration::from_secs(3)
        && swept.at.elapsed() < Duration::from_secs(2)
    {
        return swept.found.clone();
    }
    let found = started_claudes(session);
    cache.insert(
        session.to_string(),
        Swept {
            at: now,
            found: found.clone(),
            panes: panes.to_vec(),
            changed,
        },
    );
    found
}

/// zanagsu: the panes of `session` whose foreground process is an interactive
/// Claude Code (`claude` without `-p`/`--print`: a script's one-shot run in a
/// shell pane is not the pane's agent).
fn started_claudes(session: &str) -> std::collections::HashSet<u64> {
    let mut panes = std::collections::HashSet::new();
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return panes;
    };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().filter(|name| name.parse::<u32>().is_ok()) else {
            continue;
        };
        let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        if !interactive_claude(&cmdline) {
            continue;
        }
        let foreground = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .is_some_and(|stat| in_foreground(&stat));
        if !foreground {
            continue;
        }
        let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) else {
            continue;
        };
        let pane = environ.split(|byte| *byte == 0).find_map(|var| {
            std::str::from_utf8(var)
                .ok()?
                .strip_prefix("ZTERM_PANE=")?
                .parse::<u64>()
                .ok()
        });
        if let Some(pane) = pane
            && runs_in_pane(&environ, &pane.to_string(), session)
        {
            panes.insert(pane);
        }
    }
    panes
}

/// A command line (`NUL`-separated) of `claude` run to talk to, not to print.
fn interactive_claude(cmdline: &[u8]) -> bool {
    let mut args = cmdline
        .split(|byte| *byte == 0)
        .map(String::from_utf8_lossy);
    let Some(program) = args.next() else {
        return false;
    };
    let base = |path: &str| path.rsplit('/').next().unwrap_or_default().to_string();
    // An install that is a script runs as `node …/claude` (or a shell).
    let named = base(&program) == "claude"
        || (matches!(
            base(&program).as_str(),
            "node" | "bun" | "sh" | "bash" | "dash"
        ) && args.next().is_some_and(|script| base(&script) == "claude"));
    named && !args.any(|arg| arg == "-p" || arg == "--print")
}

/// Whether `/proc/<pid>/stat` says the process's group owns its terminal.
fn in_foreground(stat: &str) -> bool {
    // After `(comm)`: state ppid pgrp session tty_nr tpgid.
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return false;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    matches!((fields.get(2), fields.get(5)), (Some(pgrp), Some(tpgid)) if pgrp == tpgid)
}

/// zanagsu: `--model X` or `--model=X` in a process command line
/// (`NUL`-separated).
fn model_arg(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline
        .split(|byte| *byte == 0)
        .map(String::from_utf8_lossy);
    while let Some(arg) = args.next() {
        let value = match arg.strip_prefix("--model=") {
            Some(value) => value.to_string(),
            None if arg == "--model" => args.next()?.into_owned(),
            None => continue,
        };
        return (!value.is_empty()).then_some(value);
    }
    None
}

/// Claude Code's folder name for a project: every non-alphanumeric as `-`.
fn project_folder(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `projects/<cwd with every non-alphanumeric as '-'>/<id>.jsonl`, or the
/// first project folder holding `<id>.jsonl`.
fn transcript_path(projects: &std::path::Path, cwd: &str, session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    let direct = projects.join(project_folder(cwd)).join(&file);
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// zanagsu: the tab's note for zterm's reply to a `send` (#87).
fn send_note(reply: &str) -> Option<&'static str> {
    let reply: serde_json::Value = serde_json::from_str(reply).ok()?;
    (reply["warning"] == "unknown_state")
        .then_some("This pane has no hook: there is no telling whether it is done.")
}

/// zanagsu: a box read as `now` holds `draft`. zterm trims the end of every
/// row it reads (#74): a draft ending in a space reads without it and is the
/// same box; a break near the edge reads as a wrap (#39): the same words in
/// the same order are the same box too. Until zterm reads rows untrimmed,
/// the space the box holds comes from what was typed (`draft`), never from
/// the read.
fn box_holds(now: &str, draft: &str) -> bool {
    now == draft || now == draft.trim_end() || now.split_whitespace().eq(draft.split_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_diff_types_only_what_changed() {
        assert_eq!(draft_diff("abc", "abc d"), ("", " d"));
        assert_eq!(draft_diff("abc d", "abc"), (" d", ""));
        assert_eq!(draft_diff("abc", "abc"), ("", ""));
        // A space the box read lost at a wrap: erased from there, not all.
        assert_eq!(
            draft_diff("fluido.ahora", "fluido. ahora l"),
            ("ahora", " ahora l")
        );
        assert_eq!(draft_diff("", "hola"), ("", "hola"));
        assert_eq!(draft_diff("canción", "cancion"), ("ón", "on"));
        assert_eq!(draft_diff("más", "má"), ("s", ""));
    }

    #[test]
    fn a_draft_ending_in_a_space_is_the_box_zterm_reads_trimmed() {
        assert!(box_holds("hola", "hola "));
        assert!(box_holds("hola", "hola  "));
        assert!(box_holds("dos\nlineas", "dos\nlineas "));
        assert!(box_holds("uno dos", "uno\ndos"));
        assert!(!box_holds("hola", "hola x"));
        assert!(!box_holds("hol", "hola "));
    }

    #[test]
    fn a_command_line_names_its_model() {
        assert_eq!(
            model_arg(b"claude\0--model\0claude-opus-5-5\0--effort\0medium\0").as_deref(),
            Some("claude-opus-5-5")
        );
        assert_eq!(
            model_arg(b"gs\0--model=nan/glm5.3\0").as_deref(),
            Some("nan/glm5.3")
        );
        assert_eq!(model_arg(b"sh\0-c\0claude --model opus\0"), None);
        assert_eq!(model_arg(b"claude\0--model\0"), None);
    }

    #[test]
    fn a_process_environment_names_its_pane_and_session() {
        let env = b"HOME=/h\0ZTERM_PANE=42\0ZTERM=0.1.0\0";
        assert!(runs_in_pane(env, "42", DEFAULT_SESSION));
        assert!(!runs_in_pane(env, "4", DEFAULT_SESSION));
        assert!(!runs_in_pane(env, "42", "work"));
        let env = b"ZTERM_SESSION=work\0ZTERM_PANE=42\0";
        assert!(runs_in_pane(env, "42", "work"));
        assert!(!runs_in_pane(b"HOME=/h\0", "42", DEFAULT_SESSION));
    }

    #[test]
    fn the_transcript_is_in_the_folder_named_after_the_cwd_or_found() {
        let projects =
            std::env::temp_dir().join(format!("pane-host-projects-{}", std::process::id()));
        let named = projects.join("-home-x-Dev-a-b");
        let other = projects.join("elsewhere");
        std::fs::create_dir_all(&named).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(named.join("s1.jsonl"), "").unwrap();
        std::fs::write(other.join("s2.jsonl"), "").unwrap();
        assert_eq!(
            transcript_path(&projects, "/home/x/Dev/a.b", "s1"),
            Some(named.join("s1.jsonl"))
        );
        assert_eq!(
            transcript_path(&projects, "/home/x/Dev/a.b", "s2"),
            Some(other.join("s2.jsonl"))
        );
        assert_eq!(transcript_path(&projects, "/home/x/Dev/a.b", "s3"), None);
        std::fs::remove_dir_all(&projects).unwrap();
    }

    #[test]
    fn a_zterm_that_names_the_foreground_process_spares_the_sweep() {
        let new = "{\"pane\":1,\"fg\":\"fish\",\"fg_pid\":40}\n{\"pane\":2}\n{\"pane\":3,\"fg\":\"claude\",\"fg_pid\":77}";
        assert_eq!(super::foreground_pids(new), Some(vec![(1, 40), (3, 77)]));
        // An older zterm: no `fg_pid` anywhere, `/proc` is swept.
        assert_eq!(super::foreground_pids("{\"pane\":1}\n{\"pane\":2}"), None);
    }

    fn frame(kind: u8, id: u64, data: &str) -> Vec<u8> {
        let mut bytes = ctl_frame(id, data);
        bytes[4] = kind;
        bytes
    }

    #[test]
    fn an_events_subscription_reads_its_own_frames() {
        let mut bytes = frame(CTL_REPLY, 1, r#"{"ev":"open","pane":3,"initial":true}"#);
        bytes.extend(frame(7, 1, "{}"));
        bytes.extend(frame(CTL_REPLY, 2, r#"{"ok":true}"#));
        bytes.extend(frame(CTL_REPLY, 1, r#"{"ok":false,"error":"no"}"#));
        let mut reader = std::io::Cursor::new(bytes);
        let mut next = || {
            let (kind, id, data) = read_frame(&mut reader).unwrap();
            event_frame(kind, id, &data)
        };
        let EventFrame::Event(line) = next() else {
            panic!("an event")
        };
        assert_eq!(
            crate::parse_event(&line).map(|event| (event.ev, event.pane)),
            Some(("open".to_string(), 3))
        );
        assert_eq!(next(), EventFrame::Other);
        assert_eq!(next(), EventFrame::Other);
        assert_eq!(next(), EventFrame::Refused);
        assert!(read_frame(&mut reader).is_err());
        // A length no frame has is an error, not a 4 GB read.
        assert!(read_frame(&mut std::io::Cursor::new(vec![3, 0, 0, 0, 1, 2, 3])).is_err());
    }

    #[test]
    fn a_cut_subscription_falls_back_on_the_process() {
        use std::io::Write;
        let (mut server, client) = std::os::unix::net::UnixStream::pair().unwrap();
        server
            .write_all(&frame(
                CTL_REPLY,
                1,
                r#"{"ev":"state","pane":4,"state":"working"}"#,
            ))
            .unwrap();
        let fake = std::env::temp_dir().join(format!("pane-host-events-{}.sh", std::process::id()));
        std::fs::write(&fake, "#!/bin/sh\necho '{\"ev\":\"close\",\"pane\":4}'\n").unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut events = SocketEvents {
            socket: PathBuf::from("/nonexistent/zterm.sock"),
            req: String::new(),
            reader: Some(std::io::BufReader::new(client)),
            tries: 0,
            argv: vec![fake.display().to_string()],
            fallback: None,
        };
        let mut stream = EventStream::from_lines(move || events.next_line());
        let event = stream.next_event().unwrap().unwrap();
        assert_eq!((event.ev.as_str(), event.pane), ("state", 4));
        drop(server);
        let event = stream.next_event().unwrap().unwrap();
        assert_eq!((event.ev.as_str(), event.pane), ("close", 4));
        assert!(stream.next_event().is_none());
        std::fs::remove_file(&fake).unwrap();
    }

    #[test]
    fn the_session_rides_on_every_command_except_the_default_one() {
        let host = ZtermHost::with_bin("/bin/zterm", "work");
        assert_eq!(
            host.argv(&["pane-attach", "7"]),
            vec!["/bin/zterm", "pane-attach", "7", "--session", "work"]
        );
        let host = ZtermHost::with_bin("/bin/zterm", DEFAULT_SESSION);
        assert_eq!(host.argv(&["close", "7"]), vec!["/bin/zterm", "close", "7"]);
    }
}

/// zanagsu: set_draft itself, under the trait method that traces it.
impl ZtermHost {
    fn set_draft_raw(&self, pane: u64, text: &str) -> Result<()> {
        let held = match self.screen_draft(pane)? {
            Some(draft) if draft == text => return Ok(()),
            Some(draft) => draft,
            // Not the box on screen (a dialog, the welcome): typing there would
            // land somewhere else.
            None => {
                return Err(anyhow!(
                    "zterm pane {pane} shows no input box; nothing was typed"
                ));
            }
        };
        let number = pane.to_string();
        // zanagsu: emptied with backspace from its end when it is short. Any
        // kill key (ctrl+u, ctrl+w) makes Claude Code draw `ctrl+y to paste
        // deleted text` on the prompt row, over the end of a long draft: the
        // box then read as the draft with the hint glued in («anteriormctrl+y
        // to paste deleted text ahora…») and the composer took it. Two
        // presses more: the read drops a trailing space.
        let presses = held.chars().count() + 2;
        if !held.is_empty() && presses <= BACKSPACE_CLEAR_MAX && self.to_end(pane, &held).is_ok() {
            let mut args = vec!["keys", number.as_str(), "--delay", "0"];
            args.extend(std::iter::repeat_n("backspace", presses));
            self.output(&args)?;
        }
        // Claude Code's own key for the box, a press per row of a wrapped
        // draft. The box is read again after the presses, never assumed empty.
        for _ in 0..CLEAR_ROUNDS {
            if self.screen_draft(pane)?.as_deref() == Some("") {
                break;
            }
            self.press(pane, &["ctrl+u"; CLEAR_PRESSES], KEY_DELAY)?;
            if self.screen_draft(pane)?.as_deref() == Some("") {
                break;
            }
        }
        if self.screen_draft(pane)?.as_deref() != Some("") {
            return Err(anyhow!(
                "zterm pane {number} did not clear its draft; nothing was typed"
            ));
        }
        // Typed into the box, not submitted: no Enter ever comes from here.
        self.type_text(pane, text)
    }
}
