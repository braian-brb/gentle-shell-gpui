//! zanagsu: the pane host link (ZANAGSU.md, patch 14).
//!
//! A profile with a `pane_host` shows that host's spaces, tabs and panes in
//! the sidebar through [`pane_host::PaneHost`] (`zterm` is the one host today):
//! its panes are read once and again, and its `events` stream (a child
//! process, one JSON per line) keeps them live and is reopened when it ends.
//! A row opens a desktop terminal running the host's `attach_command`, or,
//! for a Claude Code pane with a transcript, an agent tab that follows it, so
//! the same pane is worked on from either side. Without the host or without
//! the session there is one line saying so.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use pane_host::{PaneHost, PaneInfo, from_config};

use crate::features::app_profile::PaneHostConfig;

/// What a pane's row says: its label, else its title, else its space.
pub fn pane_name(pane: &PaneInfo) -> &str {
    if !pane.label.is_empty() {
        &pane.label
    } else if !pane.title.is_empty() {
        &pane.title
    } else {
        &pane.space_name
    }
}

/// Whether the pane's chat can be shown natively: it runs Claude Code, or Pi
/// (gs) with its session file named.
/// zanagsu: the file need not be on disk — neither agent writes it before the
/// first prompt, and a pane just started (`claude`, `gs`) is a chat from its
/// first frame: the bridge follows the file once the pane names or writes it.
/// zanagsu (#76): what a saved pane number is checked against after a
/// restart: its agent's session, else its transcript, else its folder.
pub fn row_key(row: &PaneInfo) -> String {
    row.session_id
        .clone()
        .or_else(|| row.transcript.clone())
        .unwrap_or_else(|| row.cwd.clone())
}

/// zanagsu (#44): what tells a pane apart for the follow tabs: its session or
/// its transcript, never its folder (a shell beside the Claude Code, or a
/// Claude Code that has no session yet, shares it). None: nothing to tell.
pub fn identity_key(row: &PaneInfo) -> Option<String> {
    row.session_id.clone().or_else(|| row.transcript.clone())
}

/// zanagsu (#44): the follow tabs' numbers whose pane is now another one:
/// the key the number had (`followed`) is listed under another number, so
/// the pane moved there (a zterm restart renumbered the panes; two Claude
/// Code in split, same tab and folder, can swap numbers). The pane is found
/// again by its session, never by its folder or its order: a key that only
/// changed (a `/clear`) without showing up elsewhere is the same pane.
pub fn moved_follows(followed: &HashMap<u64, String>, listed: &HashMap<u64, String>) -> Vec<u64> {
    let mut moved: Vec<u64> = followed
        .iter()
        .filter(|(id, key)| {
            // None too: the old number now holds a pane with no session yet (a
            // shell), and the session shows up under another one.
            listed.get(id) != Some(*key)
                && listed
                    .iter()
                    .any(|(other, now)| other != *id && now == *key)
        })
        .map(|(id, _)| *id)
        .collect();
    moved.sort();
    moved
}

pub fn chat_ready(pane: &PaneInfo) -> bool {
    if runs_pi(pane) {
        return pane.transcript.is_some();
    }
    matches!(pane.agent.as_deref(), Some("claude" | "claude-code" | "cc"))
}

/// Whether the pane runs Pi (gs is Pi inside Gentle Shell): its transcript is
/// Pi's own session file, followed with `--follow-format pi`.
pub fn runs_pi(pane: &PaneInfo) -> bool {
    matches!(
        pane.agent.as_deref(),
        Some("pi" | "gs" | "gentle" | "gentle-shell")
    )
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

/// The panes grouped as the rail draws them: (space, its name, (tab, panes)).
pub type Groups<'a> = Vec<(u64, String, Vec<(u64, Vec<&'a PaneInfo>)>)>;

/// One tab of a space as the top strip draws it.
pub struct SpaceTab<'a> {
    /// The host's tab number.
    pub tab: u64,
    /// The pane that speaks for the tab: its heaviest, like the rail.
    pub row: &'a PaneInfo,
    /// Whether the desktop is showing this tab.
    pub active: bool,
}

/// What a thread reports back to the UI.
enum Msg {
    Rows(Vec<PaneInfo>),
    /// The pane's agent changed state (the host's events). zanagsu (#79):
    /// with the agent the event names, when it does.
    State(u64, String, Option<String>),
    /// zanagsu (#34): what a `state`, `rename` or `cwd` event says of the
    /// pane besides its state, applied as is (no `zterm ls` for it).
    Place(u64, Place),
    /// zanagsu: the host focused this pane (its own window or `zterm focus`);
    /// `true` for the snapshot a new stream starts with.
    Focus(u64, bool),
    Error,
    /// zanagsu: a command of ours the host refused (what it said): Alt+C
    /// (`Space`) and Alt+A (`Tab`) stop waiting for what they asked; a refused
    /// focus (`Focus`) is asked again next time; every refusal reads the panes
    /// again, so a row closed or renamed ahead of the host comes back as it is.
    Failed(Asked, String),
}

/// zanagsu (#34): the fields of a row an event carries; `None` is what the
/// event did not say.
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
    space_name: Option<String>,
    label: Option<String>,
    title: Option<String>,
    cwd: Option<String>,
    transcript: Option<String>,
    session_id: Option<String>,
}

impl Place {
    fn of(event: &pane_host::PaneEvent) -> Self {
        let said = |text: &str| (!text.is_empty()).then(|| text.to_string());
        Place {
            space_name: said(&event.info.space_name),
            // A `rename` always names the label: none is a label cleared.
            label: (event.ev == "rename").then(|| event.info.label.clone()),
            // zterm names the title in a `rename` since it sends one when the
            // title changes; an older zterm leaves it out (the reread brings it).
            title: said(&event.info.title),
            cwd: said(&event.info.cwd),
            transcript: event.info.transcript.clone(),
            session_id: event.info.session_id.clone(),
        }
    }

    /// Put what the event said on `row`; `true` when it changed.
    fn apply(&self, row: &mut PaneInfo) -> bool {
        let before = row.clone();
        let put = |to: &mut String, from: &Option<String>| {
            if let Some(from) = from {
                to.clone_from(from);
            }
        };
        put(&mut row.space_name, &self.space_name);
        put(&mut row.label, &self.label);
        put(&mut row.title, &self.title);
        put(&mut row.cwd, &self.cwd);
        if self.transcript.is_some() {
            row.transcript.clone_from(&self.transcript);
        }
        if self.session_id.is_some() {
            row.session_id.clone_from(&self.session_id);
        }
        *row != before
    }
}

/// zanagsu (#14): the threads' sender: each message also rings the
/// workspace (a full ring is already waiting to be heard).
#[derive(Clone)]
struct Waking {
    tx: std::sync::mpsc::Sender<Msg>,
    wake: async_channel::Sender<()>,
}

impl Waking {
    fn send(&self, msg: Msg) -> Result<(), std::sync::mpsc::SendError<Msg>> {
        self.tx.send(msg)?;
        let _ = self.wake.try_send(());
        Ok(())
    }
}

/// zanagsu: what a refused command had asked the host for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Asked {
    Space,
    Tab,
    Focus(u64),
    Other,
}

