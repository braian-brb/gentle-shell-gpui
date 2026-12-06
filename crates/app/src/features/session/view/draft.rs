//! zanagsu: the composer's draft and the input box of the Claude Code pane a
//! tab follows, as one (ZANAGSU.md, patch 14).
//!
//! While the tab is on screen, that pane's box is read every [`READ_EVERY`]
//! and shown in the composer, and what the person writes in the composer is
//! typed into the box once they stop for [`TYPING_PAUSE`]. Both run on threads
//! of their own: `zterm read`, `keys` and `send` are processes, and a slow one
//! must not hold a frame. Nothing is ever submitted from here — the push types
//! into the box, it never presses Enter. A prompt sent from the composer is
//! submitted by the bridge, which only presses Enter when the box already
//! holds it; so a prompt sent while a push is on its way waits for that push.
//!
//! The person's text in the pane is never wiped from here: a push only types
//! into a box that still holds what this side last saw ([`takes_push`]). A box
//! somebody wrote in since — the person, in zterm — wins, and the composer
//! takes its text instead of typing over it. A share that just started knows
//! nothing about the box, so it never pushes before its first read either.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use gpui_kit::component::input::Position;
use gpui_kit::*;
use pane_host::PaneHost;

use super::SessionView;
use crate::features::session::ZtermFollow;
use crate::features::session::attachments::Attachment;
use crate::shared::language;

/// How often the pane's box is read while the tab is on screen.
const READ_EVERY: Duration = Duration::from_millis(150);
/// How long the typing here has to pause before it is typed in the pane.
const TYPING_PAUSE: Duration = Duration::from_millis(40);
/// How long after that a read is still the person's own: a read asked for
/// while they were typing says nothing about the box any more.
const READ_GRACE: Duration = Duration::from_millis(300);
/// How long after a push lands a read is still the box before it.
const PUSH_GRACE: Duration = Duration::from_millis(250);
/// The step the window applies what the threads reported at.
const TICK: Duration = Duration::from_millis(30);
/// The longest the prompts held for a push wait on it once the share stops.
/// zanagsu: only a hung zterm reaches it. At 1 s a slow push (two rounds of
/// clearing, a loaded machine) was still typing when the bridge pressed
/// Enter, and the box got the prompt back; a push that lands, or a push
/// thread that is gone, ends the wait at once.
const HELD_WAIT: Duration = Duration::from_secs(10);
/// How many times the push thread looks at a box that is not what this side
/// last saw before it takes it as somebody else's: Claude Code draws a push a
/// few ms after it lands, so a box read right then still shows the one before.
const SETTLE_READS: u32 = 6;
const SETTLE_STEP: Duration = Duration::from_millis(25);
/// How many of the boxes this side knew it remembers ([`DraftShare::knew`]).
const SEEN: usize = 16;
/// zanagsu: how long the prompt just sent still hides the box once the tab
/// is idle: a box showing it later is Claude Code giving it back (the turn
/// was stopped before it answered), a draft again. While the prompt is in
/// flight it hides the box up to [`SENT_HOLD`].
const SENT_GRACE: Duration = Duration::from_millis(1500);
const SENT_HOLD: Duration = Duration::from_secs(30);
/// zanagsu: how many reads in a row must find the box empty before the
/// bridge counts as done with it (it empties the box before typing a prompt
/// that is not there, and a read may fall right in between).
const SENT_EMPTY_READS: u32 = 2;

/// The box and a text as one draft: the box is read off the screen, where a
/// trailing space does not show, so it never counts as a difference.
/// zanagsu: nor does the kind of break between two words: a line the person
/// broke near the box's edge reads as a wrapped one (a space), and the
/// composer lost its line break to that read (or every push found the box
/// "changed" and gave up). The same words in the same order are one draft.
fn same(a: &str, b: &str) -> bool {
    a.trim_end() == b.trim_end() || a.split_whitespace().eq(b.split_whitespace())
}
/// zanagsu: a `draft-trace:` line on stderr under `GSG_DRAFT_TRACE` (the
/// e2e read the share's steps off the log).
fn trace(line: std::fmt::Arguments) {
    if std::env::var_os("GSG_DRAFT_TRACE").is_some() {
        eprintln!("draft-trace: {line}");
    }
}
/// A box showing a long paste shows this, not the text it holds.
const PASTE_TOKEN: &str = "[Pasted text #";

/// What the share's threads report to the window.
enum Msg {
    /// The pane's box, under the push count it was read with, and the images
    /// pasted in it with their `[Image #N]` numbers, in the box's order.
    Read(Option<String>, u64, Vec<(usize, Attachment)>),
    /// A push landed: reads asked for before it are stale. It carries the text
    /// the box holds now, `None` when the pane took nothing.
    Pushed(Option<String>),
    /// The box was not what this side last saw, so the push never went: the
    /// box is as it is now and its text wins over the composer's.
    BoxWins(Option<String>),
}

/// What the push thread types into the pane, and the box it must find to do
/// it: the box as this side last saw it.
struct Push {
    text: String,
    known: Option<String>,
}

/// Whether a push still owns the box: only while the box holds exactly what
/// this side last saw. Anything else means somebody wrote in the pane (the
/// person, in zterm), and their text wins — the desktop never empties or
/// replaces it. A box this side never read, or one it cannot read now, takes
/// no push either.
fn takes_push(box_now: Option<&str>, known: Option<&str>) -> bool {
    match (box_now, known) {
        (Some(box_now), Some(known)) => same(box_now, known),
        _ => false,
    }
}

/// zanagsu: a read of the box while this side knows nothing of it yet (a
/// share that just started, or a push that lost track of it): whether the
/// read is learned as what the box holds, and if so whether the composer is
/// pushed to it (`Some(push)`); `None` leaves it to the ordinary path.
/// The box is learned when it holds nothing this side could wipe: empty, a
/// text this side knew, or what the composer already shows. That holds also
/// while the composer owns the draft (`owns`: it has the keyboard in the
/// active window): skipped then, a desktop opened with the composer focused
/// never learned the box, and nothing typed in it ever reached the pane.
fn first_read(owns: bool, edited: bool, composer: &str, text: &str, knew: bool) -> Option<bool> {
    let safe = text.trim().is_empty() || knew || same(composer, text);
    if !(owns || edited) || !safe {
        return None;
    }
    // Only a composer touched by hand is pushed: one kept from before (a
    // draft already sent from zterm, say) would come back into its box.
    Some(edited && !same(composer, text))
}

