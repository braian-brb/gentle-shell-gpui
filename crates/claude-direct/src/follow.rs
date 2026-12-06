//! `--follow-pane <N>`: a tab that shows a pane's Claude Code session.
//!
//! Nothing is launched here: the pane already runs Claude Code, so this mode
//! speaks Pi's RPC and reads the session's transcript the pane host names
//! (`PaneHost::events`/`list`): `get_messages` is the history (`resume.rs`,
//! the same reader a resumed tab uses) and every record appended afterwards
//! goes through [`Stream`] into Pi's streaming events, so the desktop shows
//! the turn in course as its own. A prompt is typed into the pane
//! (`PaneHost::send`), an abort presses Esc, and a pane waiting on a
//! permission or a question is a `select` dialog answered through the host.
//!
//! The transcript has no `result` record: a turn ends with a `system`
//! `turn_duration` (or `stop_hook_summary`), or with the pane's state going
//! `done`; either one closes the open message and the turn.
//!
//! The same records feed the tab's Desktop channel (`desktop.rs`): a
//! subagent's own file beside the session's transcript
//! (`<session>/subagents/agent-*.jsonl`) is its thread and a command sent to
//! the background is a job, so the app's rail and its jobs chip follow the
//! pane the way they follow a tab of their own. A `/gentle:desktop <json>`
//! prompt is answered from that state and never typed into the pane.
//!
//! Two record kinds are not the conversation: a `user` record another part of
//! Claude Code wrote (`origin.kind` other than `human`) is a small system row
//! with its `<summary>`, never the person's message, and a `queue-operation`
//! is a prompt waiting behind the turn (the app's `N queued` label) — its own
//! `user` record arrives afterwards, when it is really sent.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use pane_host::{Ask, PaneEvent, PaneHost, PaneInfo};
use serde_json::{Value, json};

use crate::args::{self, Options};
use crate::desktop::{self, Desktop};
use crate::models;
use crate::permissions;
use crate::questions::{self, Asking, Key, Step};
use crate::resume::{self, Command};

/// How often the transcript is checked for new records.
pub(crate) const POLL: Duration = Duration::from_millis(250);
/// zanagsu: the same while the pane works (or its turn closes, or an Esc
/// waits): the host's events only say states, so the screen and the records
/// Claude Code writes are looked at this often. At `POLL` a line drawn or a
/// record written reached the desktop 0-250 ms late (~120 on average); at
/// this it is within ~45 ms, for one `zterm read` per look while working.
const POLL_BUSY: Duration = Duration::from_millis(40);
/// zanagsu #53: the same while the pane is quiet (not working, closing nor
/// stopping): the host's events and the desktop's commands wake the loop at
/// once, so a quiet bridge only looks for what no event says. At `POLL`
/// (250 ms) each quiet bridge woke 4 times a second for nothing.
const POLL_QUIET: Duration = Duration::from_millis(1000);
/// zanagsu #53: with the pane quiet the subagents' folder is listed every
/// this many rounds of `POLL_QUIET` (unless the last look found them moving),
/// not on every one: a quiet bridge's `read_dir` and a `stat` per subagent
/// file each second were for nothing. A wake (event or command) looks at once.
const QUIET_LOOK: u32 = 3;
/// zanagsu #53: how long the settings' model is taken as read before its
/// file is `stat`ed again (it was on every round, 25 a second while busy).
const SETTINGS_LOOK: Duration = Duration::from_secs(3);
/// zanagsu: the levels Claude Code's `/effort` takes.
const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// zanagsu: how long the screen shows no live item before the live block
/// goes (see `Follow::live_gone`).
const LIVE_GONE_AFTER: Duration = Duration::from_millis(1000);
/// zanagsu: how long a turn the pane ended waits for its last records (the
/// final answer, `turn_duration`) before it ends anyway (see
/// `Follow::closing`).
const CLOSE_WAIT: Duration = Duration::from_millis(1500);

/// zanagsu: how long a `/model` waits for Claude Code's `Switch model?`.
const MODEL_SWITCH_WAIT: Duration = Duration::from_secs(4);
/// zanagsu: how long an Esc waits for its interrupt record before another
/// goes, and how many go before the tab ends the turn itself.
const ABORT_RETRY: Duration = Duration::from_millis(1500);
const ABORT_TRIES: u8 = 3;

/// What reaches the loop while it runs.
pub(crate) enum Incoming {
    Command(Value),
    /// One event of the pane host.
    State(Box<PaneEvent>),
    /// Our stdin closed: the app is done with this tab.
    Closed,
    /// zanagsu: the next-prompt guess for the turn counted by `.0`.
    Suggestion(u64, String),
}

pub fn run(options: Options) -> Result<()> {
    let pane = options
        .follow_pane
        .context("`--follow-pane` is needed in follow mode")?;
    let host = pane_host::from_config(
        options.host.as_deref().unwrap_or(pane_host::zterm::KIND),
        options
            .host_session
            .as_deref()
            .unwrap_or(pane_host::zterm::DEFAULT_SESSION),
    )?;
    Follow::new(options, host, pane).run()
}

pub struct Follow {
    /// zanagsu: this session's floor in Gentle Tower.
    tower: crate::tower::Tower,
    host: Box<dyn PaneHost>,
    pane: u64,
    model: String,
    /// The transcript named `model` (until then it is Claude Code's default
    /// from its settings, or the bridge's own).
    model_known: bool,
    /// The pane's Claude Code session id, when the host says it.
    claude_session: Option<String>,
    transcript: Option<PathBuf>,
    /// zanagsu: the app has the conversation (`get_messages` answered): a
    /// transcript opened after that reaches it as `session_replaced`.
    answered: bool,
    /// zanagsu: where the followed pane sits (space, tab, cwd) as first
    /// listed: after a `ready`, the same place running another session is the
    /// same pane after a `/clear` in the gap, not a renumbered one.
    place: Option<(u64, u64, String)>,
    /// Where the last read of `transcript` stopped, and the bytes of a line
    /// not written whole yet.
    transcript_tail: Tail,
    stream: Stream,
    /// zanagsu: the head line of the pane's last on-screen item when the
    /// transcript last grew (or the turn opened): that item is already in the
    /// chat, so only a newer one is shown live.
    settled_head: Option<String>,
    /// zanagsu: what the live block has shown so far (lines), so an answer
    /// that scrolled off the pane's top keeps its beginning.
    live_acc: Vec<String>,
    live_acc_head: Option<String>,
    /// zanagsu: since when the screen reads show no live item. Claude Code
    /// redraws (a tool starting, the spinner line changing, the box resizing
    /// as you type) leave the item off one read: taking the live block away
    /// on that read and back on the next made the answer blink in the
    /// desktop. Only `LIVE_GONE_AFTER` of none takes it away.
    live_gone: Option<Instant>,
    /// zanagsu: since when the pane says its turn is done (or Claude Code
    /// wrote its Stop hooks' summary) and the turn's end, `turn_duration`, has
    /// not come: Claude Code's Stop hook says done before it writes the last
    /// answer and the turn's end. Ending the turn then sent `agent_settled`
    /// ahead of the final answer and without its duration (the app put the
    /// turn's footer on the message before). The turn ends with
    /// `turn_duration`, or `CLOSE_WAIT` after the last record; a live text
    /// still without its record stays as the message's (`kept`) and its
    /// record replaces it when it lands.
    closing: Option<Instant>,
    /// The conversation as the transcript holds it, for `get_messages`.
    messages: Vec<Value>,
    busy: bool,
    /// zanagsu: a model asked for with `/model` and not confirmed by the
    /// transcript yet, with when it was asked: Claude Code may show its
    /// `Switch model?` dialog, which the tick answers.
    pending_model: Option<(String, Instant)>,
    /// zanagsu: a model picked while the pane waited on an ask (the host
    /// refuses to type into one, `"code":"ask"`): typed once the pane leaves
    /// it, instead of failing or declining the ask.
    deferred_model: Option<String>,
    /// zanagsu: the effort the pane's last assistant record carried
    /// (`"effort": "high"`), and the level last told to the app.
    effort: Option<String>,
    reported_effort: Option<String>,
    /// zanagsu: when `tick` last read the effort off the pane's footer.
    effort_read: Option<Instant>,
    /// zanagsu: an abort in course: when the last Esc went and how many went.
    /// The turn ends on the transcript's `[Request interrupted` record, not
    /// on the Esc itself (the pane's state stays `working` a while).
    stopping: Option<(Instant, u8)>,
    /// zanagsu: the turn's `turn_duration`, for its `agent_settled`.
    turn_took: Option<u64>,
    /// zanagsu: the turn in course has had a record of its own (its prompt,
    /// an answer): a turn's end read before that is the last turn's, late.
    turn_seen: bool,
    /// zanagsu: the last turn ended before its `turn_duration` was read (the
    /// pane went done and `CLOSE_WAIT` passed, a prompt came): the one that
    /// lands later is that turn's — the app gets its duration for the turn's
    /// footer — and never the end of a turn opened since.
    end_unread: bool,
    /// zanagsu: the model changed during the turn: its replies still name the
    /// old one and must not move the chip back.
    switched: bool,
    /// The prompts Claude Code queued behind the turn, in its own order, for
    /// the app's `N queued` line.
    queued: Vec<String>,
    /// The ask the pane waits on, with the dialog id the app answers, and the
    /// last one shown (a host repeats it while it waits).
    ask: Option<(String, Ask)>,
    last_ask: Option<Ask>,
    ask_seq: u64,
    /// zanagsu: an `AskUserQuestion` being walked through, one dialog per
    /// step, and the `tool_use` id of the last one answered (the host keeps
    /// repeating the ask until the pane moves on).
    question: Option<Asking>,
    answered_question: Option<String>,
    /// zanagsu: Claude Code`s permission mode, from the last user record
    /// (`permissionMode`); `None` until one names it.
    permission_mode: Option<String>,
    /// zanagsu: a host ask that names `AskUserQuestion` before the transcript
    /// holds the call (zterm sets `ask` from the PreToolUse hook, ahead of
    /// Claude Code writing the `tool_use`), with when it came: it waits for
    /// the record (`ask_waiting_question`) instead of the first question's
    /// labels as one dialog, which answered only that one.
    question_wait: Option<(Ask, Instant)>,
    last_text: String,
    /// zanagsu: the person's last prompt, for the next-prompt guess.
    last_prompt: String,
    /// zanagsu: turns begun; a guess for an older one is dropped.
    suggestion_turn: u64,
    /// zanagsu: the history was seeded: turns that end now are live.
    live: bool,
    /// zanagsu: the token use the last assistant message reported (Pi's
    /// shape), for the context ring: what the conversation costs the window.
    usage_last: Value,
    /// zanagsu: the session's summed token use (input, output, cache read,
    /// cache write), for the stats rows, summed once per message id.
    sums: (u64, u64, u64, u64),
    /// zanagsu: the assistant messages whose usage the sums already include.
    summed: HashSet<String>,
    /// What the app asks about subagents and background jobs: Claude Code's
    /// own, read from the same transcripts.
    desktop: Desktop,
    /// How many Desktop widget records went out, for their Ui ids.
    widget: u64,
    /// The lists as last published, so only a real change is an event.
    published: String,
    /// zanagsu: the plan usage as last published (`rate_limit`).
    usage: crate::usage::Watch,
    /// The tool calls the session opened, by id: the name and arguments a
    /// later tool result or `task-notification` is read against.
    calls: HashMap<String, (String, Value)>,
    /// Where the session's subagent transcripts live, and the reading of each
    /// of their files.
    subagents: Option<PathBuf>,
    /// zanagsu #53: rounds of the loop since the last wake (an event, a
    /// command or a busy pane), and whether the subagents' last look found
    /// any of them moving (see `QUIET_LOOK`).
    quiet_rounds: u32,
    subagents_moved: bool,
    subagent_tails: HashMap<PathBuf, Tail>,
    /// The subagents whose metadata said they were finished, by the id Claude
    /// Code files them under; a running one is read again on every poll, so
    /// its end is not missed.
    known_subagents: HashSet<String>,
    /// The transcript as it was when it was opened, waiting to be read into
    /// the Desktop lists: the jobs and subagents started before the tab was.
    history: Option<Vec<Value>>,
    sender: Sender<Incoming>,
}

impl Follow {
    fn new(options: Options, host: Box<dyn PaneHost>, pane: u64) -> Self {
        let requested = args::model(&options);
        // zanagsu: the model the pane's `claude --model X` was started with
        // comes before the settings' one.
        let launched = host
            .launch_model(pane)
            .map(|model| claude_model(&model).unwrap_or(model));
        Self {
            model: launched
                .or_else(settings_model)
                .unwrap_or_else(|| crate::catalog::catalog().resolve(&requested)),
            model_known: false,
            host,
            pane,
            claude_session: None,
            answered: false,
            place: None,
            transcript: None,
            transcript_tail: Tail::default(),
            stream: Stream::default(),
            settled_head: None,
            live_acc: Vec::new(),
            live_acc_head: None,
            live_gone: None,
            closing: None,
            messages: Vec::new(),
            busy: false,
            pending_model: None,
            deferred_model: None,
            effort: None,
            reported_effort: None,
            effort_read: None,
            stopping: None,
            turn_took: None,
            turn_seen: false,
            end_unread: false,
            switched: false,
            queued: Vec::new(),
            ask: None,
            last_ask: None,
            ask_seq: 0,
            question: None,
            answered_question: None,
            permission_mode: None,
            question_wait: None,
            last_text: String::new(),
            last_prompt: String::new(),
            suggestion_turn: 0,
            live: false,
            usage_last: Value::Null,
            sums: (0, 0, 0, 0),
            summed: HashSet::new(),
            tower: crate::tower::Tower::new(crate::tower::hub_dir()),
            desktop: Desktop::default(),
            widget: 0,
            published: String::new(),
            usage: crate::usage::Watch::default(),
            calls: HashMap::new(),
            subagents: None,
            subagent_tails: HashMap::new(),
            known_subagents: HashSet::new(),
            history: None,
            quiet_rounds: 0,
            subagents_moved: false,
            sender: mpsc::channel().0,
        }
    }

