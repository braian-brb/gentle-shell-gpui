//! zanagsu: the zterm link (ZANAGSU.md, patch 14).
//!
//! A profile with `zterm_session` shows that zterm session's spaces, tabs and
//! panes in the sidebar: `zterm ls` (one JSON per pane) is read once and again,
//! and `zterm events --agents` (a child process, one JSON per line) keeps it
//! live and is reopened when it ends. A row opens a desktop terminal running
//! `zterm pane-attach PANE`, so the same pane is worked on from either side.
//! Without zterm or without the session there is one line saying so.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The program the link shells out to: `$ZTERM_BIN`, else `~/.local/bin/zterm`
/// (an app started from the compositor has no `~/.local/bin` on its PATH),
/// else `zterm` on the PATH.
pub fn bin() -> String {
    if let Some(bin) = std::env::var_os("ZTERM_BIN").filter(|b| !b.is_empty()) {
        return bin.to_string_lossy().into_owned();
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = std::path::Path::new(&home).join(".local/bin/zterm");
        if local.is_file() {
            return local.to_string_lossy().into_owned();
        }
    }
    "zterm".to_string()
}
/// The session used when a profile names none.
pub const DEFAULT_SESSION: &str = "default";

/// One pane of the session, as `zterm ls` reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub pane: u64,
    pub space: u64,
    pub space_name: String,
    pub tab: u64,
    pub agent: Option<String>,
    pub state: Option<String>,
    pub title: String,
    pub cwd: String,
    pub label: String,
    pub branch: String,
    /// The pane that opened this one (`zterm space new` / `tab new`): a task,
    /// not the space's own agent.
    pub parent: Option<u64>,
    /// The `.jsonl` of the Claude Code session running in the pane, and its
    /// id: a pane whose agent is claude can show a native chat from them.
    pub transcript: Option<String>,
    pub session_id: Option<String>,
}

impl Row {
    /// Whether the pane's chat can be shown natively: Claude Code with a
    /// transcript on disk.
    pub fn chat_ready(&self) -> bool {
        self.transcript
            .as_deref()
            .is_some_and(|path| std::path::Path::new(path).is_file())
            && matches!(self.agent.as_deref(), Some("claude" | "claude-code" | "cc"))
    }
}

/// The agent's glyph, like zterm's rail: each agent keeps its mark.
pub fn agent_glyph(agent: &str) -> char {
    match agent {
        "claude" | "claude-code" | "cc" => '\u{2733}',
        "pi" => '\u{3c0}',
        "gs" | "gentle" | "gentle-shell" => '\u{273f}',
        "codex" => '\u{058e}',
        _ => '\u{25cf}',
    }
}

/// How much an agent state asks for the eye: the same order zterm's rail
/// picks a space's mark with.
fn rank(state: Option<&str>) -> u8 {
    match state {
        Some("ask") => 4,
        Some("working") => 3,
        Some("done") => 2,
        Some(_) => 1,
        None => 0,
    }
}

impl Row {
    /// A line of `zterm ls`; `None` for anything else (a notice, a blank).
    pub fn parse(line: &str) -> Option<Row> {
        let value: Value = serde_json::from_str(line.trim()).ok()?;
        if !value.get("pane").is_some() {
            return None;
        }
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let num = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        let agent = value
            .get("agent")
            .and_then(Value::as_str)
            .filter(|a| !a.is_empty())
            .map(str::to_string);
        let parent = value.get("parent").and_then(Value::as_u64);
        let path = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        Some(Row {
            pane: num("pane"),
            space: num("space"),
            space_name: text("space_name"),
            tab: num("tab"),
            state: value
                .get("state")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            agent,
            title: text("title"),
            label: text("label"),
            cwd: text("cwd"),
            branch: text("branch"),
            parent,
            transcript: path("transcript"),
            session_id: path("session_id"),
        })
    }

    /// What the row says: the agent's own title, else the plain one.
    pub fn name(&self) -> &str {
        if !self.label.is_empty() {
            &self.label
        } else if !self.title.is_empty() {
            &self.title
        } else {
            &self.space_name
        }
    }
}

/// What a thread reports back to the UI.
enum Msg {
    Rows(Vec<Row>),
    /// The pane's agent changed state (`zterm events`).
    State(u64, String),
    Error,
}

/// The link's live state, owned by the workspace.
#[derive(Default)]
pub struct Link {
    session: Option<String>,
    rows: Vec<Row>,
    error: Option<String>,
    /// The desktop pane showing each zterm pane.
    pub panes: HashMap<u64, crate::shared::pane::PaneId>,
    /// The spaces the rail shows open; the first one opens by itself.
    pub open: std::collections::HashSet<u64>,
    /// The first read already chose the space to open.
    seeded: bool,
    rx: Option<Receiver<Msg>>,
    /// A thread may read `zterm ls` again now.
    dirty: Option<Arc<AtomicBool>>,
    /// Where it polls and drops the finished work; set by the workspace.
    pub poll: Option<gpui_kit::Task<()>>,
}