/// The link's live state, owned by the workspace.
#[derive(Default)]
pub struct Link {
    /// The host the profile names; `None` until the link starts.
    host: Option<Arc<dyn PaneHost>>,
    session: Option<String>,
    rows: Vec<PaneInfo>,
    error: Option<String>,
    /// The agent tab following each pane.
    pub panes: HashMap<u64, crate::shared::pane::PaneId>,
    /// The terminal attached to each pane.
    pub terminals: HashMap<u64, crate::shared::pane::PaneId>,
    /// The panes whose terminal the person asked for over their chat (⌘⇧U):
    /// kept as terminals when their agent is there.
    pub manual: std::collections::HashSet<u64>,
    /// Follow tabs the person closed here: their panes are not opened again
    /// by themselves (zanagsu/e2e-sync.sh: a tab zterm made by itself opens).
    pub dismissed: std::collections::HashSet<u64>,
    /// The spaces the rail shows open; the first one opens by itself.
    pub open: std::collections::HashSet<u64>,
    /// The space the rail last chose: whose tabs the top strip shows.
    pub selected: Option<u64>,
    /// zanagsu: Alt+C asked the host for a space; the spaces there were then,
    /// and when it asked. The first read with one more opens its pane here;
    /// it stops waiting when the host refuses, or after 15 s (a space that
    /// shows up later is not pulled onto the screen).
    pub awaiting_space: Option<(std::collections::HashSet<u64>, std::time::Instant)>,
    /// zanagsu: Alt+A asked the host for a tab in this space; the panes
    /// there were then, and when it asked. The first read with a new pane in it
    /// opens it here; after 15 s (the tab never came) it stops waiting.
    pub awaiting_tab: Option<(u64, std::collections::HashSet<u64>, std::time::Instant)>,
    /// The first read already chose the space to open.
    seeded: bool,
    /// zanagsu: a read of the panes worked since the link started.
    listed: bool,
    rx: Option<Receiver<Msg>>,
    /// zanagsu: where the commands run off the UI thread say they failed.
    tx: Option<Waking>,
    /// zanagsu: what the host refused since the workspace last looked, for
    /// it to say (a notice); taken with [`Link::take_failures`].
    failures: Vec<String>,
    /// A thread may read the panes again now.
    dirty: Option<Arc<AtomicBool>>,
    /// zanagsu (#15): wakes the reader at once (an event, a command of ours)
    /// instead of its next look.
    reread_wake: Option<std::sync::mpsc::Sender<()>>,
    /// zanagsu (#14): rings when a thread reported something, so the
    /// workspace takes it at once instead of on a 50 ms timer.
    ui_wake: Option<async_channel::Sender<()>>,
    ui_woken: Option<async_channel::Receiver<()>>,
    /// zanagsu (#34): what the events said of each pane besides its state,
    /// and when: wins over a read older than the event, like `event_states`.
    event_places: HashMap<u64, (Place, Instant)>,
    /// Where it polls and drops the finished work; set by the workspace.
    pub poll: Option<gpui_kit::Task<()>>,
    /// zanagsu: the last `GSG_LINK_DUMP` written (e2e-sync.sh).
    pub last_dump: Option<String>,
    /// zanagsu: the panes this desktop asked the host to focus, oldest
    /// first: the first echo (`ev focus`) of one clears it and the older
    /// ones and is not followed back (no bounce); they expire after 5 s.
    asked: Vec<(u64, Instant)>,
    /// zanagsu: a pane the host focused by itself, for the workspace to show,
    /// and since when: kept until its row is listed (a tab just made), 3 s.
    pub host_focus: Option<(u64, Instant)>,
    /// zanagsu: the person moved here (a key, a click on the rail or the
    /// strip): the next `open_zterm_pane` is theirs and goes to the host.
    pub user_nav: bool,
    /// zanagsu: the pane the person chose here, waiting to be on screen to
    /// send its `focus` to the host.
    pub want_focus: Option<(u64, Instant)>,
    /// zanagsu: the pane zterm last said is focused (its `ev focus`, or what
    /// this desktop asked): asking for it again would get no echo.
    zterm_focused: Option<u64>,
    /// zanagsu: one worker sends focus and renames to the host in order;
    /// of the focus requests waiting, only the latest goes.
    ops: Option<std::sync::mpsc::Sender<Op>>,
    /// zanagsu: the last state the host's events gave each pane, and when:
    /// a read of the panes can be older than the event (zterm's `ls` keeps a
    /// copy for 250 ms, and the read may have started before the event), so
    /// for [`STATE_HOLD`] the event's state wins over the read's. zanagsu
    /// (#79): so does its agent over a read without one: a pane whose agent
    /// just started is a chat at once, not at the next fresh read (a zterm
    /// before fix/chat-4-zterm answers the read the event wakes with its
    /// copy of `ls`: 600 ms to open a new agent's tab, measured).
    event_states: HashMap<u64, (Option<String>, Option<String>, Instant)>,
    /// zanagsu: since when the host has failed every read (no read worked
    /// since): one failed read (a slow `zterm ls`, a server swapping itself)
    /// does not wipe the rail, only one that lasts [`ERROR_GRACE`].
    failing_since: Option<Instant>,
    /// zanagsu: the hot-reload key of each terminal in `terminals` (its
    /// `TerminalView::keep_key`): a reload builds new pane ids, and the
    /// terminal is found again by this key.
    pub terminal_keys: HashMap<u64, String>,
    /// zanagsu: terminals a hot reload left to find again by their key in
    /// the restored tabs (the workspace adopts them once they are there).
    pub kept_terminals: HashMap<u64, String>,
    /// zanagsu (#90): where each follow tab was (desktop space, tab index)
    /// when a hot reload dropped the workspace. Follow tabs are not saved
    /// and open again with the first read; there they go back to their
    /// place, not to the end of the current space.
    pub follow_slots: HashMap<u64, (usize, usize)>,
    /// zanagsu (#44): the key ([`row_key`]) of the pane each follow tab
    /// showed at the last read, to tell a pane that moved to another number
    /// (a zterm restart) from one that changed its session (`/clear`).
    pub follow_keys: HashMap<u64, String>,
    /// zanagsu (#76): the mirror the last run of the app saved, applied with
    /// the first read (when no hot reload parked a newer one).
    pub restored: Option<crate::features::workspaces::SavedZterm>,
    /// zanagsu (#76): the pane whose follow tab goes in front when it opens.
    pub front: Option<u64>,
    /// zanagsu (#76): the mirror as the layout last saved it: choosing a
    /// space or closing a chat saves the layout when it differs.
    pub last_saved: Option<crate::features::workspaces::SavedZterm>,
}

/// zanagsu: what a hot reload keeps of the link (stable types only, see
/// `gentle_keep`): the session it was for, the closed chats, the open
/// spaces, the chosen one, the ⌘⇧U terminals, each attached terminal's
/// keep key, and whether the first read already chose a space.
type KeptLink = (
    String,
    std::collections::HashSet<u64>,
    std::collections::HashSet<u64>,
    Option<u64>,
    std::collections::HashSet<u64>,
    HashMap<u64, String>,
    bool,
);
pub(crate) const KEEP: &str = "zterm-link";
/// zanagsu (#90): [`Link::follow_slots`] across a hot reload, apart from
/// [`KeptLink`] so a build before it still takes that back.
pub(crate) const KEEP_SLOTS: &str = "zterm-link-follow-slots";
/// zanagsu (#90): the zterm pane whose follow tab was in front when a hot
/// reload dropped the workspace: the restored layout holds no follow tab, so
/// without it the reload came back on a saved tab (the shell beside the chat).
pub(crate) const KEEP_FRONT: &str = "zterm-link-front";