    fn run(mut self) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        self.sender = sender.clone();
        Self::spawn_stdin_reader(sender.clone());
        Self::spawn_event_reader(
            self.host.kind(),
            self.host.session().to_string(),
            self.pane,
            sender,
        );
        // The pane's transcript right away, so the tab opens with its history
        // — and working, when the pane already is.
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        self.seed_from_list(&mut out)?;
        self.live = true;
        loop {
            let got = receiver.recv_timeout(self.poll());
            self.quiet_rounds = match got {
                Err(mpsc::RecvTimeoutError::Timeout) if self.poll() == POLL_QUIET => {
                    self.quiet_rounds.wrapping_add(1)
                }
                _ => 0,
            };
            match got {
                Ok(Incoming::Command(command)) => self.command(&command, &mut out)?,
                Ok(Incoming::State(event)) => {
                    if self.pane_left(&event) {
                        withdraw_ask(&mut self.ask, &mut out)?;
                        break;
                    }
                    self.on_event(&event, &mut out)?
                }
                Ok(Incoming::Suggestion(turn, text)) => {
                    if turn == self.suggestion_turn {
                        let event = json!({"type": "prompt_suggestion", "suggestion": text});
                        self.write(&mut out, &event)?;
                    }
                }
                Ok(Incoming::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.tail(&mut out)?;
            self.ask_waiting_question(&mut out)?;
            self.live(&mut out)?;
            self.tick(&mut out)?;
            self.sync_tower();
            // zanagsu: the plan chip follows the usage while the pane is
            // followed (looked at every `usage::WATCH`, told when it moved).
            if let Some(snapshots) = self.usage.changed(false) {
                let data = json!({"source": "response", "snapshots": snapshots});
                let event = self.desktop.event("rate_limit", data);
                self.write_widget(&mut out, &event)?;
            }
        }
        Ok(())
    }

    /// zanagsu: whether `event` says the followed pane is gone. #38b: after a
    /// (re)opened event stream (`ready`, zterm restarted) the restored panes
    /// are renumbered, so the pane listed under this number may be another
    /// one: a pane running another Claude Code session is gone as well, or
    /// the tab would follow someone else's chat.
    fn pane_left(&self, event: &PaneEvent) -> bool {
        if event.ev != "ready" {
            return pane_gone(&*self.host, self.pane, event);
        }
        let Ok(panes) = self.host.list() else {
            return false;
        };
        left_on_ready(
            &panes,
            self.pane,
            self.claude_session.as_deref(),
            self.transcript.as_deref(),
            self.place.as_ref(),
        )
    }

    /// zanagsu: how long the loop waits for a command or an event before it
    /// looks at the pane again (see `POLL_BUSY`).
    fn poll(&self) -> Duration {
        if self.busy || self.closing.is_some() || self.stopping.is_some() {
            POLL_BUSY
        } else {
            POLL_QUIET
        }
    }

    pub(crate) fn spawn_stdin_reader(sender: Sender<Incoming>) {
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in std::io::BufRead::lines(stdin.lock()) {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let incoming = match serde_json::from_str::<Value>(line.trim()) {
                    Ok(command) => {
                        // zanagsu: a prompt pasting images stops for it.
                        if command["type"] == "abort" {
                            crate::images::abort_seen();
                        }
                        Incoming::Command(command)
                    }
                    Err(error) => Incoming::Command(json!({
                        "type": "parse",
                        "error": format!("Failed to parse command: {error}"),
                    })),
                };
                if sender.send(incoming).is_err() {
                    return;
                }
            }
            let _ = sender.send(Incoming::Closed);
        });
    }

    /// The host's events while it lives; a host that ends is opened again.
    pub(crate) fn spawn_event_reader(
        host_kind: &'static str,
        session: String,
        pane: u64,
        sender: Sender<Incoming>,
    ) {
        std::thread::spawn(move || {
            let mut backoff = Duration::from_millis(200);
            loop {
                let host = match pane_host::from_config(host_kind, &session) {
                    Ok(host) => host,
                    Err(_) => return,
                };
                let opened = Instant::now();
                let mut events = match host.events(&[pane]) {
                    Ok(events) => events,
                    Err(_) => {
                        std::thread::sleep(backoff);
                        backoff = (backoff * 2).min(Duration::from_secs(5));
                        continue;
                    }
                };
                while let Some(Ok(event)) = events.next_event() {
                    // zanagsu: the pane closed: its `zterm events` would
                    // outlive the bridge (it never ends); stop it first.
                    if event.ev == "close" && event.pane == pane {
                        drop(events);
                        let _ = sender.send(Incoming::State(Box::new(event)));
                        return;
                    }
                    if sender.send(Incoming::State(Box::new(event))).is_err() {
                        return;
                    }
                }
                drop(events);
                // zanagsu: a stream that ends at once (zterm down, the session
                // restarting: `zterm events` starts and exits) backs off like
                // one that fails to start; it was opened again every 200 ms
                // for as long as the host stayed away. One that ran a while
                // ended for its own reasons: it is opened again soon.
                backoff = if opened.elapsed() >= Duration::from_secs(2) {
                    Duration::from_millis(200)
                } else {
                    (backoff * 2).min(Duration::from_secs(5))
                };
                std::thread::sleep(backoff);
            }
        });
    }

    /// The pane as the host lists it now: the transcript to read before the
    /// events start arriving.
    /// The pane's state as listed is the tab's from the start: a pane already
    /// working opens a working tab, without waiting for the host's events.
    fn seed_from_list(&mut self, out: &mut impl Write) -> Result<()> {
        let Ok(panes) = self.host.list() else {
            return Ok(());
        };
        let Some(info) = panes.into_iter().find(|info| info.id == self.pane) else {
            // zanagsu: the pane is gone already: nothing to follow.
            std::process::exit(0);
        };
        if !info.cwd.is_empty() {
            self.place = Some((info.space, info.tab, info.cwd.clone()));
        }
        let working = matches!(info.state.as_deref(), Some("working" | "ask"));
        self.follow_transcript(info.transcript, info.session_id, out)?;
        if working && !self.busy {
            // zanagsu: what the pane shows now is the history the app just
            // loaded (`get_messages`), not a live item: without this the
            // first `live` drew its last item a second time. Only an answer
            // the history does not hold yet (Claude Code writes it once whole,
            // seconds late) is live.
            if let Some(screen) = self.host.screen(self.pane) {
                let item = live_item(&screen);
                // zanagsu: a message sent mid-turn (a steer, filed as a
                // `queued_command`) is a user message of the history but not
                // the turn's prompt: the answer before it is this turn's too.
                let steers: Vec<String> = self
                    .history
                    .iter()
                    .flatten()
                    .filter_map(resume::queued_command)
                    .map(|prompt| queued_text(&prompt))
                    .collect();
                let streaming = item.as_ref().is_some_and(|(head, text)| {
                    head.starts_with("● ") && !in_last_answer(&self.messages, text, &steers)
                });
                if !streaming {
                    self.settled_head = item.map(|(head, _)| head);
                }
            }
            // A turn in course has its records already.
            self.start_turn(true, out)?;
        }
        self.tail(out)
    }

    fn write(&self, out: &mut impl Write, record: &Value) -> Result<()> {
        self.write_at(out, record, now_ms())
    }

    /// zanagsu: `stamp` is the trace's time for this event: the events of one
    /// `emit` share theirs (see there).
    fn write_at(&self, out: &mut impl Write, record: &Value, stamp: u128) -> Result<()> {
        trace_event_at(record, stamp);
        writeln!(out, "{record}")?;
        out.flush()?;
        Ok(())
    }

    fn emit(&mut self, events: &[Value], out: &mut impl Write) -> Result<()> {
        // zanagsu: one stamp for the batch in the trace. They are one write
        // for the app (it paints once), and e2e-chat's sim.js tells that by
        // the stamp: one per event let a `text_start` and its `text_delta`
        // fall on two milliseconds with the machine loaded, and the sim read
        // the text as gone for 1 ms (`thinking_keeps_live_text` red in half
        // the gate's runs, never alone).
        let stamp = now_ms();
        for event in events {
            if event["type"] == "message_end" && event["message"]["role"] == "assistant" {
                let text = event["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                // zanagsu: a message that only calls tools (one record split
                // off after the text) does not erase the answer's text.
                if !text.is_empty() {
                    self.last_text = text;
                }
            }
            match event["type"].as_str() {
                Some("message_start") if event["message"]["role"] == "user" => {
                    let text = text_of(&event["message"]["content"]);
                    if !text.trim().is_empty() {
                        self.last_prompt = text;
                    }
                }
                Some("agent_start") => self.suggestion_turn += 1,
                Some("agent_settled") if event["aborted"] != true => self.suggest(),
                _ => {}
            }
            self.write_at(out, event, stamp)?;
        }
        Ok(())
    }

    /// zanagsu: guess the next prompt off the loop (`suggest::guess`); it
    /// comes back as `Incoming::Suggestion`. Only a turn ended live asks: a
    /// history replayed on opening the tab does not.
    fn suggest(&self) {
        if !self.live || self.last_prompt.is_empty() || self.last_text.is_empty() {
            return;
        }
        let (turn, sender) = (self.suggestion_turn, self.sender.clone());
        let (prompt, answer) = (self.last_prompt.clone(), self.last_text.clone());
        std::thread::spawn(move || {
            if let Some(text) = crate::suggest::guess(&prompt, &answer) {
                let _ = sender.send(Incoming::Suggestion(turn, text));
            }
        });
    }

    fn respond(
        &self,
        out: &mut impl Write,
        id: Value,
        command: &str,
        data: Value,
        success: bool,
    ) -> Result<()> {
        let mut response = json!({
            "id": id, "type": "response", "command": command, "success": success,
        });
        if !data.is_null() {
            response["data"] = data;
        }
        self.write(out, &response)
    }

    fn fail_error(
        &self,
        out: &mut impl Write,
        id: Value,
        command: &str,
        error: &str,
    ) -> Result<()> {
        self.write(
            out,
            &json!({"id": id, "type": "response", "command": command, "success": false, "error": error}),
        )
    }

    fn command(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let id = command["id"].clone();
        match command["type"].as_str().unwrap_or_default() {
            "prompt" => self.prompt(command, id, out),
            "abort" => self.abort(id, out),
            // zanagsu: written straight from the messages: a big session's
            // were cloned whole into the answer first.
            "get_messages" => {
                trace_event(&json!({"type": "response", "command": "get_messages"}));
                self.answered = true;
                write!(
                    out,
                    r#"{{"id":{id},"type":"response","command":"get_messages","success":true,"data":{{"messages":"#
                )?;
                serde_json::to_writer(&mut *out, &self.messages)?;
                writeln!(out, "}}}}")?;
                out.flush()?;
                Ok(())
            }
            // `gentle:desktop` is what the app's gate reads to open the
            // Desktop channel (see `desktop::commands`).
            "get_commands" => self.respond(out, id, "get_commands", desktop::commands(), true),
            "get_state" => self.respond(out, id, "get_state", self.state_object(), true),
            "get_available_models" => self.respond(
                out,
                id,
                "get_available_models",
                json!({"models": models::known_models()}),
                true,
            ),
            "get_available_thinking_levels" => self.respond(
                out,
                id,
                "get_available_thinking_levels",
                json!({"levels": EFFORT_LEVELS}),
                true,
            ),
            // zanagsu: the tokens the transcript itself reported, against the
            // real model's window: the context ring's numbers.
            "get_session_stats" => self.respond(
                out,
                id,
                "get_session_stats",
                json!({
                    "sessionId": self.claude_session,
                    "userMessages": 0,
                    "assistantMessages": 0,
                    "toolCalls": 0,
                    "toolResults": 0,
                    "totalMessages": self.messages.len(),
                    "tokens": {
                        "input": self.sums.0,
                        "output": self.sums.1,
                        "cacheRead": self.sums.2,
                        "cacheWrite": self.sums.3,
                        "total": self.sums.0 + self.sums.1 + self.sums.2 + self.sums.3,
                    },
                    "cost": 0.0,
                    "contextUsage": {
                        "tokens": self.used_tokens(),
                        "contextWindow": self.context_window(),
                        "percent": (self.used_tokens() > 0).then(|| {
                            self.used_tokens() as f64 * 100.0 / self.context_window() as f64
                        }),
                        // zanagsu: Claude Code's «N% until auto-compact».
                        "autoCompactLeft": crate::catalog::auto_compact_left(
                            self.used_tokens(),
                            self.context_window(),
                        ),
                    },
                }),
                true,
            ),
            "get_last_assistant_text" => self.respond(
                out,
                id,
                "get_last_assistant_text",
                json!({"text": self.last_text}),
                true,
            ),
            // The pane's model is Claude Code's: the choice is typed there as
            // `/model`, and the tab keeps showing the model the transcript
            // says until it says another.
            "set_model" => self.set_model(command, id, out),
            // zanagsu: its effort is typed there as `/effort <level>`; the
            // tab shows the level the next record (or the settings) says.
            "set_thinking_level" => self.set_effort(command, id, out),
            "set_session_name" | "clear_queue" => self.respond(
                out,
                id,
                command["type"].as_str().unwrap_or_default(),
                Value::Null,
                true,
            ),
            "new_session" => self.fail_error(
                out,
                id,
                "new_session",
                "This tab follows a zterm pane: start a new session in the terminal.",
            ),
            // The app's answer to an ask dialog.
            "extension_ui_response" => self.answer_ask(command, out),
            "" => self.fail_error(
                out,
                id,
                "parse",
                command["error"].as_str().unwrap_or("Unreadable command"),
            ),
            other => self.fail_error(
                out,
                id,
                other,
                &format!("{other} is not supported by a followed pane"),
            ),
        }
    }

    /// `/model <id>` typed in the pane (queued by Claude Code when a turn is
    /// running). The answer is the model the pane runs now: the new one is
    /// only shown once the transcript confirms it (`model_changed`).
    fn set_model(&mut self, command: &Value, id: Value, out: &mut impl Write) -> Result<()> {
        let requested = command["modelId"].as_str().unwrap_or_default();
        if requested.is_empty() {
            return self.fail_error(out, id, "set_model", "set_model names no model");
        }
        // zanagsu: the provider the picker named: an id alone took the
        // catalog's first entry with it, another backend's included.
        let catalog = crate::catalog::catalog();
        let entry = command["provider"]
            .as_str()
            .filter(|provider| !provider.is_empty())
            .and_then(|provider| catalog.find(&format!("{provider}/{requested}")))
            .cloned()
            .unwrap_or_else(|| catalog.entry(requested));
        // A model behind another endpoint needs Claude Code started with its
        // environment; `/model` in a running pane cannot switch to it.
        if entry.base_url.is_some() {
            return self.fail_error(
                out,
                id,
                "set_model",
                &format!(
                    "{} runs on another backend: the followed pane's Claude Code cannot switch to it with /model.",
                    entry.name
                ),
            );
        }
        match self.type_model(&entry.id) {
            Ok(()) => self.deferred_model = None,
            // zanagsu: the pane waits on an ask: the model goes when it
            // leaves it (`on_event`); the chip moves on its record as always.
            Err(error) if is_ask_refusal(&error) => self.deferred_model = Some(entry.id.clone()),
            Err(error) => return self.fail_error(out, id, "set_model", &format!("{error:#}")),
        }
        self.respond(out, id, "set_model", self.model_object(), true)
    }

    /// `/model <id>` typed in the pane. zanagsu: a session with history
    /// answers it with its `Switch model?` dialog (even mid-turn); left open
    /// it eats the next Esc. The tick says yes to it, and the chip moves on
    /// the `Set model to` record.
    fn type_model(&mut self, model: &str) -> Result<()> {
        self.host
            .send(self.pane, &format!("/model {model}"), true)?;
        self.pending_model = Some((model.to_string(), Instant::now()));
        Ok(())
    }

    /// zanagsu: the effort set with keys in the pane: alt+n / alt+shift+n
    /// (the user's binpatch `effort-keys`: low→…→max→low, at once, no record
    /// and the draft untouched), the shortest way round, one press at a time
    /// and each waited on until the footer moves. Nothing is typed.
    fn set_effort(&mut self, command: &Value, id: Value, out: &mut impl Write) -> Result<()> {
        let level = command["level"].as_str().unwrap_or_default();
        match self.press_effort(level) {
            Ok(()) => {
                self.effort = Some(level.to_string());
                self.respond(out, id, "set_thinking_level", Value::Null, true)
            }
            Err(message) => self.fail_error(out, id, "set_thinking_level", &message),
        }
    }

    fn press_effort(&mut self, level: &str) -> std::result::Result<(), String> {
        let Some(target) = EFFORT_LEVELS.iter().position(|known| *known == level) else {
            return Err(format!("Claude Code has no effort level {level:?}"));
        };
        if self.pane_waits() {
            return Err("the pane waits on an answer; answer it first".to_string());
        }
        let Some(screen) = self.host.screen(self.pane) else {
            return Err("the pane's screen could not be read".to_string());
        };
        let Some(start) = footer_effort(&screen) else {
            return Err("Claude Code's footer shows no effort; nothing was pressed".to_string());
        };
        let n = EFFORT_LEVELS.len();
        let from = EFFORT_LEVELS.iter().position(|known| *known == start).unwrap_or(0);
        let up = (target + n - from) % n;
        let key = if up <= n - up { "alt+n" } else { "alt+shift+n" };
        let mut current = start;
        for _ in 0..up.min(n - up) {
            self.host
                .keys(self.pane, &[key])
                .map_err(|error| format!("{error:#}"))?;
            let moved = (0..PERMISSION_POLLS).find_map(|_| {
                std::thread::sleep(PERMISSION_GAP);
                self.host
                    .screen(self.pane)
                    .and_then(|s| footer_effort(&s))
                    .filter(|effort| *effort != current)
            });
            current =
                moved.ok_or_else(|| format!("Claude Code's footer stayed on `{current}` after {key}"))?;
        }
        if current != level {
            return Err(format!("Claude Code's footer shows `{current}`, not `{level}`"));
        }
        Ok(())
    }

    /// zanagsu: the pane waits on an answer (an ask, a question, or the
    /// host's `ask` state): keys pressed there would answer it.
    fn pane_waits(&self) -> bool {
        let pane_asks = self
            .host
            .list()
            .ok()
            .and_then(|panes| panes.into_iter().find(|info| info.id == self.pane))
            .is_some_and(|info| info.state.as_deref() == Some("ask"));
        self.ask.is_some() || self.question.is_some() || self.question_wait.is_some() || pane_asks
    }

    /// zanagsu: the pane's effort: its last assistant record's, else the one
    /// Claude Code's settings keep (`effortLevel`), else its default.
    fn thinking_level(&self) -> String {
        self.effort
            .clone()
            .or_else(|| settings_effort(&self.model))
            .unwrap_or_else(|| "high".to_string())
    }

    /// zanagsu: an assistant record's `effort`, and the app told when the
    /// level it shows moved (`thinking_level_changed`).
    fn note_effort(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        if record["type"] == "assistant"
            && let Some(effort) = record["effort"].as_str()
        {
            self.effort = Some(effort.to_string());
        }
        self.report_effort(out)
    }

    fn report_effort(&mut self, out: &mut impl Write) -> Result<()> {
        let level = self.thinking_level();
        if self.reported_effort.as_deref() == Some(level.as_str()) {
            return Ok(());
        }
        self.reported_effort = Some(level.clone());
        self.write(
            out,
            &json!({"type": "thinking_level_changed", "level": level}),
        )
    }

    /// The pane's model as the app's picker knows it. `reasoning: true`: the
    /// effort goes to the pane and comes back from it (`note_effort`), so the
    /// tab draws its thinking level. zanagsu: the context window
    /// this tab reports the model's (`[1m]` or a use above it: 1M).
    fn model_object(&self) -> Value {
        let mut object = models::model_object(&self.model);
        object["reasoning"] = json!(true);
        object["contextWindow"] = json!(self.context_window());
        object
    }

    /// zanagsu: what an assistant message's usage said of token use, kept for
    /// the context ring (the last one) and the stats rows (summed once per
    /// message id: Claude Code writes one record per content block, each
    /// carrying the message's usage).
    /// zanagsu: what an assistant message's usage said of token use (Pi's
    /// shape, as [`usage`] makes it), kept for the context ring (the last
    /// one) and the stats rows (summed once per message id: Claude Code
    /// writes one record per content block, each carrying the usage).
    fn saw_usage(&mut self, used: &Value, id: Option<&str>) {
        if let Some(id) = id
            && !id.is_empty()
            && !self.summed.insert(id.to_string())
        {
            return;
        }
        let input = used["input"].as_u64().unwrap_or(0);
        let output = used["output"].as_u64().unwrap_or(0);
        let cache_read = used["cacheRead"].as_u64().unwrap_or(0);
        let cache_write = used["cacheWrite"].as_u64().unwrap_or(0);
        self.usage_last = used.clone();
        self.sums = (
            self.sums.0 + input,
            self.sums.1 + output,
            self.sums.2 + cache_read,
            self.sums.3 + cache_write,
        );
    }

    /// zanagsu: the context used, as the last assistant message's usage says:
    /// input plus the cache moved on both sides (Claude Code's semantics for
    /// a full context window).
    fn used_tokens(&self) -> u64 {
        self.usage_last["input"].as_u64().unwrap_or(0)
            + self.usage_last["cacheRead"].as_u64().unwrap_or(0)
            + self.usage_last["cacheWrite"].as_u64().unwrap_or(0)
    }

    /// zanagsu: the real model's window. The transcript never carries `[1m]`,
    /// so the records name the base id whatever the model is: the settings
    /// model's suffix decides, or a use past the listed window.
    /// zanagsu: the Tower floor follows the pane (written only when it
    /// changed). No cost: the transcript does not carry it.
    fn sync_tower(&mut self) {
        let window = self.context_window();
        let tower = &mut self.tower;
        tower.model = self.model.clone();
        tower.window = window;
        if let Some(id) = &self.claude_session {
            tower.session_id = Some(id.clone());
        }
        tower.subagents = self.desktop.subagents()["agents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        tower.publish();
    }

    fn context_window(&self) -> u64 {
        let mut window = crate::catalog::catalog().entry(&self.model).context;
        if window <= 200_000
            && (self.model.ends_with("[1m]") || settings_model_1m() || self.used_tokens() > 200_000)
        {
            window = 1_000_000;
        }
        window
    }

    /// zanagsu: a user record naming another permission mode tells the app
    /// (`permission_mode_changed` on the widget, an `external` change: it was
    /// made in the terminal).
    fn note_permission_mode(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        let Some(mode) = record["permissionMode"]
            .as_str()
            .filter(|_| record["type"] == "user")
        else {
            return Ok(());
        };
        if self.permission_mode.as_deref() == Some(mode) {
            return Ok(());
        }
        let previous = self.permission_mode_object()["mode"].clone();
        self.permission_mode = Some(mode.to_string());
        let data = self.permission_mode_changed(previous, "external");
        let event = self.desktop.event("permission_mode_changed", data);
        self.write_widget(out, &event)
    }

    /// zanagsu: `set_permission_mode` for a followed pane: alt+m (the user's
    /// `chat:cycleMode`; shift+tab raises the effort in this setup), one at a
    /// time and each waited on until the footer moves, until Claude Code's
    /// footer shows the asked mode (`PERMISSION_TRIES` presses at most). The
    /// answer, plus the `permission_mode_changed` data to send after it when
    /// the mode moved. An error, with no key pressed, for a mode the pane does
    /// not take, a pane that waits on an answer (a key in a permission
    /// dialog may answer it) or a screen that cannot be read; `not_reached` for a
    /// footer that did not move or went all the way round back to the start.
    fn set_permission_mode(
        &mut self,
        wire: &str,
    ) -> std::result::Result<(Value, Option<Value>), (String, String)> {
        let fail = |code: &str, message: String| (code.to_string(), message);
        let Some(target) = crate::permissions::claude_mode(wire).filter(|_| wire != "super-yolo")
        else {
            return Err(fail(
                "invalid_params",
                format!("this tab does not take permission mode `{wire}`"),
            ));
        };
        if self.pane_waits() {
            return Err(fail(
                "busy",
                "the pane waits on an answer; answer it first".to_string(),
            ));
        }
        let Some(screen) = self.host.screen(self.pane) else {
            return Err(fail(
                "host_error",
                "the pane's screen could not be read".to_string(),
            ));
        };
        let start = footer_mode(&screen);
        let mut current = start;
        let mut presses = 0;
        while current != target {
            if presses == PERMISSION_TRIES {
                return Err(fail(
                    "not_reached",
                    format!(
                        "Claude Code's footer did not show `{target}` after {PERMISSION_TRIES} alt+m"
                    ),
                ));
            }
            if let Err(error) = self.host.keys(self.pane, &["alt+m"]) {
                return Err(fail("host_error", format!("{error:#}")));
            }
            presses += 1;
            let moved = (0..PERMISSION_POLLS).find_map(|_| {
                std::thread::sleep(PERMISSION_GAP);
                self.host
                    .screen(self.pane)
                    .map(|s| footer_mode(&s))
                    .filter(|mode| *mode != current)
            });
            let Some(next) = moved else {
                return Err(fail(
                    "not_reached",
                    format!("Claude Code's footer stayed on `{current}` after alt+m"),
                ));
            };
            current = next;
            if current == start {
                return Err(fail(
                    "not_reached",
                    format!(
                        "Claude Code's alt+m went round back to `{start}` without `{target}`"
                    ),
                ));
            }
        }
        let changed = start != target;
        let previous = self.permission_mode_object()["mode"].clone();
        self.permission_mode = Some(target.to_string());
        let mut data = self.permission_mode_object();
        data["persisted"] = json!(false);
        data["changed"] = json!(changed);
        let event = changed.then(|| self.permission_mode_changed(previous, "desktop"));
        Ok((data, event))
    }

    /// zanagsu: a `permission_mode_changed` event's data, the shape
    /// `PermissionModeChanged` reads: the mode now, the one before, the
    /// default, `persisted` (never: the pane's mode is not the default) and
    /// who made the change.
    fn permission_mode_changed(&self, previous: Value, source: &str) -> Value {
        let mut data = self.permission_mode_object();
        data["previous_mode"] = previous;
        data["persisted"] = json!(false);
        data["source"] = json!(source);
        data
    }

    /// The mode as the Desktop wire names it, with settings.json`s default.
    fn permission_mode_object(&self) -> Value {
        let default = settings_file()
            .and_then(|s| s["permissions"]["defaultMode"].as_str().map(str::to_string))
            .unwrap_or_else(|| "default".to_string());
        let mode = self
            .permission_mode
            .clone()
            .unwrap_or_else(|| default.clone());
        json!({"mode": crate::permissions::wire_mode(&mode), "default_mode": crate::permissions::wire_mode(&default), "claude_mode": mode})
    }

    /// A record that names the pane's model (a reply, or `/model`'s own
    /// answer) moves the tab's chip when it is another one.
    fn note_model(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        // zanagsu: a typed prompt starts a request on the model chosen now;
        // until then a reply still names the one it was started on.
        if is_typed_prompt(record) {
            self.switched = false;
        }
        if self.switched && record["type"] == "assistant" {
            return Ok(());
        }
        let current = self.model_known.then_some(self.model.as_str());
        let Some(model) = pane_model(record, current) else {
            return Ok(());
        };
        if record["type"] == "user" {
            self.pending_model = None;
            self.switched = true;
        }
        self.model_known = true;
        if model == self.model {
            return Ok(());
        }
        self.model = model;
        let event = json!({"type": "model_changed", "model": self.model_object()});
        self.write(out, &event)
    }

    fn prompt(&mut self, command: &Value, id: Value, out: &mut impl Write) -> Result<()> {
        let message = command["message"].as_str().unwrap_or_default().to_string();
        let image_count = command["images"].as_array().map_or(0, Vec::len);
        pane_host::trace::event(
            "bridge",
            self.pane,
            "prompt",
            json!({"message": message, "images": image_count}),
        );
        // The app's own channel: answered here from the transcripts, never
        // typed into the pane, and answerable while a turn is running.
        if desktop::is_request(&message) {
            return self.answer_desktop(&message, id, out);
        }
        // No local echo: the transcript writes the user's message and that is
        // what the chat shows (a second one would double it). A prompt that
        // arrives mid-turn is typed anyway — Claude Code queues typed input
        // and sends it when the turn ends, which is what the app expects when
        // it steers — and no second `agent_start` goes out: the turn in course
        // owns the tab.
        // zanagsu: the images go as files whose paths the pane attaches, and
        // the composer's `[Image #N]` tokens give way to the pane's own.
        let (message, images) = match command["images"].as_array() {
            Some(images) if !images.is_empty() => match crate::images::save(images) {
                Ok(paths) => (crate::images::strip_tokens(&message), paths),
                Err(error) => {
                    let error = format!("{error:#}");
                    trace_error(self.pane, "images_save", &error);
                    return self.fail_error(out, id, "prompt", &error);
                }
            },
            _ => (message, Vec::new()),
        };
        pane_host::trace::event(
            "bridge",
            self.pane,
            "prompt_stripped",
            json!({"message": message, "images": images.len()}),
        );
        // A prompt sent while the last turn waits for its record starts a
        // turn of its own, not one queued behind it. zanagsu: what the
        // transcript holds by now goes first: closing on the screen's text
        // alone kept a partial answer, and its record doubled it.
        if self.closing.is_some() {
            self.tail(out)?;
        }
        if self.closing.is_some() {
            self.close_turn(out, false)?;
        }
        // Mid-turn, Claude Code files the prompt as a `queued_command`
        // attachment and the chat draws it from there, as one typed in zterm:
        // the app draws no bubble of its own for a prompt sent while a turn
        // runs (a steer).
        let typed = self.type_over_ask(&message, &images, out);
        match typed {
            // zanagsu: zterm sent it blind (a pane with no hook): the tab
            // says so, nothing will tell whether it was answered (#87).
            Ok(Some(note)) => {
                let notice = json!({
                    "type": "message_end",
                    "message": {"role": "notice", "content": note},
                });
                self.emit(&[notice], out)?;
            }
            Ok(None) => {}
            Err(error) => {
                let error = format!("{error:#}");
                trace_error(self.pane, "type", &error);
                return self.fail_error(out, id, "prompt", &error);
            }
        }
        // zanagsu: `!cmd` runs in the box's bash mode: Claude Code writes it
        // to the transcript and answers nothing, so it starts no turn (one
        // started here would never end and leave the tab running). Only a
        // leading `!` is one: the app sends ` !…` (a space first) for a prompt
        // that starts with `!` and is no command, and Claude Code answers it.
        // A `!cmd` Claude Code does answer with a turn turns the pane
        // `working`, which opens the tab's turn (`on_event`).
        if !self.busy && message.starts_with('!') {
            return self.respond(out, id, "prompt", json!({"disposition": "handled"}), true);
        }
        if self.busy {
            return self.respond(out, id, "prompt", json!({"disposition": "queued"}), true);
        }
        self.respond(out, id, "prompt", json!({"disposition": "started"}), true)?;
        self.start_turn(false, out)
    }

    /// zanagsu: a message written while the pane waits on an ask (a question
    /// or a permission) is the person's own reply, as in the terminal: Esc
    /// declines the ask and the message goes once the pane takes input. The
    /// host refuses to type into an ask (`"code":"ask"`), which left the tab
    /// with an error and no way on.
    fn type_over_ask(
        &mut self,
        message: &str,
        images: &[std::path::PathBuf],
        out: &mut impl Write,
    ) -> Result<Option<&'static str>> {
        // The images already in the box, so a retry does not paste them again.
        let mut pasted = 0;
        let refused = match self.type_prompt(message, images, &mut pasted) {
            Err(error) if is_ask_refusal(&error) => error,
            done => return done,
        };
        pane_host::trace::event(
            "bridge",
            self.pane,
            "ask_refusal",
            json!({"error": format!("{refused:#}")}),
        );
        withdraw_ask(&mut self.ask, out)?;
        self.question_wait = None;
        if let Some(asking) = self.question.take() {
            self.answered_question = Some(asking.key);
        }
        self.host.keys(self.pane, &["Escape"])?;
        let mut last = refused;
        for attempt in 0..ASK_RETRIES {
            std::thread::sleep(ASK_RETRY_GAP);
            let result = self.type_prompt(message, images, &mut pasted);
            pane_host::trace::event(
                "bridge",
                self.pane,
                "ask_retry",
                json!({
                    "attempt": attempt + 1,
                    "error": result.as_ref().err().map(|error| format!("{error:#}")),
                }),
            );
            match result {
                Err(error) if is_ask_refusal(&error) => last = error,
                done => return done,
            }
        }
        Err(last)
    }

    /// Type `message` into the pane's box and press Enter. With the shared
    /// draft (`share_draft`) the box may already hold it: then only Enter goes,
    /// or it would be sent twice. A box holding something else is emptied
    /// first, so the prompt goes out alone. zanagsu: each image path is
    /// pasted on its own first (the pane attaches it as `[Image #N]`), and a
    /// shared draft is never taken as the prompt then: it lacks them.
    fn type_prompt(
        &self,
        message: &str,
        images: &[std::path::PathBuf],
        pasted: &mut usize,
    ) -> Result<Option<&'static str>> {
        let read = self.host.draft(self.pane);
        let trace = |decision: &str, typed: Option<&str>| {
            pane_host::trace::event(
                "bridge",
                self.pane,
                "type_prompt",
                json!({
                    "box": read,
                    "typed": typed,
                    "message": message,
                    "images": images.len(),
                    "decision": decision,
                }),
            );
        };
        match read.clone() {
            Some(draft) if draft == message && images.is_empty() => {
                trace("enter_only", None);
                let sent = self.host.send_noted(self.pane, "", true);
                trace_result(self.pane, "send_noted", &sent);
                return sent;
            }
            Some(draft) if !draft.is_empty() => {
                // zanagsu: with images the app pushes nothing to the box (its
                // tokens are its own), so a box that is not this message (or
                // its start, pushed before the image came) holds what the
                // person typed in the pane: emptying it lost that text, and
                // failing to empty it glued it to this prompt. The box's own
                // `[Image #N]` chips are the images this prompt sends (an
                // image pasted in zterm, the composer mirroring the text).
                let typed = crate::images::strip_tokens(&draft);
                if !images.is_empty() && !message.trim().starts_with(typed.trim()) {
                    trace("bail_box_differs", Some(&typed));
                    anyhow::bail!(
                        "zterm's box holds text that was not sent: send or clear it there first \
                         (box: {:?}, expected: {:?})",
                        clip(&draft, 60),
                        clip(message, 60),
                    );
                }
                trace("clear_then_type", Some(&typed));
                // Not emptied (a long paste, a box it cannot read): typed anyway.
                let cleared = self.host.set_draft(self.pane, "");
                trace_result(self.pane, "set_draft", &cleared);
                // Clearing drops any [Image #N] already in the box: paste them again.
                *pasted = 0;
            }
            _ => trace("type", None),
        }
        let pasted_result = crate::images::paste(self.host.as_ref(), self.pane, images, pasted);
        trace_result(self.pane, "images_paste", &pasted_result);
        pasted_result?;
        let sent = self.host.send_noted(self.pane, message, true);
        trace_result(self.pane, "send_noted", &sent);
        sent
    }

    /// Esc in the pane, Claude Code's own interrupt — always, even when this
    /// side thinks the turn is over: the app only asks while it shows one
    /// running. zanagsu: the turn ends when the transcript says it was
    /// interrupted (the pane's state lags), and the tick presses Esc again
    /// when the first one went to something else (a dialog).
    fn abort(&mut self, id: Value, out: &mut impl Write) -> Result<()> {
        crate::images::abort_done();
        self.pending_model = None;
        if let Err(error) = self.host.keys(self.pane, &["esc"]) {
            return self.fail_error(out, id, "abort", &format!("{error:#}"));
        }
        if self.busy {
            self.stopping = Some((Instant::now(), 1));
            // Esc drops what Claude Code had queued behind the turn, so the
            // label says nothing waits any more.
            self.clear_queue(out)?;
        }
        self.respond(out, id, "abort", Value::Null, true)
    }

    /// zanagsu: what waits on the pane rather than on an event: a model
    /// switch dialog to confirm, and an abort whose interrupt record has not
    /// come.
    fn tick(&mut self, out: &mut impl Write) -> Result<()> {
        // zanagsu: an effort changed with keys in the pane writes no record:
        // its footer, read once a second, says so and wins over the last one.
        if self
            .effort_read
            .is_none_or(|read| read.elapsed() >= EFFORT_READ_EVERY)
        {
            self.effort_read = Some(Instant::now());
            if let Some(effort) = self.host.screen(self.pane).as_deref().and_then(footer_effort)
                && self.effort.as_deref() != Some(effort)
            {
                self.effort = Some(effort.to_string());
            }
        }
        // zanagsu: an `effortLevel` changed in the settings moves the chip.
        self.report_effort(out)?;
        // zanagsu: the record replaced the live block, or it is late: the
        // turn the pane ended ends here.
        if let Some(since) = self.closing
            && since.elapsed() > CLOSE_WAIT
        {
            self.close_turn(out, false)?;
        }
        if let Some((model, since)) = self.pending_model.clone() {
            if since.elapsed() > MODEL_SWITCH_WAIT {
                self.pending_model = None;
            } else if let Some(screen) = self.host.screen(self.pane)
                && screen.contains("Switch model?")
            {
                self.host.keys(self.pane, &["enter"])?;
                // The record confirms it; one Claude Code does not write
                // (mid-turn) still moves the chip, the dialog having said yes.
                self.switched = true;
                self.pending_model = None;
                if model != self.model {
                    self.model = model;
                    self.model_known = true;
                    let event = json!({"type": "model_changed", "model": self.model_object()});
                    self.write(out, &event)?;
                }
            }
        }
        if let Some((last, sent)) = self.stopping {
            if !self.busy {
                self.stopping = None;
            } else if self
                .host
                .screen(self.pane)
                .is_some_and(|screen| !screen.contains("esc to interrupt"))
            {
                // An Esc before any reply writes no record: Claude Code puts
                // the prompt back in its box and only its screen says so.
                self.stopping = None;
                return self.close_turn(out, true);
            } else if last.elapsed() >= ABORT_RETRY {
                if sent >= ABORT_TRIES {
                    // Nothing came: the tab stops waiting rather than spin.
                    self.stopping = None;
                    return self.close_turn(out, true);
                }
                self.host.keys(self.pane, &["esc"])?;
                self.stopping = Some((Instant::now(), sent + 1));
            }
        }
        Ok(())
    }

    /// One event of the pane: its new state and, when the host says so, the
    /// transcript it is writing (a `/clear` or a compaction opens another).
    fn on_event(&mut self, event: &PaneEvent, out: &mut impl Write) -> Result<()> {
        // zanagsu: the event stream (re)opened: a `/clear` while it was down
        // put the pane on another transcript the list already names.
        if event.ev == "ready"
            && let Ok(panes) = self.host.list()
            && let Some(listed) = panes.into_iter().find(|listed| listed.id == self.pane)
        {
            return self.follow_transcript(listed.transcript, listed.session_id, out);
        }
        if event.ev != "state" {
            return Ok(());
        }
        let info = &event.info;
        self.follow_transcript(info.transcript.clone(), info.session_id.clone(), out)?;
        // zanagsu: the records written before the pane changed state come
        // before the change: a turn closed on `working`/`done` ahead of them
        // kept the screen's text (doubled when its record landed) and ended
        // before its last answer.
        self.tail(out)?;
        // zanagsu: a pane followed since before its first prompt, whose event
        // names no transcript: the host's list may know it by now.
        if self.transcript.is_none()
            && let Ok(panes) = self.host.list()
            && let Some(listed) = panes.into_iter().find(|listed| listed.id == self.pane)
        {
            self.follow_transcript(listed.transcript, listed.session_id, out)?;
        }
        // zanagsu: the pane left its ask without the app answering it (it was
        // answered in the terminal): the app's dialog goes too.
        if matches!(event.state(), Some("working" | "done" | "idle")) {
            // zanagsu: the model picked during the ask goes now; refused
            // again (another ask came first), it waits for the next one.
            if let Some(model) = self.deferred_model.clone() {
                match self.type_model(&model) {
                    Err(error) if is_ask_refusal(&error) => {}
                    _ => self.deferred_model = None,
                }
            }
            withdraw_ask(&mut self.ask, out)?;
            self.last_ask = None;
            self.question = None;
            self.answered_question = None;
            self.question_wait = None;
        }
        match event.state() {
            Some("working") => {
                // zanagsu: the pane works again and no turn's end was read:
                // the same turn goes on (a Stop hook sent Claude Code on). A
                // new prompt's own record opens the next one (`record`).
                self.closing = None;
                if !self.busy {
                    self.settle();
                    self.start_turn(false, out)?;
                }
            }
            Some("ask") => {
                self.busy = true;
                // zanagsu: the host reads its ask off the screen and may
                // send none (Claude Code's tabbed question dialog); the
                // transcript's pending `AskUserQuestion` is enough to ask.
                let ask = event.ask.clone().or_else(|| {
                    self.transcript
                        .as_deref()
                        .and_then(pending_question)
                        .map(|_| Ask {
                            kind: "question".to_string(),
                            tool: questions::TOOL.to_string(),
                            ..Ask::default()
                        })
                });
                if let Some(ask) = ask {
                    self.show_ask(ask, out)?;
                }
            }
            // zanagsu: the turn waits for its last records (`closing`).
            Some("done" | "idle") if self.busy => {
                self.closing.get_or_insert_with(Instant::now);
            }
            Some("done" | "idle") => self.close_turn(out, false)?,
            _ => {}
        }
        Ok(())
    }

    /// Read the transcript from the start when the pane names another one.
    ///
    /// zanagsu: another one after the first (a `/clear`, a resume, a
    /// compaction) closes what the tab had open (the message, the turn) and
    /// hands the app the new conversation (`session_replaced`): resetting only
    /// the bridge left the old chat on screen and its last message streaming
    /// for good, with the new turn under it.
    fn follow_transcript(
        &mut self,
        transcript: Option<String>,
        session_id: Option<String>,
        out: &mut impl Write,
    ) -> Result<()> {
        if session_id.is_some() {
            self.claude_session = session_id;
        }
        let Some(transcript) = transcript else {
            return Ok(());
        };
        let path = PathBuf::from(transcript);
        if self.transcript.as_deref() == Some(path.as_path()) {
            return Ok(());
        }
        self.open_transcript(path, out)
    }

    /// zanagsu: read `path` from its start as the tab's conversation; one
    /// open before is closed and replaced in the app (`session_replaced`).
    fn open_transcript(&mut self, path: PathBuf, out: &mut impl Write) -> Result<()> {
        let switched = self.transcript.is_some();
        if switched {
            // The open message closes; the turn itself stays as the pane says
            // (a compaction mid-turn goes on working), and so does `busy`.
            self.closing = None;
            let events = self.stream.close();
            self.emit(&events, out)?;
            withdraw_ask(&mut self.ask, out)?;
            self.last_ask = None;
            self.question = None;
            self.answered_question = None;
            self.question_wait = None;
            self.settled_head = None;
            self.live_acc.clear();
            self.live_acc_head = None;
            self.live_gone = None;
            self.stopping = None;
        }
        // The tab opens on this session's history and follows the records
        // written from here on; its subagents are read from their own files.
        // zanagsu: the file is read once: the same records are the history
        // (`get_messages`) and the Desktop lists' past (it was read twice and
        // the messages cloned, ~40 % of opening a big session).
        self.transcript_tail = Tail::default();
        let records = self.transcript_tail.read(&path).unwrap_or_default();
        let mut messages = Vec::new();
        for record in &records {
            resume::append(&mut messages, record);
        }
        // zanagsu: the token use the opening history already says, so the tab
        // starts with the context it has (the stats read below).
        self.summed.clear();
        for message in &messages {
            if message["role"] == "assistant" && message["usage"].is_object() {
                self.saw_usage(
                    &message["usage"],
                    Some(message["id"].as_str().unwrap_or_default()),
                );
            }
        }
        self.messages = messages;
        self.history = Some(records);
        self.subagents = Some(path.with_extension("").join("subagents"));
        self.subagent_tails.clear();
        self.known_subagents.clear();
        self.desktop = Desktop::default();
        self.published.clear();
        self.calls.clear();
        self.queued.clear();
        self.transcript = Some(path);
        self.stream = Stream::default();
        // zanagsu: what this file holds is the turn in course's (its prompt
        // read as history, the first transcript after a `/clear`), and the
        // last file's end records never land here: a `turn_duration` from now
        // on is this turn's. Without this it was taken for the old turn's and
        // the turn ended on done + CLOSE_WAIT, its footer with no duration.
        self.turn_seen = self.busy;
        self.end_unread = false;
        // zanagsu: the first transcript too once the app asked: a pane whose
        // list did not name it yet when the bridge started (the desktop opens
        // the tab on zterm's first event, before `ls` says the file) answered
        // `get_messages` with nothing, and the conversation never came.
        // zanagsu #6: written straight from `self.messages`, never cloned
        // into an event first (a third copy of the conversation at the peak).
        if switched || self.answered {
            trace_event(&json!({"type": "session_replaced"}));
            write!(out, r#"{{"type":"session_replaced","messages":"#)?;
            serde_json::to_writer(&mut *out, &self.messages)?;
            writeln!(out, "}}")?;
            out.flush()?;
        }
        trim_heap();
        Ok(())
    }

    /// Copy what the transcript grew since the last read; a line written in
    /// two pieces waits for its end. The subagent transcripts beside it are
    /// read the same way.
    fn tail(&mut self, out: &mut impl Write) -> Result<()> {
        // zanagsu: the same file rewritten shorter is another conversation
        // too: read from its start it repeated the whole chat as new
        // messages under the old one.
        if let Some(path) = self.transcript.clone()
            && self.transcript_tail.shrunk(&path)
        {
            self.open_transcript(path, out)?;
        }
        // The history first, once: the subagents' metadata, then what the
        // session said of its jobs and tasks before the tab opened. None of it
        // is chat (that came from `get_messages`); only the lists move.
        if let Some(history) = self.history.take() {
            self.tail_subagents(out)?;
            for record in &history {
                self.note_model(record, out)?;
                self.note_effort(record, out)?;
                self.observe(record);
            }
            drop(history);
            trim_heap();
            self.publish_lists(out)?;
        }
        let mut grew = false;
        if let Some(path) = self.transcript.clone() {
            // Unreadable is no growth, as it was: the pane may be rewriting it.
            let records = self.transcript_tail.read(&path).unwrap_or_default();
            grew = !records.is_empty();
            for record in &records {
                // zanagsu: the conversation grows with the transcript, so
                // `get_messages` and the counts are today's and not the
                // opening's.
                resume::append(&mut self.messages, record);
                self.record(record, out)?;
            }
            // Only a record that carries an item (text or a tool call) means
            // the pane's last item is in the chat: a hook, a thinking block or
            // a progress line landing first must not take the live text away
            // (seen with real Claude Code: the answer vanished for ~4 s).
            if records.iter().any(carries_item) {
                self.settle();
            }
        }
        // zanagsu #53: a quiet pane's subagents every `QUIET_LOOK` rounds; at
        // once when the session's transcript or a subagent's just moved.
        if !grew && !self.subagents_moved && self.quiet_rounds % QUIET_LOOK != 0 {
            return Ok(());
        }
        self.tail_subagents(out)
    }

    /// zanagsu: what the pane's screen shows as its last item, remembered as
    /// already in the chat (the transcript just grew, or the turn opened).
    fn settle(&mut self) {
        if let Some(screen) = self.host.screen(self.pane) {
            self.settled_head = live_item(&screen).map(|(head, _)| head);
        }
    }

    /// zanagsu: Claude Code writes a block to its transcript only once the
    /// block is whole (a long answer lands seconds after the pane showed it).
    /// While the pane works, the item it is drawing and the transcript has not
    /// written yet goes out as a live block of the open message, replaced by
    /// the real one when its record arrives.
    fn live(&mut self, out: &mut impl Write) -> Result<()> {
        // zanagsu: a turn the pane ended (`closing`) still reads the screen:
        // Claude Code draws the rest of its answer after going done, and a
        // frozen live block closed the turn on part of it.
        if !self.busy || self.ask.is_some() || self.stopping.is_some() {
            return Ok(());
        }
        let Some(screen) = self.host.screen(self.pane) else {
            return Ok(());
        };
        let item = live_item(&screen);
        // zanagsu: the record can land before the pane draws its text: that
        // item is the chat's already (a live copy of it doubled the answer,
        // and the tool call after it went to an empty row of its own).
        if let Some((head, text)) = &item
            && Some(head) != self.settled_head.as_ref()
            && same_bare_answer(text, &self.stream.recorded, &self.stream.recorded_words)
        {
            self.settled_head = Some(head.clone());
        }
        let events = match item {
            Some((head, text)) if Some(&head) != self.settled_head.as_ref() => {
                // Inline code is drawn between powerline caps (U+E0B6 / U+E0B4).
                let text: String = text
                    .chars()
                    .filter(|c| !('\u{e0b0}'..='\u{e0bf}').contains(c))
                    .collect();
                let window: Vec<String> = text.lines().map(str::to_string).collect();
                // A new `●` item starts over; the same item grows (and scrolls).
                if head.starts_with("● ") && self.live_acc_head.as_ref() != Some(&head) {
                    self.live_acc.clear();
                    self.live_acc_head = Some(head.clone());
                }
                self.live_gone = None;
                merge_live(&mut self.live_acc, &window);
                let events = self
                    .stream
                    .live(&join_live(&self.live_acc, screen_width(&screen)));
                // zanagsu: Claude Code still drawing after done (a Stop hook
                // sent it on) keeps the turn open.
                if !events.is_empty()
                    && let Some(since) = self.closing.as_mut()
                {
                    *since = Instant::now();
                }
                events
            }
            // The item the pane shows is the chat's already (its record
            // arrived and replaced the live block): nothing to wait for.
            Some(_) => {
                self.live_gone = None;
                self.live_acc.clear();
                self.live_acc_head = None;
                match self.stream.live.take() {
                    Some((index, _)) => self.stream.drop_live(index),
                    None => Vec::new(),
                }
            }
            // No item on this read: the live block stays until the screen
            // shows none for a while (a redraw is not the item going away).
            None => {
                let since = *self.live_gone.get_or_insert_with(Instant::now);
                if since.elapsed() < LIVE_GONE_AFTER {
                    return Ok(());
                }
                self.live_acc.clear();
                self.live_acc_head = None;
                self.stream.unlive()
            }
        };
        self.emit(&events, out)
    }

    fn record(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        self.tower.observe(record);
        self.note_model(record, out)?;
        self.note_permission_mode(record, out)?;
        self.note_effort(record, out)?;
        // zanagsu: Claude Code's own record of an Esc is the turn's end.
        if is_interrupt(record) {
            let events = self.stream.feed(record);
            self.emit(&events, out)?;
            self.stopping = None;
            return self.close_turn(out, true);
        }
        // zanagsu: a prompt of the person's while the tab still runs the turn
        // its last answer ended (no `turn_duration` read, the pane state
        // late): that turn is over, this is another.
        if self.busy && self.turn_seen && is_typed_prompt(record) {
            self.close_turn(out, false)?;
        }
        // zanagsu: a prompt typed in the pane opens a turn even when the
        // pane's state never left `working` (it lags after an interrupt).
        if !self.busy && is_typed_prompt(record) {
            self.start_turn(true, out)?;
        }
        // zanagsu: a turn the pane ended keeps waiting while records come.
        if let Some(since) = self.closing.as_mut() {
            *since = Instant::now();
        }
        // What opens a turn in the transcript is a `user` record of the
        // session (a prompt, a notification, a `!cmd`); the last turn's late
        // answer or tool results are not this turn's.
        if record["type"] == "user"
            && record["isSidechain"] != true
            && record["isMeta"] != true
            && !is_tool_result(record)
        {
            self.turn_seen = true;
        }
        // A prompt waiting behind the turn is not the chat: it is the app's
        // `N queued` label until Claude Code sends it for real.
        if record["type"] == "queue-operation" {
            return self.queue_operation(record, out);
        }
        // A session's own records end its turn; a subagent's sidechain is
        // another thread and never the chat's.
        if record["type"] == "system"
            && matches!(
                record["subtype"].as_str(),
                Some("turn_duration" | "stop_hook_summary")
            )
        {
            // zanagsu: the last turn's end, read after this one opened (a
            // prompt sent while it waited for its record): it ended the new
            // turn at once and gave it the old duration.
            let took = record["durationMs"].as_u64();
            let summary = record["subtype"] == "stop_hook_summary";
            if self.busy && !self.turn_seen && self.end_unread {
                self.end_unread = summary;
                return Ok(());
            }
            // zanagsu: the Stop hooks' summary comes first and says no
            // duration; `turn_duration` follows with it (`closing` waits).
            // Closing on the summary sent the turn's end without it, and a
            // hook that sends Claude Code on left the tab ended mid-work.
            if summary {
                if self.busy {
                    self.closing = Some(Instant::now());
                }
                return Ok(());
            }
            // zanagsu: the turn ended before it (`CLOSE_WAIT`): its footer
            // gets the duration now.
            if !self.busy {
                if std::mem::take(&mut self.end_unread)
                    && let Some(took) = took
                {
                    let event = json!({"type": "turn_duration", "durationMs": took});
                    self.write(out, &event)?;
                }
                return Ok(());
            }
            self.turn_took = took;
            self.close_turn(out, false)?;
            self.end_unread = false;
            return Ok(());
        }
        // The person's own record for a prompt that was queued: it is in the
        // chat now, so the label must not keep counting it.
        if record["type"] == "user"
            && record["isSidechain"] != true
            && record["isMeta"] != true
            && record["origin"]["kind"]
                .as_str()
                .is_none_or(|kind| kind == "human")
            && !is_tool_result(record)
        {
            // zanagsu: a prompt with an image is blocks, not a string.
            self.delivered(&text_of(&record["message"]["content"]), out)?;
        }
        // The same records are what the app asks about in its Desktop channel:
        // the subagents it opened and the commands it sent to the background.
        if record["type"] == "assistant"
            && record["isSidechain"] != true
            && record["message"]["usage"].is_object()
        {
            let used = usage(&record["message"]["usage"]);
            self.saw_usage(
                &used,
                Some(record["message"]["id"].as_str().unwrap_or_default()),
            );
        }
        if self.observe(record) {
            self.publish_lists(out)?;
        }
        let mut events = Vec::new();
        // zanagsu: a message the person sent while Claude Code was working is
        // filed as a `queued_command` attachment, not a `user` record: the
        // chat shows it in its place as their message, images and all — one
        // sent from the app too (it drew no bubble of its own for a steer;
        // dropping this copy left the message out of the chat).
        if let Some(prompt) = resume::queued_command(record) {
            let text = queued_text(&prompt);
            if !text.is_empty() {
                self.delivered(&text, out)?;
                events.extend(self.stream.feed(&prompt));
            }
        } else if let Some(note) = resume::queued_notice(record) {
            // zanagsu: a Monitor's event queued under another mode is Claude
            // Code's notice row, not dropped.
            events.extend(self.stream.feed(&note));
        }
        let feed = self.stream.feed(record);
        events.extend(feed);
        self.emit(&events, out)
    }

    /// A prompt Claude Code queued behind the turn (`queue-operation`:
    /// `enqueue` adds it, `remove`/`dequeue` takes it away). The app draws the
    /// count in its activity line; nothing here becomes a bubble — the prompt
    /// itself arrives later as the person's own `user` record.
    fn queue_operation(&mut self, record: &Value, out: &mut impl Write) -> Result<()> {
        let content = record["content"].as_str().unwrap_or_default().to_string();
        // A job or subagent announcing its end waits in the same queue, but
        // it is no prompt of the person's: the Desktop lists take it instead.
        // zanagsu: its enqueue is already the job's end. The `user` record
        // that repeats it comes only when Claude Code takes it into a turn,
        // which may never happen (the session ended, the tab closed first):
        // the job stayed `running` for good.
        if content.trim_start().starts_with("<task-notification>") {
            if record["operation"] == "enqueue" && self.observe(record) {
                self.publish_lists(out)?;
            }
            return Ok(());
        }
        match record["operation"].as_str() {
            Some("enqueue") => self.queued.push(content),
            Some("remove" | "dequeue") => {
                if self.queued.is_empty() {
                    return Ok(());
                }
                // The queued text names it. zanagsu: Claude Code also queues
                // with no text (a notification, a reminder it takes back by
                // its own text): one that names none waiting takes such an
                // entry, never the person's prompt that still waits (the
                // label dropped it; its `user` record fixes the count).
                let Some(ix) = self
                    .queued
                    .iter()
                    .position(|text| *text == content)
                    .or_else(|| self.queued.iter().position(String::is_empty))
                else {
                    return Ok(());
                };
                self.queued.remove(ix);
            }
            _ => return Ok(()),
        }
        self.publish_queue(out)
    }

    /// Say what waits behind the turn (`queue_update`), which is the line the
    /// app draws as `N queued`.
    fn publish_queue(&mut self, out: &mut impl Write) -> Result<()> {
        let steering = self.queued.clone();
        self.emit(
            &[json!({"type": "queue_update", "steering": steering, "followUp": []})],
            out,
        )
    }

    /// A queued prompt reached the turn as the person's own record: it is no
    /// longer waiting, so the label drops it.
    fn delivered(&mut self, text: &str, out: &mut impl Write) -> Result<()> {
        let Some(ix) = self.queued.iter().position(|queued| queued == text) else {
            return Ok(());
        };
        self.queued.remove(ix);
        self.publish_queue(out)
    }

    /// The turn is over: nothing waits behind it any more.
    fn clear_queue(&mut self, out: &mut impl Write) -> Result<()> {
        if self.queued.is_empty() {
            return Ok(());
        }
        self.queued.clear();
        self.publish_queue(out)
    }

    /// Feed one record of the session's transcript to the Desktop channel and
    /// remember the tool calls it opens, so a later result or notification
    /// finds what started it.
    fn observe(&mut self, record: &Value) -> bool {
        // A subagent's own records are never the session's: they come from its
        // file below, already attributed to it.
        if record["isSidechain"] == true {
            return false;
        }
        if record["type"] == "assistant" {
            for part in record["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if part["type"] != "tool_use" {
                    continue;
                }
                if let Some(call) = part["id"].as_str() {
                    let name = part["name"].as_str().unwrap_or_default().to_string();
                    let input = kept_input(&name, &part["input"]);
                    self.calls.insert(call.to_string(), (name, input));
                }
            }
        }
        // What the transcript says in its own words goes first, so a job the
        // record starts is known when the record itself is read.
        let mut changed = false;
        for made in self.desktop_records(record) {
            changed |= self.desktop.observe(&made);
        }
        changed |= self.desktop.observe(record);
        changed
    }

    /// The Desktop records a transcript record stands for. `desktop.rs` reads
    /// Claude Code's `stream-json` shapes (what `bridge.rs` feeds it) and a
    /// followed transcript says the same things its own way: the tool result
    /// that sent a command to the background names its job, and a
    /// `task-notification` announces the end of a job or a subagent.
    fn desktop_records(&self, record: &Value) -> Vec<Value> {
        // A notification that arrived mid-turn is not a `user` record: Claude
        // Code absorbs it into the turn and files it as a `queued_command`
        // attachment.
        let absorbed = record["type"] == "attachment"
            && record["attachment"]["type"] == "queued_command"
            && record["attachment"]["commandMode"] == "task-notification";
        // zanagsu: and before either, the queue entry Claude Code files it as
        // the moment the job ends (see `queue_operation`).
        let queued = record["type"] == "queue-operation"
            && record["operation"] == "enqueue"
            && record["content"]
                .as_str()
                .is_some_and(|text| text.trim_start().starts_with("<task-notification>"));
        if record["type"] != "user" && !absorbed && !queued {
            return Vec::new();
        }
        if absorbed || queued || record["origin"]["kind"] == "task-notification" {
            let content = if absorbed {
                &record["attachment"]["prompt"]
            } else if queued {
                &record["content"]
            } else {
                &record["message"]["content"]
            };
            let Some(note) = Notification::parse(content) else {
                return Vec::new();
            };
            // zanagsu: the queue also carries the notifications of a
            // subagent's own jobs, which never reach this transcript as a
            // `user` record: only one for a call of the session's counts.
            if queued && !self.calls.contains_key(&note.tool_use) {
                return Vec::new();
            }
            let mut records = Vec::new();
            let spawn = self
                .calls
                .get(&note.tool_use)
                .map(|(name, _)| name.as_str());
            // A subagent's task is one the metadata files already listed; a
            // command's is a job of its own, opened here for a notification
            // whose tool result this tab never saw.
            if !matches!(spawn, Some("Agent" | "Task")) {
                records.push(json!({
                    "type": "system",
                    "subtype": "task_started",
                    "task_type": "local_bash",
                    "task_id": note.task,
                    "tool_use_id": note.tool_use,
                    "description": quoted(&note.summary).unwrap_or_default(),
                    "output_file": note.output_file,
                }));
            }
            records.push(json!({
                "type": "system",
                "subtype": "task_notification",
                "task_id": note.task,
                "tool_use_id": note.tool_use,
                "status": note.status,
                "output_file": note.output_file,
                "summary": note.summary,
                // zanagsu: its end; without it `close` took "now" and every
                // background subagent of the past looked just finished.
                "timestamp": record["timestamp"],
            }));
            return records;
        }
        record["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "tool_result")
            .filter_map(|block| {
                let call = block["tool_use_id"].as_str()?;
                let (name, input) = self.calls.get(call)?;
                // zanagsu: a TaskStop (KillShell before it) ends the job or
                // subagent it names with its own tool result; Claude Code
                // writes no `task-notification` for it, so the job read
                // `running` until the tab closed.
                if matches!(name.as_str(), "TaskStop" | "KillShell" | "KillBash") {
                    if block["is_error"] == true {
                        return None;
                    }
                    let task = ["toolUseResult", "tool_use_result"]
                        .iter()
                        .find_map(|key| record[key]["task_id"].as_str())
                        .or(input["task_id"].as_str())
                        .or(input["shell_id"].as_str())?;
                    return Some(json!({
                        "type": "system",
                        "subtype": "task_updated",
                        "task_id": task,
                        "patch": {"status": "killed"},
                        "timestamp": record["timestamp"],
                    }));
                }
                if name != "Bash" || input["run_in_background"] != true {
                    return None;
                }
                let (task, file) = background_job(&text_of(&block["content"]))?;
                Some(json!({
                    "type": "system",
                    "subtype": "task_started",
                    "task_type": "local_bash",
                    "task_id": task,
                    "tool_use_id": call,
                    "description": input["description"]
                        .as_str()
                        .filter(|text| !text.is_empty())
                        .or(input["command"].as_str())
                        .unwrap_or_default(),
                    "output_file": file,
                    // zanagsu: the result's own time, so a job the tab opens late
                    // counts from its start, not from the opening.
                    "timestamp": record["timestamp"],
                }))
            })
            .collect()
    }

    /// Tail the subagent transcripts Claude Code writes beside the session's
    /// (`<session>/subagents/agent-<id>.jsonl`, each with a `.meta.json`
    /// naming the tool call that spawned it), so the app's rail follows the
    /// work the way it follows a tab's own helpers.
    fn tail_subagents(&mut self, out: &mut impl Write) -> Result<()> {
        let Some(dir) = self.subagents.clone() else {
            return Ok(());
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(());
        };
        let mut metas = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            match path.file_name().and_then(|name| name.to_str()) {
                Some(name) if name.ends_with(".meta.json") => metas.push(path),
                Some(name) if name.ends_with(".jsonl") => files.push(path),
                _ => {}
            }
        }
        let mut changed = false;
        let mut grew = false;
        for meta in metas {
            let Some(agent) = agent_id(&meta) else {
                continue;
            };
            if self.known_subagents.contains(&agent) {
                continue;
            }
            let (moved, finished) = self.register_subagent(&agent, &meta);
            changed |= moved;
            if finished {
                self.known_subagents.insert(agent);
            }
        }
        for file in files {
            let records = self
                .subagent_tails
                .entry(file.clone())
                .or_default()
                .read(&file)
                .unwrap_or_default();
            grew |= !records.is_empty();
            for record in &records {
                changed |= self.desktop.observe(&with_agent_id(record));
            }
        }
        self.subagents_moved = grew || changed;
        if changed {
            return self.publish_lists(out);
        }
        Ok(())
    }

    /// One subagent's metadata — the tool call that spawned it, its type, its
    /// model and whether it is done — fed to `desktop.rs` in the shape it
    /// knows: `(did the lists move, does it say it is finished)`.
    fn register_subagent(&mut self, agent: &str, meta: &Path) -> (bool, bool) {
        let Ok(text) = std::fs::read_to_string(meta) else {
            return (false, false);
        };
        let Ok(meta) = serde_json::from_str::<Value>(&text) else {
            return (false, false);
        };
        let mut changed = self.desktop.observe(&json!({
            "type": "system",
            "subtype": "task_started",
            "task_type": "local_agent",
            "task_id": agent,
            "tool_use_id": meta["toolUseId"],
            "description": meta["description"],
            "subagent_type": meta["agentType"],
            "model": meta["pickedEffortModel"],
        }));
        let finished = meta["finished"] == true;
        if finished {
            // zanagsu: its end is when its transcript was last written. The
            // metadata names none, and "now" made every subagent of the
            // session's past look just finished each time a tab opened: the
            // strip showed them all for its linger, with hours-long times.
            let ended = finished_at(&self.subagents, agent);
            changed |= self.desktop.observe(&json!({
                "type": "system",
                "subtype": "task_updated",
                "task_id": agent,
                "patch": {"status": "completed", "end_time": ended},
            }));
        }
        (changed, finished)
    }

    /// One `/gentle:desktop` request: the outer `prompt` answer the app needs
    /// to stop waiting, then the domain record on the widget it reads.
    fn answer_desktop(&mut self, message: &str, id: Value, out: &mut impl Write) -> Result<()> {
        self.respond(out, id, "prompt", json!({"disposition": "handled"}), true)?;
        let payload = message.trim_start_matches(desktop::PROMPT_COMMAND).trim();
        // zanagsu: a `permission_mode_changed` goes after the response it reports.
        let mut after = None;
        let record = match serde_json::from_str::<Value>(payload) {
            Ok(request) => {
                let request_id = request["requestId"].as_str().map(str::to_string);
                let answer = if request["method"] == "capabilities" {
                    Ok(desktop::follow_capabilities())
                } else if request["method"] == "get_permission_mode" {
                    Ok(self.permission_mode_object())
                } else if request["method"] == "set_permission_mode" {
                    let wire = request["params"]["mode"].as_str().unwrap_or_default();
                    self.set_permission_mode(wire).map(|(data, event)| {
                        after = event;
                        data
                    })
                } else {
                    self.desktop.answer(&request)
                };
                // zanagsu: the app drops a `rate_limit` that comes before it
                // has the capabilities, so the plan chip stayed empty until
                // the numbers moved: told again right after them.
                if request["method"] == "capabilities" {
                    self.usage = crate::usage::Watch::default();
                }
                desktop::response(request_id.as_deref(), answer)
            }
            Err(error) => desktop::response(
                None,
                Err(("invalid_request".to_string(), error.to_string())),
            ),
        };
        self.write_widget(out, &record)?;
        if let Some(data) = after {
            let event = self.desktop.event("permission_mode_changed", data);
            self.write_widget(out, &event)?;
        }
        Ok(())
    }

    /// Tell the app its lists moved, so the rail and the jobs chip follow the
    /// work as it happens instead of at the next poll.
    fn publish_lists(&mut self, out: &mut impl Write) -> Result<()> {
        // A message moving a thread is not a list change: the app reads that
        // from `get_subagent_thread`.
        let signature = self.desktop.change_marker();
        if signature == self.published {
            return Ok(());
        }
        self.published = signature;
        let agents = self.desktop.subagents();
        let event = self.desktop.event("agents_update", agents);
        self.write_widget(out, &event)?;
        let jobs = self.desktop.jobs();
        let event = self.desktop.event("jobs_update", jobs);
        self.write_widget(out, &event)
    }

    /// One Desktop record, as the widget the app decodes it from.
    fn write_widget(&mut self, out: &mut impl Write, record: &Value) -> Result<()> {
        self.widget += 1;
        let request = json!({
            "type": "extension_ui_request",
            "id": format!("gsg-desktop-{}", self.widget),
            "method": "setWidget",
            "widgetKey": desktop::WIDGET_KEY,
            "widgetLines": [record.to_string()],
        });
        self.write(out, &request)
    }

    /// zanagsu: a turn opens (the app's `agent_start`); `seen` when the
    /// record that opens it is already read (a prompt typed in the pane).
    fn start_turn(&mut self, seen: bool, out: &mut impl Write) -> Result<()> {
        self.busy = true;
        self.turn_seen = seen;
        self.emit(&[json!({"type": "agent_start"})], out)
    }

    /// The turn is over: the open message closes and the tab goes quiet.
    fn close_turn(&mut self, out: &mut impl Write, aborted: bool) -> Result<()> {
        self.closing = None;
        let mut events = self.stream.close();
        // zanagsu: what the screen shows now is the chat's (its record, or
        // the live text the close kept): the next turn must not draw it live
        // again (a prompt sent right after a fast answer doubled it).
        self.live_acc.clear();
        self.live_acc_head = None;
        self.live_gone = None;
        self.settle();
        if self.busy {
            self.busy = false;
            events.push(
                json!({"type": "agent_end", "messages": [], "willRetry": false, "costUsd": 0.0}),
            );
            let mut settled = json!({"type": "agent_settled", "aborted": aborted});
            if let Some(took) = self.turn_took {
                settled["durationMs"] = json!(took);
            }
            self.end_unread = true;
            events.push(settled);
        }
        self.turn_took = None;
        self.emit(&events, out)?;
        self.clear_queue(out)
    }

    /// The pane's ask as the dialog the app answers, once per ask.
    fn show_ask(&mut self, ask: Ask, out: &mut impl Write) -> Result<()> {
        if self.last_ask.as_ref() == Some(&ask) {
            return Ok(());
        }
        // zanagsu: Claude Code's question dialog, read from the transcript
        // with every question and option (the host's ask may only say
        // "permission" or carry the first question's labels).
        if is_question(&ask)
            && let Some((tool_use, input)) = self.transcript.as_deref().and_then(pending_question)
        {
            let asked = questions::parse(&input);
            let same = |key: Option<&String>| key.is_some_and(|key| *key == tool_use);
            if same(self.question.as_ref().map(|asking| &asking.key))
                || same(self.answered_question.as_ref())
            {
                self.last_ask = Some(ask);
                return Ok(());
            }
            if !asked.is_empty() {
                self.question_wait = None;
                self.ask_seq += 1;
                let mut asking = Asking::new(asked, tool_use, &format!("gsg-ask-{}", self.ask_seq));
                let dialog = asking.start();
                withdraw_ask(&mut self.ask, out)?;
                self.last_ask = Some(ask.clone());
                self.ask = Some((asking.id().to_string(), ask));
                self.question = Some(asking);
                return self.write(out, &dialog);
            }
        }
        // zanagsu: the host names `AskUserQuestion` but the transcript has no
        // pending call yet: wait for it (`ask_waiting_question` asks again
        // after every read). Past `QUESTION_WAIT` (a session that saves no
        // transcript) the host's own ask shows, as before.
        if ask.tool == questions::TOOL {
            let since = match &self.question_wait {
                Some((_, since)) => *since,
                None => Instant::now(),
            };
            if since.elapsed() < QUESTION_WAIT {
                self.question_wait = Some((ask, since));
                return Ok(());
            }
        }
        self.question_wait = None;
        self.ask_seq += 1;
        let id = format!("gsg-ask-{}", self.ask_seq);
        let dialog = match ask.kind.as_str() {
            "question" => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "select",
                "title": ask.text,
                "options": ask.options,
            }),
            "plan" => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "select",
                "title": ask.text,
                "options": PLAN_OPTIONS,
            }),
            "input" => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "input",
                "title": ask.text,
            }),
            // `permission`: the same three answers a Claude Code ask has.
            _ => json!({
                "type": "extension_ui_request",
                "id": id,
                "method": "select",
                "title": title(&ask),
                "options": permissions::OPTIONS,
            }),
        };
        // A different ask replaced the one shown: that dialog is stale.
        withdraw_ask(&mut self.ask, out)?;
        self.last_ask = Some(ask.clone());
        self.ask = Some((id, ask));
        self.write(out, &dialog)
    }

    /// zanagsu: a question that waits for its transcript record, asked again
    /// (whole once the record is read, or the host's ask past the wait).
    fn ask_waiting_question(&mut self, out: &mut impl Write) -> Result<()> {
        match self.question_wait.clone() {
            Some((ask, _)) => self.show_ask(ask, out),
            None => Ok(()),
        }
    }

    /// The app's answer, as the pane's own answer (`accept`, `session`,
    /// `decline` or the number of an option).
    fn answer_ask(&mut self, command: &Value, out: &mut impl Write) -> Result<()> {
        let Some((id, ask)) = self.ask.clone() else {
            return Ok(());
        };
        if command["id"].as_str() != Some(id.as_str()) {
            return Ok(());
        }
        self.ask = None;
        if let Some(mut asking) = self.question.take() {
            let result = match asking.answer(command) {
                Step::Dialog(dialog) => {
                    self.ask = Some((asking.id().to_string(), ask));
                    self.question = Some(asking);
                    return self.write(out, &dialog);
                }
                Step::Done(answers) => {
                    self.answered_question = Some(asking.key.clone());
                    self.type_keys(&questions::keys(&asking.questions, &answers))
                }
                // Esc: Claude Code's own "no" to the questions.
                Step::Cancelled => self.host.answer(self.pane, Some("decline"), None),
            };
            return match result {
                Ok(()) => Ok(()),
                Err(error) => self.write(
                    out,
                    &json!({
                        "type": "extension_ui_request",
                        "id": format!("{id}-error"),
                        "method": "notify",
                        "message": format!("Could not answer the pane: {error:#}"),
                        "notifyType": "error",
                    }),
                ),
            };
        }
        let (choice, text) = decision(&ask, command);
        // A host may not be able to answer: the dialog says nothing happened
        // and the person answers in the terminal instead.
        if let Err(error) = self
            .host
            .answer(self.pane, choice.as_deref(), text.as_deref())
        {
            return self.write(
                out,
                &json!({
                    "type": "extension_ui_request",
                    "id": format!("{id}-error"),
                    "method": "notify",
                    "message": format!("Could not answer the pane: {error:#}"),
                    "notifyType": "error",
                }),
            );
        }
        Ok(())
    }

    /// zanagsu: press `keys` in the pane, one at a time, so Claude Code's
    /// dialog redraws between them.
    fn type_keys(&self, keys: &[Key]) -> Result<()> {
        for (index, key) in keys.iter().enumerate() {
            if index > 0 {
                std::thread::sleep(KEY_GAP);
            }
            match key {
                Key::Press(key) => self.host.keys(self.pane, &[key.as_str()])?,
                Key::Type(text) => self.host.send(self.pane, text, false)?,
            }
        }
        Ok(())
    }

    fn state_object(&self) -> Value {
        json!({
            "model": self.model_object(),
            "thinkingLevel": self.thinking_level(),
            "isStreaming": self.busy,
            "isCompacting": false,
            "steeringMode": "all",
            "followUpMode": "one-at-a-time",
            "sessionId": self.claude_session,
            "sessionName": Value::Null,
            "autoCompactionEnabled": false,
            "messageCount": self.messages.len(),
            "pendingMessageCount": 0,
        })
    }
}