/// The composer's draft and the followed pane's input box as one.
#[derive(Default)]
pub(in crate::features::session) struct DraftShare {
    /// The box as this side last saw it: what the composer shows, or what was
    /// pushed into it.
    known: Option<String>,
    /// When the person last touched the composer by hand.
    typed_at: Option<Instant>,
    /// A push is on its way to the pane.
    pushing: bool,
    /// When the last push landed: Claude Code draws it a little later, so a
    /// read right after still shows the box before it.
    pushed_at: Option<Instant>,
    /// Counts the pushes: a read asked for before the last one is stale.
    epoch: Arc<AtomicU64>,
    /// What the threads report.
    rx: Option<Receiver<Msg>>,
    /// What the push thread types into the pane.
    pushes: Option<Sender<Push>>,
    /// Applies the above while the tab is on screen.
    task: Option<Task<()>>,
    /// The pane this share speaks to.
    pane: Option<u64>,
    /// The last prompt sent from here, as the box held it and as the bridge
    /// types it (with the attached files' paths): a read still showing it in
    /// the box is the box before the bridge pressed Enter, not a draft to
    /// bring back.
    sent: Vec<String>,
    /// zanagsu: when `sent` was last filled, and how many reads in a row
    /// found the box empty since.
    sent_at: Option<Instant>,
    sent_empty_reads: u32,
    /// zanagsu: reads in a row that found the box empty while the person
    /// types: one alone can be a redraw (a resize), so the box's old text
    /// leaves the composer only at SENT_EMPTY_READS (revisor).
    typing_empty_reads: u32,
    /// zanagsu: `sent` and when, kept for the pane when the share stops: a
    /// tab hidden and shown again before the bridge pressed Enter read the
    /// prompt in the box as a draft and put it back in the composer (sent
    /// twice with another Enter).
    kept_sent: Option<(u64, Vec<String>, Option<Instant>)>,
    /// zanagsu: the box as the newest read found it, whoever owns the draft.
    last_read: Option<String>,
    /// The prompts sent while a push was on its way, in order: they go when
    /// the push lands, so the bridge never types into a box the push is still
    /// filling, or when the share stops (never dropped with it).
    held: Vec<(String, Vec<Attachment>)>,
    /// The person changed the composer by hand since a push last carried it
    /// to the box (reset with the share: a share that just started lets the
    /// box win over a stale composer).
    edited: bool,
    /// What this side last knew the box to hold, newest last: a box that
    /// shows one of them (or a cut of one) is Claude Code drawing late, not
    /// somebody writing in the pane.
    seen: std::collections::VecDeque<String>,
    /// The `[Image #N]` number of each of the box's images (`box_images`),
    /// in the same order: what the composer's tokens are matched by.
    box_numbers: Vec<usize>,
    /// zanagsu: the last reason a push did not go, traced once per change.
    push_skip: Option<&'static str>,
}

impl DraftShare {
    /// The person is typing here: their text wins over any read.
    fn typing(&self) -> bool {
        self.typed_at
            .is_some_and(|at| at.elapsed() < TYPING_PAUSE + READ_GRACE)
    }

    /// The box holds `text` now, as this side knows it.
    fn know(&mut self, text: String) {
        if self.seen.back() != Some(&text) {
            if self.seen.len() == SEEN {
                self.seen.pop_front();
            }
            self.seen.push_back(text.clone());
        }
        self.known = Some(text);
    }

    /// zanagsu: the prompts held for a push, taken out (a reload parks them
    /// and the new build sends them, [`SessionView::send_held`]).
    pub(in crate::features::session) fn take_held(&mut self) -> Vec<(String, Vec<Attachment>)> {
        std::mem::take(&mut self.held)
    }

    /// zanagsu: the share stops: `sent` stays with the pane it went to.
    fn reset(&mut self, task: Option<Task<()>>) {
        let kept = match self.pane {
            Some(pane) if !self.sent.is_empty() => {
                Some((pane, std::mem::take(&mut self.sent), self.sent_at))
            }
            _ => self.kept_sent.take(),
        };
        *self = DraftShare {
            task,
            kept_sent: kept,
            ..DraftShare::default()
        };
    }

    /// zanagsu: whether the prompt just sent still hides the box, after the
    /// read `draft`: until the bridge is done with the box (it reads empty a
    /// few times in a row) or the tab went idle without it (Claude Code
    /// gave the prompt back to its box: a draft again). Pushes wait for it
    /// meanwhile: one typed into the box while the bridge empties and types
    /// it mixed the two, or was wiped.
    fn sent_settles(&mut self, draft: Option<&str>, busy: bool) {
        if self.sent.is_empty() {
            return;
        }
        match draft {
            Some(text) if text.trim().is_empty() => self.sent_empty_reads += 1,
            Some(_) => self.sent_empty_reads = 0,
            None => {}
        }
        let age = self.sent_at.map_or(SENT_HOLD, |at| at.elapsed());
        if self.sent_empty_reads >= SENT_EMPTY_READS
            || age >= SENT_HOLD
            || (!busy && age >= SENT_GRACE)
        {
            self.sent.clear();
            self.sent_at = None;
            self.sent_empty_reads = 0;
        }
    }

    /// Whether a box showing `text` is one this side knew (or one Claude Code
    /// has not finished erasing): anything else is somebody else's text.
    fn knew(&self, text: &str) -> bool {
        let text = text.trim_end();
        self.seen
            .iter()
            .any(|seen| same(seen, text) || (!text.is_empty() && seen.starts_with(text)))
    }
}

impl SessionView {
    /// The tab came on screen, or left it: the draft is shared with the pane
    /// this tab follows only while it is the one shown.
    pub(in crate::features::session) fn draft_visibility(
        &mut self,
        shown: bool,
        cx: &mut Context<Self>,
    ) {
        if !shown {
            self.draft_stop(cx);
            return;
        }
        let Some(follow) = self.follow.clone().filter(|follow| follow.share_draft) else {
            return;
        };
        if self.draft.pane.is_some() {
            return;
        }
        // What the threads report is applied with the window at hand.
        self.in_window(cx, move |this, window, cx| {
            this.draft_start(&follow, window, cx);
        });
    }