/// zanagsu: what the host worker sends.
enum Op {
    Focus(u64),
    RenameSpace(u64, String),
    RenameTab(u64, String),
}

/// zanagsu: how often the panes are read again with no event from the host:
/// an agent typed in a shell pane says nothing until its own hook runs, and
/// the tab must turn into its chat as it starts.
/// zanagsu (#15): the host's events say every change but a title (a state,
/// with its agent, wakes a read when the agent is new), so this is only the
/// net under them.
const REREAD: Duration = Duration::from_secs(5);

/// zanagsu: how long an agent state the host's events gave wins over the
/// reads of the panes: longer than zterm's `ls` copy (250 ms) plus a read.
const STATE_HOLD: Duration = Duration::from_millis(1500);

/// zanagsu: how long the host may fail its reads before the rail says it
/// is not there (and drops the panes it showed).
const ERROR_GRACE: Duration = Duration::from_millis(1500);

/// zanagsu: an event's state as a row carries it: `gone` (its agent left)
/// is no state at all, like a read without the agent.
fn event_state(state: &str) -> Option<String> {
    (state != "gone").then(|| state.to_string())
}

/// zanagsu (#91): the session to watch. A profile that leaves zterm's
/// default one takes the session zterm gave the desktop's environment
/// (`ZTERM_SESSION`, set in every zterm pane): a desktop started from a pane
/// of `zterm --session work` shows `work`, not an empty default.
fn host_session(config: &PaneHostConfig, env: Option<String>) -> String {
    match env.as_deref().map(str::trim) {
        Some(env) if config.kind == "zterm" && config.session == "default" && !env.is_empty() => {
            env.to_string()
        }
        _ => config.session.clone(),
    }
}

/// zanagsu (#76): what the first read takes back of what the last run of
/// the app saved, for the panes that still have the key they were saved
/// with: the closed chats, the pane in front and the chosen space.
fn restored_for(
    saved: Option<crate::features::workspaces::SavedZterm>,
    session: Option<&str>,
    rows: &[PaneInfo],
) -> Option<(Vec<u64>, Option<u64>, Option<u64>)> {
    let saved = saved.filter(|saved| Some(saved.session.as_str()) == session)?;
    let here = |(id, key): &(u64, String)| {
        rows.iter()
            .find(|row| row.id == *id && row_key(row) == *key)
    };
    let closed = saved
        .dismissed
        .iter()
        .filter(|closed| here(closed).is_some())
        .map(|closed| closed.0)
        .collect();
    let front = saved.front.as_ref().and_then(here).map(|row| row.id);
    let space = saved.selected.as_ref().and_then(here).map(|row| row.space);
    Some((closed, front, space))
}

impl Link {
    /// zanagsu: a hot reload is dropping the workspace: what the person did
    /// with the mirror (closed chats, open and chosen spaces, attached
    /// terminals) is parked for the next build's link. Without it every
    /// reload opened the closed chats again, jumped the rail to the first
    /// space and attached a second terminal to each pane that had one.
    pub fn park(&self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if !gentle_keep::reloading() {
            return;
        }
        let keys: HashMap<u64, String> = self
            .terminal_keys
            .iter()
            .filter(|(pane, _)| self.terminals.contains_key(pane))
            .map(|(pane, key)| (*pane, key.clone()))
            .chain(self.kept_terminals.clone())
            .collect();
        let kept: KeptLink = (
            session,
            self.dismissed.clone(),
            self.open.clone(),
            self.selected,
            self.manual.clone(),
            keys,
            self.seeded,
        );
        gentle_keep::park(KEEP, kept);
        gentle_keep::park(
            KEEP_SLOTS,
            (self.session.clone(), self.follow_slots.clone()),
        );
        gentle_keep::park(KEEP_FRONT, (self.session.clone(), self.front));
    }

    /// zanagsu: take back what the last build's link parked, when it was for
    /// this session.
    fn unpark(&mut self, session: &str) {
        if let Some((Some(was), slots)) =
            gentle_keep::take::<(Option<String>, HashMap<u64, (usize, usize)>)>(KEEP_SLOTS)
            && was == session
        {
            self.follow_slots = slots;
        }
        if let Some((Some(was), front)) =
            gentle_keep::take::<(Option<String>, Option<u64>)>(KEEP_FRONT)
            && was == session
        {
            self.front = front;
        }
        let Some((was, dismissed, open, selected, manual, keys, seeded)) =
            gentle_keep::take::<KeptLink>(KEEP)
        else {
            return;
        };
        if was != session {
            return;
        }
        self.dismissed = dismissed;
        self.open = open;
        self.selected = selected;
        self.manual = manual;
        self.kept_terminals = keys;
        self.seeded = seeded;
    }

    /// zanagsu (#76): the mirror as [`SavedZterm`] for the saved layout.
    /// Before the first read it is still what the last run saved.
    pub fn saved(&self, front: Option<u64>) -> Option<crate::features::workspaces::SavedZterm> {
        let session = self.session.clone()?;
        if !self.listed() {
            return self.restored.clone();
        }
        let keyed = |id: u64| {
            self.rows
                .iter()
                .find(|row| row.id == id)
                .map(|row| (id, row_key(row)))
        };
        let mut dismissed: Vec<_> = self.dismissed.iter().filter_map(|id| keyed(*id)).collect();
        dismissed.sort();
        let selected = self
            .selected
            .and_then(|space| self.rows.iter().find(|row| row.space == space))
            .map(|row| (row.id, row_key(row)));
        Some(crate::features::workspaces::SavedZterm {
            session,
            dismissed,
            selected,
            front: front.and_then(keyed),
        })
    }