/// zanagsu: Claude Code's record of an Esc: `[Request interrupted by user]`
/// (or `… for tool use`), in the session itself.
fn is_interrupt(record: &Value) -> bool {
    record["type"] == "user"
        && record["isSidechain"] != true
        && record["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(std::iter::once(&record["message"]["content"]))
            .filter_map(|part| part["text"].as_str().or(part.as_str()))
            .any(|text| text.starts_with("[Request interrupted"))
}

/// zanagsu: a `user` record carrying tool results (the tools answering).
fn is_tool_result(record: &Value) -> bool {
    record["message"]["content"]
        .as_array()
        .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_result"))
}

/// zanagsu: the person's own prompt (typed in the pane), not a command's
/// echo, a hook's note or a subagent's.
fn is_typed_prompt(record: &Value) -> bool {
    record["type"] == "user"
        && record["isSidechain"] != true
        && record["isMeta"] != true
        && record["origin"]["kind"]
            .as_str()
            .is_none_or(|kind| kind == "human")
        && record["isCompactSummary"] != true
        && record["isVisibleInTranscriptOnly"] != true
        && !is_tool_result(record)
        && {
            // zanagsu: a prompt with an image is blocks: its text is the prompt.
            let text = text_of(&record["message"]["content"]);
            !text.trim().is_empty()
                && !text.trim_start().starts_with('<')
                && !text.starts_with("[Request interrupted")
        }
}

/// The model a session record says the pane runs, against `current`, as the
/// id the catalog lists: a reply's `message.model`, or `/model`'s answer
/// (`Set model to \`Opus 5.5\``). A reply never carries `[1m]`, so one on the
/// same base model as `current` keeps it.
fn pane_model(record: &Value, current: Option<&str>) -> Option<String> {
    if record["isSidechain"] == true {
        return None;
    }
    let catalog = crate::catalog::catalog();
    match record["type"].as_str()? {
        "assistant" => {
            let model = record["message"]["model"].as_str()?;
            // `<synthetic>` is Claude Code's own error reply, no model's.
            if model.is_empty() || model.starts_with('<') {
                return None;
            }
            let base = |id: &str| id.strip_suffix("[1m]").unwrap_or(id).to_string();
            if let Some(current) = current
                && base(model) == base(current)
            {
                return Some(current.to_string());
            }
            Some(
                catalog
                    .find_id(model)
                    .map_or_else(|| model.to_string(), |entry| entry.id.clone()),
            )
        }
        "user" => {
            let text = record["message"]["content"].as_str()?;
            let named = text.split("Set model to `").nth(1)?.split('`').next()?;
            catalog.by_name(named).map(|entry| entry.id.clone())
        }
        _ => None,
    }
}

/// The model Claude Code starts with, from its user settings (`model`: an id
/// or an alias such as `opus`), as the id the catalog lists: what a pane
/// whose transcript has no reply yet runs.
/// zanagsu: whether the model Claude Code's settings name has `[1m]` — the
/// suffix the transcript never carries (the records name the base id).
fn settings_model_1m() -> bool {
    settings_facts().0
}

/// zanagsu: the `effortLevel` Claude Code's settings keep for `model`: the
/// one under `modelSettings.<model>` (what Claude Code opens that model on),
/// else the top-level one.
fn settings_effort(model: &str) -> Option<String> {
    let (_, effort, per_model) = settings_facts();
    let base = model.trim_end_matches("[1m]");
    per_model
        .into_iter()
        .find(|(id, _)| id.trim_end_matches("[1m]") == base)
        .map(|(_, effort)| effort)
        .or(effort)
}

/// zanagsu: what the settings say of the `[1m]` model and the effort.
fn settings_facts() -> (bool, Option<String>, Vec<(String, String)>) {
    // zanagsu #2: asked on every tick (`sync_tower`, each 250 ms, also with
    // the tab hidden): the file is read and parsed again only when its
    // modification time or size changed. #53: and it is `stat`ed at most
    // every `SETTINGS_LOOK`.
    type Stamp = Option<(PathBuf, std::time::SystemTime, u64)>;
    type Facts = (bool, Option<String>, Vec<(String, String)>);
    static SEEN: std::sync::Mutex<Option<(Stamp, Facts, Instant)>> =
        std::sync::Mutex::new(None);
    let Ok(mut seen) = SEEN.lock() else {
        return (false, None, Vec::new());
    };
    if let Some((_, answer, looked)) = seen.as_ref()
        && looked.elapsed() < SETTINGS_LOOK
    {
        return answer.clone();
    }
    let stamp: Stamp = settings_path().and_then(|path| {
        let meta = std::fs::metadata(&path).ok()?;
        Some((path, meta.modified().ok()?, meta.len()))
    });
    if let Some((was, answer, _)) = seen.as_ref()
        && *was == stamp
        && stamp.is_some()
    {
        let answer = answer.clone();
        *seen = Some((stamp, answer.clone(), Instant::now()));
        return answer;
    }
    let settings = settings_file().unwrap_or_default();
    let answer = (
        settings["model"]
            .as_str()
            .is_some_and(|model| model.ends_with("[1m]")),
        settings["effortLevel"].as_str().map(str::to_string),
        settings["modelSettings"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, set)| Some((id.clone(), set["effortLevel"].as_str()?.to_string())))
            .collect(),
    );
    *seen = Some((stamp, answer.clone(), Instant::now()));
    answer
}