    /// Read and push the draft of `follow.pane` until the tab leaves the
    /// screen or the tab stops following it.
    fn draft_start(&mut self, follow: &ZtermFollow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.web_shown || self.draft.pane.is_some() {
            return;
        }
        let Ok(host) = pane_host::from_config(&follow.host, &follow.session) else {
            return;
        };
        let host: Arc<dyn PaneHost> = Arc::from(host);
        let pane = follow.pane;
        let (tx, rx) = std::sync::mpsc::channel();
        let (pushes, push_rx) = std::sync::mpsc::channel::<Push>();
        self.draft.rx = Some(rx);
        self.draft.pushes = Some(pushes);
        self.draft.pane = Some(pane);
        if let Some((kept, sent, at)) = self.draft.kept_sent.take()
            && kept == pane
        {
            self.draft.sent = sent;
            self.draft.sent_at = at;
        }
        self.draft.epoch = Arc::new(AtomicU64::new(0));
        let epoch = self.draft.epoch.clone();
        // The reads.
        let reads = tx.clone();
        let reader = host.clone();
        let read_epoch = epoch.clone();
        std::thread::spawn(move || {
            let mut known = Pasted::default();
            let zterm = reader.kind() == pane_host::zterm::KIND;
            loop {
                let seen = read_epoch.load(Ordering::SeqCst);
                // zanagsu: zterm's screen is read once: the draft and the
                // images pasted in it (a `[Image #N]` there and a file
                // paste-thumbs saved; the composer shows that file).
                let screen = if zterm { reader.screen(pane) } else { None };
                let draft = match screen.as_deref() {
                    Some(screen) => pane_host::draft_from_screen(screen),
                    None if zterm => None,
                    None => reader.draft(pane),
                };
                let images = match (draft.as_deref(), screen.as_deref()) {
                    (Some(text), Some(screen)) if text.contains("[Image #") => {
                        box_images(screen, text, &mut known)
                    }
                    _ => Vec::new(),
                };
                if reads.send(Msg::Read(draft, seen, images)).is_err() {
                    return;
                }
                std::thread::sleep(READ_EVERY);
            }
        });
        // The pushes, one at a time and in order: the box is emptied with
        // Claude Code's own key and the text is typed in, never submitted. The
        // box is read here first: a push only goes while it still holds what
        // this side last saw, so nothing the person wrote in zterm is wiped.
        std::thread::spawn(move || {
            while let Ok(push) = push_rx.recv() {
                let mut now = host.draft(pane);
                for _ in 0..SETTLE_READS {
                    if takes_push(now.as_deref(), push.known.as_deref()) {
                        break;
                    }
                    std::thread::sleep(SETTLE_STEP);
                    now = host.draft(pane);
                }
                if !takes_push(now.as_deref(), push.known.as_deref()) {
                    trace(format_args!(
                        "push {:?} over {:?}: box wins {now:?}",
                        push.text, push.known
                    ));
                    pane_host::trace::event(
                        "app",
                        pane,
                        "push_box_wins",
                        serde_json::json!({
                            "text": push.text,
                            "known": push.known,
                            "box": now,
                        }),
                    );
                    epoch.fetch_add(1, Ordering::SeqCst);
                    if tx.send(Msg::BoxWins(now)).is_err() {
                        return;
                    }
                    continue;
                }
                // Only the difference is typed: the end typed on, or erased.
                let from = push.known.as_deref().unwrap_or_default();
                let edited = host.edit_draft(pane, from, &push.text);
                if let Err(error) = &edited {
                    pane_host::trace::event(
                        "app",
                        pane,
                        "push_error",
                        serde_json::json!({
                            "text": push.text,
                            "known": push.known,
                            "box": now,
                            "error": format!("{error:#}"),
                        }),
                    );
                }
                let typed = edited.is_ok();
                trace(format_args!(
                    "push {:?} over {from:?} (box {now:?}): typed {typed}",
                    push.text
                ));
                epoch.fetch_add(1, Ordering::SeqCst);
                let text = typed.then_some(push.text);
                if tx.send(Msg::Pushed(text)).is_err() {
                    return;
                }
            }
        });
        self.draft.task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let Ok(open) = this.update_in(cx, |this, window, cx| this.draft_tick(window, cx))
                else {
                    break;
                };
                if !open {
                    break;
                }
            }
        }));
    }

    /// Stop sharing: the tab left the screen, or the pane is gone. The task and
    /// the threads go with it.
    fn draft_stop(&mut self, cx: &mut Context<Self>) {
        self.draft_release(cx);
        self.draft.reset(None);
        self.box_images.clear();
    }

    /// The same, from inside the task that applies the share: dropping that
    /// task there would cancel it while it runs, so `draft_tick`'s `false` ends
    /// the loop instead and only the task handle stays.
    fn draft_end(&mut self, cx: &mut Context<Self>) {
        self.draft_release(cx);
        let task = self.draft.task.take();
        self.draft.reset(task);
        self.box_images.clear();
    }

    /// The prompts held for a push go now: the push landed, or the share is
    /// stopping (the tab left the screen, the pane changed) and nothing else
    /// would send them. A push still on its way when the share stops goes on
    /// typing in the box: the prompts wait for it (the push thread counts
    /// it in `epoch` when it lands), or the bridge would press Enter and the
    /// push leave the prompt typed in the box again.
    fn draft_release(&mut self, cx: &mut Context<Self>) {
        let held = std::mem::take(&mut self.draft.held);
        if held.is_empty() {
            return;
        }
        if !self.draft.pushing {
            self.send_held(held, cx);
            return;
        }
        let epoch = self.draft.epoch.clone();
        let from = epoch.load(Ordering::SeqCst);
        cx.spawn(async move |this, cx| {
            let since = Instant::now();
            while epoch.load(Ordering::SeqCst) == from && since.elapsed() < HELD_WAIT {
                cx.background_executor().timer(TICK).await;
            }
            let _ = this.update(cx, |this, cx| this.send_held(held, cx));
        })
        .detach();
    }

    /// Send the prompts that were held, in order.
    pub(in crate::features::session) fn send_held(
        &mut self,
        held: Vec<(String, Vec<Attachment>)>,
        cx: &mut Context<Self>,
    ) {
        for (message, images) in held {
            // A held `!cmd`: no images, and Claude Code takes a leading `!` as
            // its bash mode however it was typed.
            if images.is_empty() && message.starts_with('!') {
                self.send_bang(message, cx);
            } else {
                self.send_prompt_with(message, images, cx);
            }
        }
    }

    /// zanagsu: the images the box holds now. A composer that is the box
    /// takes them as chips again (a read that found the image before its file
    /// showed `[Image #1]` as text).
    fn draft_box_images(
        &mut self,
        is_box: bool,
        images: Vec<(usize, Attachment)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A composer holding its own images or pastes is the draft: the box's
        // images were taken into it already (or are not its own).
        if !is_box || self.has_local_tokens() {
            return;
        }
        let numbers: Vec<usize> = images.iter().map(|(n, _)| *n).collect();
        let keys = |list: &[Attachment]| list.iter().map(|image| image.key).collect::<Vec<_>>();
        let images: Vec<Attachment> = images.into_iter().map(|(_, image)| image).collect();
        if keys(&images) == keys(&self.box_images) && numbers == self.draft.box_numbers {
            return;
        }
        self.box_images = images;
        self.draft.box_numbers = numbers;
        if std::env::var_os("GSG_DRAFT_TRACE").is_some() {
            eprintln!("draft-trace: box images {}", self.box_images.len());
        }
        let composer = self.composer.read(cx).value().to_string();
        if self
            .draft
            .known
            .as_deref()
            .is_some_and(|known| same(known, &composer))
            && !self.composer_owns(window)
        {
            self.set_composer(&composer, window, cx);
        }
        cx.notify();
    }

    /// Apply what the share's threads reported; `false` when the share ended.
    fn draft_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pane) = self.draft.pane else {
            return false;
        };
        if !self.web_shown || self.follow.as_ref().map(|follow| follow.pane) != Some(pane) {
            self.draft_end(cx);
            return false;
        }
        let mut reads: Vec<(Option<String>, u64, Vec<(usize, Attachment)>)> = Vec::new();
        let mut pushed: Option<Option<String>> = None;
        let mut box_wins = None;
        let mut open = true;
        if let Some(rx) = self.draft.rx.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(Msg::Read(draft, seen, images)) => reads.push((draft, seen, images)),
                    Ok(Msg::Pushed(text)) => pushed = Some(text),
                    Ok(Msg::BoxWins(draft)) => {
                        pushed = Some(None);
                        box_wins = Some(draft);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        open = false;
                        break;
                    }
                }
            }
        }
        if let Some(pushed) = pushed {
            self.draft.pushing = false;
            self.draft.pushed_at = Some(Instant::now());
            // What the box holds now is what was typed into it.
            match pushed {
                Some(text) => {
                    self.draft.edited = false;
                    self.draft.know(text);
                }
                None => self.draft.known = None,
            }
            self.draft_release(cx);
        }
        if let Some(draft) = box_wins {
            // The person's text in the pane is the draft: the composer takes
            // it, whether or not they were typing here.
            self.draft_take(draft, window, cx);
        }
        // The newest read no push has made stale.
        let epoch = self.draft.epoch.load(Ordering::SeqCst);
        if let Some((draft, _, images)) = reads
            .into_iter()
            .filter(|(_, seen, _)| *seen >= epoch)
            .next_back()
        {
            if draft != self.draft.last_read {
                trace(format_args!("read {draft:?} known {:?}", self.draft.known));
            }
            let busy = self.busy();
            self.draft.sent_settles(draft.as_deref(), busy);
            self.draft.last_read = draft.clone();
            self.draft_box_images(draft.is_some(), images, window, cx);
            self.draft_apply(draft, window, cx);
        }
        self.draft_push(cx);
        if !open {
            // The push thread is gone: a held prompt still goes, at once —
            // no push of it can land any more (zanagsu: it waited the whole
            // HELD_WAIT for one).
            self.draft.pushing = false;
            self.draft_end(cx);
        }
        open
    }

    /// Show the pane's box here: never over what the person is typing, and
    /// never over their text with a read a push has made stale.
    fn draft_apply(&mut self, draft: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.pushing
            || self
                .draft
                .pushed_at
                .is_some_and(|at| at.elapsed() < PUSH_GRACE)
        {
            return;
        }
        // Every applied read counts toward an emptied box, typing or not (a
        // stale count never survives): only reads in a row where the box's
        // old text would leave the composer.
        let emptied = if self.draft.sent.is_empty() {
            let composer = self.composer.read(cx).value().to_string();
            draft
                .as_deref()
                .and_then(|text| emptied_under_typing(self.draft.known.as_deref(), text, &composer))
        } else {
            None
        };
        self.draft.typing_empty_reads = if emptied.is_some() {
            self.draft.typing_empty_reads + 1
        } else {
            0
        };
        if self.draft.typing() {
            // zanagsu: the box was submitted or emptied in the pane (`/clear`
            // and Enter there) and the person started typing here before the
            // empty box was read: the box's old text is gone from the
            // composer, what they typed after it stays. Kept, it went out
            // with the next prompt («/clearresponde…», e2e-hot-follow 5).
            if self.draft.typing_empty_reads >= SENT_EMPTY_READS
                && let Some(rest) = emptied
            {
                self.draft.typing_empty_reads = 0;
                self.draft_drop_emptied(rest, window, cx);
            }
            return;
        }
        let owns = self.composer_owns(window);
        let composer = self.composer.read(cx).value().to_string();
        // A screen that is not the box says nothing: the composer stays.
        let Some(text) = draft else {
            return;
        };
        if shows_sent(&self.draft.sent, &text) {
            return;
        }
        // zanagsu: a paste token while a prompt just went is the bridge
        // pasting it (a prompt of several lines): not a draft.
        if !self.draft.sent.is_empty() && text.contains(PASTE_TOKEN) {
            return;
        }
        if self
            .draft
            .known
            .as_deref()
            .is_some_and(|known| same(known, &text))
        {
            return;
        }
        // The pane's box only replaces a composer this side has not changed
        // since the last time the two agreed: the person's own text is never
        // overwritten or wiped by a read.
        // A share that just started (nothing seen yet) takes a box that holds
        // text: what was written in zterm wins over a stale composer.
        // This side lost track of the box (a push found it hidden or unread)
        // while the person was typing here: their text is the draft. The box
        // is only what this side knows now, and the composer goes to it —
        // when the box came back empty or as this side knew it. Text this
        // side never saw was written in zterm meanwhile (the person answered
        // the dialog there and typed on): it wins below, as any box does.
        // zanagsu: the same while the composer owns the draft (see
        // `first_read`): the box is learned, the composer never replaced.
        if self.draft.known.is_none()
            && let Some(push) = first_read(
                owns,
                self.draft.edited,
                &composer,
                &text,
                self.draft.knew(&text),
            )
        {
            self.draft.know(text);
            if push {
                self.draft.typed_at = Some(Instant::now());
            }
            return;
        }
        // A read never replaces a composer that owns the draft.
        if owns {
            return;
        }
        let untouched = composer.is_empty()
            || self
                .draft
                .known
                .as_deref()
                .is_some_and(|known| same(known, &composer))
            || (self.draft.known.is_none() && !text.is_empty());
        self.draft.know(text.clone());
        // zanagsu: a box holding a long paste shows its token, and the
        // composer shows that token as text, as the box does: kept out, the
        // next push typed the composer over the box with Ctrl+U and the paste
        // written in zterm was gone. Sent as is, the bridge finds the box
        // holding the prompt and only presses Enter: the paste goes whole.
        if untouched && !same(&composer, &text) {
            self.draft_replaces(&composer, &text, cx);
            self.set_composer(&text, window, cx);
        }
    }

    /// The pane's box wins the draft: the composer takes it and nothing is
    /// typed into the pane. The person's own text in the box is never wiped by
    /// a composer this side was about to push.
    fn draft_take(&mut self, draft: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.pushing = false;
        self.draft.typed_at = None;
        let Some(text) = draft else {
            // No box on screen (a dialog, the welcome): nothing to take.
            return;
        };
        // The box still shows the prompt just sent (the bridge has not pressed
        // Enter yet): that is no draft to take. The push is tried again later.
        if shows_sent(&self.draft.sent, &text)
            || (!self.draft.sent.is_empty() && text.contains(PASTE_TOKEN))
        {
            self.draft.typed_at = Some(Instant::now());
            return;
        }
        if self
            .draft
            .known
            .as_deref()
            .is_some_and(|known| same(known, &text))
        {
            return;
        }
        // The person is editing here (the composer has the keyboard, or holds
        // images or pastes only this side knows) and the box is one this side
        // knew, drawn late: the composer is the draft and goes again from what
        // the box holds now. A box with text this side never saw is somebody
        // writing in zterm meanwhile: it wins below, even over the keyboard,
        // or the next push would erase it.
        if self.composer_owns(window) && (self.has_local_tokens() || self.draft.knew(&text)) {
            self.draft.know(text);
            self.draft.typed_at = Some(Instant::now());
            return;
        }
        // A box that is the start of the composer is a push Claude Code has not
        // drawn yet (or the one before it), not somebody else's text: the rest
        // goes again from what the box holds.
        let composer = self.composer.read(cx).value().to_string();
        if !text.is_empty() && composer.starts_with(text.trim_end()) {
            self.draft.know(text);
            self.draft.typed_at = Some(Instant::now());
            return;
        }
        // zanagsu: a box emptied in the pane under what the person typed
        // after its old text: only that old text goes (see `draft_apply`).
        // `known` is gone with the push that lost track: the last box seen.
        if let Some(rest) =
            emptied_under_typing(self.draft.seen.back().map(String::as_str), &text, &composer)
        {
            self.draft_drop_emptied(rest, window, cx);
            return;
        }
        self.draft.know(text.clone());
        // zanagsu: a long paste's token included (see `draft_apply`).
        self.draft_replaces(&composer, &text, cx);
        self.set_composer(&text, window, cx);
    }

    /// zanagsu: the box is empty now and the composer keeps only `rest`, what
    /// the person typed after the box's old text; it goes to the box as their
    /// own draft once they pause.
    fn draft_drop_emptied(&mut self, rest: String, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.know(String::new());
        self.set_composer(&rest, window, cx);
        self.draft.edited = true;
        self.draft.typed_at = Some(Instant::now());
    }

    /// zanagsu: before a prompt goes from a composer holding images, pastes
    /// or files (the draft lives only here then, and the box is not pushed
    /// nor read into the composer): text written in the box meanwhile, in
    /// zterm, would be emptied by the bridge with nobody seeing it. It goes
    /// at the end of the composer instead, with a line saying so, and that
    /// Enter sends nothing: `true` when so.
    pub(in crate::features::session) fn draft_box_unseen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draft.pane.is_none() {
            return false;
        }
        let composer = self.composer.read(cx).value().to_string();
        let box_now = self.draft.last_read.clone();
        let unseen = |this: &Self, decision: &str| {
            this.draft_trace(
                "box_unseen",
                serde_json::json!({ "decision": decision, "box": box_now, "composer": composer }),
            );
        };
        if !self.has_local_tokens() {
            unseen(self, "no_local_tokens");
            return false;
        }
        let Some(text) = self.draft.last_read.clone() else {
            unseen(self, "no_read");
            return false;
        };
        if text.trim().is_empty() || self.draft.knew(&text) {
            unseen(self, "known");
            return false;
        }
        if shows_sent(&self.draft.sent, &text) {
            unseen(self, "already_sent");
            return false;
        }
        if composer.contains(text.trim()) {
            unseen(self, "in_composer");
            self.draft.know(text);
            return false;
        }
        unseen(self, "appended");
        let joined = format!("{}\n\n{}", composer.trim_end(), text.trim());
        let end = joined.len();
        self.set_composer_text(joined, end, window, cx);
        self.draft.know(text);
        self.note(language::text(cx, "session.draft.pane_text_tail"), cx);
        true
    }

    /// zanagsu: the box's `text` is about to replace the composer's own
    /// text: that goes to the prompt history first, where ↑ brings it back,
    /// and a line says so (setting the composer clears its undo, and what the
    /// person wrote here was gone without a trace).
    fn draft_replaces(&mut self, composer: &str, text: &str, cx: &mut Context<Self>) {
        let composer = composer.trim();
        if composer.is_empty() || same(composer, text) || self.draft.knew(composer) {
            return;
        }
        self.prompt_history.record(composer);
        self.note(language::text(cx, "session.draft.replaced_by_pane"), cx);
    }

    /// Type what the person wrote here into the pane, once they stopped.
    fn draft_push(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.draft.typed_at else {
            return;
        };
        if at.elapsed() < TYPING_PAUSE || self.draft.pushing {
            return;
        }
        // zanagsu: the bridge is still on the prompt just sent: the push goes
        // once it is done with the box (`sent_settles`).
        if !self.draft.sent.is_empty() {
            self.draft_skip("sent_pending", cx);
            return;
        }
        self.draft.typed_at = None;
        // Images and long pastes live only here: their tokens typed into the
        // pane would be plain text there, so such a draft stays here until it
        // is sent (the bridge sends it whole, with its images).
        if self.has_local_tokens() {
            self.draft_skip("has_local_tokens", cx);
            return;
        }
        let text = self.composer.read(cx).value().to_string();
        // The box already holds it: there is nothing to type.
        if self.draft.known.as_deref() == Some(text.as_str()) {
            self.draft_skip("known_eq_text", cx);
            return;
        }
        // Nothing is pushed into a box this side never read: a tab that just
        // came on screen (or back, after a reload) has no idea what the box
        // holds, and typing into it would wipe what the person wrote there.
        if self.draft.known.is_none() {
            self.draft_skip("known_none", cx);
            return;
        }
        self.draft_push_text(text, cx);
    }

    /// Hand `text` to the thread that types it into the pane's box, with the
    /// box this side last saw: the thread reads the box and only types when it
    /// still holds that.
    fn draft_push_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(pushes) = self.draft.pushes.clone() else {
            self.draft_skip("no_push_thread", cx);
            return;
        };
        self.draft.push_skip = None;
        self.draft_trace(
            "push",
            serde_json::json!({ "known": self.draft.known, "text": text }),
        );
        let push = Push {
            known: self.draft.known.clone(),
            text,
        };
        self.draft.pushing = true;
        if pushes.send(push).is_err() {
            self.draft_stop(cx);
        }
    }

    /// zanagsu: a push that did not go, traced only when its reason changes.
    fn draft_skip(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        if self.draft.push_skip == Some(reason) {
            return;
        }
        self.draft.push_skip = Some(reason);
        let composer = self.composer.read(cx).value().to_string();
        self.draft_trace(
            "push_skip",
            serde_json::json!({ "reason": reason, "known": self.draft.known, "composer": composer }),
        );
    }

    /// zanagsu: a prompt-trace event of the app layer for the followed pane
    /// (none without one).
    pub(in crate::features::session) fn draft_trace(&self, event: &str, fields: serde_json::Value) {
        if let Some(pane) = self.draft.pane {
            pane_host::trace::event("app", pane, event, fields);
        }
    }

    /// zanagsu: the share's state for a `submit` trace, read before
    /// `draft_sent` clears it.
    pub(in crate::features::session) fn draft_state(&self) -> serde_json::Value {
        serde_json::json!({
            "known": self.draft.known,
            "last_read": self.draft.last_read,
            "edited": self.draft.edited,
            "typed_pending": self.draft.typed_at.is_some(),
            "pushing": self.draft.pushing,
        })
    }

    /// Whether the composer, not the pane's box, is the draft now: it has the
    /// keyboard in the active window, or holds images or pastes the box can't.
    /// A read then never replaces it — that is what made the cursor jump to the
    /// end and an erased word come back while editing mid-text.
    fn composer_owns(&self, window: &Window) -> bool {
        (self.composer_focused && window.is_window_active()) || self.has_local_tokens()
    }

    /// The composer holds images, long pastes or files only this side knows:
    /// the box would get the text without them.
    fn has_local_tokens(&self) -> bool {
        !self.attachments.is_empty() || !self.pasted.is_empty() || !self.files.is_empty()
    }

    /// zanagsu: the box's images become the composer's own, before the
    /// person adds one here or sends: numbered first, as their `[Image #N]`
    /// already are, so no two images share a number and a prompt that goes
    /// out with images (the bridge empties the box and pastes them all
    /// again) never drops the box's or sends its token as text. An image
    /// whose token left the composer goes ([`Self::sync_tokens`]).
    pub(in crate::features::session) fn adopt_box_images(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.box_images.is_empty() {
            return;
        }
        use crate::features::session::attachments::{Kind, find_tokens, token};
        let mut images = std::mem::take(&mut self.box_images);
        images.append(&mut self.attachments);
        self.attachments = images;
        // Claude Code numbers its images over the whole session (the box's
        // may be `[Image #3]`): here they are 1.., in the box's order, each
        // token going to the image that carries its number (the composer's
        // text may sit in another order than the box's).
        let text = self.composer.read(cx).value().to_string();
        let mut order: Vec<usize> = std::mem::take(&mut self.draft.box_numbers);
        let mut renumbered = String::with_capacity(text.len());
        let mut last = 0;
        for (range, n) in find_tokens(&text, Kind::Image) {
            let ix = order.iter().position(|seen| *seen == n).unwrap_or_else(|| {
                order.push(n);
                order.len() - 1
            });
            renumbered.push_str(&text[last..range.start]);
            renumbered.push_str(&token(Kind::Image, ix + 1));
            last = range.end;
        }
        renumbered.push_str(&text[last..]);
        let end = renumbered.len();
        self.set_composer_text(renumbered, end, window, cx);
        self.sync_tokens(window, cx);
    }

    /// Put `text` in the composer as the pane's draft. The input reports no
    /// change for this, so it never turns into a push of its own.
    fn set_composer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let row = text.lines().count().max(1) as u32 - 1;
        let column = text
            .lines()
            .last()
            .map_or(0, |line| line.chars().map(char::len_utf16).sum::<usize>())
            as u32;
        self.draft.edited = false;
        let text = text.to_string();
        if std::env::var_os("GSG_DRAFT_TRACE").is_some() {
            eprintln!(
                "draft-trace: composer {text:?} images {}",
                self.box_images.len()
            );
        }
        // The box's `[Image #N]` are chips over its images, as the composer's own.
        if !self.box_images.is_empty() {
            let end = text.len();
            self.set_composer_text(text, end, window, cx);
            cx.notify();
            return;
        }
        self.composer.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.set_cursor_position(Position::new(row, column), window, cx);
        });
        cx.notify();
    }

    /// The person touched the composer by hand: the pane gets their text when
    /// they stop, and no read may replace it meanwhile.
    pub(in crate::features::session) fn draft_typed(&mut self) {
        if self.draft.pane.is_some() {
            self.draft.typed_at = Some(Instant::now());
            self.draft.edited = true;
        }
    }

    /// The composer was emptied by a send: nothing more is pushed for it. The
    /// bridge submits the box (or empties and types it), so a push of `""`
    /// here would race it and could wipe or refill the box. `message` is the
    /// prompt as it goes out (the attached files' paths after the text).
    pub(in crate::features::session) fn draft_sent(&mut self, message: &str) {
        if self.draft.pane.is_none() {
            return;
        }
        self.draft.edited = false;
        self.draft.typed_at = None;
        self.box_images.clear();
        self.draft.box_numbers.clear();
        // A prompt still held for a push is yet to be typed by the bridge:
        // what it sent stays known beside this one.
        if self.draft.held.is_empty() {
            self.draft.sent.clear();
        }
        let known = self.draft.known.take();
        self.draft.sent.extend(
            known
                .into_iter()
                .chain(Some(message.to_string()))
                .filter(|sent| !sent.trim().is_empty()),
        );
        self.draft.sent_at = Some(Instant::now());
        self.draft.sent_empty_reads = 0;
        self.draft.typing_empty_reads = 0;
        // zanagsu: the boxes known before are gone with the send: one that
        // shows up again is Claude Code giving the prompt back, not a late
        // draw of this side's text.
        self.draft.seen.clear();
        self.draft.know(String::new());
    }

    /// A command that runs here, not in the pane (`/copy`, `/model`, …),
    /// emptied the composer: the box still holds what was typed into it for
    /// that command, and nobody presses Enter there. It is emptied the way
    /// erasing the composer by hand would, so the box and the composer stay
    /// one (marking it sent left the command in the box for good, and every
    /// later push found the box not as known and gave up).
    pub(in crate::features::session) fn draft_cleared(&mut self) {
        if self.draft.pane.is_none() {
            return;
        }
        self.box_images.clear();
        self.draft.box_numbers.clear();
        self.draft.sent.clear();
        self.draft.edited = true;
        self.draft.typed_at = Some(Instant::now());
    }

    /// Send `message` now, or hold it while a push is filling the pane's box:
    /// `true` when it was held.
    pub(in crate::features::session) fn draft_hold(
        &mut self,
        message: &str,
        images: &mut Vec<Attachment>,
    ) -> bool {
        if self.draft.pane.is_none() || !self.draft.pushing {
            return false;
        }
        // A second Enter before the push lands queues behind the first.
        self.draft
            .held
            .push((message.to_string(), std::mem::take(images)));
        true
    }
}