    /// The panes as the last read reported them.
    pub fn rows(&self) -> &[PaneInfo] {
        &self.rows
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// zanagsu: whether the rows are what the host listed last (a read
    /// worked and none failed since): a pane missing from them is gone.
    pub fn listed(&self) -> bool {
        self.listed && self.error.is_none() && self.failing_since.is_none()
    }

    /// Whether a desktop pane here already shows pane `pane`.
    pub fn shows(&self, pane: u64) -> bool {
        self.panes.contains_key(&pane) || self.terminals.contains_key(&pane)
    }

    /// Start reading the host's session. Two threads: `events` (reopened when
    /// it ends) only says there is news, and the reader lists the panes then;
    /// it also re-reads every few seconds in case a change was missed.
    pub fn start(&mut self, config: &PaneHostConfig) {
        let session = host_session(config, std::env::var("ZTERM_SESSION").ok());
        self.session = Some(session.clone());
        self.unpark(&session);
        let host = match from_config(&config.kind, &session) {
            Ok(host) => Arc::<dyn PaneHost>::from(host),
            Err(error) => {
                self.host = None;
                self.error = Some(error.to_string());
                return;
            }
        };
        self.host = Some(host.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = Some(rx);
        let (ui_wake, ui_woken) = async_channel::bounded::<()>(1);
        self.ui_wake = Some(ui_wake.clone());
        self.ui_woken = Some(ui_woken);
        let tx = Waking { tx, wake: ui_wake };
        self.tx = Some(tx.clone());
        let (ops_tx, ops_rx) = std::sync::mpsc::channel::<Op>();
        self.ops = Some(ops_tx);
        let ops_host = host.clone();
        let ops_said = tx.clone();
        std::thread::spawn(move || {
            let kind = ops_host.kind();
            while let Ok(first) = ops_rx.recv() {
                let mut batch = vec![first];
                batch.extend(ops_rx.try_iter());
                let last_focus = batch.iter().rposition(|op| matches!(op, Op::Focus(_)));
                for (i, op) in batch.into_iter().enumerate() {
                    // zanagsu (#81): what the host refuses is said, not dropped.
                    let (asked, what, done) = match op {
                        Op::Focus(pane) if Some(i) == last_focus => {
                            (Asked::Focus(pane), "show the pane", ops_host.focus(pane))
                        }
                        Op::Focus(_) => continue,
                        Op::RenameSpace(space, name) => (
                            Asked::Other,
                            "rename the space",
                            ops_host.rename_space(space, &name),
                        ),
                        Op::RenameTab(pane, name) => (
                            Asked::Other,
                            "rename the tab",
                            ops_host.rename_tab(pane, &name),
                        ),
                    };
                    if let Err(error) = done {
                        let said = format!("{kind} could not {what}: {error}");
                        let _ = ops_said.send(Msg::Failed(asked, said));
                    }
                }
            }
        });
        let dirty = Arc::new(AtomicBool::new(true));
        self.dirty = Some(dirty.clone());

        let events_host = host.clone();
        let events_tx = tx.clone();
        // zanagsu: an event wakes the reader at once instead of at its next
        // 100 ms look, so the rail follows zterm in well under 150 ms.
        let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
        self.reread_wake = Some(wake_tx.clone());
        let events_dirty = dirty.clone();
        std::thread::spawn(move || {
            // A host that goes away (or the session's socket) must not spin.
            let mut backoff = Duration::from_millis(200);
            loop {
                let stream = events_host.events(&[]);
                let Ok(mut stream) = stream else {
                    if events_tx.send(Msg::Error).is_err() {
                        return;
                    }
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                };
                let opened = Instant::now();
                while let Some(event) = stream.next_event() {
                    let Ok(event) = event else { break };
                    // zanagsu (#34): what the event carries is applied as is;
                    // only what changes the structure (open, close, move,
                    // ready) or the branch (cwd) reads the panes again.
                    if !matches!(event.ev.as_str(), "state" | "rename" | "focus") {
                        events_dirty.store(true, Ordering::Relaxed);
                        let _ = wake_tx.send(());
                    }
                    if matches!(event.ev.as_str(), "state" | "rename" | "cwd")
                        && events_tx
                            .send(Msg::Place(event.pane, Place::of(&event)))
                            .is_err()
                    {
                        return;
                    }
                    if event.ev == "focus"
                        && events_tx
                            .send(Msg::Focus(event.pane, event.initial))
                            .is_err()
                    {
                        return;
                    }
                    if let Some(state) = event.state()
                        && events_tx
                            .send(Msg::State(
                                event.pane,
                                state.to_string(),
                                event.info.agent.clone(),
                            ))
                            .is_err()
                    {
                        return;
                    }
                }
                // The stream ends when the host goes away: reopen shortly.
                // zanagsu (#44): one that ends at once (no server for the
                // session: `zterm events` starts and quits) waits longer each
                // time, up to 5 s, instead of a new process every 200 ms; one
                // that ran a while (the server swapped itself) starts over.
                if opened.elapsed() > Duration::from_secs(5) {
                    backoff = Duration::from_millis(200);
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        });

        std::thread::spawn(move || {
            let mut last = Instant::now() - Duration::from_secs(10);
            loop {
                let wanted = dirty.swap(false, Ordering::Relaxed);
                if !wanted && last.elapsed() < REREAD {
                    // zanagsu (#15): whoever sets `dirty` also wakes this.
                    let left = REREAD.saturating_sub(last.elapsed());
                    if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
                        wake_rx.recv_timeout(left)
                    {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    continue;
                }
                last = Instant::now();
                let msg = match host.list() {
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
                    // zanagsu: zterm numbers spaces by position, so closing
                    // one renumbers the ones after it: the chosen space (and
                    // the open ones) follow their panes, not their numbers.
                    // zanagsu (#92): a space none of whose panes is left was
                    // closed: its number is the next space's now, so it is
                    // no longer open, and the chosen one becomes the space of
                    // the pane zterm focuses (else the first).
                    let follow = |space: u64, old: &[PaneInfo], new: &[PaneInfo]| {
                        let mut had = old.iter().filter(|r| r.space == space).peekable();
                        if had.peek().is_none() {
                            return Some(space);
                        }
                        had.find_map(|r| new.iter().find(|n| n.id == r.id))
                            .map(|n| n.space)
                    };
                    if let Some(space) = self.selected {
                        self.selected = follow(space, &self.rows, &rows).or_else(|| {
                            let focused = self.zterm_focused?;
                            rows.iter().find(|r| r.id == focused).map(|r| r.space)
                        });
                    }
                    self.open = self
                        .open
                        .iter()
                        .filter_map(|space| follow(*space, &self.rows, &rows))
                        .collect();
                    // zanagsu (#38): the host is back after it was gone (the
                    // rail said it was not running): a restarted zterm gives
                    // its restored panes new numbers, so what this side keeps
                    // by number (closed chats, ⌘⇧U terminals) is another
                    // pane's now.
                    if self.listed && self.error.is_some() {
                        self.dismissed.clear();
                        self.manual.clear();
                    }
                    let before = std::mem::replace(&mut self.rows, rows);
                    // A state an event gave since this read started is newer
                    // than the read: kept, or the rail jumps back to the old
                    // state until the next read (half a second).
                    self.event_states
                        .retain(|_, (_, _, at)| at.elapsed() < STATE_HOLD);
                    self.event_places
                        .retain(|_, (_, at)| at.elapsed() < STATE_HOLD);
                    for row in &mut self.rows {
                        if let Some((place, _)) = self.event_places.get(&row.id) {
                            place.apply(row);
                        }
                        if let Some((state, agent, _)) = self.event_states.get(&row.id) {
                            row.state = state.clone();
                            if row.agent.is_none() && state.is_some() {
                                row.agent = agent.clone();
                            }
                        }
                    }
                    // zanagsu (#80): the same panes as before redraw nothing:
                    // a read every half second marked a change each time, and
                    // the whole window redrew twice a second at rest.
                    if self.rows != before || self.error.is_some() || !self.listed {
                        changed = true;
                    }
                    self.error = None;
                    self.failing_since = None;
                    self.listed = true;
                    if !self.seeded
                        && let Some((closed, front, space)) =
                            restored_for(self.restored.take(), self.session.as_deref(), &self.rows)
                    {
                        self.dismissed.extend(closed);
                        // #90: the one a hot reload parked is newer.
                        self.front = self.front.or(front);
                        if let Some(space) = space {
                            self.open.insert(space);
                            self.selected = Some(space);
                            self.seeded = true;
                            changed = true;
                        }
                    }
                    if !self.seeded
                        && let Some(first) = self.rows.first()
                    {
                        self.open.insert(first.space);
                        self.selected = Some(first.space);
                        self.seeded = true;
                        changed = true;
                    }
                }
                Ok(Msg::State(pane, state, agent)) => {
                    let state = event_state(&state);
                    self.event_states
                        .insert(pane, (state.clone(), agent.clone(), Instant::now()));
                    let mut reread = true;
                    if let Some(row) = self.rows.iter_mut().find(|r| r.id == pane) {
                        reread = false;
                        if row.state != state {
                            row.state = state.clone();
                            changed = true;
                        }
                        if row.agent.is_none() && state.is_some() && agent.is_some() {
                            row.agent = agent;
                            changed = true;
                            // zanagsu (#34): an agent just started in the
                            // pane: the rest of its row (title) is read.
                            reread = true;
                        }
                    }
                    if reread {
                        self.reread();
                    }
                }
                Ok(Msg::Place(pane, place)) => {
                    if let Some(row) = self.rows.iter_mut().find(|r| r.id == pane)
                        && place.apply(row)
                    {
                        changed = true;
                    }
                    self.event_places.insert(pane, (place, Instant::now()));
                }
                Ok(Msg::Focus(pane, initial)) => {
                    self.zterm_focused = Some(pane);
                    if initial {
                        continue;
                    }
                    self.asked
                        .retain(|(_, at)| at.elapsed() < Duration::from_secs(5));
                    match self.asked.iter().position(|(asked, _)| *asked == pane) {
                        // Our own request coming back: cleared, not followed.
                        Some(i) => _ = self.asked.drain(..=i),
                        // zterm moved by itself: what we asked is settled.
                        None => {
                            self.asked.clear();
                            self.host_focus = Some((pane, Instant::now()));
                            changed = true;
                        }
                    }
                }
                Ok(Msg::Error) => {
                    let since = *self.failing_since.get_or_insert_with(Instant::now);
                    if !self.rows.is_empty() && since.elapsed() < ERROR_GRACE {
                        continue;
                    }
                    if !self.rows.is_empty() || self.error.is_none() {
                        self.rows.clear();
                        changed = true;
                    }
                    let text = format!("{} is not running this session", self.kind());
                    if self.error.as_deref() != Some(text.as_str()) {
                        self.error = Some(text);
                        changed = true;
                    }
                }
                Ok(Msg::Failed(asked, said)) => {
                    match asked {
                        Asked::Space => self.awaiting_space = None,
                        Asked::Tab => self.awaiting_tab = None,
                        Asked::Focus(pane) => {
                            if self.zterm_focused == Some(pane) {
                                self.zterm_focused = None;
                            }
                        }
                        Asked::Other => {}
                    }
                    self.reread();
                    self.failures.push(said);
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        changed
    }

    /// The host's name, for the line that says it is not there and for a tab
    /// that follows one of its panes.
    pub fn kind(&self) -> &str {
        self.host.as_ref().map_or("", |host| host.kind())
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
        self.selected = Some(space);
    }

    /// Make space `space` the one the rail and the top strip show.
    pub fn select_space(&mut self, space: u64) {
        self.selected = Some(space);
    }

    /// The space the top strip shows: the one the rail chose while it still
    /// has panes, else the host's first one.
    pub fn current_space(&self) -> Option<u64> {
        if let Some(space) = self.selected
            && self.rows.iter().any(|row| row.space == space)
        {
            return Some(space);
        }
        self.rows.first().map(|row| row.space)
    }

    /// The tabs of `space`, in the host's order, one per tab: the pane that
    /// speaks for it, and whether it is the one on screen (`active`).
    pub fn space_tabs(&self, space: u64, active: Option<u64>) -> Vec<SpaceTab<'_>> {
        let mut numbers: Vec<u64> = self
            .rows
            .iter()
            .filter(|row| row.space == space)
            .map(|row| row.tab)
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        numbers
            .into_iter()
            .filter_map(|tab| {
                let row = self.tab_row(space, tab)?;
                Some(SpaceTab {
                    tab,
                    row,
                    active: active == Some(tab),
                })
            })
            .collect()
    }

    /// The row that speaks for space `space`: its own agent (a pane no other
    /// pane opened) in the heaviest state, like zterm's rail; a space of only
    /// tasks falls back to any of them.
    pub fn space_row(&self, space: u64) -> Option<&PaneInfo> {
        let of_space = || self.rows.iter().filter(move |r| r.space == space);
        of_space()
            .filter(|r| r.agent.is_some() && r.parent.is_none())
            .max_by_key(|r| rank(r.state.as_deref()))
            .or_else(|| {
                of_space()
                    .filter(|r| r.agent.is_some())
                    .max_by_key(|r| rank(r.state.as_deref()))
            })
            .or_else(|| of_space().min_by_key(|r| r.id))
    }

    /// The row that speaks for tab `tab` of `space`: its pane in the heaviest
    /// state, else its first one.
    pub fn tab_row(&self, space: u64, tab: u64) -> Option<&PaneInfo> {
        self.rows
            .iter()
            .filter(|r| r.space == space && r.tab == tab)
            .max_by_key(|r| (rank(r.state.as_deref()), std::cmp::Reverse(r.id)))
    }

    /// Read the session again now (after a command of ours).
    pub fn refresh_now(&self) {
        self.reread();
    }

    fn reread(&self) {
        if let Some(dirty) = &self.dirty {
            dirty.store(true, Ordering::Relaxed);
        }
        if let Some(wake) = &self.reread_wake {
            let _ = wake.send(());
        }
    }

    /// zanagsu (#14): what rings when a thread reported something (and when
    /// the person moved here), for the workspace to wait on.
    pub fn woken(&self) -> Option<async_channel::Receiver<()>> {
        self.ui_woken.clone()
    }

    /// zanagsu (#14): the workspace looks again now.
    pub fn kick(&self) {
        if let Some(wake) = &self.ui_wake {
            let _ = wake.try_send(());
        }
    }

    /// The rows grouped as the host shows them: spaces, then tabs.
    pub fn groups(&self) -> Groups<'_> {
        let mut spaces: Groups<'_> = Vec::new();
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

    /// The argv of the terminal that shows pane `pane` here.
    pub fn attach_command(&self, pane: u64) -> Option<Vec<String>> {
        Some(self.host.as_ref()?.attach_command(pane))
    }

    /// A new tab in `space` (when named) working in `cwd`, running `run`
    /// instead of the shell when given, off the UI thread. zanagsu: when the
    /// host refuses, Alt+A stops waiting for it and the workspace says so.
    pub fn create_tab(&self, space: Option<u64>, cwd: &str, run: Option<&str>) {
        let cwd = cwd.to_string();
        let run = run.map(str::to_string);
        self.off_thread(Asked::Tab, "open a tab", move |host| {
            host.create_tab(space, &cwd, run.as_deref())
        });
    }

    /// A new space working in `cwd`, off the UI thread. zanagsu: when the
    /// host refuses, Alt+C stops waiting for it and the workspace says so.
    pub fn create_space(&self, cwd: &str) {
        let cwd = cwd.to_string();
        self.off_thread(Asked::Space, "open a space", move |host| {
            host.create_space(&cwd)
        });
    }

    /// zanagsu: run `op` on the host off the UI thread; its failure comes
    /// back to [`Link::poll_once`] as what the host said, `what` naming it.
    fn off_thread(
        &self,
        asked: Asked,
        what: &'static str,
        op: impl FnOnce(&dyn PaneHost) -> anyhow::Result<()> + Send + 'static,
    ) {
        let Some(host) = self.host.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let kind = host.kind();
        std::thread::spawn(move || {
            if let Err(error) = op(host.as_ref())
                && let Some(tx) = tx
            {
                let _ = tx.send(Msg::Failed(
                    asked,
                    format!("{kind} could not {what}: {error}"),
                ));
            }
        });
    }

    /// zanagsu: what the host refused since the last call, oldest first.
    pub fn take_failures(&mut self) -> Vec<String> {
        std::mem::take(&mut self.failures)
    }

    /// zanagsu: move space `space` one place down (`by` = 1) or up (`by` =
    /// -1) in the host, off the UI thread. The rows swap numbers with the
    /// neighbour now, so the rail and the marked chip move before the next
    /// read; the shown space stays selected under its new number.
    pub fn move_space(&mut self, space: u64, by: i64) {
        let Some(other) = space.checked_add_signed(by) else {
            return;
        };
        if other == 0 || !self.rows.iter().any(|row| row.space == other) {
            return;
        }
        for row in &mut self.rows {
            if row.space == space {
                row.space = other;
            } else if row.space == other {
                row.space = space;
            }
        }
        self.rows.sort_by_key(|row| row.space);
        let (a, b) = (self.open.remove(&space), self.open.remove(&other));
        if a {
            self.open.insert(other);
        }
        if b {
            self.open.insert(space);
        }
        if self.selected == Some(space) {
            self.selected = Some(other);
        } else if self.selected == Some(other) {
            self.selected = Some(space);
        }
        self.off_thread(Asked::Other, "move the space", move |host| {
            host.move_space(space, by)
        });
    }

    /// zanagsu: rename space `space` in the host, off the UI thread; the rows
    /// carry the new name now.
    pub fn rename_space(&mut self, space: u64, name: &str) {
        let name = name.trim();
        for row in self.rows.iter_mut().filter(|row| row.space == space) {
            row.space_name = name.to_string();
        }
        self.send(Op::RenameSpace(space, name.to_string()));
    }

    /// zanagsu: the person moved here: what shows next goes to zterm, and a
    /// focus zterm sent before no longer pulls the screen away.
    pub fn user_moved(&mut self) {
        self.user_nav = true;
        self.host_focus = None;
        // zanagsu (#14): the tick that sends the focus to zterm runs now.
        self.kick();
    }

    fn send(&self, op: Op) {
        if let Some(ops) = &self.ops {
            let _ = ops.send(op);
        }
    }

    /// zanagsu: rename the tab pane `pane` is in, off the UI thread.
    pub fn rename_tab(&mut self, pane: u64, name: &str) {
        let name = name.trim();
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == pane) {
            row.label = name.to_string();
        }
        self.send(Op::RenameTab(pane, name.to_string()));
    }

    /// zanagsu: the desktop shows pane `pane`: the host's window goes there
    /// too (`zterm focus`, which never takes the keyboard), off the UI thread.
    pub fn focus(&mut self, pane: u64) {
        // Already zterm's: no echo would come back to clear the request.
        if self.zterm_focused == Some(pane) {
            return;
        }
        self.zterm_focused = Some(pane);
        self.asked
            .retain(|(_, at)| at.elapsed() < Duration::from_secs(5));
        self.asked.push((pane, Instant::now()));
        self.send(Op::Focus(pane));
    }

    /// Close pane `pane` in the host, off the UI thread. zanagsu: its row
    /// goes now, so what runs next (the space to show, the tab strip) does not
    /// see it until the next read.
    pub fn close(&mut self, pane: u64) {
        self.rows.retain(|row| row.id != pane);
        // zanagsu (#81): a refusal is said, unless the pane is gone anyway
        // (zterm closed it at the same time, or quit with its last pane).
        self.off_thread(Asked::Other, "close the pane", move |host| {
            let Err(error) = host.close(pane) else {
                return Ok(());
            };
            match host.list() {
                Ok(rows) if rows.iter().any(|row| row.id == pane) => Err(error),
                _ => Ok(()),
            }
        });
    }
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
    #[test]
    fn a_follow_tab_finds_its_pane_by_session_after_a_restart() {
        use std::collections::HashMap;
        let map = |pairs: &[(u64, &str)]| -> HashMap<u64, String> {
            pairs
                .iter()
                .map(|(id, key)| (*id, key.to_string()))
                .collect()
        };
        // Two Claude Code in split, same tab and folder: the restart swapped
        // their numbers. Both tabs showed the other's chat.
        let followed = map(&[(1, "sess-a"), (2, "sess-b")]);
        assert_eq!(
            super::moved_follows(&followed, &map(&[(1, "sess-b"), (2, "sess-a")])),
            vec![1, 2]
        );
        // Only one moved (its number now holds a new pane).
        assert_eq!(
            super::moved_follows(&followed, &map(&[(1, "sess-a"), (2, "/w"), (3, "sess-b")])),
            vec![2]
        );
        // A `/clear`: the number's session changed and the old one is nowhere.
        assert!(super::moved_follows(&followed, &map(&[(1, "sess-c"), (2, "sess-b")])).is_empty());
        // Same folder, no session yet: the folder is no identity to follow.
        let cwd = map(&[(1, "/w"), (2, "/w")]);
        assert!(super::moved_follows(&cwd, &map(&[(1, "/w"), (2, "/w")])).is_empty());
        // Unchanged.
        assert!(super::moved_follows(&followed, &followed).is_empty());
        // The revisor's case: a Claude Code just opened (no session yet, so
        // no key) gets its session while a shell sits in the same folder.
        // Folders never enter the maps, so nothing moved.
        let fresh: HashMap<u64, String> = HashMap::new();
        assert!(super::moved_follows(&fresh, &map(&[(1, "sess-a")])).is_empty());
        // Two in one folder, the first gets its session: the second has no key.
        assert!(super::moved_follows(&map(&[(1, "sess-a")]), &map(&[(1, "sess-a")])).is_empty());
        // After a restart the old number is a shell (no key) and the session
        // shows up under another number: it moved.
        assert_eq!(
            super::moved_follows(&map(&[(3, "sess-a")]), &map(&[(5, "sess-a")])),
            vec![3]
        );
    }

    use super::*;

    #[test]
    fn a_pi_pane_with_its_session_file_opens_as_a_chat() {
        let file = std::env::temp_dir().join("gsg-chat-ready-pi.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        let pane = |agent: &str, transcript: Option<&std::path::Path>| PaneInfo {
            agent: Some(agent.to_string()),
            transcript: transcript.map(|path| path.display().to_string()),
            ..Default::default()
        };
        assert!(chat_ready(&pane("pi", Some(&file))));
        assert!(chat_ready(&pane("gs", Some(&file))));
        assert!(runs_pi(&pane("gs", Some(&file))));
        assert!(!runs_pi(&pane("claude", Some(&file))));
        // No transcript (an older zterm-status): the attached terminal, as before.
        assert!(!chat_ready(&pane("pi", None)));
        // zanagsu: a pane just started has written nothing yet.
        let unwritten = std::env::temp_dir().join("gsg-chat-ready-none.jsonl");
        assert!(chat_ready(&pane("gs", Some(&unwritten))));
        assert!(chat_ready(&pane("claude", None)));
        assert!(!chat_ready(&pane("fish", None)));
        assert!(!chat_ready(&pane("codex", Some(&file))));
    }

    #[test]
    fn groups_keep_spaces_then_tabs() {
        let mut link = Link::default();
        let row = |pane: u64, space: u64, space_name: &str, tab: u64| PaneInfo {
            id: pane,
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
        assert_eq!(groups[0].2[0].1[0].id, 1);
        assert_eq!(groups[1].2[0].1[0].id, 3);
    }

    #[test]
    fn a_space_speaks_through_its_own_agent() {
        let row =
            |pane: u64, space: u64, agent: Option<&str>, state: Option<&str>, parent| PaneInfo {
                id: pane,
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
        assert_eq!(link.space_row(1).map(|r| r.id), Some(1));
        assert_eq!(link.space_row(2).map(|r| r.id), Some(4));
        assert!(link.space_row(3).is_none());
        // A tab picks its heaviest pane.
        assert_eq!(link.tab_row(1, 1).map(|r| r.id), Some(2));
        assert_eq!(agent_glyph("claude"), '\u{2733}');
        assert_eq!(agent_glyph("gs"), '\u{273f}');
        assert_eq!(agent_glyph("algo"), '\u{25cf}');
    }

    /// A hot reload keeps what the person did with the mirror: the closed
    /// chats stay closed, the rail stays on its space and each attached
    /// terminal is found again by its key. What another session parked is
    /// not this link's.
    #[test]
    fn a_hot_reload_keeps_the_mirror_as_it_was() {
        let kept: KeptLink = (
            "s".into(),
            [7].into(),
            [2, 3].into(),
            Some(3),
            [9].into(),
            [(9, "term-9".to_string())].into(),
            true,
        );
        gentle_keep::park(KEEP, kept.clone());
        let mut link = Link::default();
        link.unpark("s");
        assert!(link.dismissed.contains(&7));
        assert_eq!(link.selected, Some(3));
        assert!(link.open.contains(&2) && link.open.contains(&3));
        assert!(link.manual.contains(&9));
        assert_eq!(
            link.kept_terminals.get(&9).map(String::as_str),
            Some("term-9")
        );
        assert!(link.seeded);
        // Taken once: a second link starts fresh.
        let mut again = Link::default();
        again.unpark("s");
        assert!(again.dismissed.is_empty() && !again.seeded);
        // Another session's mirror is dropped, not applied.
        gentle_keep::park(KEEP, kept);
        let mut other = Link::default();
        other.unpark("otra");
        assert!(other.dismissed.is_empty() && other.selected.is_none());
    }

    /// #43: a read of the panes older than the host's event (zterm's `ls`
    /// copy) does not take the state back; `gone` is no state.
    #[test]
    fn an_event_state_wins_over_an_older_read() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut link = Link {
            rx: Some(rx),
            ..Default::default()
        };
        let row = |state: &str| PaneInfo {
            id: 1,
            space: 1,
            state: Some(state.to_string()),
            ..Default::default()
        };
        tx.send(Msg::Rows(vec![row("idle")])).unwrap();
        tx.send(Msg::State(1, "working".into(), None)).unwrap();
        tx.send(Msg::Rows(vec![row("idle")])).unwrap();
        link.poll_once();
        assert_eq!(link.rows()[0].state.as_deref(), Some("working"));
        tx.send(Msg::State(1, "gone".into(), None)).unwrap();
        tx.send(Msg::Rows(vec![row("done")])).unwrap();
        link.poll_once();
        assert_eq!(link.rows()[0].state, None);
    }

    /// #79: a state event that names the agent makes the pane a chat at once,
    /// and an older read without the agent (zterm's copy of `ls`) does not
    /// take it back.
    #[test]
    fn an_event_agent_makes_the_pane_a_chat_before_the_read() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut link = Link {
            rx: Some(rx),
            ..Default::default()
        };
        let shell = PaneInfo {
            id: 1,
            space: 1,
            ..Default::default()
        };
        tx.send(Msg::Rows(vec![shell.clone()])).unwrap();
        link.poll_once();
        tx.send(Msg::State(1, "idle".into(), Some("claude".into())))
            .unwrap();
        assert!(link.poll_once());
        assert!(chat_ready(&link.rows()[0]));
        tx.send(Msg::Rows(vec![shell])).unwrap();
        link.poll_once();
        assert!(chat_ready(&link.rows()[0]));
    }

    /// #45: one failed read keeps the rail; a session with no panes is an
    /// empty rail, not "not running"; no read ever worked is the error.
    #[test]
    fn one_failed_read_keeps_the_rail() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut link = Link {
            rx: Some(rx),
            ..Default::default()
        };
        tx.send(Msg::Error).unwrap();
        link.poll_once();
        assert!(link.error().is_some());
        let row = PaneInfo {
            id: 1,
            space: 1,
            ..Default::default()
        };
        tx.send(Msg::Rows(vec![row])).unwrap();
        tx.send(Msg::Error).unwrap();
        link.poll_once();
        assert_eq!(link.rows().len(), 1);
        assert!(link.error().is_none());
        tx.send(Msg::Rows(Vec::new())).unwrap();
        link.poll_once();
        assert!(link.rows().is_empty() && link.error().is_none());
    }

    /// #38: back after the host was gone, the closed chats kept by number
    /// are forgotten (a restarted zterm numbers its panes again).
    #[test]
    fn a_host_back_from_an_outage_forgets_numbers() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut link = Link {
            rx: Some(rx),
            ..Default::default()
        };
        let row = PaneInfo {
            id: 6,
            space: 1,
            ..Default::default()
        };
        tx.send(Msg::Rows(vec![row.clone()])).unwrap();
        link.poll_once();
        link.dismissed.insert(6);
        // A blip: nothing forgotten.
        tx.send(Msg::Error).unwrap();
        tx.send(Msg::Rows(vec![row.clone()])).unwrap();
        link.poll_once();
        assert!(link.dismissed.contains(&6));
        // Gone long enough for the rail to say so, then back.
        tx.send(Msg::Error).unwrap();
        link.poll_once();
        link.failing_since = Some(Instant::now() - ERROR_GRACE * 2);
        tx.send(Msg::Error).unwrap();
        link.poll_once();
        assert!(link.error().is_some() && link.rows().is_empty());
        tx.send(Msg::Rows(vec![row])).unwrap();
        link.poll_once();
        assert!(link.dismissed.is_empty() && link.listed());
    }

    /// #80: a read with the same panes is no change (no redraw at rest).
    #[test]
    fn the_same_read_again_changes_nothing() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut link = Link {
            rx: Some(rx),
            ..Default::default()
        };
        let row = PaneInfo {
            id: 1,
            space: 1,
            ..Default::default()
        };
        tx.send(Msg::Rows(vec![row.clone()])).unwrap();
        assert!(link.poll_once());
        tx.send(Msg::Rows(vec![row.clone()])).unwrap();
        assert!(!link.poll_once());
        let renamed = PaneInfo {
            label: "otro".into(),
            ..row
        };
        tx.send(Msg::Rows(vec![renamed])).unwrap();
        assert!(link.poll_once());
    }

    /// #92: zterm closed space 2 whole: space 3 is number 2 now. The rail
    /// neither keeps space 2 open (that would open the old 3) nor shows it;
    /// it shows the space of the pane zterm focuses.
    #[test]
    fn a_space_closed_whole_is_not_followed_by_its_number() {
        let (tx, rx) = std::sync::mpsc::channel();
        let pane = |id, space| PaneInfo {
            id,
            space,
            ..Default::default()
        };
        let mut link = Link {
            rx: Some(rx),
            listed: true,
            rows: vec![pane(1, 1), pane(2, 2), pane(3, 3)],
            selected: Some(2),
            open: [2, 3].into_iter().collect(),
            zterm_focused: Some(1),
            seeded: true,
            ..Default::default()
        };
        tx.send(Msg::Rows(vec![pane(1, 1), pane(3, 2)])).unwrap();
        link.poll_once();
        assert_eq!(link.selected, Some(1));
        assert_eq!(link.open, [2].into_iter().collect());
    }

    #[test]
    fn the_first_read_opens_its_space_once() {
        let mut link = Link {
            rows: vec![PaneInfo {
                id: 1,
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
    fn a_space_shows_one_tab_per_tab_of_the_host() {
        // A fake host, so the strip's tabs come from the pane host and not
        // from a list written here.
        struct FakeHost(Vec<&'static str>);
        impl PaneHost for FakeHost {
            fn kind(&self) -> &'static str {
                "fake"
            }
            fn session(&self) -> &str {
                "test"
            }
            fn list(&self) -> anyhow::Result<Vec<PaneInfo>> {
                Ok(pane_host::parse_panes(&self.0.join("\n")))
            }
            fn events(&self, _: &[u64]) -> anyhow::Result<pane_host::EventStream> {
                anyhow::bail!("a fake host has no events")
            }
            fn send(&self, _: u64, _: &str, _: bool) -> anyhow::Result<()> {
                Ok(())
            }
            fn keys(&self, _: u64, _: &[&str]) -> anyhow::Result<()> {
                Ok(())
            }
            fn answer(&self, _: u64, _: Option<&str>, _: Option<&str>) -> anyhow::Result<()> {
                Ok(())
            }
            fn attach_command(&self, pane: u64) -> Vec<String> {
                vec!["attach".to_string(), pane.to_string()]
            }
        }
        let host = FakeHost(vec![
            r#"{"pane":1,"space":2,"space_name":"gs","tab":1,"title":"dev","state":"idle"}"#,
            r#"{"pane":2,"space":2,"space_name":"gs","tab":2,"agent":"claude","state":"working","title":"claude work"}"#,
            r#"{"pane":3,"space":2,"space_name":"gs","tab":2,"agent":"pi","state":"ask","label":"fix tabs"}"#,
            r#"{"pane":4,"space":2,"space_name":"gs","tab":3,"agent":"claude","state":"done","title":"zterm"}"#,
            // Another space: not the chosen one's tabs.
            r#"{"pane":5,"space":9,"space_name":"otro","tab":7,"agent":"claude","state":"working"}"#,
        ]);
        let link = Link {
            rows: host.list().expect("the fake host's panes"),
            ..Default::default()
        };
        let tabs = link.space_tabs(2, Some(2));
        assert_eq!(
            tabs.iter().map(|t| t.tab).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        // Each tab speaks through its heaviest pane, as the rail does.
        assert_eq!(tabs[0].row.id, 1);
        assert_eq!(tabs[1].row.id, 3);
        assert_eq!(tabs[2].row.id, 4);
        // Its name: the label, else the pane's title.
        assert_eq!(pane_name(tabs[0].row), "dev");
        assert_eq!(pane_name(tabs[1].row), "fix tabs");
        assert_eq!(
            agent_glyph(tabs[2].row.agent.as_deref().unwrap()),
            '\u{2733}'
        );
        // The tab on screen is the one marked.
        assert!(!tabs[0].active && tabs[1].active && !tabs[2].active);
        assert!(link.space_tabs(9, None).iter().all(|tab| !tab.active));
        assert!(link.space_tabs(4, None).is_empty());
    }

    #[test]
    fn the_strip_follows_the_space_the_rail_chose() {
        let mut link = Link {
            rows: vec![
                PaneInfo {
                    id: 1,
                    space: 1,
                    ..Default::default()
                },
                PaneInfo {
                    id: 2,
                    space: 2,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(link.current_space(), Some(1));
        link.select_space(2);
        assert_eq!(link.current_space(), Some(2));
        // A chosen space the host no longer has falls back to the first one.
        link.selected = Some(7);
        assert_eq!(link.current_space(), Some(1));
    }

    #[test]
    fn a_name_falls_back_to_the_space() {
        let pane = PaneInfo {
            label: "fix tabs".into(),
            title: "zterm".into(),
            space_name: "gs".into(),
            ..Default::default()
        };
        assert_eq!(pane_name(&pane), "fix tabs");
        let pane = PaneInfo {
            title: "zterm".into(),
            space_name: "gs".into(),
            ..Default::default()
        };
        assert_eq!(pane_name(&pane), "zterm");
    }

    #[test]
    fn a_default_profile_watches_the_session_zterm_gave_the_desktop() {
        let config = |session: &str| PaneHostConfig {
            kind: "zterm".into(),
            session: session.into(),
        };
        let env = |s: &str| Some(s.to_string());
        assert_eq!(host_session(&config("default"), env("work")), "work");
        assert_eq!(host_session(&config("default"), None), "default");
        assert_eq!(host_session(&config("default"), env(" ")), "default");
        // A profile that names its session keeps it.
        assert_eq!(host_session(&config("mine"), env("work")), "mine");
    }

    #[test]
    fn a_restart_takes_back_only_the_panes_that_kept_their_key() {
        let row = |id: u64, space: u64, sid: &str| PaneInfo {
            id,
            space,
            session_id: Some(sid.to_string()),
            ..Default::default()
        };
        let rows = [row(3, 1, "a"), row(5, 2, "b"), row(7, 2, "z")];
        let saved = crate::features::workspaces::SavedZterm {
            session: "default".into(),
            // 7 is another conversation now (a restarted zterm reused it).
            dismissed: vec![(3, "a".into()), (7, "c".into())],
            selected: Some((5, "b".into())),
            front: Some((5, "b".into())),
        };
        let (closed, front, space) =
            restored_for(Some(saved.clone()), Some("default"), &rows).unwrap();
        assert_eq!((closed, front, space), (vec![3], Some(5), Some(2)));
        assert!(restored_for(Some(saved), Some("work"), &rows).is_none());
    }
}