fn settings_path() -> Option<PathBuf> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    Some(dir.join("settings.json"))
}

/// The settings file Claude Code owns (`~/.claude/settings.json` or its
/// `CLAUDE_CONFIG_DIR`), when it is readable JSON.
fn settings_file() -> Option<Value> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn settings_model() -> Option<String> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    let settings: Value = serde_json::from_str(&text).ok()?;
    claude_model(settings["model"].as_str()?)
}

/// A model as Claude Code takes it (an id, or an alias such as `opus`), as
/// the id the catalog lists.
fn claude_model(model: &str) -> Option<String> {
    let catalog = crate::catalog::catalog();
    if let Some(entry) = catalog.find_id(model) {
        return Some(entry.id.clone());
    }
    // An alias (`opus`, `opus[1m]`): the first Claude model of that family.
    let (alias, long) = match model.strip_suffix("[1m]") {
        Some(alias) => (alias, true),
        None => (model, false),
    };
    let family = format!("claude-{}-", alias.to_lowercase());
    catalog
        .entries
        .iter()
        .find(|entry| entry.id.starts_with(&family) && entry.id.ends_with("[1m]") == long)
        .map(|entry| entry.id.clone())
}

/// zanagsu: whether `event` says pane `pane` is gone: its `close`, or a
/// (re)opened event stream (`ready`) whose session no longer lists it.
pub(crate) fn pane_gone(host: &dyn PaneHost, pane: u64, event: &PaneEvent) -> bool {
    match event.ev.as_str() {
        "close" => event.pane == pane,
        "ready" => host
            .list()
            .is_ok_and(|panes| !panes.iter().any(|info| info.id == pane)),
        _ => false,
    }
}

/// zanagsu: after a (re)opened stream, whether the followed pane (`pane`,
/// running `session` / `transcript`, at `place`) is gone from `panes`.
/// Another session where it sat is that pane after a `/clear` while the
/// stream was down: it stays, and its new transcript comes with its next
/// event. #44: unless its own session is listed under another number: a
/// zterm restart renumbered the panes (two Claude Code in split, same tab
/// and folder, can swap numbers), and the place matched the wrong one. The
/// pane is told by its session, not by its folder or its order.
fn left_on_ready(
    panes: &[PaneInfo],
    pane: u64,
    session: Option<&str>,
    transcript: Option<&Path>,
    place: Option<&(u64, u64, String)>,
) -> bool {
    let Some(info) = panes.iter().find(|info| info.id == pane) else {
        return true;
    };
    if !other_session(info, session, transcript) {
        return false;
    }
    let ours = |other: &PaneInfo| {
        let known = (other.session_id.is_some() && session.is_some())
            || (other.transcript.is_some() && transcript.is_some());
        known && !other_session(other, session, transcript)
    };
    if panes.iter().any(|other| other.id != pane && ours(other)) {
        return true;
    }
    place != Some(&(info.space, info.tab, info.cwd.clone()))
}

/// #38b: whether the pane listed runs another Claude Code session than the
/// one followed (`session`, `transcript`). Only what both sides know counts:
/// a pane whose session is not known yet is not taken for another.
fn other_session(info: &PaneInfo, session: Option<&str>, transcript: Option<&Path>) -> bool {
    if let (Some(listed), Some(followed)) = (info.session_id.as_deref(), session) {
        return listed != followed;
    }
    if let (Some(listed), Some(followed)) = (info.transcript.as_deref(), transcript) {
        return Path::new(listed) != followed;
    }
    false
}

/// zanagsu: withdraw the dialog of an ask the app did not answer. Pi has no
/// record for it; the app reads `extension_ui_cancel` as "drop dialog `id`".
pub(crate) fn withdraw_ask(ask: &mut Option<(String, Ask)>, out: &mut impl Write) -> Result<()> {
    if let Some((id, _)) = ask.take() {
        writeln!(out, "{}", json!({"type": "extension_ui_cancel", "id": id}))?;
        out.flush()?;
    }
    Ok(())
}

/// zanagsu: the footer's last lines with text, past the input line and the
/// rules around it (bottom first).
fn footer_lines(screen: &str) -> Vec<&str> {
    let is_rule = |line: &str| line.chars().all(|c| matches!(c, '─' | '━' | '═' | '-'));
    screen
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['›', '>']) && !is_rule(line))
        .take(3)
        .collect()
}

/// zanagsu: the effort the `gsr-bar` footer shows at the end of the model's
/// line (`claude-opus-5-5 · low`), `None` when it shows none. Only the
/// footer, as `footer_mode`: the chat or the draft may quote a level.
fn footer_effort(screen: &str) -> Option<&'static str> {
    footer_lines(screen).into_iter().find_map(|line| {
        EFFORT_LEVELS.iter().copied().find(|level| {
            line.match_indices(&format!("· {level}")).any(|(at, found)| {
                line[at + found.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric())
            })
        })
    })
}

/// zanagsu: the permission mode Claude Code's footer shows, as its own name
/// (`default` when it names none).
fn footer_mode(screen: &str) -> &'static str {
    // zanagsu: only the footer (the last lines with text, past the input line
    // and the rules around it): the chat above, or the prompt being typed,
    // may quote any of these. The user's `gsr-bar` mod draws `│ AUTO` /
    // `│ PLAN` / `│ ACCEPT EDITS` / `│ BYPASS` / `│ DON'T ASK` (nothing in
    // default); plain Claude Code, its `⏵⏵ … on` pill at the line's start
    // (`⏸ plan mode on` for plan).
    let footer = footer_lines(screen);
    let has = |bar: &str, pill: &str| {
        footer.iter().any(|line| {
            line.contains(&format!("│ {bar}"))
                || (line.starts_with(['⏵', '⏸']) && line.to_lowercase().contains(pill))
        })
    };
    if has("PLAN", "plan mode on") {
        "plan"
    } else if has("ACCEPT EDITS", "accept edits on") {
        "acceptEdits"
    } else if has("BYPASS", "bypass permissions on") {
        "bypassPermissions"
    } else if has("DON'T ASK", "don't ask on") {
        "dontAsk"
    } else if has("AUTO", "auto mode on") {
        "auto"
    } else {
        "default"
    }
}

/// zanagsu: at most how many alt+m `set_permission_mode` presses, and how
/// it waits on the footer after each: read every `PERMISSION_GAP`,
/// `PERMISSION_POLLS` times (~1 s).
/// zanagsu: how often `tick` reads the effort off the pane's footer.
const EFFORT_READ_EVERY: Duration = Duration::from_secs(1);
const PERMISSION_TRIES: usize = 8;
const PERMISSION_POLLS: usize = 20;
#[cfg(not(test))]
const PERMISSION_GAP: Duration = Duration::from_millis(50);
#[cfg(test)]
const PERMISSION_GAP: Duration = Duration::from_millis(0);

/// zanagsu: the host refused to type because the pane waits on an ask.
fn is_ask_refusal(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains(r#""code":"ask""#)
}

/// zanagsu: how long a message written over an ask waits for the pane to
/// leave it after Esc: `ASK_RETRIES` tries `ASK_RETRY_GAP` apart.
const ASK_RETRIES: usize = 20;
#[cfg(not(test))]
const ASK_RETRY_GAP: Duration = Duration::from_millis(150);
#[cfg(test)]
const ASK_RETRY_GAP: Duration = Duration::from_millis(0);

/// zanagsu: how long a host ask for `AskUserQuestion` waits for its call in
/// the transcript before the host's own (first question only) ask shows.
const QUESTION_WAIT: Duration = Duration::from_secs(3);

/// zanagsu: the pause between two keys typed into a pane's dialog.
#[cfg(not(test))]
const KEY_GAP: Duration = Duration::from_millis(60);
#[cfg(test)]
const KEY_GAP: Duration = Duration::from_millis(0);

/// zanagsu: whether the host's ask can be Claude Code's question dialog: a
/// `question`, or a permission ask that names no tool or names that one (the
/// notification that follows the dialog says only "permission").
fn is_question(ask: &Ask) -> bool {
    ask.kind == "question" || ask.tool.is_empty() || ask.tool == questions::TOOL
}

/// zanagsu: the last `AskUserQuestion` call in the transcript with no result
/// yet: its `tool_use` id and input. Only the file's end is read.
fn pending_question(path: &Path) -> Option<(String, Value)> {
    const WINDOW: u64 = 512 * 1024;
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(WINDOW)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut pending: Option<(String, Value)> = None;
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record["isSidechain"] == true {
            continue;
        }
        for block in record["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
        {
            match block["type"].as_str() {
                Some("tool_use") if block["name"] == questions::TOOL => {
                    if let Some(id) = block["id"].as_str() {
                        pending = Some((id.to_string(), block["input"].clone()));
                    }
                }
                Some("tool_result")
                    if pending
                        .as_ref()
                        .is_some_and(|(id, _)| block["tool_use_id"] == id.as_str()) =>
                {
                    pending = None;
                }
                _ => {}
            }
        }
    }
    pending
}

/// The plan ask's two answers: zterm answers a plan by number, never by
/// `accept` (that would change Claude Code's permission mode).
const PLAN_OPTIONS: [&str; 2] = ["Approve plan", "Deny"];

/// The one line naming a permission ask.
fn title(ask: &Ask) -> String {
    let head = match ask.tool.is_empty() {
        true => "Claude Code wants permission".to_string(),
        false => format!("{}: {}", ask.tool, ask.input),
    };
    let line = head.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(140) {
        Some((index, _)) => format!("{}…", &line[..index]),
        None => line,
    }
}

/// What to tell the host for the app's answer: the decision and, for an
/// `input` ask, the text (which takes no decision of its own).
fn decision(ask: &Ask, command: &Value) -> (Option<String>, Option<String>) {
    if command["cancelled"] == true {
        return (Some("decline".to_string()), None);
    }
    let value = command["value"].as_str().unwrap_or_default();
    let choice = match ask.kind.as_str() {
        "permission" => {
            let index = permissions::OPTIONS
                .iter()
                .position(|option| *option == value)
                .unwrap_or(permissions::OPTIONS.len() - 1);
            ["accept", "session", "decline"][index].to_string()
        }
        "question" => {
            let index = ask
                .options
                .iter()
                .position(|option| option == value)
                .map(|index| index + 1)
                .unwrap_or(1);
            index.to_string()
        }
        "plan" => match value {
            "Approve plan" => "1".to_string(),
            _ => "decline".to_string(),
        },
        "input" => return (None, Some(value.to_string())),
        _ => "decline".to_string(),
    };
    (Some(choice), None)
}

/// What Claude Code reported about token use, in Pi's shape.
fn usage(usage: &Value) -> Value {
    let cache_read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
    let cache_write = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    let input = usage["input_tokens"].as_u64().unwrap_or(0);
    let output = usage["output_tokens"].as_u64().unwrap_or(0);
    json!({
        "input": input,
        "output": output,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": input + output + cache_read + cache_write,
        "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0, "total": 0.0}
    })
}

/// The one line a record another part of Claude Code wrote is worth: its
/// `<summary>` when it has one (a task notification names the job's end
/// there: `Background command "npm test" completed (exit code 0)`), else its
/// first line of prose. `None` when the text is only markup, so nothing is
/// shown rather than a line of tags.
pub(crate) fn system_line(content: &Value) -> Option<String> {
    let text = text_of(content);
    let summary = text
        .split("<summary>")
        .nth(1)
        .map(|rest| rest.split("</summary>").next().unwrap_or(rest));
    let line = summary
        .into_iter()
        .chain(text.lines())
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('<'))?;
    Some(match line.char_indices().nth(200) {
        Some((index, _)) => format!("{}…", &line[..index]),
        None => line.to_string(),
    })
}