/// zanagsu: the box reads empty while this side knew it holding `known` and
/// the composer still starts with that text (the person typed on after it):
/// the box was submitted or emptied in the pane, so its text is no longer the
/// draft. `Some(what the person typed after it)`, else `None`.
fn emptied_under_typing(known: Option<&str>, read: &str, composer: &str) -> Option<String> {
    let known = known?;
    if !read.is_empty() || known.trim().is_empty() {
        return None;
    }
    composer.strip_prefix(known).map(str::to_string)
}

/// Whether a box read as `read` still shows the prompt just `sent`: as the
/// box held it or as the bridge types it, whitespace aside (the screen wraps
/// a long path anywhere), or most of its start while the bridge is still typing.
fn shows_sent(sent: &[String], read: &str) -> bool {
    let flat = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let read = flat(read);
    // A start shorter than half of it is too little to tell it from a new
    // draft that begins the same way (`s` after `sí, dale`).
    !read.is_empty()
        && sent
            .iter()
            .map(|sent| flat(sent))
            .any(|sent| sent == read || (sent.starts_with(&read) && read.len() * 2 >= sent.len()))
}

/// zanagsu: what the reader knows about paste-thumbs' files: each file's
/// hash (a file is hashed once) and what each badge's hash resolved to.
#[derive(Default)]
struct Pasted {
    hashes: std::collections::HashMap<std::path::PathBuf, String>,
    images: std::collections::HashMap<String, Attachment>,
}