impl Link {
    /// The panes as the last `zterm ls` reported them.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Start reading the session. Two threads: `events` (reopened when it
    /// ends) only says there is news, and the reader runs `ls` then; it also
    /// re-reads every few seconds in case a change was missed.
    pub fn start(&mut self, session: &str) {
        self.session = Some(session.to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = Some(rx);
        let dirty = Arc::new(AtomicBool::new(true));
        self.dirty = Some(dirty.clone());

        let events_session = session.to_string();
        let events_tx = tx.clone();
        let events_dirty = dirty.clone();
        std::thread::spawn(move || {
            // A zterm that goes away (or the session's socket) must not spin.
            let mut backoff = Duration::from_millis(200);
            loop {
                let child = std::process::Command::new(bin())
                    .args(["events", "--agents", "--session", &events_session])
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                let Ok(mut child) = child else {
                    if events_tx.send(Msg::Error).is_err() {
                        return;
                    }
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                };
                if let Some(out) = child.stdout.take() {
                    for line in BufReader::new(out).lines() {
                        let Ok(line) = line else { break };
                        events_dirty.store(true, Ordering::Relaxed);
                        if let Some((pane, state)) = parse_event(&line)
                            && events_tx.send(Msg::State(pane, state)).is_err()
                        {
                            let _ = child.kill();
                            return;
                        }
                    }
                }
                let _ = child.wait();
                // `events` exits when the server goes away: reopen shortly.
                backoff = Duration::from_millis(200);
                std::thread::sleep(backoff);
            }
        });

        let ls_session = session.to_string();
        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(10);
            loop {
                let wanted = dirty.swap(false, Ordering::Relaxed);
                if !wanted && last.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                last = Instant::now();
                let msg = match list(&ls_session) {
                    Ok(rows) => Msg::Rows(rows),
                    Err(_) => Msg::Error,
                };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
    }

    /// Take what the threads reported; `true` when the sidebar must redraw.
    pub fn poll_once(&mut self) -> bool {
        let Some(rx) = self.rx.as_ref() else {
            return false;
        };
        let mut changed = false;
        loop {
            match rx.try_recv() {
                Ok(Msg::Rows(rows)) => {
                    self.rows = rows;
                    self.error = None;
                    if !self.seeded
                        && let Some(first) = self.rows.first()
                    {
                        self.open.insert(first.space);
                        self.seeded = true;
                    }
                    changed = true;
                }
                Ok(Msg::State(pane, state)) => {
                    if let Some(row) = self.rows.iter_mut().find(|r| r.pane == pane) {
                        if row.state.as_deref() != Some(state.as_str()) {
                            row.state = Some(state);
                            changed = true;
                        }
                    }
                }
                Ok(Msg::Error) => {
                    if !self.rows.is_empty() || self.error.is_none() {
                        self.rows.clear();
                        changed = true;
                    }
                    let text = "zterm is not running this session".to_string();
                    if self.error.as_deref() != Some(text.as_str()) {
                        self.error = Some(text);
                        changed = true;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        changed
    }

    /// Whether the rail shows space `space`'s tabs.
    pub fn space_open(&self, space: u64) -> bool {
        self.open.contains(&space)
    }

    /// Open or fold space `space`.
    pub fn toggle_space(&mut self, space: u64) {
        if !self.open.remove(&space) {
            self.open.insert(space);
        }
    }

    /// The row that speaks for space `space`: its own agent (a pane no other
    /// pane opened) in the heaviest state, like zterm's rail; a space of only
    /// tasks falls back to any of them.
    pub fn space_row(&self, space: u64) -> Option<&Row> {
        let of_space = || self.rows.iter().filter(move |r| r.space == space);
        of_space()
            .filter(|r| r.agent.is_some() && r.parent.is_none())
            .max_by_key(|r| rank(r.state.as_deref()))
            .or_else(|| {
                of_space()
                    .filter(|r| r.agent.is_some())
                    .max_by_key(|r| rank(r.state.as_deref()))
            })
            .or_else(|| of_space().min_by_key(|r| r.pane))
    }

    /// The row that speaks for tab `tab` of `space`: its pane in the heaviest
    /// state, else its first one.
    pub fn tab_row(&self, space: u64, tab: u64) -> Option<&Row> {
        self.rows
            .iter()
            .filter(|r| r.space == space && r.tab == tab)
            .max_by_key(|r| (rank(r.state.as_deref()), std::cmp::Reverse(r.pane)))
    }

    /// Read the session again now (after a command of ours).
    pub fn refresh_now(&self) {
        if let Some(dirty) = &self.dirty {
            dirty.store(true, Ordering::Relaxed);
        }
    }

    /// The rows grouped as zterm shows them: spaces, then tabs.
    pub fn groups(&self) -> Vec<(u64, String, Vec<(u64, Vec<&Row>)>)> {
        let mut spaces: Vec<(u64, String, Vec<(u64, Vec<&Row>)>)> = Vec::new();
        for row in &self.rows {
            let space = match spaces.iter_mut().find(|(idx, _, _)| *idx == row.space) {
                Some(space) => space,
                None => {
                    spaces.push((row.space, row.space_name.clone(), Vec::new()));
                    spaces.last_mut().expect("just pushed")
                }
            };
            let tab = match space.2.iter_mut().find(|(idx, _)| *idx == row.tab) {
                Some(tab) => tab,
                None => {
                    space.2.push((row.tab, Vec::new()));
                    space.2.last_mut().expect("just pushed")
                }
            };
            tab.1.push(row);
        }
        spaces
    }
}

/// A line of `zterm events`: the pane whose agent changed state.
pub fn parse_event(line: &str) -> Option<(u64, String)> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    if value.get("ev")?.as_str()? != "state" {
        return None;
    }
    let pane = value.get("pane")?.as_u64()?;
    let state = value.get("state")?.as_str()?.to_string();
    Some((pane, state))
}

/// `zterm ls --session S`, parsed. The error is the line to show.
fn list(session: &str) -> Result<Vec<Row>, String> {
    let out = std::process::Command::new(bin())
        .args(["ls", "--session", session])
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|_| "zterm is not installed".to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let rows: Vec<Row> = text.lines().filter_map(Row::parse).collect();
    if rows.is_empty() {
        return Err("no zterm session".to_string());
    }
    Ok(rows)
}

/// A command of the link (`tab new`, `space new`, `close`, `pane-attach`),
/// run off the UI thread; the session is added when it is not the default.
pub fn command(session: &str, args: &[String]) {
    let mut all = args.to_vec();
    if session != DEFAULT_SESSION {
        all.push("--session".to_string());
        all.push(session.to_string());
    }
    std::thread::spawn(move || {
        let _ = std::process::Command::new(bin())
            .args(&all)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// The message the chat's composer sends: `zterm send PANE TEXT --submit`
/// (the text is one argument, Enter included through `--submit`).
pub fn send_argv(session: &str, pane: u64, text: &str) -> Vec<String> {
    let mut argv = vec![
        bin(),
        "send".to_string(),
        pane.to_string(),
        text.to_string(),
        "--submit".to_string(),
    ];
    if session != DEFAULT_SESSION {
        argv.push("--session".to_string());
        argv.push(session.to_string());
    }
    argv
}

/// Write `text` to pane `pane`, Enter included, off the UI thread.
pub fn send(session: &str, pane: u64, text: &str) {
    let argv = send_argv(session, pane, text);
    std::thread::spawn(move || {
        let _ = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// The argv of the desktop terminal that shows pane `pane`.
pub fn attach_argv(session: &str, pane: u64) -> Vec<String> {
    let mut argv = vec![bin(), "pane-attach".to_string(), pane.to_string()];
    if session != DEFAULT_SESSION {
        argv.push("--session".to_string());
        argv.push(session.to_string());
    }
    argv
}

thread_local! {
    /// The program the next terminal pane starts with instead of the shell.
    static NEXT_PROGRAM: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// The next terminal pane runs `argv` (read by the terminal factory).
pub fn set_next_program(argv: Vec<String>) {
    NEXT_PROGRAM.with(|next| *next.borrow_mut() = Some(argv));
}

/// That program, once.
pub fn take_next_program() -> Option<Vec<String>> {
    NEXT_PROGRAM.with(|next| next.borrow_mut().take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_lines_are_rows() {
        let line = r#"{"pane":7,"space":2,"space_name":"gs","tab":1,"agent":"claude","state":"working","title":"zterm","cwd":"/home/x/dev","label":"fix tabs","branch":"feat/gs-tabs"}"#;
        let row = Row::parse(line).expect("a row");
        assert_eq!(row.pane, 7);
        assert_eq!(row.space, 2);
        assert_eq!(row.space_name, "gs");
        assert_eq!(row.tab, 1);
        assert_eq!(row.agent.as_deref(), Some("claude"));
        assert_eq!(row.state.as_deref(), Some("working"));
        assert_eq!(row.name(), "fix tabs");
        assert_eq!(row.branch, "feat/gs-tabs");
        // A shell pane without an agent or a label.
        let plain = r#"{"pane":3,"space":1,"space_name":"dev","tab":2,"title":"~","cwd":"/tmp"}"#;
        let row = Row::parse(plain).expect("a row");
        assert_eq!(row.agent, None);
        assert_eq!(row.state, None);
        assert_eq!(row.name(), "~");
        assert_eq!(row.transcript, None);
        // A claude pane says where its transcript is.
        let claude = r#"{"pane":9,"space":1,"space_name":"dev","tab":1,"agent":"claude","transcript":"/home/x/.claude/projects/-home-x-dev/abc.jsonl","session_id":"abc"}"#;
        let row = Row::parse(claude).expect("a row");
        assert_eq!(row.session_id.as_deref(), Some("abc"));
        assert!(row.transcript.as_deref().unwrap().ends_with("abc.jsonl"));
        // Missing on disk: no native chat, the terminal as before.
        assert!(!row.chat_ready());
        // Anything else is not a pane.
        assert!(Row::parse("{\"ev\":\"ready\"}").is_none());
        assert!(Row::parse("not json").is_none());
    }

    #[test]
    fn events_carry_the_state() {
        let line = r#"{"ev":"state","pane":7,"agent":"claude","state":"ask","prev":"working"}"#;
        assert_eq!(parse_event(line), Some((7, "ask".to_string())));
        // open/close are not states.
        assert!(parse_event(r#"{"ev":"close","pane":7}"#).is_none());
        assert!(parse_event("{\"ev\":\"ready\"}").is_none());
        assert!(parse_event("garbage").is_none());
    }

    #[test]
    fn groups_keep_spaces_then_tabs() {
        let mut link = Link::default();
        let row = |pane: u64, space: u64, space_name: &str, tab: u64| Row {
            pane,
            space,
            space_name: space_name.to_string(),
            tab,
            ..Default::default()
        };
        link.rows = vec![row(1, 1, "dev", 1), row(2, 1, "dev", 2), row(3, 2, "gs", 1)];
        let groups = link.groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].1, "dev");
        assert_eq!(groups[0].2.len(), 2);
        assert_eq!(groups[0].2[0].1[0].pane, 1);
        assert_eq!(groups[1].2[0].1[0].pane, 3);
    }

    #[test]
    fn a_space_speaks_through_its_own_agent() {
        let row = |pane: u64, space: u64, agent: Option<&str>, state: Option<&str>, parent| Row {
            pane,
            space,
            tab: 1,
            agent: agent.map(str::to_string),
            state: state.map(str::to_string),
            parent,
            ..Default::default()
        };
        let link = Link {
            rows: vec![
                row(1, 1, Some("claude"), Some("working"), None),
                // A task of that pane, asking: the space is still its agent's.
                row(2, 1, Some("claude"), Some("ask"), Some(1)),
                row(3, 1, None, None, None),
                // A space of tasks only falls back to any of them.
                row(4, 2, Some("pi"), Some("done"), Some(9)),
            ],
            ..Default::default()
        };
        assert_eq!(link.space_row(1).map(|r| r.pane), Some(1));
        assert_eq!(link.space_row(2).map(|r| r.pane), Some(4));
        assert!(link.space_row(3).is_none());
        // A tab picks its heaviest pane.
        assert_eq!(link.tab_row(1, 1).map(|r| r.pane), Some(2));
        assert_eq!(agent_glyph("claude"), '\u{2733}');
        assert_eq!(agent_glyph("gs"), '\u{273f}');
        assert_eq!(agent_glyph("algo"), '\u{25cf}');
    }

    #[test]
    fn the_first_read_opens_its_space_once() {
        let mut link = Link {
            rows: vec![Row {
                pane: 1,
                space: 3,
                ..Default::default()
            }],
            seeded: true,
            ..Default::default()
        };
        link.open.insert(3);
        assert!(link.space_open(3));
        assert!(!link.space_open(1));
        link.toggle_space(3);
        assert!(!link.space_open(3));
        link.toggle_space(3);
        assert!(link.space_open(3));
    }

    #[test]
    fn send_names_the_pane_and_submits() {
        let argv = send_argv("default", 7, "hola\nmundo");
        assert!(argv[0].ends_with("zterm"));
        assert_eq!(argv[1..3], ["send", "7"]);
        assert_eq!(argv[3], "hola\nmundo");
        assert_eq!(argv[4], "--submit");
        assert_eq!(
            send_argv("otra", 7, "x")[5..],
            ["--session".to_string(), "otra".to_string()]
        );
    }

    #[test]
    fn the_attach_argv_names_the_pane() {
        assert!(attach_argv("default", 12)[0].ends_with("zterm"));
        assert_eq!(attach_argv("default", 12)[1..], ["pane-attach", "12"]);
        assert_eq!(
            attach_argv("otra", 12)[1..],
            ["pane-attach", "12", "--session", "otra"]
        );
    }
}