/// The text of a message or tool result, whether it came as a string or as
/// blocks.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        other => other
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// The text of a message turned from a `queued_command` attachment, for
/// matching it against what this bridge typed.
fn queued_text(prompt: &Value) -> String {
    match &prompt["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The command a job's summary quotes (`Background command "npm test"
/// completed (exit code 0)`), as the job's label.
fn quoted(summary: &str) -> Option<String> {
    summary
        .split('"')
        .nth(1)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// zanagsu #75: the part of a tool call's arguments its result is read
/// against later (`desktop_records`): a stop's task, a backgrounded command's
/// description; nothing for the rest. `calls` lives as long as the
/// transcript, and it kept every call's whole `input` (a `Write`'s file, an
/// `Edit`'s text).
fn kept_input(name: &str, input: &Value) -> Value {
    let keys: &[&str] = match name {
        "TaskStop" | "KillShell" | "KillBash" => &["task_id", "shell_id"],
        "Bash" if input["run_in_background"] == true => {
            &["run_in_background", "description", "command"]
        }
        _ => return Value::Null,
    };
    Value::Object(
        keys.iter()
            .filter_map(|key| Some((key.to_string(), input.get(*key)?.clone())))
            .collect(),
    )
}

/// The job a backgrounded `Bash` result started: Claude Code answers it with
/// `Command running in background with ID: <task id>. Output is being written
/// to: <file>. You will be notified when it completes.`
fn background_job(text: &str) -> Option<(String, Option<String>)> {
    let rest = text
        .split("Command running in background with ID:")
        .nth(1)?;
    let id = rest.split('.').next()?.trim();
    if id.is_empty() {
        return None;
    }
    let file = rest
        .split("Output is being written to: ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .map(|path| path.trim_end_matches('.').to_string())
        .filter(|path| !path.is_empty());
    Some((id.to_string(), file))
}

/// What a `task-notification` record says, from the XML Claude Code writes
/// into the message: `<task-id>`, `<tool-use-id>`, `<output-file>`,
/// `<status>` and `<summary>`.
struct Notification {
    task: String,
    tool_use: String,
    status: String,
    output_file: Option<String>,
    summary: String,
}

impl Notification {
    fn parse(content: &Value) -> Option<Self> {
        let text = text_of(content);
        let tag = |name: &str| -> Option<String> {
            let open = format!("<{name}>");
            let close = format!("</{name}>");
            let value = text.split(&open).nth(1)?.split(&close).next()?.trim();
            (!value.is_empty()).then(|| value.to_string())
        };
        Some(Self {
            task: tag("task-id")?,
            tool_use: tag("tool-use-id").unwrap_or_default(),
            status: tag("status").unwrap_or_default(),
            output_file: tag("output-file"),
            summary: tag("summary").unwrap_or_default(),
        })
    }
}

/// `agent-<id>.meta.json` names `<id>`, the task Claude Code files that
/// subagent under.
fn agent_id(path: &Path) -> Option<String> {
    path.file_name()?
        .to_str()?
        .strip_prefix("agent-")?
        .strip_suffix(".meta.json")
        .map(str::to_string)
}

/// zanagsu: a finished subagent's end in Unix ms: when `agent-<id>.jsonl`
/// (else its `.meta.json`) was last written. `None` when neither can be read.
fn finished_at(dir: &Option<PathBuf>, agent: &str) -> Option<u64> {
    let dir = dir.as_ref()?;
    [
        format!("agent-{agent}.jsonl"),
        format!("agent-{agent}.meta.json"),
    ]
    .iter()
    .find_map(|name| {
        std::fs::metadata(dir.join(name))
            .and_then(|m| m.modified())
            .ok()
    })
    .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
    .map(|since| since.as_millis() as u64)
}

/// A subagent transcript's records name their agent in camel case
/// (`agentId`); `desktop.rs` reads the session's `agent_id`, so the record
/// gains it before it is observed.
fn with_agent_id(record: &Value) -> Value {
    let mut record = record.clone();
    let agent = record["agentId"].as_str().map(str::to_string);
    if let (Some(agent), Some(object)) = (agent, record.as_object_mut()) {
        object.insert("agent_id".to_string(), json!(agent));
    }
    record
}

/// Where the reading of one transcript file stands: the offset reached, and
/// the bytes of a line not written whole yet.
#[derive(Default)]
pub(crate) struct Tail {
    offset: u64,
    pending: Vec<u8>,
}

impl Tail {
    /// The whole records the file grew by since the last read.
    pub(crate) fn read(&mut self, path: &Path) -> Result<Vec<Value>> {
        // zanagsu #53: the size first; the file is opened only when it grew
        // (or shrank): a quiet transcript costs one `stat` a look.
        let len = std::fs::metadata(path)?.len();
        if len == self.offset {
            return Ok(Vec::new());
        }
        let mut file = std::fs::File::open(path)?;
        if len < self.offset {
            // Rewritten or truncated: start over, it is another conversation.
            self.offset = 0;
            self.pending.clear();
        }
        if len == self.offset {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        self.pending.extend_from_slice(&bytes);
        let complete = match self.pending.iter().rposition(|byte| *byte == b'\n') {
            Some(end) => self.pending.drain(..=end).collect::<Vec<u8>>(),
            None => return Ok(Vec::new()),
        };
        let text = String::from_utf8_lossy(&complete);
        Ok(text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .collect())
    }

    /// zanagsu: the file is shorter than what was read of it (rewritten).
    pub(crate) fn shrunk(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|meta| meta.len() < self.offset)
    }

    /// What is in the file now is history: reading starts at its end.
    pub(crate) fn skip(&mut self, path: &Path) {
        self.offset = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        self.pending.clear();
    }
}

/// One message under construction, from the whole records a transcript
/// carries (no deltas): each block is announced, streamed whole and closed
/// in its own update, so the chat draws the turn as it is written.
#[derive(Default)]
struct Stream {
    id: Option<String>,
    blocks: Vec<Value>,
    open: bool,
    usage: Value,
    index: usize,
    /// Tool name and arguments by `tool_use` id, for the result that closes it.
    tools: HashMap<String, (String, Value)>,
    /// A slash command whose output has not arrived yet.
    command: Option<String>,
    /// zanagsu: the content index of the live block (the pane's screen, not
    /// written to the transcript yet) and its text.
    live: Option<(usize, String)>,
    /// The open message was started by a live block, not by a record.
    live_opened: bool,
    /// zanagsu: the message that ended last, so the rest of its tool calls
    /// (parallel ones, written one record each) don't open another.
    ended: Option<String>,
    /// zanagsu: the live text a close kept as its message's text (the turn
    /// ended before the record): the record that lands later with it is that
    /// message, already in the chat, and opens no other.
    kept: Option<String>,
    /// zanagsu: the text of this turn's answers the records wrote (since the
    /// last prompt): the pane drawing one of them late is no live text.
    /// zanagsu #3: kept already [`bare`]: the live read compared it on every
    /// tick, bare-ing the whole turn's text each time.
    recorded: String,
    /// zanagsu: the [`words`] of those texts, for [`same_words`].
    recorded_words: HashSet<String>,
}

impl Stream {
    fn feed(&mut self, record: &Value) -> Vec<Value> {
        if record["isSidechain"] == true {
            return Vec::new();
        }
        let mut events = Vec::new();
        // zanagsu: only a record that changes what the screen shows (a prompt,
        // a tool result) takes the live block away; the bookkeeping written
        // mid-turn (`queue-operation`, `attachment`, `system`, hooks, meta) is
        // not this message's end, and closing on it made the answer blink.
        if record["type"] == "user" && record["isMeta"] != true {
            events.extend(self.unlive());
            // zanagsu: a tool's result is not the next answer: the record of
            // a kept text may still come after it. A prompt is, and a kept
            // text with no record (an Esc cut it) must not stand for it.
            if !is_tool_result(record) {
                self.kept = None;
                self.recorded.clear();
                self.recorded_words.clear();
            }
        }
        // A slash command is two records, the call and what it printed: the
        // call waits for the next record so both go out as one `notice` row.
        // Any other record means it printed nothing, and it goes out alone.
        let notice = |message: Value| json!({"type": "message_end", "message": message});
        let command = match record["type"] == "user" && record["isMeta"] != true {
            true => resume::command(record),
            false => None,
        };
        match command {
            Some(Command::Output(output)) => {
                let call = self.command.take();
                events.extend(self.close());
                events.push(notice(resume::output_notice(call.as_deref(), &output)));
                return events;
            }
            Some(Command::Nothing) => return events,
            _ => {}
        }
        if let Some(call) = self.command.take() {
            events.push(notice(resume::command_notice(&call)));
        }
        if let Some(Command::Call(line)) = command {
            events.extend(self.close());
            self.command = Some(line);
            return events;
        }
        if record["isMeta"] == true {
            return events;
        }
        events.extend(match record["type"].as_str() {
            Some("user") => self.user(record),
            Some("assistant") => self.assistant(record),
            _ => Vec::new(),
        });
        events
    }

    /// A prompt is the person's message; a record carrying tool results is
    /// the tools answering, not the person typing.
    fn user(&mut self, record: &Value) -> Vec<Value> {
        // Another part of Claude Code wrote this record (`origin.kind` is
        // `task-notification`, `peer`, …): it is not the person typing, so it
        // is never a user bubble. Its summary line goes out as a `notice`
        // message, which the app draws as its small system row (a line of text
        // with an icon — not a card to fold, and never a message).
        if resume::not_the_person(record) {
            return match system_line(&record["message"]["content"]) {
                Some(line) => vec![json!({
                    "type": "message_end",
                    "message": {"role": "notice", "content": line},
                })],
                None => Vec::new(),
            };
        }
        // zanagsu: a compaction's summary is Claude Code's, written as a user
        // record only its transcript view shows: one small row, never the
        // person's bubble with the whole summary in it.
        if record["isCompactSummary"] == true || record["isVisibleInTranscriptOnly"] == true {
            return [
                self.close(),
                vec![json!({
                    "type": "message_end",
                    "message": {"role": "notice", "content": "Conversation compacted"},
                })],
            ]
            .concat();
        }
        let content = &record["message"]["content"];
        if content
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_result"))
        {
            return content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "tool_result")
                .map(|block| self.tool_end(block))
                .collect();
        }
        // The history's own reader builds the message, so a prompt looks the
        // same live as it does when the tab opens.
        let mut messages = Vec::new();
        resume::user_message(record, &mut messages);
        let mut events = self.close();
        for message in messages {
            events.push(json!({"type": "message_start", "message": message}));
            events.push(json!({"type": "message_end", "message": message}));
        }
        events
    }

    fn assistant(&mut self, record: &Value) -> Vec<Value> {
        let message = &record["message"];
        let id = message["id"].as_str().unwrap_or_default();
        if id.is_empty() {
            return Vec::new();
        }
        // zanagsu: the late record of an answer a close already showed with
        // its live text (`kept`): it takes that message's place in the chat
        // (`replacesKept`), whole and with its markdown. Opening another one
        // doubled the answer whenever the screen's text was not the very same
        // (a part of it, a wrapped line drawn twice, a text + tool_use record).
        let mut replaces = false;
        if let Some(kept) = self.kept.take() {
            let parts = message["content"].as_array().cloned().unwrap_or_default();
            let text = parts
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if text.trim().is_empty() {
                // Its thinking, written before the text: the text may come
                // (the message is shown already; the thinking waits for the
                // history).
                if parts.iter().all(|part| part["type"] == "thinking") {
                    self.kept = Some(kept);
                    return Vec::new();
                }
            } else {
                replaces = kept_answer(&kept, &text);
            }
        }
        let mut events = Vec::new();
        // zanagsu: a live block is replaced by this record's first block,
        // landing at its index; a message the live block opened is this one.
        // zanagsu: a record with no text nor tool call (its thinking, written
        // first) is not the live text's: the live block stays, after it.
        let carries = carries_item(record);
        let live = match carries {
            true => self.live.take(),
            false => None,
        };
        if !replaces && self.open && self.id.is_none() && self.live_opened {
            self.id = Some(id.to_string());
            self.usage = usage(&message["usage"]);
            self.live_opened = false;
        }
        let parts = message["content"].as_array().cloned().unwrap_or_default();
        // zanagsu: a message ends at its first tool call (below); the calls
        // after it under the same id are only tools starting, not a message.
        let more_calls = self.ended.as_deref() == Some(id)
            && parts.iter().all(|part| part["type"] == "tool_use");
        // One API message arrives as one record per block, all under the same
        // id: the first opens the message, the rest add to it.
        if (self.id.as_deref() != Some(id) && !more_calls) || replaces {
            events.extend(self.close());
            self.id = Some(id.to_string());
            self.open = true;
            self.blocks.clear();
            self.index = 0;
            self.usage = usage(&message["usage"]);
            let mut start =
                json!({"role": "assistant", "id": id, "content": [], "usage": self.usage});
            if replaces {
                start["replacesKept"] = json!(true);
            }
            events.push(json!({"type": "message_start", "message": start}));
        }
        for part in parts {
            match part["type"].as_str() {
                Some("text") => {
                    let text = part["text"].as_str().unwrap_or_default().to_string();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let index = self.next_index();
                    events.push(self.update(index, "text_start", json!({})));
                    events.push(self.update(index, "text_delta", json!({"delta": text})));
                    events.push(self.update(index, "text_end", json!({"content": text})));
                    self.recorded.push_str(&bare(&text));
                    self.recorded_words.extend(words(&text));
                    self.blocks.push(json!({"type": "text", "text": text}));
                }
                Some("thinking") => {
                    let text = part["thinking"].as_str().unwrap_or_default().to_string();
                    let index = self.next_index();
                    events.push(self.update(index, "thinking_start", json!({})));
                    events.push(self.update(index, "thinking_delta", json!({"delta": text})));
                    events.push(self.update(index, "thinking_end", json!({"content": text})));
                    self.blocks
                        .push(json!({"type": "thinking", "thinking": text}));
                }
                Some("tool_use") => {
                    let call = part["id"].as_str().unwrap_or_default().to_string();
                    if self.tools.contains_key(&call)
                        || self.blocks.iter().any(|block| {
                            block["type"] == "toolCall" && block["id"] == call.as_str()
                        })
                    {
                        continue;
                    }
                    let name = part["name"].as_str().unwrap_or_default().to_string();
                    let arguments = part["input"].clone();
                    if !self.open {
                        events.push(json!({
                            "type": "tool_execution_start",
                            "toolCallId": call.clone(),
                            "toolName": name.clone(),
                            "args": arguments.clone(),
                        }));
                        self.tools.insert(call, (name, arguments));
                        continue;
                    }
                    let index = self.next_index();
                    events.push(self.update(
                        index,
                        "toolcall_start",
                        json!({"id": call.clone(), "toolName": name.clone()}),
                    ));
                    events.push(self.update(
                        index,
                        "toolcall_delta",
                        json!({"delta": arguments.to_string()}),
                    ));
                    events.push(self.update(
                        index,
                        "toolcall_end",
                        json!({"toolCall": {"id": call.clone(), "name": name.clone(), "arguments": arguments.clone()}}),
                    ));
                    events.push(json!({
                        "type": "tool_execution_start",
                        "toolCallId": call.clone(),
                        "toolName": name.clone(),
                        "args": arguments.clone(),
                    }));
                    self.tools
                        .insert(call.clone(), (name.clone(), arguments.clone()));
                    self.blocks.push(json!({
                        "type": "toolCall", "id": call, "name": name, "arguments": arguments,
                    }));
                }
                _ => {}
            }
        }
        if let Some((index, _)) = live
            && self.index <= index
        {
            events.push(self.update(index, "text_end", json!({"content": ""})));
        }
        // zanagsu: the thinking took the live block's index: the live text
        // moves to the next one (taking it as thinking blanked the answer
        // until its record, or for good when the turn was cut there).
        if let Some((index, text)) = self.live.clone()
            && index < self.index
        {
            let index = self.index;
            events.push(self.update(index, "text_start", json!({})));
            events.push(self.update(index, "text_end", json!({"content": text})));
            self.live = Some((index, text));
        }
        // zanagsu: a record is whole, so its text is final, but the app shows
        // a message's text only once it ends. The record after it (the next
        // tool call) may not come for a while — Claude Code writes it after
        // the permission prompt — so the message ends here, and what follows
        // under the same id opens one of its own, as the history reader does.
        //
        // zanagsu: a tool call ends it too. Pi's message ends before its tools
        // run; one left open while they did kept its item streaming, so the
        // chat drew its "Working…" above the tool card and a second one at
        // the end once the tool was done (two at once on every tool turn).
        if self
            .blocks
            .iter()
            .any(|block| matches!(block["type"].as_str(), Some("text" | "toolCall")))
        {
            events.extend(self.close());
        }
        events
    }

    /// zanagsu: show `text` as the live block, opening a message for it when
    /// none is open; the block keeps the index the next record will take.
    fn live(&mut self, text: &str) -> Vec<Value> {
        if self.live.as_ref().is_some_and(|(_, shown)| shown == text) {
            return Vec::new();
        }
        let mut events = Vec::new();
        // A message the records opened (its tool calls drawn above their
        // cards) ends here: the live block is a message below them.
        if self.open && self.live.is_none() && !self.live_opened {
            events.extend(self.close());
        }
        if !self.open {
            self.open = true;
            self.live_opened = true;
            self.id = None;
            self.blocks.clear();
            self.index = 0;
            events.push(json!({
                "type": "message_start",
                "message": {"role": "assistant", "content": [], "usage": self.usage, "live": true},
            }));
        }
        let index = match &self.live {
            Some((index, _)) => *index,
            None => {
                events.push(self.update(self.index, "text_start", json!({})));
                self.index
            }
        };
        // zanagsu: the same text grown at its end (the usual case while the
        // pane writes) goes as its new part; only a change above it (a line
        // re-wrapped, the head scrolled) sends the whole text again.
        match self
            .live
            .as_ref()
            .and_then(|(_, shown)| text.strip_prefix(shown.as_str()))
        {
            Some(tail) => events.push(self.update(index, "text_delta", json!({"delta": tail}))),
            None => events.push(self.update(index, "text_end", json!({"content": text}))),
        }
        self.live = Some((index, text.to_string()));
        events
    }

    /// zanagsu: take the live block away (the screen moved on, or a record
    /// that is not this message's arrived).
    fn unlive(&mut self) -> Vec<Value> {
        let Some((index, text)) = self.live.take() else {
            return Vec::new();
        };
        // zanagsu: a message only the live block opened ends with its text
        // (kept, like a turn that ends before the record), never empty: an
        // empty end took the text away until its record came (seconds later,
        // with the tool call it precedes), or for good when the turn was cut.
        if !text.trim().is_empty() {
            self.live = Some((index, text));
            return self.close();
        }
        self.drop_live(index)
    }

    /// zanagsu: the live block goes for good: the item it showed is in the
    /// chat already (its record replaced it).
    fn drop_live(&mut self, index: usize) -> Vec<Value> {
        if self.live_opened && self.id.is_none() && self.blocks.is_empty() {
            return self.close();
        }
        vec![self.update(index, "text_end", json!({"content": ""}))]
    }

    fn next_index(&mut self) -> usize {
        self.index += 1;
        self.index - 1
    }

    fn update(&self, index: usize, kind: &str, fields: Value) -> Value {
        let mut event = fields;
        if let Some(object) = event.as_object_mut() {
            object.insert("type".to_string(), json!(kind));
            object.insert("contentIndex".to_string(), json!(index));
        }
        json!({"type": "message_update", "usage": self.usage, "assistantMessageEvent": event})
    }

    /// The tool result that closes the call Pi was told started.
    fn tool_end(&mut self, block: &Value) -> Value {
        let id = block["tool_use_id"].as_str().unwrap_or_default();
        let (name, args) = self.tools.remove(id).unwrap_or_default();
        json!({
            "type": "tool_execution_end",
            "toolCallId": id,
            "toolName": name,
            "isError": block["is_error"].as_bool().unwrap_or(false),
            "result": {"content": result_content(&block["content"]), "details": args},
        })
    }

    /// The message ends, with the blocks the records built.
    fn close(&mut self) -> Vec<Value> {
        if !self.open {
            return Vec::new();
        }
        self.open = false;
        // zanagsu: the message ends here; a following record under the same id
        // only starts its tools, and the follow-live block is gone with it.
        self.ended = self.id.take();
        let live_opened = std::mem::take(&mut self.live_opened);
        let mut content = std::mem::take(&mut self.blocks);
        // zanagsu: a live block still shown (the turn ended before its record,
        // which can land 6-11 s late) stays as the message's text: ending it
        // empty took the answer away until the record came, or for good.
        let mut kept = false;
        if let Some((_, text)) = self.live.take()
            && !text.trim().is_empty()
        {
            content.push(json!({"type": "text", "text": text}));
            self.kept = Some(text);
            kept = true;
        }
        if content.is_empty() && !live_opened {
            return Vec::new();
        }
        let mut message = json!({
            "role": "assistant",
            "content": content,
            "usage": self.usage,
            "stopReason": "stop",
        });
        // The app remembers it: the record that lands later replaces it.
        if kept {
            message["kept"] = json!(true);
        }
        // zanagsu: the end names its message, so the app never applies it to
        // another one.
        if let Some(id) = &self.ended {
            message["id"] = json!(id);
        }
        vec![json!({"type": "message_end", "message": message})]
    }
}

/// zanagsu: fold the pane's visible lines into what was shown: the window
/// continues `acc` from some line on (its last line may have grown or
/// re-wrapped), so what scrolled off the top stays; with no overlap the
/// window replaces it.
fn merge_live(acc: &mut Vec<String>, window: &[String]) {
    if acc.len() >= 2 {
        let last = acc.len() - 1;
        for i in 0..last {
            let fits = window.len() > last - i && (i..last).all(|j| acc[j] == window[j - i]);
            if fits {
                acc.truncate(i);
                acc.extend(window.iter().cloned());
                return;
            }
        }
    }
    *acc = window.to_vec();
}

/// zanagsu: the pane's width in columns less the two of indent the live text
/// loses: the longest row on its screen (the rule under the answer fills it).
fn screen_width(screen: &str) -> usize {
    screen
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0)
        .saturating_sub(2)
}

/// zanagsu: the reply-style mod (zanagsu-claude) draws an answer's prose in a
/// reading column at most this wide (its `anchoMax`, 100 by default), not the
/// pane's: measured against the pane, every row it wrapped read as the
/// answer's own break and the live block came out ragged, cut mid-sentence.
const READING_COLUMN: usize = 100;

/// zanagsu: a row the reply-style mod drew, back as the markdown it came
/// from, so the live block renders like the finished answer: a numbered
/// section (` 1  Name ───`) as `### Name`, a title (`── Síntesis · x ───`)
/// as bold, a `▸ ` bullet as `- `. Any other row as it is.
fn unstyle_live(line: &str) -> String {
    let t = line.trim();
    let bare = t.trim_end_matches('─');
    if t.len() - bare.len() >= 3 * '─'.len_utf8() && bare.ends_with(' ') {
        let bare = bare.trim_end();
        if let Some(title) = bare.strip_prefix("── ") {
            return format!("**{}**", title.trim());
        }
        let name = bare.trim_start_matches(|c: char| c.is_ascii_digit());
        if name.len() < bare.len()
            && let Some(name) = name.strip_prefix("  ")
        {
            return format!("### {}", name.trim());
        }
    }
    let lead = line.len() - line.trim_start().len();
    match line[lead..].strip_prefix("▸ ") {
        Some(rest) => format!("{}- {rest}", &line[..lead]),
        None => line.to_string(),
    }
}

/// zanagsu: the live lines as markdown that keeps the answer's own breaks
/// (markdown folds a single newline into a space): a line the terminal wrapped
/// by width (the one above filled the row and this one is not a list item)
/// joins the one above; code fences, blank lines and list items keep a plain
/// newline; any other line break becomes a hard break.
fn join_live(lines: &[String], width: usize) -> String {
    let width = width.min(READING_COLUMN);
    let lines: Vec<String> = lines.iter().map(|line| unstyle_live(line)).collect();
    let indent = |line: &str| line.len() - line.trim_start().len();
    let item = |line: &str| {
        let t = line.trim_start();
        let digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
        t.starts_with("- ")
            || t.starts_with("* ")
            || t.starts_with("+ ")
            || t.starts_with("> ")
            || t.starts_with('#')
            || t.starts_with('|')
            || (digits.len() < t.len() && (digits.starts_with(". ") || digits.starts_with(") ")))
    };
    let mut out = String::new();
    let mut fenced = false;
    for (at, line) in lines.iter().enumerate() {
        let fence = line.trim_start().starts_with("```");
        if at > 0 {
            let above = &lines[at - 1];
            let first_word = line
                .split_whitespace()
                .next()
                .map_or(0, |w| w.chars().count());
            // zanagsu: a row Claude Code cut at the width ends in `…` (a long
            // diff row under a tool, a table row): it fills the row like a
            // wrapped one, but the next row is its own line. Joining them
            // glued a `.md` diff's table rows into one paragraph.
            let wrapped = !fenced
                && !fence
                && !line.trim().is_empty()
                && !above.trim().is_empty()
                && !above.trim_end().ends_with('…')
                && !item(line)
                && indent(line) >= indent(above)
                && above.chars().count() + 1 + first_word > width;
            if wrapped {
                out.push(' ');
            } else if fenced
                || fence
                || line.trim().is_empty()
                || above.trim().is_empty()
                || item(line)
            {
                out.push('\n');
            } else {
                out.push_str("  \n");
            }
        }
        if fence {
            fenced = !fenced;
        }
        let wrapped_in = at > 0 && out.ends_with(' ') && !out.ends_with("  \n");
        out.push_str(if wrapped_in { line.trim_start() } else { line });
    }
    out
}

/// zanagsu: the spinner of the layout that draws it as `❀ Working… 4s`.
fn elapsed_status(line: &str) -> bool {
    line.split_once("… ").is_some_and(|(_, rest)| {
        rest.strip_suffix('s')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    })
}

/// zanagsu: an assistant record of the session with a text or tool-call block.
fn carries_item(record: &Value) -> bool {
    record["type"] == "assistant"
        && record["isSidechain"] != true
        && record["message"]["content"]
            .as_array()
            .is_some_and(|blocks| {
                blocks
                    .iter()
                    .any(|block| matches!(block["type"].as_str(), Some("text" | "tool_use")))
            })
}

/// zanagsu: `GSG_FOLLOW_TRACE=<file>` logs each event the bridge emits with
/// a wall-clock stamp (ms since epoch), for e2e-live.sh to compare with the
/// moment the pane showed the text.
/// The file is opened once, on the first event (it was opened and closed on
/// every one).
/// zanagsu #6: the heap a big conversation's opening freed goes back to the
/// system. glibc keeps it otherwise: the bridge stayed at ~11x the jsonl
/// (90 MB after a 5000-record one) even back on a small conversation.
fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc's own call, no arguments to get wrong.
        unsafe {
            malloc_trim(0);
        }
    }
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn trace_event(record: &Value) {
    trace_event_at(record, now_ms());
}

fn trace_event_at(record: &Value, ms: u128) {
    use std::io::Write as _;
    static TRACE: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> =
        std::sync::OnceLock::new();
    let Some(file) = TRACE.get_or_init(|| {
        let path = std::env::var_os("GSG_FOLLOW_TRACE")?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
            .map(std::sync::Mutex::new)
    }) else {
        return;
    };
    let Ok(mut file) = file.lock() else {
        return;
    };
    let ended: String = record["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    // A `text_delta` carries only its new part (`delta`), the others the
    // whole text (`content`).
    let update = &record["assistantMessageEvent"];
    let text = update["content"]
        .as_str()
        .or_else(|| update["delta"].as_str())
        .unwrap_or(ended.as_str());
    let _ = writeln!(
        file,
        "{ms} {}{} chars={} {}",
        record["type"].as_str().unwrap_or("?"),
        // A block update names its kind (`message_update text_end`), so the
        // e2e tells the live text going blank from a block starting.
        record["assistantMessageEvent"]["type"]
            .as_str()
            .map_or(String::new(), |kind| format!(" {kind}")),
        text.chars().count(),
        text.chars()
            .take(40)
            .collect::<String>()
            .replace('\n', "\\n")
    );
}

/// zanagsu: the last item Claude Code draws above its spinner, as its head
/// line and the text to show live: an answer (`● …`) or a tool line (`▎ …`).
/// `None` when the screen shows neither (thinking, a dialog, the welcome).
/// zanagsu: a text as the screen and a record both hold it: letters and
/// digits only (the screen draws no markdown, wraps lines and puts bullets).
fn bare(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// zanagsu: a kept live text and the first record that lands after it are the
/// same answer: one holds the other, or they start alike (the screen draws no
/// markdown, may wrap a line twice or show only part of a long answer).
fn kept_answer(kept: &str, record: &str) -> bool {
    let (kept_text, record_text) = (kept, record);
    let (kept, record) = (bare(kept), bare(record));
    if kept.is_empty() || record.is_empty() {
        return false;
    }
    if kept.contains(&record) || record.contains(&kept) {
        return true;
    }
    let common = kept
        .chars()
        .zip(record.chars())
        .take_while(|(a, b)| a == b)
        .count();
    common >= kept.chars().count().min(record.chars().count()).min(24)
        || same_words(&kept_text, &words(record_text))
}

/// zanagsu: the pane's live text and a record's text are the same answer:
/// one holds the other once both are [`bare`] (the screen may show only the
/// end of a long one, or the record the end of what scrolled).
fn same_answer(screen: &str, record: &str) -> bool {
    same_bare_answer(screen, &bare(record), &words(record))
}

/// zanagsu #3: [`same_answer`] with the record already [`bare`] (and its
/// [`words`]).
fn same_bare_answer(screen: &str, record: &str, record_words: &HashSet<String>) -> bool {
    let bare_screen = bare(screen);
    !bare_screen.is_empty()
        && !record.is_empty()
        && (record.contains(&bare_screen)
            || bare_screen.contains(record)
            || same_words(screen, record_words))
}

/// zanagsu: a text's words of 3 or more letters and digits, each [`bare`].
fn words(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(bare)
        .filter(|word| word.chars().count() >= 3)
        .collect()
}

/// zanagsu: the screen's text is the record's even out of order: at least 90 %
/// of its words (8 or more) are the record's. A table cell the screen splits
/// over rows (row 1 holds the first piece of each column, row 2 the second)
/// and the section numbers reply-style adds broke both `contains` and the
/// common prefix, and the answer stayed as the screen's copy.
fn same_words(screen: &str, record_words: &HashSet<String>) -> bool {
    let screen: Vec<String> = screen
        .split(|c: char| !c.is_alphanumeric())
        .map(bare)
        .filter(|word| word.chars().count() >= 3)
        .collect();
    if screen.len() < 8 {
        return false;
    }
    let hits = screen.iter().filter(|word| record_words.contains(*word)).count();
    hits * 10 >= screen.len() * 9
}

/// zanagsu: whether `text` (the pane's live item) is one of the texts of the
/// history's last answer, the assistant messages after the last prompt
/// (`steers`, the messages sent mid-turn, are not one).
fn in_last_answer(messages: &[Value], text: &str, steers: &[String]) -> bool {
    messages
        .iter()
        .rev()
        .take_while(|message| {
            message["role"] != "user" || steers.contains(&text_of(&message["content"]))
        })
        .filter(|message| message["role"] == "assistant")
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter(|block| block["type"] == "text")
        .any(|block| same_answer(text, block["text"].as_str().unwrap_or_default()))
}

/// zanagsu: binpatch `scrollbar` (Claude Code 2.1.336) draws a bar in the
/// pane's last column beside the transcript (`│` track, `█` thumb, `━` a
/// prompt's or an answer's mark). Read as text, the answer's live row was
/// `OK-28 <pad> █`, never the record's `OK-28`: the same answer ended twice
/// (e2e-live #28). The bar's rows are the widest ones ending in one of those
/// glyphs after a space; with at least 4 of them that column goes.
fn without_scrollbar(screen: &str) -> std::borrow::Cow<'_, str> {
    const BAR: [char; 3] = ['│', '█', '━'];
    let width = screen
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let on_bar = |line: &str| {
        let mut tail = line.chars().rev();
        line.chars().count() == width
            && tail.next().is_some_and(|glyph| BAR.contains(&glyph))
            && tail.next() == Some(' ')
    };
    if width < 3 || screen.lines().filter(|line| on_bar(line)).count() < 4 {
        return std::borrow::Cow::Borrowed(screen);
    }
    std::borrow::Cow::Owned(
        screen
            .lines()
            .map(|line| {
                if on_bar(line) {
                    let cut = line.char_indices().last().map_or(0, |(at, _)| at);
                    line[..cut].trim_end()
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn live_item(screen: &str) -> Option<(String, String)> {
    let screen = without_scrollbar(screen);
    let lines: Vec<&str> = screen.lines().collect();
    let spinner = |line: &str| {
        let line = line.trim_start();
        let mut chars = line.chars();
        chars
            .next()
            .is_some_and(|glyph| !glyph.is_alphanumeric() && glyph != '●' && glyph != '▎')
            && (line.contains("… (") || elapsed_status(line))
    };
    let rule = |line: &str| line.starts_with('─') || line.starts_with("› ") || line == "›";
    // zanagsu: with no spinner (Claude Code draws `✻ Elucidating…` with no
    // `(…)` for the turn's first seconds) the box is the LAST rule-like row:
    // a `› Message from @agent (ctrl+o to expand)` row higher up is part of
    // the transcript, and taking it as the box made the answer above it, a
    // turn old, the new turn's live text.
    // (The box's own rows, its rule and the `› ` under it, count from the
    // top one: an indented answer read up to the `› ` took the rule as text
    // and gave no item, so a scrolled answer froze.)
    let boxed = || {
        let mut end = lines.iter().rposition(|line| rule(line))?;
        while let Some(above) = (0..end).rev().find(|&at| !lines[at].trim().is_empty())
            && rule(lines[above])
        {
            end = above;
        }
        Some(end)
    };
    let end = lines.iter().position(|line| spinner(line)).or_else(boxed)?;
    // zanagsu: a message sent mid-turn waits under the answer as its own
    // block (`▎ the message`, `▎ ✿ queued`, `⎿  Queued · …`): it is not the
    // item, and reading it as one left the answer without live text (frozen
    // until its record came, then twice).
    let end = queued_top(&lines[..end]).unwrap_or(end);
    // zanagsu: with subagents alive Claude Code lists them over its rule
    // (`  ● main`, `  ○ general-purpose  …  2m 10s · ↓ 109.8k tokens`): no
    // rows of the answer, and their clock, read as its text, changed it every
    // second and kept a turn the pane had ended open for good.
    let end = agents_top(&lines[..end]).unwrap_or(end);
    // (Row 0 is Claude Code's status line and a rule may follow it: neither
    // is the answer's head, whichever layout the pane has.)
    let start = (1..end).rev().find(|&at| {
        let line = lines[at];
        !line.is_empty() && !line.starts_with(' ') && !line.starts_with('─')
    });
    // An answer longer than the screen: its `●` scrolled off the top, and
    // every line left is its indented rest.
    let Some(start) = start else {
        // (The rows above it, if any, are Claude Code's own header; zterm's
        // pane header can take two, the second one indented too: both end in
        // its `»`, and read as text they went out live and broke the merge.)
        let first = lines[..end].iter().position(|line| {
            line.starts_with("  ") && !line.trim().is_empty() && !line.trim_end().ends_with('»')
        })?;
        // zanagsu: a code block of the answer is drawn with a bar, indented
        // under the answer like the rest of its text (`  ▎ L28-11: …`, `  ▎ -
        // item`, `  ▎ $ cmd`, `  ▎     return x`): those rows are its text,
        // whatever follows the bar. A tool card is no answer, but Claude Code
        // 2.1.336 draws it at column 0 (`▎ • Write {}`, `▎ $ echo hola`, `▎
        // read a.txt  ✓ 0.2s`: cc-tools' ToolUse rows sit beside the answer,
        // not inside it), and any row at column 0 already ends the answer
        // here. Reading an indented `▎ - item` or `▎  code` as a card gave no
        // item once a fenced answer's `●` scrolled off, the live block closed
        // (kept) a second later and its record ended it again (e2e-live #28,
        // twice with a code fence).
        if lines[first..end]
            .iter()
            .any(|line| !line.is_empty() && !line.starts_with("  "))
        {
            return None;
        }
        let rest: Vec<String> = lines[first..end]
            .iter()
            .map(|line| {
                line.strip_prefix("  ")
                    .unwrap_or(line)
                    .trim_end()
                    .to_string()
            })
            .collect();
        let text = rest.join("\n").trim_end().to_string();
        return Some((lines[first].trim_end().to_string(), text));
    };
    // zanagsu: a tool card under the answer (`▎ • Write {}` while Claude Code
    // writes its arguments, `▎  read a.txt  ✓ 0.2s` once done) is no item to
    // show live: the `●` above it is, the text before the tool, whose record
    // Claude Code writes only with the tool call, seconds later. Reading the
    // card as the item took that text away (the card replaced it, or no item
    // for a second emptied the message).
    let (start, end) = match is_card(lines[start]) {
        false => (start, end),
        true => {
            let head = (1..start).rev().find(|&at| {
                let line = lines[at];
                !line.is_empty()
                    && !line.starts_with(' ')
                    && !line.starts_with('─')
                    && !is_card(line)
            })?;
            let below = (head + 1..start)
                .find(|&at| is_card(lines[at]))
                .unwrap_or(start);
            (head, below)
        }
    };
    let head = lines[start].trim_end();
    if let Some(first) = head.strip_prefix("● ") {
        let mut text = vec![first.to_string()];
        for line in &lines[start + 1..end] {
            text.push(
                line.strip_prefix("  ")
                    .unwrap_or(line)
                    .trim_end()
                    .to_string(),
            );
        }
        let text = text.join("\n").trim_end().to_string();
        return (!text.is_empty()).then(|| (head.to_string(), text));
    }
    None
}

/// zanagsu: where Claude Code's list of the session's agents starts, if the
/// rows above the rule are that list: `  ● main` and one row per subagent.
fn agents_top(lines: &[&str]) -> Option<usize> {
    let at = lines
        .iter()
        .rposition(|line| line.starts_with("  ") && line.trim() == "● main")?;
    lines[at + 1..]
        .iter()
        .all(|line| {
            line.trim().is_empty()
                || (line.starts_with("  ")
                    && line
                        .trim_start()
                        .chars()
                        .next()
                        .is_some_and(|glyph| !glyph.is_alphanumeric()))
        })
        .then_some(at)
}

/// zanagsu: where the messages waiting behind the turn start on the screen:
/// the `▎ ✿ queued` row of the first one and its message's rows above it.
fn queued_top(lines: &[&str]) -> Option<usize> {
    let queued = |line: &str| {
        line.trim_end()
            .strip_prefix("▎ ")
            .and_then(|rest| rest.split_once(' '))
            .is_some_and(|(glyph, rest)| {
                // zanagsu: the label can carry a count and its time
                // (`✿ queued · 1s`, `✿ 2 queued 6s`, `✿ queued · 1m 4s`), but
                // the label is the whole row: a tool card or a prompt that
                // only mentions "queued" (`▎ ⌘ grep -rn queued src/`) is not it.
                let mut words = rest.split_whitespace().filter(|w| *w != "·").peekable();
                if words
                    .peek()
                    .is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()))
                {
                    words.next();
                }
                // after the word: its time (`6s`, `1m 4s`), the sent time and
                // date (`20:33`, `03/12/2026`) and the pane's scrollbar
                // (`█`, `│`, `━`) at the row's end
                let tail = |w: &str| {
                    let digits = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                    let time = !digits.is_empty()
                        && digits.len() < w.len()
                        && digits.chars().all(|c| c.is_ascii_digit());
                    let clock = w
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == ':' || c == '/')
                        && w.contains([':', '/']);
                    let bar = w.chars().count() == 1
                        && w.chars().all(|c| ('\u{2500}'..='\u{259f}').contains(&c));
                    time || clock || bar
                };
                glyph.chars().count() == 1
                    && !glyph.chars().all(char::is_alphanumeric)
                    && words.next() == Some("queued")
                    && words.all(tail)
            })
    };
    let mut top = lines.iter().position(|line| queued(line))?;
    while top > 0 && lines[top - 1].starts_with("▎ ") && !is_card(lines[top - 1]) {
        top -= 1;
    }
    Some(top)
}

/// zanagsu: a tool card of the pane: the bar and two spaces (`▎  read a.txt
/// ✓ 0.2s`) or the bar, a glyph and a space (`▎ • Write {}`, `▎ <icon> read
/// a.txt`). The person's prompt (`▎ hola`) and the status above the spinner
/// (`▎ ❀ Working… 4s`) are not cards.
fn is_card(line: &str) -> bool {
    let Some(rest) = line.trim_end().strip_prefix("▎ ") else {
        return false;
    };
    if elapsed_status(line)
        || line.contains("… (")
        || line.trim_end().ends_with('…')
        || rest.trim().is_empty()
    {
        return false;
    }
    let mut chars = rest.chars();
    match chars.next() {
        Some(' ') => true,
        Some(glyph) => !glyph.is_alphanumeric() && chars.next() == Some(' '),
        None => false,
    }
}

// zanagsu: the same reading as the direct path (a loaded tool as a line, error
// tags off, JSON as text), so a followed pane's cards match the app's own.
fn result_content(content: &Value) -> Vec<Value> {
    crate::map::result_content(content)
}

/// Read a transcript file the way the tailer does, for a test's fixture.
#[cfg(test)]
fn records_of(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// zanagsu: a reply-style table the screen splits over rows (and numbers)
    /// is still the record's answer: the record replaces the live copy.
    #[test]
    fn follow_split_table_is_the_record_answer() {
        let record = "**Síntesis · cambios**\n\n\
            | Qué | Dónde | Estado |\n|---|---|---|\n\
            | Arreglo del criterio de coincidencia | `crates/claude-direct/src/follow.rs` | `✓ hecho` |\n\
            | Prueba unitaria nueva | módulo tests | `✓ hecho` |";
        let screen = "1. Síntesis · cambios\n\
            ┌──────────────┬─────────────┬────────┐\n\
            │ Qué          │ Dónde       │ Estado │\n\
            ├──────────────┼─────────────┼────────┤\n\
            │ Arreglo del  │ crates/     │ ✓ hecho│\n\
            │ criterio de  │ claude-     │        │\n\
            │ coincidencia │ direct/src/ │        │\n\
            │              │ follow.rs   │        │\n\
            ├──────────────┼─────────────┼────────┤\n\
            │ Prueba       │ módulo      │ ✓ hecho│\n\
            │ unitaria     │ tests       │        │\n\
            │ nueva        │             │        │\n\
            └──────────────┴─────────────┴────────┘";
        assert!(kept_answer(screen, record));
        assert!(same_answer(screen, record));
        assert!(!same_answer(screen, "Otra respuesta distinta, con otra tabla y otras palabras sueltas acá."));
    }
    use anyhow::anyhow;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use pane_host::{EventStream, PaneInfo};

    /// The live text after each update that changes it: a whole text
    /// (`text_end`) or the last one grown by its new part (`text_delta`).
    fn live_texts(events: &[Value]) -> Vec<String> {
        let mut texts: Vec<String> = Vec::new();
        for update in events.iter().map(|event| &event["assistantMessageEvent"]) {
            match update["type"].as_str() {
                Some("text_end") => texts.push(update["content"].as_str().unwrap().to_string()),
                Some("text_delta") => {
                    let grown = texts.last().cloned().unwrap_or_default()
                        + update["delta"].as_str().unwrap();
                    texts.push(grown);
                }
                _ => {}
            }
        }
        texts
    }

    pub(super) fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/follow-transcript.jsonl")
    }

    /// A copy of the fixture in the test's own file, for a test that appends.
    fn copy(name: &str) -> PathBuf {
        // Its own folder per call: three tests copy the same name at once,
        // and one removing its copy failed another's read (a flaky
        // `another_transcript_replaces_the_chat`).
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join(format!("claude-direct-copies-{}-{n}", std::process::id()))
            .join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(fixture(), &path).unwrap();
        path
    }

    /// Real screens of Claude Code (haiku 5.5, `zterm read --visible`), kept
    /// as they came: the live item is what the pane draws as its answer.
    fn screen(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/screens")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn live_text_keeps_what_scrolled_off() {
        let v = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
        let mut acc = Vec::new();
        merge_live(&mut acc, &v("1\n2\n3"));
        merge_live(&mut acc, &v("1\n2\n3 and\n4"));
        assert_eq!(acc, v("1\n2\n3 and\n4"));
        // Scrolled by two lines: the top two are kept.
        merge_live(&mut acc, &v("3 and\n4\n5\n6"));
        assert_eq!(acc, v("1\n2\n3 and\n4\n5\n6"));
        merge_live(&mut acc, &v("4\n5\n6\n7"));
        assert_eq!(acc, v("1\n2\n3 and\n4\n5\n6\n7"));
        // Nothing in common: a new text.
        merge_live(&mut acc, &v("x\ny"));
        assert_eq!(acc, v("x\ny"));
    }

    #[test]
    fn live_lines_keep_breaks_and_join_wraps() {
        let v = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
        // The real screen: each LIVE-n is its own line (hard breaks).
        let scr = screen("layout-b-head.txt");
        let (_, text) = live_item(&scr).unwrap();
        let joined = join_live(&v(&text), screen_width(&scr));
        assert!(
            joined.starts_with("LIVE-1: Arranca el día con café.  \nLIVE-2: "),
            "{joined}"
        );
        // A list and a code block as in the pane; a wrapped line is joined.
        let scr = screen("list-and-code.txt");
        let (_, text) = live_item(&scr).unwrap();
        let joined = join_live(&v(&text), screen_width(&scr));
        assert_eq!(
            joined,
            "Pasos para empezar con el proyecto y dejarlo andando en la máquina local en esta computadora:\n\n- instalar las dependencias\n- correr los tests con cuidado de no olvidar nada\n\n```sh\ncargo build\ncargo test\n```\n\nListo.  \nSegunda línea.",
        );
    }

    #[test]
    fn a_fenced_answer_scrolled_off_stays_the_live_item() {
        // e2e-live #28 with haiku answering in a code fence: Claude Code draws
        // its rows with a bar, the `●` scrolled off and a message waits
        // under it. The answer is still the item (no item for a second closed
        // the live block, and its record ended the answer a second time).
        let scr = [
            " ✿ w1  /tmp/gs-live.FxcFLN/w1                                   rail »",
            "",
            "  ▎ L28-9: Una cafetera hirviendo llena la cocina de vapor y de",
            "  ▎ silencio.",
            "  ▎ L28-10: Los pájaros cantan antes de que salga el sol.",
            "  ▎ L28-11: El viento mueve las cortinas de la ventana abierta",
            "",
            "▎ MSG-28: cuando termines respondé solo OK-28        19:39 · 03/12/2026",
            "▎ ✿ queued",
            "  ⎿  Queued · ctrl+enter to send now",
            "",
            "─ ✿ working… ─────────────────────────────────────── esc to interrupt ─",
            "",
            "› Press up to edit queued messages",
        ]
        .join("\n");
        let (_, text) = live_item(&scr).unwrap();
        assert!(text.starts_with("▎ L28-9: Una cafetera"), "{text}");
        assert!(
            text.ends_with("▎ L28-11: El viento mueve las cortinas de la ventana abierta"),
            "{text}"
        );
        assert!(!text.contains("MSG-28"), "{text}");
        // Fence rows that start with a symbol and a space (a list, a
        // heading, a prompt, a quote, a table) or with code's own indent are
        // still the answer's text, not tool cards.
        for row in [
            "- item",
            "# x",
            "$ cmd",
            "> cita",
            "* x",
            "| a | b |",
            "    return x",
            "• punto",
        ] {
            let fenced = scr.replace("  ▎ silencio.", &format!("  ▎ {row}"));
            let (_, text) =
                live_item(&fenced).unwrap_or_else(|| panic!("no item with `  ▎ {row}`"));
            assert!(text.contains(&format!("▎ {row}")), "{row}: {text}");
            assert!(
                text.ends_with("▎ L28-11: El viento mueve las cortinas de la ventana abierta"),
                "{text}"
            );
        }
        // A tool card (Claude Code draws it at column 0) in those rows is
        // still no answer.
        for card in [
            "▎  read a.txt  ✓ 0.2s",
            "▎ • Write {}",
            "▎ $ echo hola",
            "▎ \u{f15c} read a.txt  ✓ 0.2s",
        ] {
            let card = scr.replace("  ▎ silencio.", card);
            assert_eq!(live_item(&card), None, "{card}");
        }
    }

    #[test]
    fn the_scrollbar_column_is_no_text() {
        let pad = |text: &str, bar: char| format!("{text:<40}{bar}");
        let rows = [
            pad("  L28-24: El faro", '█'),
            pad("  noche.", '━'),
            pad("  L28-25: Al final", '█'),
            pad("", '█'),
            pad("● OK-28", '█'),
            String::new(),
            "─ ✿ waiting for input ───".to_string(),
            "› ".to_string(),
        ];
        let read = without_scrollbar(&rows.join("\n")).into_owned();
        assert!(read.lines().any(|line| line == "● OK-28"), "{read}");
        assert!(!read.contains('█') && !read.contains('━'), "{read}");
        // A box border or a lone glyph at a row's end stays.
        let card = "╭───╮\n│ a │\n╰───╯";
        assert_eq!(without_scrollbar(card), card);
    }

    #[test]
    fn live_item_on_real_screens() {
        // Thinking: the spinner sits under `▎ ❀ Working… 4s`, which is not text.
        assert_eq!(live_item(&screen("thinking.txt")), None);
        // Prompt just sent: nothing to show yet.
        assert_eq!(live_item(&screen("prompt-sent.txt")), None);
        // Prompt just sent under a short answer and a `› Message from …` row
        // (a subagent's message): that row is no box, and the spinner has
        // no `(…)` yet; the old answer is not the new turn's text.
        let scr = screen("prompt-after-message-row.txt");
        assert_eq!(live_item(&scr), None);
        let scr = scr.replace(
            "✻ Elucidating…",
            "✻ Elucidating… (4s · ↓ 36 tokens · thinking with high effort)",
        );
        assert_eq!(live_item(&scr), None);
        // Scrolled (no `●`, no spinner) above the rule and a `› ` box: the
        // box counts from its rule, the indented rows are the answer.
        let scr =
            " ✿ work  ~/w  rail\n\n  L-13: trece\n  L-14: catorce\n\n─ ✿ working ────\n\n› \n";
        let (_, text) = live_item(scr).unwrap();
        assert_eq!(text, "L-13: trece\nL-14: catorce");
        // A message sent mid-answer waits under it: the answer is the item.
        let (_, text) = live_item(&screen("queued-mid-answer.txt")).unwrap();
        assert!(text.ends_with("L28-12: El soporte técnico resp"), "{text}");
        assert!(
            !text.contains("MSG-28") && !text.contains("Queued"),
            "{text}"
        );
        // Claude Code 2.1.336: the label carries its seconds.
        let timed = screen("queued-mid-answer.txt").replace("▎ ✿ queued\n", "▎ ✿ queued · 1s\n");
        let (_, text) = live_item(&timed).unwrap();
        assert!(
            text.ends_with("L28-12: El soporte técnico resp") && !text.contains("MSG-28"),
            "{text}"
        );
        // Only the whole label counts: a card or a prompt that mentions
        // "queued" is not where the waiting messages start.
        assert_eq!(queued_top(&["▎ ✿ queued · 1m 4s"]), Some(0));
        assert_eq!(queued_top(&["▎ ✿ 2 queued 6s"]), Some(0));
        // the pane's scrollbar closes the row (e2e-live #28 on 03/12)
        assert_eq!(
            queued_top(&["▎ ✿ queued · 1s                                                    █"]),
            Some(0)
        );
        assert_eq!(
            queued_top(&["▎ ✿ queued · 1s          20:33 · 03/12/2026  │"]),
            Some(0)
        );
        let barred = screen("queued-mid-answer.txt")
            .replace("▎ ✿ queued\n", "▎ ✿ queued · 1s                 █\n");
        let (_, text) = live_item(&barred).unwrap();
        assert!(
            text.ends_with("L28-12: El soporte técnico resp") && !text.contains("MSG-28"),
            "{text}"
        );
        assert_eq!(queued_top(&["▎ ⌘ grep -rn queued src/  ✓ 0.2s"]), None);
        assert_eq!(
            queued_top(&["▎ > los jobs quedan queued y no arrancan   04:28 · 03/12/2026"]),
            None
        );
        // The head of an answer streaming in, no spinner (just the rule).
        let (head, text) = live_item(&screen("answer-head.txt")).unwrap();
        assert_eq!(head, "● 1. Sonó el despertador.");
        assert!(
            text.starts_with("1. Sonó el despertador.\n2. Hacía frío."),
            "{text}"
        );
        assert!(text.ends_with("11. Até"), "{text}");
        // Scrolled: the `●` is off the top, the rest is the answer.
        let (_, text) = live_item(&screen("answer-scrolled.txt")).unwrap();
        assert!(text.starts_with("3. Me levanté despacio."), "{text}");
        assert!(text.ends_with("19. Se"), "{text}");
        // The answer whole, Claude Code running its Stop hooks under it.
        let (_, text) = live_item(&screen("stop-hooks.txt")).unwrap();
        assert!(text.contains("100. Fin."), "{text}");
        // The other layout (status line on top, `❀ Working… 4s` under the text).
        let (head, text) = live_item(&screen("layout-b-head.txt")).unwrap();
        assert!(head.starts_with("● LIVE-1: "), "{head}");
        assert!(
            text.ends_with("LIVE-8: Suena una guitarra lejana"),
            "{text}"
        );
        let (_, text) = live_item(&screen("layout-b-scrolled.txt")).unwrap();
        assert!(
            text.starts_with("LIVE-20: Un libro queda abierto en la mesa."),
            "{text}"
        );
        assert_eq!(live_item(&screen("layout-b-thinking.txt")), None);
        // After a tool card, the answer, still streaming.
        let (head, text) = live_item(&screen("tool-then-answer.txt")).unwrap();
        assert_eq!(
            head,
            "● 1. Leí el archivo \u{e0b6}/tmp/lv0/w/a.txt\u{e0b4} con la herramienta Read."
        );
        assert!(text.ends_with("2. El"), "{text}");
        let (_, text) = live_item(&screen("answer-streaming-after-tool.txt")).unwrap();
        assert!(text.ends_with("15. El número"), "{text}");
        // zanagsu: a tool card under the text (its arguments being written,
        // or done) is not the item: the text before the tool still is.
        for card in [
            "▎ • Write {}",
            "▎  write big.txt   ✓ 0.1s",
            "▎ \u{f15c} read a.txt  ✓ 0.2s",
        ] {
            let scr = format!(
                "▎ hola\n\n● PASO: voy a escribir\n  big.txt\n{card}\n\n─ ✿ working ─\n› \n"
            );
            assert_eq!(
                live_item(&scr),
                Some((
                    "● PASO: voy a escribir".to_string(),
                    "PASO: voy a escribir\nbig.txt".to_string()
                )),
                "{card}"
            );
        }
        // Only a card since the prompt: nothing to show.
        assert_eq!(
            live_item("▎ hola\n\n▎ • Write {}\n\n─ ✿ working ─\n› \n"),
            None
        );
    }

    /// A host in memory: nobody runs anything, and what the caller did shows
    /// in `calls`.
    #[derive(Default)]
    struct FakeHost {
        transcript: Option<PathBuf>,
        /// The pane's listed state; idle when unset.
        state: Option<&'static str>,
        events: Vec<String>,
        calls: Arc<Mutex<Vec<String>>>,
        /// zanagsu: what the pane's screen shows.
        screen: Arc<Mutex<String>>,
        /// zanagsu: submits refused as an ask (`"code":"ask"`) before one goes.
        refuse_submits: Arc<Mutex<usize>>,
        /// zanagsu: the pane has no hook: zterm sends blind and says so (#87).
        blind: bool,
    }

    impl FakeHost {
        fn watch(transcript: &Path) -> Self {
            Self {
                transcript: Some(transcript.to_path_buf()),
                ..FakeHost::default()
            }
        }

        fn pane(&self) -> PaneInfo {
            PaneInfo {
                id: 7,
                agent: Some("claude".to_string()),
                state: Some(self.state.unwrap_or("idle").to_string()),
                transcript: self
                    .transcript
                    .as_ref()
                    .map(|path| path.display().to_string()),
                session_id: Some("abc".to_string()),
                ..PaneInfo::default()
            }
        }
    }

    impl PaneHost for FakeHost {
        fn kind(&self) -> &'static str {
            "fake"
        }
        fn session(&self) -> &str {
            "test"
        }
        fn list(&self) -> Result<Vec<PaneInfo>> {
            Ok(vec![self.pane()])
        }
        fn events(&self, _panes: &[u64]) -> Result<EventStream> {
            let mut child = std::process::Command::new("cat")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all((self.events.join("\n") + "\n").as_bytes())?;
            }
            let stdout = child.stdout.take().unwrap();
            Ok(EventStream::from_parts(child, stdout))
        }
        fn send_noted(&self, pane: u64, text: &str, submit: bool) -> Result<Option<&'static str>> {
            self.send(pane, text, submit)?;
            Ok(self
                .blind
                .then_some("This pane has no hook: there is no telling whether it is done."))
        }

        fn send(&self, pane: u64, text: &str, submit: bool) -> Result<()> {
            let mut refuse = self.refuse_submits.lock().unwrap();
            if submit && *refuse > 0 {
                *refuse -= 1;
                return Err(anyhow!(r#"{{"code":"ask"}}"#));
            }
            self.calls
                .lock()
                .unwrap()
                .push(format!("send {pane} {text} {submit}"));
            Ok(())
        }
        fn keys(&self, pane: u64, keys: &[&str]) -> Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("keys {pane} {keys:?}"));
            // zanagsu: alt+n / alt+shift+n move the footer's effort.
            let mut screen = self.screen.lock().unwrap();
            for key in keys {
                let step = match *key {
                    "alt+n" => 1,
                    "alt+shift+n" => EFFORT_LEVELS.len() - 1,
                    _ => continue,
                };
                if let Some(now) = footer_effort(&screen) {
                    let ix = EFFORT_LEVELS.iter().position(|l| *l == now).unwrap();
                    let next = EFFORT_LEVELS[(ix + step) % EFFORT_LEVELS.len()];
                    *screen = screen.replace(&format!("· {now}"), &format!("· {next}"));
                }
            }
            Ok(())
        }
        fn answer(&self, pane: u64, choice: Option<&str>, text: Option<&str>) -> Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("answer {pane} {choice:?} {text:?}"));
            Ok(())
        }
        fn attach_command(&self, pane: u64) -> Vec<String> {
            vec!["attach".to_string(), pane.to_string()]
        }
        fn screen(&self, _pane: u64) -> Option<String> {
            Some(self.screen.lock().unwrap().clone())
        }
    }

    /// A follow with its loop off, and what its host was told: the tests
    /// drive it record by record.
    fn follow(host: FakeHost) -> (Follow, Arc<Mutex<Vec<String>>>) {
        let calls = host.calls.clone();
        let boxed: Box<dyn PaneHost> = Box::new(host);
        let mut follow = Follow::new(args::Options::default(), boxed, 7);
        let mut out = Vec::new();
        follow.seed_from_list(&mut out).expect("the fixture reads");
        // The seed is history, not chat — but a tab that opens on a session
        // already holding subagents publishes those lists at once.
        assert!(
            events_from(&out)
                .iter()
                // zanagsu: and the model the history names (note_model).
                .all(|event| event["method"] == "setWidget"
                    || event["type"] == "model_changed"
                    || event["type"] == "thinking_level_changed"),
            "the seed is history, not events"
        );
        (follow, calls)
    }

    fn events_from(out: &[u8]) -> Vec<Value> {
        String::from_utf8_lossy(out)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
        events
            .iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    #[test]
    fn the_fixture_is_history_and_nothing_else() {
        let messages = resume::load_file(&fixture());
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap_or("?"))
            .collect();
        // One API message arrives as one record per block: the history keeps
        // them as they were written, sidechains and meta records out.
        assert_eq!(
            roles,
            ["user", "assistant", "assistant", "assistant", "toolResult"]
        );
        assert_eq!(messages[0]["content"], "¿Seguís?");
        assert_eq!(messages[4]["toolCallId"], "t1");
        assert!(messages[4]["isError"] == true);
    }

    /// The pane's list named no transcript when the bridge started and the
    /// app already asked for the conversation: the transcript named later
    /// reaches it as `session_replaced` (the app's tab stayed empty).
    #[test]
    fn a_transcript_named_after_get_messages_replaces_the_empty_chat() {
        let path = copy("follow-switch-a.jsonl");
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        follow
            .command(&json!({"id": 1, "type": "get_messages"}), &mut out)
            .unwrap();
        assert!(events_from(&out)[0]["data"]["messages"] == json!([]));
        out.clear();
        follow
            .follow_transcript(Some(path.display().to_string()), None, &mut out)
            .unwrap();
        let replaced: Vec<Value> = events_from(&out)
            .into_iter()
            .filter(|event| event["type"] == "session_replaced")
            .collect();
        assert_eq!(replaced.len(), 1, "{out:?}");
        assert!(!replaced[0]["messages"].as_array().unwrap().is_empty());
    }

    /// #38b: zterm restarted (`ready`) and renumbered its restored panes:
    /// the pane listed under the followed number running another session is
    /// gone for the tab; the same session, or one not known yet, is not.
    #[test]
    fn a_renumbered_pane_after_ready_is_gone() {
        let path = copy("follow-switch-a.jsonl");
        let (mut follow, _) = follow(FakeHost::watch(&path));
        let ready = PaneEvent {
            ev: "ready".to_string(),
            ..PaneEvent::default()
        };
        assert_eq!(follow.claude_session.as_deref(), Some("abc"));
        assert!(!follow.pane_left(&ready), "the same session stays");
        follow.claude_session = Some("other".to_string());
        assert!(
            follow.pane_left(&ready),
            "another session in pane 7 is gone"
        );
        // The pane followed sat elsewhere: pane 7 is another one, renumbered.
        follow.place = Some((1, 2, "/w".to_string()));
        assert!(
            follow.pane_left(&ready),
            "another pane under number 7 is gone"
        );
        // The same place: the pane itself, after a `/clear` in the gap.
        follow.place = Some((0, 0, String::new()));
        assert!(
            !follow.pane_left(&ready),
            "the same pane after a /clear stays"
        );
        // ... and the tab moves to the transcript the list names now.
        let second = copy("follow-ready-b.jsonl");
        follow.host = Box::new(FakeHost::watch(&second));
        follow.on_event(&ready, &mut Vec::new()).unwrap();
        assert_eq!(follow.transcript.as_deref(), Some(second.as_path()));
        follow.place = None;
        let state = PaneEvent {
            ev: "state".to_string(),
            pane: 7,
            ..PaneEvent::default()
        };
        assert!(!follow.pane_left(&state), "only a ready looks again");
        let mut listed = PaneInfo {
            session_id: None,
            transcript: Some("/x/b.jsonl".to_string()),
            ..PaneInfo::default()
        };
        assert!(other_session(&listed, None, Some(Path::new("/x/a.jsonl"))));
        assert!(!other_session(&listed, None, Some(Path::new("/x/b.jsonl"))));
        listed.transcript = None;
        assert!(
            !other_session(&listed, Some("abc"), Some(Path::new("/x/a.jsonl"))),
            "nothing known is not another"
        );
    }

    /// zanagsu (#44): two Claude Code in split, same zterm tab and folder;
    /// after a zterm restart the bridge knows its pane by its session, not
    /// by the place (both share it) nor by the number (it can be the other's).
    #[test]
    fn after_a_restart_the_pane_is_told_by_its_session() {
        let pane = |id: u64, session: &str| PaneInfo {
            id,
            space: 1,
            tab: 1,
            cwd: "/w".to_string(),
            session_id: Some(session.to_string()),
            transcript: Some(format!("/x/{session}.jsonl")),
            ..PaneInfo::default()
        };
        let place = (1, 1, "/w".to_string());
        let ours = Path::new("/x/a.jsonl");
        // Followed pane 1 ran session a. The restart swapped the numbers.
        let swapped = [pane(1, "b"), pane(2, "a")];
        assert!(
            left_on_ready(&swapped, 1, Some("a"), Some(ours), Some(&place)),
            "the place matched the other Claude"
        );
        // Same numbers: stays.
        let same = [pane(1, "a"), pane(2, "b")];
        assert!(!left_on_ready(
            &same,
            1,
            Some("a"),
            Some(ours),
            Some(&place)
        ));
        // A `/clear` while the stream was down: a new session, the old one is
        // nowhere, same place: the same pane.
        let cleared = [pane(1, "c"), pane(2, "b")];
        assert!(!left_on_ready(
            &cleared,
            1,
            Some("a"),
            Some(ours),
            Some(&place)
        ));
        // Gone, or another session somewhere else.
        assert!(left_on_ready(
            &[pane(2, "b")],
            1,
            Some("a"),
            Some(ours),
            Some(&place)
        ));
        let elsewhere = (1, 2, "/w".to_string());
        assert!(left_on_ready(
            &cleared,
            1,
            Some("a"),
            Some(ours),
            Some(&elsewhere)
        ));
        // Nothing known about the followed session yet: not taken for another.
        assert!(!left_on_ready(&swapped, 1, None, None, Some(&place)));
    }

    /// zanagsu: the pane moves to another transcript (`/clear`, a resume)
    /// mid-turn: the open message closes and the app gets the new conversation.
    #[test]
    fn another_transcript_replaces_the_chat() {
        let first = copy("follow-switch-a.jsonl");
        let second = copy("follow-switch-b.jsonl");
        let (mut follow, _) = follow(FakeHost::watch(&first));
        follow.busy = true;
        follow.closing = Some(Instant::now());
        follow.live_acc.push("viejo".to_string());
        let mut out = Vec::new();
        follow
            .follow_transcript(Some(second.display().to_string()), None, &mut out)
            .unwrap();
        let events = events_from(&out);
        // The turn goes on as the pane says (a compaction mid-turn works on).
        assert!(of_type(&events, "agent_settled").is_empty(), "{events:?}");
        let replaced = of_type(&events, "session_replaced");
        assert_eq!(replaced.len(), 1, "{events:?}");
        assert_eq!(replaced[0]["messages"], json!(follow.messages));
        assert!(follow.busy && follow.closing.is_none() && follow.live_acc.is_empty());
        // The same transcript named again is no switch.
        let mut out = Vec::new();
        follow
            .follow_transcript(Some(second.display().to_string()), None, &mut out)
            .unwrap();
        assert!(out.is_empty());
        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    #[test]
    fn the_tail_reads_only_what_grew_and_waits_for_a_whole_line() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("follow-tail.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        let (mut follow, _) = follow(FakeHost::default());
        follow.transcript = Some(path.clone());
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        assert!(out.is_empty());

        // A line written in two pieces is not read until its end arrives.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let first =
            r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"par"#;
        file.write_all(first.as_bytes()).unwrap();
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        assert!(out.is_empty(), "{}", String::from_utf8_lossy(&out));

        let rest = r#"tial"}],"usage":{}}}"#;
        file.write_all(format!("{rest}\n").as_bytes()).unwrap();
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        let texts: String = of_type(&events, "message_update")
            .iter()
            .filter_map(|event| event["assistantMessageEvent"]["delta"].as_str())
            .collect();
        assert_eq!(texts, "partial");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_live_turn_streams_block_by_block_and_closes_with_its_message() {
        let path = copy("follow-live.jsonl");
        let (mut follow, _) = follow(FakeHost::watch(&path));
        assert_eq!(follow.messages.len(), 5);
        let mut out = Vec::new();

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        // A prompt, one API message written as two records, a tool result,
        // the sidechain a subagent writes and the turn's end.
        let appended = [
            json!({"type": "user", "message": {"role": "user", "content": "hacé algo"}}),
            json!({"type": "assistant", "message": {"id": "m5", "usage": {"input_tokens": 3, "output_tokens": 1}, "content": [{"type": "thinking", "thinking": "pienso"}]}}),
            json!({"type": "assistant", "message": {"id": "m5", "content": [{"type": "text", "text": "listo"}, {"type": "tool_use", "id": "t5", "name": "Bash", "input": {"command": "ls"}}]}}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t5", "content": "a.txt"}]}}),
            json!({"type": "user", "isSidechain": true, "message": {"role": "user", "content": "subagente"}}),
            json!({"type": "system", "subtype": "turn_duration", "durationMs": 10}),
        ];
        for record in appended {
            writeln!(file, "{record}").unwrap();
        }
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);

        // The prompt is the transcript's, the assistant's message opens once.
        assert_eq!(of_type(&events, "message_start").len(), 2, "{events:?}");
        let users = of_type(&events, "message_start")
            .into_iter()
            .filter(|event| event["message"]["role"] == "user")
            .count();
        assert_eq!(users, 1, "once, never the sidechain's");
        // One message per API message, and it ends where the turn does.
        assert_eq!(of_type(&events, "message_end").len(), 2);
        let blocks = of_type(&events, "message_end")[1]["message"]["content"]
            .as_array()
            .unwrap();
        assert_eq!(
            blocks.len(),
            3,
            "thinking, text and the tool call: {blocks:?}"
        );
        assert!(blocks.iter().any(|block| block["type"] == "thinking"));
        assert!(blocks.iter().any(|block| block["type"] == "toolCall"));
        // Each block reached the chat before the message closed.
        let kinds: Vec<&str> = of_type(&events, "message_update")
            .iter()
            .filter_map(|event| event["assistantMessageEvent"]["type"].as_str())
            .collect();
        assert!(kinds.contains(&"thinking_start"), "{kinds:?}");
        assert!(kinds.contains(&"text_start"), "{kinds:?}");
        assert!(kinds.contains(&"toolcall_end"), "{kinds:?}");
        let end = of_type(&events, "tool_execution_end");
        assert_eq!(end.len(), 1);
        assert_eq!(end[0]["toolName"], "Bash");
        assert_eq!(end[0]["result"]["content"][0]["text"], "a.txt");
        let _ = std::fs::remove_file(path);
    }

    /// zanagsu: Claude Code writes the text record, then asks for permission
    /// before the tool call's record exists. The text must reach the chat as a
    /// finished message then, not when the next record comes.
    #[test]
    fn text_ends_its_message_before_the_next_record_arrives() {
        let path = copy("follow-text-end.jsonl");
        let (mut follow, _) = follow(FakeHost::watch(&path));
        let mut out = Vec::new();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        for record in [
            json!({"type": "assistant", "message": {"id": "m6", "content": [{"type": "thinking", "thinking": ""}]}}),
            json!({"type": "assistant", "message": {"id": "m6", "content": [{"type": "text", "text": "Miro los videos."}]}}),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        let ends = of_type(&events, "message_end");
        assert_eq!(ends.len(), 1, "{events:?}");
        assert_eq!(ends[0]["message"]["content"][1]["text"], "Miro los videos.");

        // zanagsu: the tool call that comes later under the same id only
        // starts the tool (no second, empty message), and the answer's text
        // stays the last text.
        writeln!(
            file,
            "{}",
            json!({"type": "assistant", "message": {"id": "m6", "content": [{"type": "tool_use", "id": "t6", "name": "Bash", "input": {"command": "ls"}}]}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type": "system", "subtype": "turn_duration", "durationMs": 10})
        )
        .unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 0, "{events:?}");
        assert_eq!(of_type(&events, "tool_execution_start").len(), 1);
        assert_eq!(follow.last_text, "Miro los videos.");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn what_the_pane_draws_shows_live_until_its_record_replaces_it() {
        let path = copy("follow-live-screen.jsonl");
        let host = FakeHost::watch(&path);
        let screen = host.screen.clone();
        let show = |item: &str| {
            *screen.lock().unwrap() = format!(
                "▎ mirá los videos\n\n{item}\n\n✻ Germinating… (3s · ↓ 10 tokens)\n\n  ● main\n─ ✿ working… ─\n› \n"
            )
        };
        let (mut follow, _) = follow(host);
        show("");
        follow.busy = true;
        follow.settle();
        let mut out = Vec::new();
        follow.live(&mut out).unwrap();
        assert!(events_from(&out).is_empty(), "the prompt is not live");

        // The answer as it is drawn: one message, its block replaced.
        show("● Miro los");
        follow.live(&mut out).unwrap();
        show("● Miro los videos\n  uno por uno.");
        follow.live(&mut out).unwrap();
        follow.live(&mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 1, "{events:?}");
        let texts = live_texts(&events);
        assert_eq!(texts, ["Miro los", "Miro los videos  \nuno por uno."]);

        // Its record lands in the same message, once, and the screen's item
        // is then the chat's.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", json!({"type": "assistant", "message": {"id": "m6", "content": [{"type": "text", "text": "Miro los videos uno por uno."}]}})).unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        follow.live(&mut out).unwrap();
        let events = events_from(&out);
        assert!(of_type(&events, "message_start").is_empty(), "{events:?}");
        let ends = of_type(&events, "message_end");
        assert_eq!(ends.len(), 1, "{events:?}");
        assert_eq!(
            ends[0]["message"]["content"],
            json!([{"type": "text", "text": "Miro los videos uno por uno."}])
        );
        assert_eq!(events.last().unwrap()["type"], "message_end");

        // A tool card drawn before its record is no live text (the answer
        // above it is already the chat's): the call opens its own message.
        show("● Miro los videos\n  uno por uno.\n\n▎  Bash ls");
        let mut out = Vec::new();
        follow.live(&mut out).unwrap();
        writeln!(file, "{}", json!({"type": "assistant", "message": {"id": "m7", "content": [{"type": "tool_use", "id": "t7", "name": "Bash", "input": {"command": "ls"}}]}})).unwrap();
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        follow.live(&mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 1, "{events:?}");
        assert_eq!(of_type(&events, "tool_execution_start").len(), 1);
        let updates: Vec<_> = events
            .iter()
            .filter_map(|event| event["assistantMessageEvent"]["type"].as_str())
            .collect();
        assert_eq!(
            updates,
            ["toolcall_start", "toolcall_delta", "toolcall_end"]
        );

        // The screen moving on to something that is not an item (thinking)
        // takes nothing away; a record that is not this message closes it.
        writeln!(file, "{}", json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t7", "content": "a"}]}})).unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        show("● Listo.");
        follow.live(&mut out).unwrap();
        follow.close_turn(&mut out, false).unwrap();
        let events = events_from(&out);
        let ends = of_type(&events, "message_end");
        // zanagsu: the live text the turn ended on stays (its record late).
        assert_eq!(
            ends.last().unwrap()["message"]["content"],
            json!([{"type": "text", "text": "Listo."}]),
            "{events:?}"
        );
        let _ = std::fs::remove_file(path);
    }

    /// zanagsu: a tab opened (or the desktop restarted) while the pane is
    /// mid-turn: the item the pane shows is the history the app loaded, so it
    /// is not drawn again as live — it was, and the last item showed twice.
    #[test]
    fn a_tab_opened_mid_turn_does_not_draw_the_last_item_twice() {
        let path = copy("follow-seed-working.jsonl");
        let mut host = FakeHost::watch(&path);
        host.state = Some("working");
        let pane = |item: &str| {
            format!("▎ ¿Seguís?\n\n{item}\n\n✻ Germinating… (3s)\n\n  ● main\n─ ✿ working… ─\n› \n")
        };
        // The history's last text, drawn with markdown gone and wrapped.
        *host.screen.lock().unwrap() = pane("● Sigo: miro el\n  archivo.");
        let screen = host.screen.clone();
        let boxed: Box<dyn PaneHost> = Box::new(host);
        let mut follow = Follow::new(args::Options::default(), boxed, 7);
        let mut out = Vec::new();
        follow.seed_from_list(&mut out).unwrap();
        assert_eq!(of_type(&events_from(&out), "agent_start").len(), 1);
        let mut out = Vec::new();
        follow.live(&mut out).unwrap();
        assert!(events_from(&out).is_empty(), "{:?}", events_from(&out));
        // What the pane draws next is live.
        *screen.lock().unwrap() = pane("● Ahora sigo.");
        follow.live(&mut out).unwrap();
        assert_eq!(of_type(&events_from(&out), "message_start").len(), 1);

        // An answer still streaming when the tab opens (its record not
        // written yet) is live from the start.
        let host = FakeHost {
            state: Some("working"),
            ..FakeHost::watch(&path)
        };
        *host.screen.lock().unwrap() = pane("● Todavía no está\n  en el registro.");
        let boxed: Box<dyn PaneHost> = Box::new(host);
        let mut follow = Follow::new(args::Options::default(), boxed, 7);
        let mut out = Vec::new();
        follow.seed_from_list(&mut out).unwrap();
        follow.live(&mut out).unwrap();
        assert_eq!(of_type(&events_from(&out), "message_start").len(), 1);
        let _ = std::fs::remove_file(path);
    }

    /// zanagsu: the pane ended its turn and the answer's record is later than
    /// `CLOSE_WAIT` (real ones land 6-11 s late): the turn closes with the
    /// live text as the message's own, and the record that lands after it is
    /// that message, not another. Before, the close sent `content: []`: the
    /// answer vanished until the record came (it blinked), or for good.
    #[test]
    fn a_turn_closed_before_its_record_keeps_the_live_text() {
        let path = copy("follow-live-late.jsonl");
        let host = FakeHost::watch(&path);
        *host.screen.lock().unwrap() =
            "▎ ¿Seguís?\n\n● Sí, terminé\n  todo.\n\n✻ Germinating… (3s)\n\n  ● main\n─ ✿ working… ─\n› \n"
                .to_string();
        let (mut follow, _) = follow(host);
        follow.busy = true;
        let mut out = Vec::new();
        follow.live(&mut out).unwrap();
        // The pane is done; the record is late.
        follow.closing = Some(Instant::now() - CLOSE_WAIT - Duration::from_millis(100));
        let mut out = Vec::new();
        follow.tick(&mut out).unwrap();
        let events = events_from(&out);
        let ends = of_type(&events, "message_end");
        assert_eq!(ends.len(), 1, "{events:?}");
        assert_eq!(
            ends[0]["message"]["content"],
            json!([{"type": "text", "text": "Sí, terminé  \ntodo."}])
        );
        assert_eq!(of_type(&events, "agent_settled").len(), 1);
        assert_eq!(ends[0]["message"]["kept"], true);
        // The record lands, with its markdown: it takes the kept message's
        // place (the app reopens that item), no second message.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", json!({"type": "assistant", "message": {"id": "m9", "content": [{"type": "text", "text": "Sí, **terminé** todo."}]}})).unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        let starts = of_type(&events, "message_start");
        assert_eq!(starts.len(), 1, "{events:?}");
        assert_eq!(starts[0]["message"]["replacesKept"], true);
        let ends = of_type(&events, "message_end");
        assert_eq!(
            ends[0]["message"]["content"],
            json!([{"type": "text", "text": "Sí, **terminé** todo."}])
        );
        // The next answer is chat as ever.
        writeln!(file, "{}", json!({"type": "assistant", "message": {"id": "m10", "content": [{"type": "text", "text": "Otra cosa."}]}})).unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        assert_eq!(of_type(&events_from(&out), "message_end").len(), 1);
        let _ = std::fs::remove_file(path);
    }

    /// zanagsu: the kept live text only stands for a record with the very
    /// same answer. One that merely holds it (the screen showed part of a
    /// long answer, or a short `Sí.` that any later answer contains) goes
    /// out: matching by `contains` swallowed it, and that text never showed.
    #[test]
    fn a_kept_live_text_does_not_swallow_a_longer_record() {
        let path = copy("follow-live-late-longer.jsonl");
        let host = FakeHost::watch(&path);
        *host.screen.lock().unwrap() =
            "▎ ¿Seguís?\n\n● Sí, terminé\n  todo.\n\n✻ Germinating… (3s)\n\n  ● main\n─ ✿ working… ─\n› \n"
                .to_string();
        let (mut follow, _) = follow(host);
        follow.busy = true;
        let mut out = Vec::new();
        follow.live(&mut out).unwrap();
        follow.closing = Some(Instant::now() - CLOSE_WAIT - Duration::from_millis(100));
        let mut out = Vec::new();
        follow.tick(&mut out).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", json!({"type": "assistant", "message": {"id": "m9", "content": [{"type": "text", "text": "Sí, terminé todo. Y además revisé los tests."}]}})).unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        assert_eq!(
            of_type(&events_from(&out), "message_end").len(),
            1,
            "{:?}",
            events_from(&out)
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_redraw_without_the_item_keeps_the_live_block() {
        let path = copy("follow-live-redraw.jsonl");
        let host = FakeHost::watch(&path);
        let screen = host.screen.clone();
        let show = |item: &str| {
            *screen.lock().unwrap() = format!(
                "▎ mirá los videos\n\n{item}\n\n✻ Germinating… (3s · ↓ 10 tokens)\n\n  ● main\n─ ✿ working… ─\n› \n"
            )
        };
        let (mut follow, _) = follow(host);
        show("");
        follow.busy = true;
        follow.settle();
        let mut out = Vec::new();
        show("● Miro los videos");
        follow.live(&mut out).unwrap();
        // Claude Code redraws: one read shows no item (no spinner, no rule
        // either), then the answer is back. The desktop must not see it go.
        *screen.lock().unwrap() = "▎ mirá los videos\n\n".to_string();
        follow.live(&mut out).unwrap();
        show("● Miro los videos");
        follow.live(&mut out).unwrap();
        show("● Miro los videos\n  uno por uno.");
        follow.live(&mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 1, "{events:?}");
        assert!(of_type(&events, "message_end").is_empty(), "{events:?}");
        let texts = live_texts(&events);
        assert_eq!(
            texts,
            ["Miro los videos", "Miro los videos  \nuno por uno."],
            "the live text blinked"
        );

        // The item really gone (longer than the grace) takes it away.
        let mut out = Vec::new();
        *screen.lock().unwrap() = "▎ mirá los videos\n\n".to_string();
        follow.live(&mut out).unwrap();
        assert!(events_from(&out).is_empty());
        std::thread::sleep(LIVE_GONE_AFTER + Duration::from_millis(50));
        follow.live(&mut out).unwrap();
        assert_eq!(of_type(&events_from(&out), "message_end").len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn mid_turn_bookkeeping_keeps_the_live_block() {
        let path = copy("follow-live-bookkeeping.jsonl");
        let host = FakeHost::watch(&path);
        let screen = host.screen.clone();
        let show = |item: &str| {
            *screen.lock().unwrap() = format!(
                "▎ mirá los videos\n\n{item}\n\n✻ Germinating… (3s · ↓ 10 tokens)\n\n  ● main\n─ ✿ working… ─\n› \n"
            )
        };
        let (mut follow, _) = follow(host);
        show("");
        follow.busy = true;
        follow.settle();
        let mut out = Vec::new();
        show("● Miro los videos");
        follow.live(&mut out).unwrap();
        // The person types in the pane while Claude answers, and hooks run:
        // none of it is the screen's item changing.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        for record in [
            json!({"type": "queue-operation", "operation": "enqueue", "content": "y el otro"}),
            json!({"type": "system", "subtype": "informational", "content": "hook"}),
            json!({"type": "attachment", "attachment": {"type": "hook_success", "content": ""}}),
            json!({"type": "user", "isMeta": true, "message": {"role": "user", "content": "meta"}}),
            json!({"type": "queue-operation", "operation": "remove", "content": "y el otro"}),
        ] {
            writeln!(file, "{record}").unwrap();
            file.flush().unwrap();
            follow.tail(&mut out).unwrap();
            show("● Miro los videos\n  uno por uno.");
            follow.live(&mut out).unwrap();
        }
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 1, "{events:?}");
        assert!(of_type(&events, "message_end").is_empty(), "{events:?}");
        assert!(
            !events
                .iter()
                .any(|event| event["assistantMessageEvent"]["content"] == ""),
            "the live text never blanks: {events:?}"
        );
        // Its record still replaces it in the same message.
        writeln!(file, "{}", json!({"type": "assistant", "message": {"id": "m6", "content": [{"type": "text", "text": "Miro los videos uno por uno."}]}})).unwrap();
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        let events = events_from(&out);
        assert!(of_type(&events, "message_start").is_empty(), "{events:?}");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_typed_prompt_after_a_short_answer_does_not_open_with_it() {
        // zanagsu: a short answer, its turn closed; a subagent's message and
        // tools under it; then a prompt with images typed in the pane. The
        // turn's first seconds draw `✻ Elucidating…` with no `(…)`: the old
        // answer above the `› Message from …` row is not the new turn's text.
        let path = copy("follow-typed-after-short.jsonl");
        let host = FakeHost::watch(&path);
        let shown = host.screen.clone();
        let (mut follow, _) = follow(host);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let old = "Dale, te aviso. Espero el arreglo de la tanda 4, mergeo, corro el gate, instalo y te cuento con la tabla final.";
        for record in [
            json!({"type": "user", "message": {"role": "user", "content": "avisame cuando termine todo"}}),
            json!({"type": "assistant", "message": {"id": "m7", "content": [{"type": "text", "text": old}]}}),
            json!({"type": "system", "subtype": "turn_duration", "durationMs": 3000}),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        file.flush().unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        follow.closing = Some(Instant::now() - CLOSE_WAIT - Duration::from_millis(100));
        follow.tick(&mut out).unwrap();
        assert!(!follow.busy);

        let prompt = json!([
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "BBBB"}},
            {"type": "text", "text": "en donde corre? [Image #3] [Image #4]"}
        ]);
        writeln!(
            file,
            "{}",
            json!({"type": "user", "message": {"role": "user", "content": prompt}})
        )
        .unwrap();
        file.flush().unwrap();
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working"}"#).unwrap();
        let mut out = Vec::new();
        follow.on_event(&working, &mut out).unwrap();
        follow.tail(&mut out).unwrap();
        *shown.lock().unwrap() = screen("prompt-after-message-row.txt");
        follow.live(&mut out).unwrap();
        follow.tick(&mut out).unwrap();
        let events = events_from(&out);
        assert!(follow.busy, "{events:?}");
        let texts = live_texts(&events);
        assert!(!texts.iter().any(|text| text.contains("Dale")), "{texts:?}");
        assert!(
            !of_type(&events, "message_end")
                .iter()
                .any(|end| end["message"]["role"] == "assistant"),
            "{events:?}"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_background_agents_rows_are_not_the_answer_and_the_turn_ends() {
        // zanagsu: Claude Code waits for input with a subagent running in
        // the background: it draws `● main` and `○ general-purpose … 2m 10s
        // · ↓ 109.8k tokens` (a clock) above its rule. Those rows are not the
        // answer's, and their clock does not keep the turn open.
        let scr = screen("background-agent-idle.txt");
        let (_, text) = live_item(&scr).unwrap();
        assert!(
            !text.contains("general-purpose") && !text.contains("main"),
            "{text}"
        );
        assert!(
            text.ends_with("esperando el arreglo de la tanda 1."),
            "{text}"
        );

        let path = copy("follow-background-agent.jsonl");
        let host = FakeHost::watch(&path);
        let shown = host.screen.clone();
        let (mut follow, _) = follow(host);
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working"}"#).unwrap();
        let mut out = Vec::new();
        follow.on_event(&working, &mut out).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", json!({"type": "user", "origin": {"kind": "task-notification"}, "message": {"role": "user", "content": "<task-notification>\n<task-id>b1</task-id>\n</task-notification>"}})).unwrap();
        file.flush().unwrap();
        follow.tail(&mut out).unwrap();
        // The answer drawn before its record; then the pane goes done.
        *shown.lock().unwrap() = scr.clone();
        follow.live(&mut out).unwrap();
        let done = pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"done"}"#).unwrap();
        follow.on_event(&done, &mut out).unwrap();
        // A second goes by on each read, and the subagent's clock with it.
        for tick in 11..16 {
            if let Some(since) = follow.closing.as_mut() {
                *since -= Duration::from_secs(1);
            }
            *shown.lock().unwrap() = scr.replace("2m 10s", &format!("2m {tick}s"));
            follow.live(&mut out).unwrap();
        }
        follow.tick(&mut out).unwrap();
        let events = events_from(&out);
        assert!(!follow.busy, "the turn never closed: {events:?}");
        assert_eq!(of_type(&events, "agent_settled").len(), 1, "{events:?}");
        assert!(
            !live_texts(&events)
                .iter()
                .any(|text| text.contains("general-purpose")),
            "{events:?}"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_panes_state_ends_the_turn_when_the_transcript_does_not() {
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working"}"#).unwrap();
        follow.on_event(&working, &mut out).unwrap();
        assert!(follow.busy);
        let done = pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"done"}"#).unwrap();
        follow.on_event(&done, &mut out).unwrap();
        // zanagsu: it waits for the turn's last records, then ends anyway.
        assert!(follow.busy && follow.closing.is_some());
        follow.closing = Some(Instant::now() - CLOSE_WAIT - Duration::from_millis(100));
        follow.tick(&mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "agent_start").len(), 1);
        assert_eq!(of_type(&events, "agent_end").len(), 1);
        assert_eq!(of_type(&events, "agent_settled")[0]["aborted"], false);
        assert!(!follow.busy);
    }

    /// zanagsu: a turn whose prompt came as the history of a new transcript
    /// (the first one after a `/clear`), after a turn that ended without its
    /// `turn_duration` (CLOSE_WAIT, Esc): its own `turn_duration` ends it,
    /// with its duration, instead of being taken for the old turn's.
    #[test]
    fn a_turn_read_as_a_new_transcripts_history_takes_its_turn_duration() {
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working"}"#).unwrap();
        let done = pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"done"}"#).unwrap();
        follow.on_event(&working, &mut out).unwrap();
        follow.on_event(&done, &mut out).unwrap();
        follow.closing = Some(Instant::now() - CLOSE_WAIT - Duration::from_millis(100));
        follow.tick(&mut out).unwrap();
        assert!(!follow.busy);
        // `/clear`, a prompt: the pane works on a new transcript that already
        // holds the prompt when the bridge opens it.
        follow.on_event(&working, &mut out).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("follow-after-clear.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let prompt = json!({"type": "user", "message": {"role": "user", "content": "hola"}});
        std::fs::write(&path, format!("{prompt}\n")).unwrap();
        follow.open_transcript(path, &mut out).unwrap();
        let mut out = Vec::new();
        follow
            .record(
                &json!({"type": "system", "subtype": "turn_duration", "durationMs": 4321}),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "agent_settled").len(), 1, "{events:?}");
        assert_eq!(of_type(&events, "agent_settled")[0]["durationMs"], 4321);
        assert!(!follow.busy);
    }

    #[test]
    fn a_prompt_is_typed_in_the_pane_and_never_echoed_locally() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "1", "type": "prompt", "message": "arreglá el bug"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["send 7 arreglá el bug true"]
        );
        let events = events_from(&out);
        assert_eq!(of_type(&events, "agent_start").len(), 1);
        // The user's own bubble comes from the transcript, not from here.
        assert!(of_type(&events, "message_start").is_empty());
        assert!(follow.busy);

        // A prompt that arrives mid-turn is typed anyway (Claude Code queues
        // what it is given) and answered as accepted, with no second
        // `agent_start`: the turn in course owns the tab.
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "2", "type": "prompt", "message": "otra", "streamingBehavior": "steer"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["send 7 arreglá el bug true", "send 7 otra true"]
        );
        let events = events_from(&out);
        assert!(String::from_utf8_lossy(&out).contains("\"success\":true"));
        assert_eq!(events[0]["data"]["disposition"], "queued");
        assert!(of_type(&events, "agent_start").is_empty());
        assert!(follow.busy);
    }

    /// zanagsu: an Anthropic model picked in the chat types `/model <id>` in
    /// the pane; one on another backend answers with an error the chat shows.
    #[test]
    fn set_model_types_model_in_the_pane_or_says_why_not() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "1", "type": "set_model", "provider": "anthropic", "modelId": "claude-sonnet-5-5"}),
                &mut out,
            )
            .unwrap();
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|call| call.ends_with("/model claude-sonnet-5-5 true")),
            "{:?}",
            calls.lock().unwrap()
        );
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "2", "type": "set_model", "provider": "nan", "modelId": "glm5.3-flash"}),
                &mut out,
            )
            .unwrap();
        let answer = events_from(&out)
            .into_iter()
            .find(|event| event["id"] == "2")
            .unwrap();
        assert_eq!(answer["success"], false);
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains("another backend")
        );
    }

    /// zanagsu #87: a prompt zterm sent blind (the pane has no hook) leaves a
    /// notice in the tab; one sent to a pane that reports leaves none.
    #[test]
    fn a_prompt_sent_blind_says_so_in_the_tab() {
        let (mut blind, _calls) = follow(FakeHost {
            blind: true,
            ..FakeHost::default()
        });
        let mut out = Vec::new();
        blind
            .command(
                &json!({"id": "1", "type": "prompt", "message": "hola"}),
                &mut out,
            )
            .unwrap();
        let notices: Vec<_> = of_type(&events_from(&out), "message_end")
            .into_iter()
            .filter(|event| event["message"]["role"] == "notice")
            .map(|event| event["message"]["content"].clone())
            .collect();
        assert_eq!(
            notices,
            [json!(
                "This pane has no hook: there is no telling whether it is done."
            )]
        );

        let (mut seen, _calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        seen.command(
            &json!({"id": "1", "type": "prompt", "message": "hola"}),
            &mut out,
        )
        .unwrap();
        assert!(of_type(&events_from(&out), "message_end").is_empty());
    }

    /// zanagsu: each image goes to a file whose path is pasted on its own
    /// (Claude Code attaches it as `[Image #N]`), then the text without the
    /// composer's tokens, submitted.
    #[test]
    fn a_prompts_images_are_pasted_as_paths_before_its_text() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        let png = "iVBORw0KGgo=";
        follow
            .command(
                &json!({"id": "1", "type": "prompt", "message": "compará [Image #1] con [Image #2] ",
                    "images": [
                        {"type": "image", "data": png, "mimeType": "image/png"},
                        {"type": "image", "data": png, "mimeType": "image/jpeg"},
                    ]}),
                &mut out,
            )
            .unwrap();
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 3, "{calls:?}");
        let path = |call: &str, extension: &str| {
            let path = call
                .strip_prefix("send 7 ")
                .and_then(|rest| rest.strip_suffix(" false"))
                .unwrap()
                .to_string();
            assert!(path.ends_with(extension), "{path}");
            assert_eq!(std::fs::read(&path).unwrap(), b"\x89PNG\r\n\x1a\n");
            let _ = std::fs::remove_file(path);
        };
        path(&calls[0], ".png");
        path(&calls[1], ".jpg");
        assert_eq!(calls[2], "send 7 compará con true");
        assert_eq!(of_type(&events_from(&out), "agent_start").len(), 1);
    }

    /// zanagsu: an ask that refuses the text after the images went in: the
    /// retry types the text, not the images again (`[Image #N]` twice).
    #[test]
    fn a_retry_over_an_ask_does_not_paste_the_images_again() {
        let host = FakeHost::default();
        *host.refuse_submits.lock().unwrap() = 2;
        let (mut follow, calls) = follow(host);
        let mut out = Vec::new();
        let png = "iVBORw0KGgo=";
        follow
            .command(
                &json!({"id": "1", "type": "prompt", "message": "mirá [Image #1] ",
                "images": [
                    {"type": "image", "data": png, "mimeType": "image/png"},
                    {"type": "image", "data": png, "mimeType": "image/png"},
                ]}),
                &mut out,
            )
            .unwrap();
        let calls = calls.lock().unwrap().clone();
        let pasted: Vec<_> = calls
            .iter()
            .filter(|call| call.ends_with(" false"))
            .collect();
        assert_eq!(pasted.len(), 2, "{calls:?}");
        assert_eq!(calls.last().unwrap(), "send 7 mirá true", "{calls:?}");
        for call in pasted {
            let path = call
                .strip_prefix("send 7 ")
                .unwrap()
                .strip_suffix(" false")
                .unwrap();
            let _ = std::fs::remove_file(path);
        }
        assert!(String::from_utf8_lossy(&out).contains("\"success\":true"));
    }

    /// zanagsu: a model picked in the chat while the pane waited on an ask
    /// (a question of Claude's) failed with the host's `"code":"ask"` and
    /// never reached the pane: it goes once the pane leaves the ask.
    #[test]
    fn a_model_picked_during_an_ask_goes_when_the_ask_ends() {
        let host = FakeHost::default();
        *host.refuse_submits.lock().unwrap() = 1;
        let (mut follow, calls) = follow(host);
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "1", "type": "set_model", "provider": "anthropic", "modelId": "claude-sonnet-5-5"}),
                &mut out,
            )
            .unwrap();
        assert!(
            String::from_utf8_lossy(&out).contains("\"success\":true"),
            "{}",
            String::from_utf8_lossy(&out)
        );
        let typed = |calls: &Arc<Mutex<Vec<String>>>| {
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| call.contains("/model"))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert!(typed(&calls).is_empty(), "{:?}", calls.lock().unwrap());
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working"}"#).unwrap();
        follow.on_event(&working, &mut out).unwrap();
        assert_eq!(typed(&calls), ["send 7 /model claude-sonnet-5-5 true"]);
        // Sent once: the next state change types nothing more.
        follow.on_event(&working, &mut out).unwrap();
        assert_eq!(typed(&calls).len(), 1);
    }

    #[test]
    fn a_queued_prompt_is_the_apps_count_and_never_a_bubble() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        let queued = |content: &str, operation: &str| json!({"type": "queue-operation", "operation": operation, "content": content});
        follow
            .record(&queued("arreglá el CSS", "enqueue"), &mut out)
            .unwrap();
        follow
            .record(&queued("y después el HTML", "enqueue"), &mut out)
            .unwrap();
        let events = events_from(&out);
        let updates: Vec<&Value> = of_type(&events, "queue_update");
        assert_eq!(updates.len(), 2, "{events:?}");
        assert_eq!(updates[0]["steering"], json!(["arreglá el CSS"]));
        assert_eq!(
            updates[1]["steering"],
            json!(["arreglá el CSS", "y después el HTML"])
        );
        // Never a message: the prompt arrives later as its own user record.
        assert!(of_type(&events, "message_start").is_empty());
        assert!(of_type(&events, "message_end").is_empty());

        // Dequeued by its text; the other one still waits.
        let mut out = Vec::new();
        follow
            .record(&queued("arreglá el CSS", "dequeue"), &mut out)
            .unwrap();
        let events = events_from(&out);
        assert_eq!(
            of_type(&events, "queue_update")[0]["steering"],
            json!(["y después el HTML"])
        );

        // The person's own record for a queued prompt that was never
        // dequeued says it is not waiting any more either.
        let mut out = Vec::new();
        follow
            .record(
                &json!({"type": "user", "message": {"role": "user", "content": "y después el HTML"}}),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "queue_update")[0]["steering"], json!([]));
        assert!(follow.queued.is_empty(), "{:?}", follow.queued);

        // A prompt sent while the pane works is typed and accepted, and it is
        // the transcript's queue the label reads, not our own send.
        follow.busy = true;
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "3", "type": "prompt", "message": "sumá esto", "streamingBehavior": "steer"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(calls.lock().unwrap().clone(), vec!["send 7 sumá esto true"]);
        let events = events_from(&out);
        assert_eq!(events[0]["data"]["disposition"], "queued");
        assert!(of_type(&events, "agent_start").is_empty());
        assert!(of_type(&events, "queue_update").is_empty());
    }

    /// A message the person sent from zterm while Claude Code worked: Claude
    /// Code files it as an attachment, and the chat shows it in its place.
    fn mid_turn(prompt: Value, mode: &str) -> Value {
        json!({
            "type": "attachment",
            "isSidechain": false,
            "attachment": {
                "type": "queued_command",
                "prompt": prompt,
                "commandMode": mode,
                "origin": {"kind": "human"},
                "humanTurn": true,
            },
        })
    }

    /// zanagsu: a Monitor's event queued under another mode was dropped; it
    /// is the notice row with its summary.
    #[test]
    fn a_monitor_event_queued_as_a_prompt_is_a_notice() {
        let (mut follow, _) = follow(FakeHost::default());
        let note = "<task-notification>\n<task-id>bmon</task-id>\n<summary>Monitor event: \"MON gate\"</summary>\n</task-notification>";
        let mut out = Vec::new();
        follow
            .record(&mid_turn(json!(note), "prompt"), &mut out)
            .unwrap();
        let events = events_from(&out);
        let ends = of_type(&events, "message_end");
        assert_eq!(ends.len(), 1, "{events:?}");
        assert_eq!(ends[0]["message"]["role"], "notice");
        assert_eq!(ends[0]["message"]["content"], "Monitor event: \"MON gate\"");
    }

    #[test]
    fn a_message_sent_while_the_turn_ran_is_the_persons_message() {
        let (mut follow, _) = follow(FakeHost::default());
        // The queue label the app draws counts it while it waits.
        let mut label = Vec::new();
        follow
            .record(
                &json!({"type": "queue-operation", "operation": "enqueue", "content": "cuanto es asi quiza"}),
                &mut label,
            )
            .unwrap();
        let mut out = Vec::new();
        follow
            .record(&mid_turn(json!("cuanto es asi quiza"), "prompt"), &mut out)
            .unwrap();
        let events = events_from(&out);
        let starts = of_type(&events, "message_start");
        assert_eq!(starts.len(), 1, "{events:?}");
        assert_eq!(starts[0]["message"]["role"], "user");
        assert_eq!(starts[0]["message"]["content"], "cuanto es asi quiza");
        assert_eq!(
            of_type(&events, "message_end")[0]["message"]["content"],
            "cuanto es asi quiza"
        );
        // It is in the chat now: the `N queued` label drops it.
        assert!(follow.queued.is_empty(), "{:?}", follow.queued);
    }

    #[test]
    fn a_message_with_a_pasted_image_keeps_it() {
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        follow
            .record(
                &mid_turn(
                    json!([
                        {"type": "text", "text": "tampoco se ve en el historial lo que mando aca [Image #1]"},
                        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}},
                    ]),
                    "prompt",
                ),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        let content = of_type(&events, "message_end")[0]["message"]["content"]
            .as_array()
            .expect("blocks")
            .clone();
        assert_eq!(
            content[0],
            json!({"type": "text", "text": "tampoco se ve en el historial lo que mando aca [Image #1]"})
        );
        assert_eq!(
            content[1],
            json!({"type": "image", "data": "QUJD", "mimeType": "image/png"})
        );
    }

    /// zanagsu: the app draws no bubble for a prompt sent while a turn runs
    /// (a steer): the transcript's `queued_command` is where the chat gets
    /// it, once. Dropping that copy left the message out of the chat until
    /// the tab reopened.
    #[test]
    fn a_message_sent_from_the_app_mid_turn_shows_once() {
        let (mut follow, _) = follow(FakeHost::default());
        follow.busy = true;
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "9", "type": "prompt", "message": "mirá esto", "streamingBehavior": "steer"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(of_type(&events_from(&out), "message_start").len(), 0);
        let mut out = Vec::new();
        follow
            .record(&mid_turn(json!("mirá esto"), "prompt"), &mut out)
            .unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 1, "{events:?}");
        // The same words typed in zterm later are a message of their own.
        let mut out = Vec::new();
        follow
            .record(&mid_turn(json!("mirá esto"), "prompt"), &mut out)
            .unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "message_start").len(), 1, "{events:?}");
    }

    #[test]
    fn a_record_another_part_of_claude_code_wrote_is_a_system_row() {
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        let notification = json!({
            "type": "user",
            "message": {"role": "user", "content": "<task-notification>\n<task-id>j-1</task-id>\n<status>completed</status>\n<summary>Background command \"npm test\" completed (exit code 0)</summary>\n</task-notification>"},
            "origin": {"kind": "task-notification"},
        });
        follow.record(&notification, &mut out).unwrap();
        // Any other non-human origin is filtered the same way.
        follow
            .record(
                &json!({
                    "type": "user",
                    "message": {"role": "user", "content": "Another Claude session sent a message:\n<agent-message from=\"x\">hola</agent-message>"},
                    "origin": {"kind": "peer"},
                }),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        // No bubble, and the raw XML never reaches the chat.
        assert!(of_type(&events, "message_start").is_empty(), "{events:?}");
        let ends = of_type(&events, "message_end");
        assert_eq!(ends.len(), 2, "{events:?}");
        assert_eq!(ends[0]["message"]["role"], "notice");
        assert_eq!(
            ends[0]["message"]["content"],
            "Background command \"npm test\" completed (exit code 0)"
        );
        assert_eq!(
            ends[1]["message"]["content"],
            "Another Claude session sent a message:"
        );
        // A person's own record still is their message.
        let mut out = Vec::new();
        follow
            .record(
                &json!({"type": "user", "message": {"role": "user", "content": "hola"}, "origin": {"kind": "human"}}),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        assert_eq!(
            of_type(&events, "message_start")[0]["message"]["role"],
            "user"
        );
    }

    #[test]
    fn an_ask_becomes_a_dialog_and_its_answer_reaches_the_pane() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        // A permission ask: the same three options a Claude Code ask has.
        let ask = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"permission","tool":"Write","input":"/tmp/x.txt"}}"#,
        )
        .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        let dialog = events_from(&out);
        assert_eq!(dialog[0]["method"], "select");
        assert_eq!(dialog[0]["title"], "Write: /tmp/x.txt");
        assert_eq!(dialog[0]["options"], json!(permissions::OPTIONS));
        let id = dialog[0]["id"].as_str().unwrap().to_string();

        follow
            .answer_ask(
                &json!({"type": "extension_ui_response", "id": id, "value": "Always allow in this session"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["answer 7 Some(\"session\") None"]
        );

        // The same ask twice is one dialog.
        let mut out = Vec::new();
        follow.on_event(&ask, &mut out).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn a_question_lists_its_options_and_answers_by_number() {
        let (mut follow, calls) = follow(FakeHost::default());
        let mut out = Vec::new();
        let ask = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"question","text":"¿Seguimos?","options":["Sí","No"]}}"#,
        )
        .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        let dialog = events_from(&out);
        assert_eq!(dialog[0]["options"], json!(["Sí", "No"]));
        let id = dialog[0]["id"].as_str().unwrap().to_string();
        follow
            .answer_ask(
                &json!({"type": "extension_ui_response", "id": id, "value": "No"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec!["answer 7 Some(\"2\") None"]
        );
    }

    /// zanagsu: the bug this fixes: the host's ask for an `AskUserQuestion`
    /// said only "permission", and the app showed "Allow once / Always allow"
    /// whose second button answered option 2. The transcript's call is the
    /// question: every question and option, and the keys that answer it.
    #[test]
    fn an_ask_user_question_is_asked_whole_and_typed_back_exactly() {
        let transcript =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/ask-user-question.jsonl");
        let (mut follow, calls) = follow(FakeHost::watch(&transcript));
        let mut out = Vec::new();
        let ask = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"permission","text":"Claude needs your permission"}}"#,
        )
        .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        let first = events_from(&out).pop().unwrap();
        assert_eq!(first["method"], "select");
        assert_eq!(
            first["title"],
            "(1/2) Database: Which database should the service use?"
        );
        assert_eq!(first["options"][1], "SQLite — One file, no server");
        assert_ne!(first["options"], json!(permissions::OPTIONS));

        let answer = |id: &Value, value: &str, follow: &mut Follow| {
            let mut out = Vec::new();
            follow
                .answer_ask(
                    &json!({"type": "extension_ui_response", "id": id, "value": value}),
                    &mut out,
                )
                .unwrap();
            events_from(&out).pop()
        };
        let second = answer(&first["id"], "MySQL — The classic", &mut follow).unwrap();
        assert_eq!(
            second["title"],
            "(2/2) Features: Which features should ship first?"
        );
        // The host repeating its ask (or its notification) changes nothing.
        let mut repeat = Vec::new();
        let again = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"question","text":"x","options":["a"]}}"#,
        )
        .unwrap();
        follow.on_event(&again, &mut repeat).unwrap();
        assert!(repeat.is_empty(), "{}", String::from_utf8_lossy(&repeat));
        let second = answer(&second["id"], "[ ] Auth — Login and sessions", &mut follow).unwrap();
        let second = answer(
            &second["id"],
            "[ ] Billing — Plans and invoices",
            &mut follow,
        )
        .unwrap();
        assert!(
            calls.lock().unwrap().is_empty(),
            "nothing typed before the end"
        );
        assert!(answer(&second["id"], "Done", &mut follow).is_none());
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec![
                "keys 7 [\"3\"]",
                "keys 7 [\"1\"]",
                "keys 7 [\"4\"]",
                "keys 7 [\"down\"]",
                "keys 7 [\"down\"]",
                "keys 7 [\"down\"]",
                "keys 7 [\"down\"]",
                "keys 7 [\"down\"]",
                "keys 7 [\"enter\"]",
                "keys 7 [\"enter\"]",
            ]
        );
        // Answered: the same ask until the pane moves on opens nothing.
        let mut out = Vec::new();
        follow.on_event(&ask, &mut out).unwrap();
        assert!(out.is_empty());
    }

    /// zanagsu: the bug this fixes: zterm sets `ask` from the PreToolUse hook,
    /// before Claude Code writes the `tool_use` to the transcript. The tab
    /// showed the host's ask (both questions as the title, the first one's
    /// labels as the options) and its answer (`zterm answer N`) answered the
    /// first question only; the rest stayed open in the pane. The ask waits
    /// for the record and then asks every question.
    #[test]
    fn a_question_asked_before_its_record_waits_for_it_and_asks_whole() {
        let fixture = include_str!("../fixtures/ask-user-question.jsonl");
        let split = fixture
            .lines()
            .position(|line| line.contains(questions::TOOL))
            .unwrap();
        let lines: Vec<&str> = fixture.lines().collect();
        let dir = std::env::temp_dir().join(format!("gsg-qwait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let transcript = dir.join("session.jsonl");
        std::fs::write(&transcript, format!("{}\n", lines[..split].join("\n"))).unwrap();
        let (mut follow, _calls) = follow(FakeHost::watch(&transcript));
        let mut out = Vec::new();
        let ask = pane_host::parse_event(
            r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"question","tool":"AskUserQuestion","text":"Which database should the service use?\nWhich features should ship first?","options":["PostgreSQL","SQLite","MySQL"]}}"#,
        )
        .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        follow.ask_waiting_question(&mut out).unwrap();
        assert!(
            events_from(&out)
                .iter()
                .all(|event| event["type"] != "extension_ui_request"
                    || event["method"] == "setWidget"),
            "no dialog before the record: {}",
            String::from_utf8_lossy(&out)
        );
        // The host repeats its ask: still nothing.
        follow.on_event(&ask, &mut out).unwrap();
        // Claude Code writes the call; the next read asks it whole.
        std::fs::write(&transcript, format!("{}\n", lines[..=split].join("\n"))).unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        follow.ask_waiting_question(&mut out).unwrap();
        let dialogs: Vec<Value> = events_from(&out)
            .into_iter()
            .filter(|event| event["type"] == "extension_ui_request" && event["method"] == "select")
            .collect();
        assert_eq!(dialogs.len(), 1, "{}", String::from_utf8_lossy(&out));
        assert_eq!(
            dialogs[0]["title"],
            "(1/2) Database: Which database should the service use?"
        );
        // Asked once: the next loop turn and the host's repeat open nothing.
        let mut out = Vec::new();
        follow.ask_waiting_question(&mut out).unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        assert!(
            events_from(&out)
                .iter()
                .all(|event| event["method"] != "select"),
            "{}",
            String::from_utf8_lossy(&out)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// zanagsu: zterm read no ask off the screen of Claude Code's tabbed
    /// question dialog (its initial state said only `ask`): the tab showed
    /// "Working…" with no dialog. The transcript's pending call asks.
    #[test]
    fn an_ask_state_with_no_ask_still_asks_the_pending_question() {
        let transcript =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/ask-user-question.jsonl");
        let (mut follow, _calls) = follow(FakeHost::watch(&transcript));
        let mut out = Vec::new();
        let ask = pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"ask","initial":true}"#)
            .unwrap();
        follow.on_event(&ask, &mut out).unwrap();
        let first = events_from(&out).pop().unwrap();
        assert_eq!(first["method"], "select");
        assert_eq!(
            first["title"],
            "(1/2) Database: Which database should the service use?"
        );
    }

    #[test]
    fn a_host_that_cannot_answer_says_so_instead_of_pretending() {
        struct DeafHost;
        impl PaneHost for DeafHost {
            fn kind(&self) -> &'static str {
                "deaf"
            }
            fn session(&self) -> &str {
                "test"
            }
            fn list(&self) -> Result<Vec<PaneInfo>> {
                Ok(Vec::new())
            }
            fn events(&self, _panes: &[u64]) -> Result<EventStream> {
                Err(anyhow!("no events"))
            }
            fn send(&self, _pane: u64, _text: &str, _submit: bool) -> Result<()> {
                Ok(())
            }
            fn keys(&self, _pane: u64, _keys: &[&str]) -> Result<()> {
                Ok(())
            }
            fn answer(&self, _pane: u64, _choice: Option<&str>, _text: Option<&str>) -> Result<()> {
                Err(anyhow!("cannot answer"))
            }
            fn attach_command(&self, _pane: u64) -> Vec<String> {
                Vec::new()
            }
        }
        let mut follow = Follow::new(args::Options::default(), Box::new(DeafHost), 7);
        let mut out = Vec::new();
        follow.ask = Some((
            "gsg-ask-1".to_string(),
            Ask {
                kind: "permission".to_string(),
                ..Ask::default()
            },
        ));
        follow
            .answer_ask(
                &json!({"type": "extension_ui_response", "id": "gsg-ask-1", "value": "Allow once"}),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        assert_eq!(events[0]["method"], "notify");
        assert!(
            events[0]["message"]
                .as_str()
                .unwrap()
                .contains("cannot answer")
        );
    }

    /// The fixture a followed session's subagents and jobs are read from: the
    /// session's transcript beside its `subagents/` folder.
    fn desktop_fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/follow-desktop.jsonl")
    }

    /// A follow of the desktop fixture with every one of its records taken as
    /// new, the way a pane's turn writes them.
    fn followed_desktop() -> (Follow, Arc<Mutex<Vec<String>>>, Vec<Value>) {
        let (mut follow, calls) = follow(FakeHost::watch(&desktop_fixture()));
        // The tab opened on the history; these records are read as if they
        // arrived afterwards.
        follow.transcript_tail = Tail::default();
        follow.desktop = Desktop::default();
        follow.published.clear();
        follow.known_subagents.clear();
        follow.subagent_tails.clear();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        (follow, calls, events_from(&out))
    }

    #[test]
    fn a_call_keeps_only_the_arguments_its_result_is_read_against() {
        let write = json!({"file_path": "/x", "content": "a lot"});
        assert_eq!(super::kept_input("Write", &write), Value::Null);
        assert_eq!(
            super::kept_input("Bash", &json!({"command": "ls"})),
            Value::Null
        );
        let bash = json!({"command": "make", "description": "build", "run_in_background": true, "timeout": 9});
        assert_eq!(
            super::kept_input("Bash", &bash),
            json!({"command": "make", "description": "build", "run_in_background": true})
        );
        assert_eq!(
            super::kept_input("TaskStop", &json!({"task_id": "j1"})),
            json!({"task_id": "j1"})
        );
    }

    #[test]
    fn a_followed_session_serves_its_subagents_and_background_jobs() {
        let (mut follow, _, events) = followed_desktop();
        // The subagent's own file and its metadata are beside the transcript.
        let agents = follow
            .desktop
            .answer(&json!({"method": "list_subagents"}))
            .unwrap();
        let list = agents["agents"].as_array().expect("agents");
        assert_eq!(list.len(), 1, "{agents}");
        assert_eq!(list[0]["id"], "toolu_agent1");
        assert_eq!(list[0]["agent"], "general-purpose");
        assert_eq!(list[0]["status"], "done");
        assert_eq!(list[0]["lastStep"], "completed");
        assert_eq!(list[0]["model"], "claude-haiku-5-5");

        let thread = follow
            .desktop
            .answer(&json!({"method": "get_subagent_thread", "params": {"id": "toolu_agent1"}}))
            .unwrap();
        let items = thread["items"].as_array().expect("items");
        assert!(
            items
                .iter()
                .any(|item| item["kind"] == "tool" && item["name"] == "Bash"),
            "{thread}"
        );
        assert!(
            items
                .iter()
                .filter_map(|item| item["text"].as_str())
                .any(|text| text.contains("dos archivos")),
            "{thread}"
        );

        // The command that went to the background is the one job, not the
        // subagent's task.
        let jobs = follow
            .desktop
            .answer(&json!({"method": "list_jobs"}))
            .unwrap();
        let jobs = jobs["jobs"].as_array().expect("jobs");
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert_eq!(jobs[0]["id"], "job777");
        assert_eq!(jobs[0]["label"], "Run tests");
        assert_eq!(jobs[0]["status"], "done");
        assert_eq!(jobs[0]["exitCode"], 0);

        // And the app was told through the widget it reads, not only asked.
        let widgets: Vec<String> = events
            .iter()
            .filter(|event| event["method"] == "setWidget")
            .filter_map(|event| event["widgetLines"][0].as_str().map(str::to_string))
            .collect();
        assert!(
            widgets
                .iter()
                .any(|line| line.contains("\"event\":\"jobs_update\"")),
            "{widgets:?}"
        );
    }

    /// zanagsu: ⚡2 with nothing running. A job stopped with TaskStop gets no
    /// `task-notification`, only TaskStop's own result; a finished one whose
    /// notification Claude Code only queued (never taken into a turn) ended
    /// at that queue entry. Both read `running` for good.
    #[test]
    fn stopped_and_queued_jobs_end_and_only_the_live_one_runs() {
        let (mut follow, _) = follow(FakeHost::default());
        let mut out = Vec::new();
        let bash = |id: &str, desc: &str| {
            json!({"type": "assistant", "message": {"id": format!("m-{id}"), "role": "assistant", "content": [
                {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "sleep 99", "description": desc, "run_in_background": true}}
            ]}})
        };
        let started = |call: &str, task: &str| {
            json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": call, "content": format!("Command running in background with ID: {task}. Output is being written to: /tmp/{task}.output")}
            ]}})
        };
        for (call, task, desc) in [
            ("t-done", "jdone", "Gate done"),
            ("t-stop", "jstop", "Gate stopped"),
            ("t-live", "jlive", "Gate live"),
        ] {
            follow.record(&bash(call, desc), &mut out).unwrap();
            follow.record(&started(call, task), &mut out).unwrap();
        }
        // The finished one: only its queue entry.
        follow
            .record(
                &json!({"type": "queue-operation", "operation": "enqueue", "content": "<task-notification>\n<task-id>jdone</task-id>\n<tool-use-id>t-done</tool-use-id>\n<status>completed</status>\n<summary>Background command \"Gate done\" completed (exit code 0)</summary>\n</task-notification>"}),
                &mut out,
            )
            .unwrap();
        // The stopped one: TaskStop and its result.
        follow
            .record(
                &json!({"type": "assistant", "message": {"id": "m-stop", "role": "assistant", "content": [
                    {"type": "tool_use", "id": "t-kill", "name": "TaskStop", "input": {"task_id": "jstop"}}
                ]}}),
                &mut out,
            )
            .unwrap();
        follow
            .record(
                &json!({"type": "user", "message": {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t-kill", "content": "{\"message\":\"Successfully stopped task: jstop (sleep 99)\",\"task_id\":\"jstop\"}"}
                ]}, "toolUseResult": {"message": "Successfully stopped task: jstop (sleep 99)", "task_id": "jstop", "task_type": "local_bash"}}),
                &mut out,
            )
            .unwrap();
        let jobs = follow
            .desktop
            .answer(&json!({"method": "list_jobs"}))
            .unwrap();
        let status = |id: &str| {
            jobs["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|job| job["id"] == id)
                .map(|job| job["status"].as_str().unwrap_or_default().to_string())
        };
        assert_eq!(status("jdone").as_deref(), Some("done"), "{jobs}");
        assert_eq!(status("jstop").as_deref(), Some("cancelled"), "{jobs}");
        assert_eq!(status("jlive").as_deref(), Some("running"), "{jobs}");
        // A subagent's own job queued in the session's transcript is no job
        // of the session.
        follow
            .record(
                &json!({"type": "queue-operation", "operation": "enqueue", "content": "<task-notification>\n<task-id>jsub</task-id>\n<tool-use-id>t-other</tool-use-id>\n<status>completed</status>\n</task-notification>"}),
                &mut out,
            )
            .unwrap();
        let jobs = follow
            .desktop
            .answer(&json!({"method": "list_jobs"}))
            .unwrap();
        assert_eq!(jobs["jobs"].as_array().unwrap().len(), 3, "{jobs}");
    }

    #[test]
    fn the_desktop_channel_is_answered_without_typing_into_the_pane() {
        let (mut follow, calls, _) = followed_desktop();
        let mut out = Vec::new();
        follow
            .command(&json!({"id": "1", "type": "get_commands"}), &mut out)
            .unwrap();
        let events = events_from(&out);
        assert_eq!(events[0]["data"]["commands"][0]["name"], "gentle:desktop");

        // The capability gate: what a follower serves, and not the permission
        // mode, which belongs to Claude Code itself.
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "2", "type": "prompt", "message": "/gentle:desktop {\"requestId\": \"d-1\", \"method\": \"capabilities\"}"}),
                &mut out,
            )
            .unwrap();
        let events = events_from(&out);
        let record: Value =
            serde_json::from_str(events[1]["widgetLines"][0].as_str().unwrap()).unwrap();
        let methods = record["data"]["methods"].as_array().unwrap();
        assert!(methods.iter().any(|method| method == "list_subagents"));
        assert!(!methods.iter().any(|method| method == "set_permission_mode"));

        // A request for the lists goes out on the widget the app decodes.
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "3", "type": "prompt", "message": "/gentle:desktop {\"requestId\": \"d-2\", \"method\": \"list_jobs\"}"}),
                &mut out,
            )
            .unwrap();
        assert!(calls.lock().unwrap().is_empty(), "the pane never sees it");
        let events = events_from(&out);
        assert_eq!(events[0]["data"]["disposition"], "handled");
        assert_eq!(events[1]["method"], "setWidget");
        assert_eq!(events[1]["widgetKey"], desktop::WIDGET_KEY);
        let record: Value =
            serde_json::from_str(events[1]["widgetLines"][0].as_str().unwrap()).unwrap();
        assert_eq!(record["requestId"], "d-2");
        assert_eq!(record["ok"], true);
        assert_eq!(record["data"]["jobs"][0]["id"], "job777");
    }

    #[test]
    fn a_followed_tab_never_runs_claude_code() {
        // The mode is selected by the flag, and its history is the file's.
        let options = args::parse(
            ["--mode", "rpc", "--host", "zterm", "--follow-pane", "7"].map(str::to_string),
        );
        assert_eq!(options.follow_pane, Some(7));
        assert_eq!(options.host.as_deref(), Some("zterm"));
        assert!(
            records_of(&fixture()).len() > 5,
            "the fixture has filtered records too"
        );
    }

    #[test]
    fn a_pane_already_working_opens_a_working_tab() {
        let host = FakeHost {
            state: Some("working"),
            ..FakeHost::watch(&fixture())
        };
        let mut follow = Follow::new(args::Options::default(), Box::new(host), 7);
        let mut out = Vec::new();
        follow.seed_from_list(&mut out).unwrap();
        let events = events_from(&out);
        assert_eq!(of_type(&events, "agent_start").len(), 1, "{events:?}");
        assert_eq!(follow.state_object()["isStreaming"], true);
        // The host's own snapshot saying the same is not a second turn.
        let working =
            pane_host::parse_event(r#"{"ev":"state","pane":7,"state":"working","initial":true}"#)
                .unwrap();
        let mut out = Vec::new();
        follow.on_event(&working, &mut out).unwrap();
        assert!(of_type(&events_from(&out), "agent_start").is_empty());
        // The transcript's end of the turn ends it.
        let mut out = Vec::new();
        follow
            .record(
                &json!({"type": "system", "subtype": "turn_duration", "durationMs": 10}),
                &mut out,
            )
            .unwrap();
        assert_eq!(of_type(&events_from(&out), "agent_end").len(), 1);
    }

    /// A session copied into the test's own folder, cut where its job and
    /// subagent are still running: its first four records and the subagent's
    /// metadata without `finished`.
    fn running_session(name: &str) -> (PathBuf, PathBuf, Vec<String>) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let subagents = dir.join("session").join("subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        let source = desktop_fixture().with_extension("").join("subagents");
        std::fs::copy(
            source.join("agent-a1b2c3d4e5f6.jsonl"),
            subagents.join("agent-a1b2c3d4e5f6.jsonl"),
        )
        .unwrap();
        let mut meta: Value = serde_json::from_str(
            &std::fs::read_to_string(source.join("agent-a1b2c3d4e5f6.meta.json")).unwrap(),
        )
        .unwrap();
        meta.as_object_mut().unwrap().remove("finished");
        let meta_path = subagents.join("agent-a1b2c3d4e5f6.meta.json");
        std::fs::write(&meta_path, meta.to_string()).unwrap();
        let lines: Vec<String> = std::fs::read_to_string(desktop_fixture())
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        let transcript = dir.join("session.jsonl");
        std::fs::write(&transcript, lines[..4].join("\n") + "\n").unwrap();
        (transcript, meta_path, lines)
    }

    fn statuses(follow: &mut Follow) -> (Vec<String>, Vec<String>) {
        let of = |value: Value, key: &str| -> Vec<String> {
            value[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| format!("{}:{}", item["id"].as_str().unwrap_or(""), item["status"]))
                .collect()
        };
        let agents = follow
            .desktop
            .answer(&json!({"method": "list_subagents"}))
            .unwrap();
        let jobs = follow
            .desktop
            .answer(&json!({"method": "list_jobs"}))
            .unwrap();
        (of(agents, "agents"), of(jobs, "jobs"))
    }

    fn list_events(out: &[u8]) -> Vec<String> {
        events_from(out)
            .iter()
            .filter(|event| event["method"] == "setWidget")
            .filter_map(|event| event["widgetLines"][0].as_str())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|record| record["event"].as_str().map(str::to_string))
            .collect()
    }

    /// zanagsu: a subagent that finished long before the tab opened ends when
    /// its transcript was last written, not when the tab read it: "now" made
    /// the strip show every past subagent of the session, with hours-long
    /// times, each time a tab opened (bug 02/12).
    #[test]
    fn a_subagent_finished_before_the_tab_keeps_its_own_end() {
        let (transcript, meta_path, _) = running_session("follow-finished-before");
        let mut meta: Value =
            serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
        meta["finished"] = json!(true);
        std::fs::write(&meta_path, meta.to_string()).unwrap();
        // A background subagent also leaves its end in the session's own
        // transcript: the task-notification Claude Code absorbed into a turn.
        let note = format!(
            "<task-notification>\n<task-id>a1b2c3d4e5f6</task-id>\n<tool-use-id>{}</tool-use-id>\n<status>completed</status>\n<summary>Agent finished</summary>\n</task-notification>",
            meta["toolUseId"].as_str().unwrap()
        );
        let absorbed = json!({
            "type": "attachment",
            "timestamp": "2026-01-01T00:00:00.000Z",
            "attachment": {"type": "queued_command", "commandMode": "task-notification", "prompt": note},
        });
        let mut history = std::fs::read_to_string(&transcript).unwrap();
        history.push_str(&format!("{absorbed}\n"));
        std::fs::write(&transcript, history).unwrap();
        let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        for name in ["agent-a1b2c3d4e5f6.jsonl", "agent-a1b2c3d4e5f6.meta.json"] {
            std::fs::File::options()
                .write(true)
                .open(meta_path.with_file_name(name))
                .unwrap()
                .set_modified(two_hours_ago)
                .unwrap();
        }
        let (mut follow, _) = follow(FakeHost::watch(&transcript));
        let agents = follow
            .desktop
            .answer(&json!({"method": "list_subagents"}))
            .unwrap();
        let agent = &agents["agents"][0];
        assert_eq!(agent["status"], "done", "{agents}");
        let ended = agent["endedAt"].as_u64().expect("endedAt");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!(
            now - ended > 3_600_000,
            "ended {} s ago: {agents}",
            (now - ended) / 1000
        );
        let _ = std::fs::remove_dir_all(transcript.parent().unwrap());
    }

    #[test]
    fn work_started_before_the_tab_is_listed_and_followed_to_its_end() {
        let (transcript, meta, lines) = running_session("follow-running");
        let (mut follow, _) = follow(FakeHost::watch(&transcript));
        // Opened mid-run: the subagent and the job the history started are
        // listed, both still running.
        let (agents, jobs) = statuses(&mut follow);
        assert_eq!(agents, vec!["toolu_agent1:\"running\"".to_string()]);
        assert_eq!(jobs, vec!["job777:\"running\"".to_string()]);

        // The job's notification lands mid-turn, the way Claude Code files it
        // then: queued, absorbed as an attachment and taken off the queue.
        // The job is done, the app is told, and nothing counts as queued.
        let note: Value = serde_json::from_str(&lines[5]).unwrap();
        let text = note["message"]["content"].as_str().unwrap().to_string();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap();
        for record in [
            json!({"type": "queue-operation", "operation": "enqueue", "content": text}),
            json!({"type": "attachment", "isSidechain": false, "attachment": {
                "type": "queued_command", "prompt": text,
                "commandMode": "task-notification",
                "origin": {"kind": "task-notification"},
            }}),
            json!({"type": "queue-operation", "operation": "remove", "content": text,
                "reason": "absorbed_mid_turn"}),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        assert!(of_type(&events_from(&out), "queue_update").is_empty());
        let (_, jobs) = statuses(&mut follow);
        assert_eq!(jobs, vec!["job777:\"done\"".to_string()]);
        assert!(list_events(&out).contains(&"jobs_update".to_string()));

        // The subagent's metadata says it finished: done, and told.
        let mut finished: Value =
            serde_json::from_str(&std::fs::read_to_string(&meta).unwrap()).unwrap();
        finished["finished"] = json!(true);
        std::fs::write(&meta, finished.to_string()).unwrap();
        let mut out = Vec::new();
        follow.tail(&mut out).unwrap();
        let (agents, _) = statuses(&mut follow);
        assert_eq!(agents, vec!["toolu_agent1:\"done\"".to_string()]);
        assert!(list_events(&out).contains(&"agents_update".to_string()));
    }
    #[test]
    fn the_pane_effort_reaches_the_tab_and_its_level_is_typed_as_effort() {
        let host = FakeHost::default();
        let screen = host.screen.clone();
        *screen.lock().unwrap() =
            "› draft\n main ±1 │ BYPASS        claude-opus-5-5 · xhigh │ $0.000".to_string();
        let (mut follow, calls) = follow(host);
        let mut out = Vec::new();
        // Pane to tab: an assistant record carries Claude Code's effort.
        follow
            .record(
                &json!({"type": "assistant", "effort": "xhigh", "message": {"id": "e1", "role": "assistant", "content": []}}),
                &mut out,
            )
            .unwrap();
        assert_eq!(follow.state_object()["thinkingLevel"], "xhigh");
        assert_eq!(follow.model_object()["reasoning"], true);
        let events = events_from(&out);
        let changed = of_type(&events, "thinking_level_changed");
        assert_eq!(changed.last().unwrap()["level"], "xhigh", "{events:?}");

        // Tab to pane: alt+n the shortest way round, nothing typed.
        calls.lock().unwrap().clear();
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "2", "type": "set_thinking_level", "level": "low"}),
                &mut out,
            )
            .unwrap();
        assert_eq!(
            calls.lock().unwrap().clone(),
            vec![r#"keys 7 ["alt+n"]"#, r#"keys 7 ["alt+n"]"#]
        );
        assert_eq!(follow.state_object()["thinkingLevel"], "low");
        // Pane to tab: alt+n in the pane moves the footer, and tick reads it.
        *screen.lock().unwrap() =
            "› draft\n main ±1 │ BYPASS        claude-opus-5-5 · medium │ $0.000".to_string();
        follow.effort_read = None;
        let mut out = Vec::new();
        follow.tick(&mut out).unwrap();
        assert_eq!(follow.state_object()["thinkingLevel"], "medium");
        let mut out = Vec::new();
        follow
            .command(
                &json!({"id": "3", "type": "get_available_thinking_levels"}),
                &mut out,
            )
            .unwrap();
        let answer = events_from(&out);
        assert_eq!(
            answer[0]["data"]["levels"],
            json!(["low", "medium", "high", "xhigh", "max"])
        );
    }
}

#[cfg(test)]
#[path = "follow_replay.rs"]
mod replay;

/// zanagsu: a prompt error the app gets as `fail_error`, in the prompt trace.
fn trace_error(pane: u64, stage: &str, error: &str) {
    pane_host::trace::event("bridge", pane, "error", json!({"stage": stage, "error": error}));
}

/// zanagsu: a host step's outcome in the prompt trace, its error if any.
fn trace_result<T>(pane: u64, step: &str, result: &Result<T>) {
    let error = result.as_ref().err().map(|error| format!("{error:#}"));
    pane_host::trace::event(
        "bridge",
        pane,
        step,
        json!({"ok": error.is_none(), "error": error}),
    );
}

/// At most `max` characters of `text`, an ellipsis past them.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}