/// zanagsu: the images of the box `draft`, by the hash on paste-thumbs'
/// badges over it: each is a `<n>.png` it saved under
/// `/tmp/claude-<uid>/paste-thumbs/<session>/` with that sha256. The badges
/// sit in the order of the box's tokens, so each image takes the number of
/// the token in its place (the same picture pasted twice has one hash, and
/// its file's name could be either). All or none: a badge cut by a narrow
/// pane, or a file not found, would leave the rest numbered wrong and the
/// prompt without it (tried again on the next read).
fn box_images(screen: &str, draft: &str, known: &mut Pasted) -> Vec<(usize, Attachment)> {
    let hashes = pane_host::image_hashes_from_screen(screen);
    let numbers = box_numbers(draft);
    if hashes.len() != numbers.len() {
        return Vec::new();
    }
    let mut images = Vec::new();
    for (n, hash) in numbers.into_iter().zip(hashes) {
        if !known.images.contains_key(&hash) {
            let Some(found) = find_pasted(&hash, &mut known.hashes) else {
                return Vec::new();
            };
            known.images.insert(hash.clone(), found);
        }
        images.push((n, known.images[&hash].clone()));
    }
    images
}

/// The box's `[Image #N]` numbers, each once, in the order they first sit.
fn box_numbers(draft: &str) -> Vec<usize> {
    use crate::features::session::attachments::{Kind, find_tokens};
    let mut numbers: Vec<usize> = Vec::new();
    for (_, n) in find_tokens(draft, Kind::Image) {
        if !numbers.contains(&n) {
            numbers.push(n);
        }
    }
    numbers
}

/// The image paste-thumbs saved whose sha256 starts with `hash`; the
/// newest session's first, and no file hashed twice.
fn find_pasted(
    hash: &str,
    hashes: &mut std::collections::HashMap<std::path::PathBuf, String>,
) -> Option<Attachment> {
    use sha2::Digest;
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    let root = std::path::PathBuf::from(format!("/tmp/claude-{uid}/paste-thumbs"));
    let mut sessions: Vec<_> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    sessions.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, session) in sessions {
        let Ok(files) = std::fs::read_dir(session) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix(".png") else {
                continue;
            };
            if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let path = file.path();
            if !hashes.contains_key(&path) {
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let digest = sha2::Sha256::digest(&bytes);
                let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
                hashes.insert(path.clone(), hex);
            }
            if hashes[&path] == hash {
                let bytes = std::fs::read(&path).ok()?;
                return Attachment::from_bytes(&name, bytes).ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{
        DraftShare, box_numbers, emptied_under_typing, first_read, same, shows_sent, takes_push,
    };

    /// The person typed in the composer and somebody typed in zterm meanwhile:
    /// the box is not what this side last saw, so it wins and no push goes.
    /// This is the bug where a draft written in zterm was wiped with ctrl+u.
    #[test]
    fn a_box_somebody_else_wrote_in_takes_no_push() {
        // The box still holds what this side read: the push goes.
        assert!(takes_push(
            Some("lo que escribí acá"),
            Some("lo que escribí acá")
        ));
        // Somebody wrote in the pane since that read: their text wins.
        assert!(!takes_push(
            Some("lo que escribí en zterm"),
            Some("lo que escribí acá")
        ));
        assert!(!takes_push(Some("texto nuevo"), Some("")));
        // A box this side never read, or cannot read now (a dialog, the
        // welcome), takes no push: a share that just started types nothing.
        assert!(!takes_push(Some(""), None));
        assert!(!takes_push(Some("texto"), None));
        assert!(!takes_push(None, Some("texto")));
        assert!(!takes_push(None, None));
    }

    /// A line the person broke near the box's edge reads as a wrapped one:
    /// the same draft, not the box changed (the composer lost its break).
    /// A space removed or added inside a word is a real change.
    #[test]
    fn a_break_read_as_a_wrap_is_the_same_draft() {
        assert!(same(
            "una línea larga\nsegunda cosa",
            "una línea larga segunda cosa"
        ));
        assert!(same("hola ", "hola"));
        assert!(!same("hola mundo", "holamundo"));
        assert!(!same("https://a.com/xy", "https://a.com/x y"));
    }

    /// A push found the box changed while the composer had the keyboard. A
    /// box this side knew (or one Claude Code is still erasing) is a late
    /// draw and the composer goes again; text it never saw was typed in
    /// zterm and wins. This is the bug where typing in both within a push
    /// wiped what was written in zterm.
    #[test]
    fn a_box_this_side_never_saw_is_somebody_elses() {
        let mut share = DraftShare::default();
        share.know("hola".into());
        share.know("hola mundo".into());
        assert!(share.knew("hola"));
        assert!(share.knew("hola mundo "));
        // Erasing " mundo" drawn halfway.
        assert!(share.knew("hola mun"));
        assert!(!share.knew("escrito en zterm"));
        assert!(!share.knew(""));
        share.know(String::new());
        assert!(share.knew(""));
    }

    /// The box's images take their numbers from its tokens in the order they
    /// sit (paste-thumbs draws its badges in that order), each once. One
    /// badge fewer than tokens (cut by a narrow pane) sends none: the prompt
    /// went without it, or with the images swapped.
    #[test]
    fn the_box_images_follow_its_tokens() {
        assert_eq!(
            box_numbers("mirá [Image #4] y [Image #2] otra vez [Image #4]"),
            vec![4, 2]
        );
        assert!(box_numbers("sin imágenes").is_empty());
    }

    /// A prompt sent with a file goes out with the file's path after the
    /// text: the box showing it (wrapped by the screen, or half typed by the
    /// bridge) is the prompt just sent, not a draft to bring back to the
    /// composer. This is the bug where it flashed back in the composer.
    #[test]
    fn the_box_showing_the_prompt_just_sent_is_no_draft() {
        let sent = vec![
            "mirá esto".to_string(),
            "mirá esto\n\n/home/z/doc/informe-largo.pdf".to_string(),
        ];
        assert!(shows_sent(&sent, "mirá esto"));
        assert!(shows_sent(&sent, "mirá esto /home/z/doc/informe-"));
        assert!(shows_sent(
            &sent,
            "mirá esto /home/z/doc/inform e-largo.pdf"
        ));
        assert!(!shows_sent(&sent, ""));
        assert!(!shows_sent(&sent, "otra cosa"));
        // A new draft that starts like the prompt sent is the person's.
        assert!(!shows_sent(&sent, "mi"));
        assert!(!shows_sent(&[], "mirá esto"));
    }

    /// e2e-hot-follow 5 (intermittent): `/clear` typed and submitted in the
    /// pane, the person typing in the composer before the empty box was
    /// read: the prompt went out as «/clearresponde solo OK-E2E».
    #[test]
    fn a_box_emptied_in_the_pane_leaves_only_what_was_typed_after() {
        assert_eq!(
            emptied_under_typing(Some("/clear"), "", "/clearresponde").as_deref(),
            Some("responde")
        );
        assert_eq!(
            emptied_under_typing(Some("/"), "", "/r").as_deref(),
            Some("r")
        );
        // The box still holds text, or this side knew it empty: nothing.
        assert_eq!(
            emptied_under_typing(Some("/clear"), "/clear", "/clearx"),
            None
        );
        assert_eq!(emptied_under_typing(Some(""), "", "hola"), None);
        assert_eq!(emptied_under_typing(None, "", "hola"), None);
        // The person edited the box's text itself: theirs, not touched.
        assert_eq!(emptied_under_typing(Some("/clear"), "", "/cle"), None);
    }

    /// Bug 03/12 15:55: the desktop reopened with the composer focused (it
    /// owns the draft) on a pane whose Claude Code had just started, its box
    /// empty. The first read was dropped, the box stayed unknown and nothing
    /// typed in the composer ever reached it. The box is learned; the
    /// composer is pushed when it holds something else, and a box with text
    /// this side never saw is still left to the ordinary path.
    #[test]
    fn a_focused_composer_still_learns_the_box() {
        // Focused, both empty: learned, nothing to push.
        assert_eq!(first_read(true, false, "", "", false), Some(false));
        // Focused, typed before the first read: learned and pushed.
        assert_eq!(first_read(true, true, "hola", "", false), Some(true));
        // Focused with a composer kept from before (sent from zterm since):
        // the empty box is learned, the old draft never typed back into it.
        assert_eq!(first_read(true, false, "hola", "", false), Some(false));
        // The box holds text written in zterm: not learned here (never wiped).
        assert_eq!(
            first_read(true, true, "hola", "escrito en zterm", false),
            None
        );
        // The box shows what the composer has: learned, nothing to push.
        assert_eq!(first_read(true, false, "hola", "hola", false), Some(false));
        // Not focused nor edited: the ordinary path, as before.
        assert_eq!(first_read(false, false, "", "", false), None);
        assert_eq!(first_read(false, true, "hola", "", false), Some(true));
    }
}
