//! zanagsu: the one interface to the terminal that hosts the panes.
//!
//! The desktop's sidebar and the Claude bridge in follow mode both speak to
//! the panes through [`PaneHost`] and never to a terminal's own command line:
//! adding another host (tmux, wezterm) is writing one implementation of the
//! trait and naming it in the profile (`pane_host`), not another branch in
//! each caller. `zterm` is the only implementation today (`zterm.rs`).
//!
//! A host gives: the panes it has ([`PaneHost::list`]), its changes as a
//! stream ([`PaneHost::events`]: open, close, state, cwd, with the agent's
//! Claude transcript when it knows it), how to type into a pane
//! ([`PaneHost::send`]) and press keys ([`PaneHost::keys`]), how to answer a
//! permission ask ([`PaneHost::answer`]), the argv that shows a pane in a
//! terminal of this desktop ([`PaneHost::attach_command`]) and, when it can,
//! creating and closing panes.

use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdout};

use anyhow::{Result, anyhow};
use serde_json::Value;

pub mod trace;
pub mod zterm;

/// One pane, as the host lists it. The extra fields past the required ones
/// are what the desktop's rail shows; a host without them leaves them empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneInfo {
    pub id: u64,
    pub space: u64,
    pub tab: u64,
    pub title: String,
    pub cwd: String,
    /// `Some` for a pane an agent runs in, as the host names it (`claude`,
    /// `pi`, …).
    pub agent: Option<String>,
    /// `working`, `ask`, `done`, `idle`; `None` when the host does not know.
    pub state: Option<String>,
    /// The `.jsonl` of the Claude Code session running in the pane, when the
    /// host knows it: what the follow mode reads.
    pub transcript: Option<String>,
    /// Claude Code's own session id, when the host knows it.
    pub session_id: Option<String>,
    // What the desktop rail shows on top of the above.
    pub space_name: String,
    pub label: String,
    pub branch: String,
    /// The pane that opened this one: a task, not the space's own agent.
    pub parent: Option<u64>,
}

/// What an agent is waiting for: zterm's ask detail (`kind`, `tool`, `text`,
/// `options`, `input`). Other hosts may fill fewer fields; `kind` says how to
/// answer it (`permission`, `question`, `plan`, `input`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    pub kind: String,
    pub tool: String,
    pub text: String,
    pub options: Vec<String>,
    pub input: String,
}

/// One line of [`PaneHost::events`].
#[derive(Clone, Debug, Default)]
pub struct PaneEvent {
    /// `open`, `close`, `state`, `cwd`, `rename`, `focus` or `ready`.
    pub ev: String,
    pub pane: u64,
    /// Everything the event knows about the pane (state, agent, transcript).
    pub info: PaneInfo,
    /// The ask the pane is waiting on, for a `state` of `ask`.
    pub ask: Option<Ask>,
    /// The first snapshot a subscriber gets, not a change.
    pub initial: bool,
}

impl PaneEvent {
    /// The pane's new state, for a `state` event.
    pub fn state(&self) -> Option<&str> {
        match self.ev.as_str() {
            "state" => self.info.state.as_deref(),
            _ => None,
        }
    }
}

/// The panes of one session of a host.
pub trait PaneHost: Send + Sync {
    /// The host's name, as a profile writes it (`zterm`).
    fn kind(&self) -> &'static str;

    /// The session this host speaks to.
    fn session(&self) -> &str;

    /// Every pane of the session.
    fn list(&self) -> Result<Vec<PaneInfo>>;

    /// A live stream of the session's events, one [`PaneEvent`] per line. It
    /// ends when the host does; the caller opens another.
    fn events(&self, panes: &[u64]) -> Result<EventStream>;

    /// Type `text` into `pane`, with Enter when `submit`.
    fn send(&self, pane: u64, text: &str, submit: bool) -> Result<()>;

    /// zanagsu: [`PaneHost::send`], and the note for the tab when the host
    /// sent it blind: zterm sends to an agent pane with no hook (or one that
    /// has not reported yet) but warns `unknown_state`, and nothing will say
    /// whether that prompt was answered or the pane is waiting (#87).
    fn send_noted(&self, pane: u64, text: &str, submit: bool) -> Result<Option<&'static str>> {
        self.send(pane, text, submit).map(|()| None)
    }

    /// Press loose keys (`esc`, `enter`, `1`, …) in `pane`.
    fn keys(&self, pane: u64, keys: &[&str]) -> Result<()>;

    /// Answer the pane's ask: `accept`, `session`, `decline` or the number of
    /// an option, or `text` for an `input` ask (which takes no choice).
    fn answer(&self, pane: u64, choice: Option<&str>, text: Option<&str>) -> Result<()>;

    /// The draft in the agent's input box in `pane`, as the host shows it:
    /// Claude Code's `›` line and the rows it wraps onto. `None` when the
    /// pane has no box in view (another screen, a dialog) or the box is empty.
    fn draft(&self, _pane: u64) -> Option<String> {
        None
    }

    /// What `pane` shows now, as text (its visible rows). `None` when the
    /// host cannot say.
    fn screen(&self, _pane: u64) -> Option<String> {
        None
    }

    /// Put `text` in the agent's input box in `pane`, never submitting it:
    /// the box is emptied first, with the agent's own key.
    fn set_draft(&self, _pane: u64, _text: &str) -> Result<()> {
        Err(unsupported(self.kind(), "setting a draft"))
    }

    /// zanagsu: take the box in `pane` from `from` (what it holds, as the
    /// caller last saw it) to `to`, typing only the difference when the host
    /// can: the end typed on, or erased with backspace. Never submits.
    fn edit_draft(&self, pane: u64, _from: &str, to: &str) -> Result<()> {
        self.set_draft(pane, to)
    }

    /// zanagsu: the model the agent in `pane` was started with (`--model X`
    /// on its command line), as written there; `None` when it named none or
    /// the host cannot tell.
    fn launch_model(&self, _pane: u64) -> Option<String> {
        None
    }

    /// The argv a terminal runs to show `pane` here.
    fn attach_command(&self, pane: u64) -> Vec<String>;

    /// A new tab, in `space` when named, working in `cwd`.
    /// `run`: the command the new pane runs instead of the shell.
    fn create_tab(&self, _space: Option<u64>, _cwd: &str, _run: Option<&str>) -> Result<()> {
        Err(unsupported(self.kind(), "creating a tab"))
    }

    /// A new space working in `cwd`.
    fn create_space(&self, _cwd: &str) -> Result<()> {
        Err(unsupported(self.kind(), "creating a space"))
    }

    /// Close `pane`.
    fn close(&self, _pane: u64) -> Result<()> {
        Err(unsupported(self.kind(), "closing a pane"))
    }

    /// Move `space` one place down (`by` > 0) or up (`by` < 0).
    fn move_space(&self, _space: u64, _by: i64) -> Result<()> {
        Err(unsupported(self.kind(), "moving a space"))
    }

    /// Rename `space` (its number).
    fn rename_space(&self, _space: u64, _name: &str) -> Result<()> {
        Err(unsupported(self.kind(), "renaming a space"))
    }

    /// Rename the tab `pane` lives in (empty: back to the automatic name).
    fn rename_tab(&self, _pane: u64, _name: &str) -> Result<()> {
        Err(unsupported(self.kind(), "renaming a tab"))
    }

    /// Bring the host's own window to `pane`, without taking the keyboard
    /// from whoever asks.
    fn focus(&self, _pane: u64) -> Result<()> {
        Err(unsupported(self.kind(), "focusing a pane"))
    }
}

/// The rule Claude Code draws its input box with.
const RULE: char = '\u{2500}';
/// How many columns the box leaves unused on the right of a wrapped row.
const BOX_SLACK: usize = 4;
/// Hints Claude Code shows right under its box (after Ctrl+U, an update…).
const HINTS: &[&str] = &[
    "to paste deleted text",
    "Restart to update",
    "for shortcuts",
    "Update installed",
    "Transcript saving is off",
];
/// zanagsu: hints only over the prompt line (`ctrl+g to edit in Nvim`, while
/// a draft of several lines is open). Kept apart from [`HINTS`]: those also
/// end the draft below the prompt, and a draft may well say "to edit in".
const HINTS_ABOVE: &[&str] = &["to edit in "];
/// zanagsu: how many rows a `>` prompt line may sit above the screen's last
/// one: the box's own rows and its footer.
const ASCII_MARKER_ROWS: usize = 10;
/// The two columns a box's wrapped and continued rows keep as padding.
const BOX_PAD: &str = "  ";

/// Claude Code's input box at the bottom of a pane's screen: the draft its
/// `›`/`>` prompt line holds, wrapped rows joined back into their line.
///
/// The box is a rule, its prompt line, the rows the draft wraps onto and, at
/// the bottom, its own footer (or a closing rule); the last prompt line on the
/// screen is the box's. A screen that is not the box (a dialog, the welcome)
/// has no draft (`None`); an empty box is `Some("")`.
///
/// ```text
/// ─ ✿ waiting for input ────────────────────────────────────────
///
/// › fix the parser, then run the tests
///   of the pane host
///  zanagsu-follow-native ±1 │ AUTO            claude-opus-5-5 · medium
/// ```
pub fn draft_from_screen(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().collect();
    // The box's prompt line is the last one on screen.
    let marker = lines.iter().rposition(|line| prompt_text(line).is_some())?;
    // zanagsu: a `>` (older Claude Code's marker, the box's own is `›`) is
    // also a quote in a reply or a `grep` output line: it counts only near
    // the bottom of the screen, where the box sits. A quote under a line of
    // dashes higher up read as the box (with the real one hidden by a
    // dialog), and a push that found it unchanged cleared the box for it.
    let bottom = lines
        .iter()
        .rposition(|line| !is_blank(line))
        .unwrap_or(marker);
    if lines[marker].starts_with('>') && bottom - marker > ASCII_MARKER_ROWS {
        return None;
    }
    // It sits under the box's rule (a blank line may come between the two).
    // zanagsu: a pasted file path becomes a chip with a thumbnail drawn in
    // kitty placeholder rows between the rule and the prompt line: they are
    // part of the box, not text, and are skipped.
    let mut above = marker.checked_sub(1)?;
    // Claude Code draws a hint (`ctrl+y to paste deleted text`, after a
    // Ctrl+U) between the rule and the prompt line too: box, not text.
    // Without skipping it the box read as absent after every clear, and the
    // desktop's draft stopped following it both ways.
    if above > 0
        && HINTS
            .iter()
            .chain(HINTS_ABOVE)
            .any(|hint| lines[above].contains(hint))
    {
        above -= 1;
    }
    // zanagsu: paste-thumbs closes thumbnails it cut short with a `↓ 2 more`
    // row (a blank row may follow it): box, not text. Without skipping it a
    // box with an image chip read as no box once the thumbnail was drawn, the
    // push found no box and what was typed or erased in the composer never
    // reached it.
    if above > 1 && is_blank(lines[above]) && is_more_row(lines[above - 1]) {
        above -= 1;
    }
    if above > 0 && is_more_row(lines[above]) && is_thumb_row(lines[above - 1]) {
        above -= 1;
    }
    // A blank row may sit between the thumbnails and the prompt line.
    if above > 0 && is_blank(lines[above]) && is_thumb_row(lines[above - 1]) {
        above -= 1;
    }
    let mut thumbs = false;
    while above > 0 && marker - above <= THUMB_ROWS + 3 && is_thumb_row(lines[above]) {
        above -= 1;
        thumbs = true;
    }
    // zanagsu: paste-thumbs puts a row of badges (`󰋩 imagen 1a2b3c4d`, a
    // video's name) right under the rule, over the thumbnails: also box, not
    // text. Without skipping it a box with an image pasted read as no box, and
    // the desktop's draft stopped following it both ways.
    if above > 0
        && !is_rule(lines[above])
        && is_rule(lines[above - 1])
        && (thumbs || lines[above].contains(BADGE_ICON))
    {
        above -= 1;
    }
    let rule = if is_rule(lines[above]) {
        above
    } else if above > 0 && is_blank(lines[above]) && is_rule(lines[above - 1]) {
        above - 1
    } else {
        return None;
    };
    let width = lines[rule].chars().count();
    // Claude Code wraps the draft by word: a row continues the one above when
    // the row's first word would not have fit at the end of that one (a row
    // the one above filled, a word longer than a row, too). Any other break is
    // the person's own. Asking only "is the row above full?" stopped at the
    // first row a long word pushed down, and the draft came back cut.
    let wraps = |above: &str, row: &str| {
        let word = row
            .split_whitespace()
            .next()
            .map_or(0, |word| word.chars().count());
        word > 0 && above.chars().count() + 1 + word + BOX_SLACK > width
    };
    // The prompt line and the rows under it that belong to the box, each with
    // whether it continues the row above.
    let mut rows: Vec<(&str, Join)> = vec![(without_hint(prompt_text(lines[marker])?), Join::Line)];
    let mut last = lines[marker];
    // Every row of the draft under the prompt line keeps the box's two-column
    // padding, a wrapped one and a row the person broke (Shift+Enter) alike;
    // the footer under the box starts one column in, and the hints Claude
    // Code shows there are skipped by name. (Asking a row to wrap the one
    // above, as this did for boxes without a closing rule, cut a draft of
    // several lines down to its first one.) A blank row is the person's empty
    // line when draft rows come after it.
    let below = &lines[marker + 1..];
    let is_draft_row = |line: &str| {
        !is_rule(line)
            && line
                .strip_prefix(BOX_PAD)
                // The default footer's permission mode row (`⏵⏵ accept edits
                // on`) keeps the padding too.
                .map(without_hint)
                .is_some_and(|row| {
                    !HINTS.iter().any(|hint| row.contains(hint))
                        && !row.trim_start().starts_with('⏵')
                })
    };
    for (ix, line) in below.iter().enumerate() {
        let row = if is_draft_row(line) {
            without_hint(&line[BOX_PAD.len()..])
        } else if is_blank(line)
            && below[ix + 1..]
                .iter()
                .find(|line| !is_blank(line))
                .is_some_and(|line| is_draft_row(line))
        {
            ""
        } else {
            break;
        };
        let join = if last.trim().is_empty() || !wraps(last, line) {
            Join::Line
        } else if cuts_word(last, line, width) {
            Join::Cut
        } else {
            Join::Wrap
        };
        rows.push((row, join));
        last = line;
    }
    let mut draft = String::new();
    for (ix, (row, join)) in rows.iter().enumerate() {
        // A wrapped row goes on after the space the wrap took, a word cut
        // goes on right where it was cut; any other break is the person's own.
        if ix > 0 {
            match join {
                Join::Line => draft.push('\n'),
                Join::Wrap => draft.push(' '),
                Join::Cut => {}
            }
        }
        let row = if *join == Join::Line {
            row.trim_end()
        } else {
            row.trim()
        };
        draft.push_str(&without_caps(row));
    }
    // A box it reads and finds empty is `Some("")`; `None` is a screen that is
    // not the box, which says nothing about the draft.
    let draft = draft.trim_end();
    if draft.trim().is_empty() {
        return Some(String::new());
    }
    // zanagsu: the spaces the last row ends with are the draft's (#74): only
    // `zterm read --visible --exact` keeps them (the cursor's row, up to the
    // cursor); a plain read trims every row and nothing changes.
    let spaces = rows
        .last()
        .map_or(0, |(row, _)| row.len() - row.trim_end_matches(' ').len());
    Some(format!("{draft}{}", " ".repeat(spaces)))
}

/// How a row of the box goes on from the one above it.
#[derive(Clone, Copy, PartialEq)]
enum Join {
    /// The person's own break (Shift+Enter): a new line.
    Line,
    /// Wrapped by word: the space the wrap took goes back.
    Wrap,
    /// zanagsu: a word longer than a row, cut where the row ended: no space
    /// was taken. Read as a wrap, a long URL or path came back with a space
    /// in the middle.
    Cut,
}

/// zanagsu: whether `row` goes on with the word `above` ends with, cut by
/// the row's end: Claude Code moves a word that fits on a row of its own
/// down whole and cuts only a longer one, filling the row first. So the row
/// above is full (two columns short of the box's width) and the word it ends
/// with, joined to the one `row` starts with, would not fit on a row. (A
/// word that ends right at the edge followed by another, together longer
/// than a row, reads the same: two such long words are rare, short words are
/// not.)
fn cuts_word(above: &str, row: &str, width: usize) -> bool {
    let full = above.trim_end().chars().count() + 2 >= width;
    let end = above
        .split_whitespace()
        .last()
        .map_or(0, |word| word.chars().count());
    let start = row
        .split_whitespace()
        .next()
        .map_or(0, |word| word.chars().count());
    full && end + start + BOX_SLACK > width
}

/// zanagsu: zterm draws an image chip (`[Image #1]`) between two round caps,
/// U+E0B6 and U+E0B4: drawing, not text. Left in, the composer showed them as
/// stray glyphs around a plain `[Image #1]`.
const CAP_OPEN: char = '\u{E0B6}';
const CAP_CLOSE: char = '\u{E0B4}';

/// `row` without the caps zterm draws around each `[Image #N]`.
fn without_caps(row: &str) -> String {
    let mut out = row.replace(&format!("{CAP_OPEN}[Image #"), "[Image #");
    while let Some(at) = out.find(&format!("]{CAP_CLOSE}")) {
        let before = &out[..at];
        if before.rfind("[Image #").is_none() {
            break;
        }
        out.replace_range(at + 1..at + 1 + CAP_CLOSE.len_utf8(), "");
    }
    out
}

/// zanagsu: the hashes paste-thumbs labels the box's pasted images with
/// (`󰋩 imagen fe1c6f43`, the first 8 hex digits of the file's sha256), in the
/// order its badge row shows them. Empty when the box shows no such row.
pub fn image_hashes_from_screen(screen: &str) -> Vec<String> {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(marker) = lines.iter().rposition(|line| prompt_text(line).is_some()) else {
        return Vec::new();
    };
    let from = marker.saturating_sub(THUMB_ROWS + 8);
    let Some(row) = lines[from..marker]
        .iter()
        .rev()
        .find(|line| line.contains(BADGE_ICON))
    else {
        return Vec::new();
    };
    let mut hashes = Vec::new();
    for badge in row.split(BADGE_ICON).skip(1) {
        let badge = badge.trim_start_matches([' ', '\u{a0}']);
        let Some(rest) = badge.strip_prefix("imagen") else {
            continue;
        };
        let hash: String = rest
            .trim_start_matches([' ', '\u{a0}'])
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        if hash.len() == 8 {
            hashes.push(hash);
        }
    }
    hashes
}

/// A prompt line's text: the marker at the line's start, and the space after
/// it. Claude Code's dialogs pick their options with another glyph (`❯`), so
/// only the box's own markers count.
fn prompt_text(line: &str) -> Option<&str> {
    let rest = line.strip_prefix(['\u{203a}', '>'])?;
    Some(rest.strip_prefix([' ', '\u{a0}']).unwrap_or(rest))
}

/// zanagsu: Claude Code 2.1.336 draws its hints (`ctrl+y to paste deleted
/// text` after a Ctrl+U, `ctrl+g to edit in Nvim` under a draft of several
/// lines) at the right end of a box row itself, past a run of spaces: box,
/// not text. Read as the draft, the composer took the
/// hint and pushed it back. The draft is what comes before that run.
fn without_hint(text: &str) -> &str {
    let trimmed = text.trim_end();
    let Some(gap) = trimmed.rfind("   ") else {
        return text;
    };
    let tail = trimmed[gap..].trim_start();
    if HINTS
        .iter()
        .chain(HINTS_ABOVE)
        .any(|hint| tail.contains(hint))
    {
        text[..gap].trim_end_matches(' ')
    } else {
        text
    }
}

/// A rule of the box: a line drawn with `─`, a badge or a hint sitting in it
/// (`─ ✿ waiting for input ────`) or a plain one.
fn is_rule(line: &str) -> bool {
    let line = line.trim_end();
    let rules = line.chars().filter(|c| *c == RULE).count();
    rules >= 10 && rules * 2 >= line.chars().count()
}

/// The icon paste-thumbs starts an image's badge with (nf-md-image).
const BADGE_ICON: char = '\u{F02E9}';

/// How many thumbnail rows a box may carry above its prompt line.
const THUMB_ROWS: usize = 12;

/// paste-thumbs' row under thumbnails it cut short: `↓ 2 more`.
fn is_more_row(line: &str) -> bool {
    let row = line.trim();
    row.starts_with('↓') && row.ends_with("more")
}

/// A row a thumbnail is drawn in: only private-use cells (kitty's Unicode
/// placeholder, U+10EEEE, and its diacritics) and spaces.
fn is_thumb_row(line: &str) -> bool {
    let mut any = false;
    for c in line.chars() {
        match c {
            c if c.is_whitespace() => {}
            '\u{10EEEE}' => any = true,
            // Combining marks kitty uses to number the placeholder's row/column.
            '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0487}'
            | '\u{0591}'..='\u{05C7}'
            | '\u{0610}'..='\u{065F}'
            | '\u{06D6}'..='\u{06ED}'
            | '\u{0730}'..='\u{074A}'
            | '\u{07EB}'..='\u{07F3}'
            | '\u{0816}'..='\u{082D}'
            | '\u{0951}'..='\u{0954}'
            | '\u{0F82}'..='\u{0F87}'
            | '\u{135D}'..='\u{135F}'
            | '\u{17DD}'
            | '\u{193A}'..='\u{193B}'
            | '\u{1A17}'..='\u{1A18}'
            | '\u{1A75}'..='\u{1A7C}'
            | '\u{1B6B}'..='\u{1B73}'
            | '\u{1CD0}'..='\u{1CF9}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20F0}'
            | '\u{2CEF}'..='\u{2CF1}'
            | '\u{2DE0}'..='\u{2DFF}'
            | '\u{A66F}'..='\u{A67D}'
            | '\u{A69E}'..='\u{A69F}'
            | '\u{A6F0}'..='\u{A6F1}'
            | '\u{A8E0}'..='\u{A8F1}'
            | '\u{FE20}'..='\u{FE2F}' => {}
            c if ('\u{F0000}'..='\u{10FFFF}').contains(&c) => any = true,
            _ => return false,
        }
    }
    any
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// The error of a host that cannot do something: a caller shows it, never
/// pretends it worked.
pub fn unsupported(kind: &str, feature: &str) -> anyhow::Error {
    anyhow!("the {kind} pane host does not support {feature}")
}

/// The host a profile names (`pane_host: { kind, session }`). An unknown
/// kind is an error saying so, not a silence.
pub fn from_config(kind: &str, session: &str) -> Result<Box<dyn PaneHost>> {
    match kind {
        "" | zterm::KIND => Ok(Box::new(zterm::ZtermHost::new(session))),
        other => Err(anyhow!("unknown pane host {other:?}")),
    }
}

/// A host's events while it runs: one JSON line at a time, and the child
/// dies with it.
pub struct EventStream {
    source: Source,
}

/// Where a stream's lines come from.
enum Source {
    /// A child printing one JSON per line (`zterm events`).
    Child {
        child: Child,
        reader: BufReader<ChildStdout>,
    },
    /// zanagsu #4: lines the host reads its own way (a socket, no process).
    Lines(Box<dyn FnMut() -> Option<std::io::Result<String>> + Send>),
}

impl EventStream {
    /// From a child whose stdout was taken by the host implementation.
    pub fn from_parts(child: Child, stdout: ChildStdout) -> Self {
        Self {
            source: Source::Child {
                child,
                reader: BufReader::new(stdout),
            },
        }
    }

    /// zanagsu #4: from lines the host reads itself: `next` hands one JSON
    /// line at a time, `None` once it ended. What it holds goes with the
    /// stream, so dropping it must not block.
    pub fn from_lines(
        next: impl FnMut() -> Option<std::io::Result<String>> + Send + 'static,
    ) -> Self {
        Self {
            source: Source::Lines(Box::new(next)),
        }
    }

    /// The next line as the host gave it, `None` when the host ended.
    pub fn next_line(&mut self) -> Option<std::io::Result<String>> {
        match &mut self.source {
            Source::Child { reader, .. } => {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => None,
                    Ok(_) => Some(Ok(line)),
                    Err(error) => Some(Err(error)),
                }
            }
            Source::Lines(next) => next(),
        }
    }

    /// The next event, `None` when the host ended.
    pub fn next_event(&mut self) -> Option<std::io::Result<PaneEvent>> {
        loop {
            match self.next_line()? {
                Ok(line) => {
                    if let Some(event) = parse_event(&line) {
                        return Some(Ok(event));
                    }
                }
                Err(error) => return Some(Err(error)),
            }
        }
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        let source = std::mem::replace(&mut self.source, Source::Lines(Box::new(|| None)));
        let Source::Child { mut child, reader } = source else {
            return;
        };
        drop(reader);
        let _ = child.kill();
        // zanagsu #63: reaping it waits for it to end (a process being
        // brought back from swap takes its time), which is no reason to hold
        // whoever dropped the stream; one already gone is reaped here.
        if !matches!(child.try_wait(), Ok(Some(_))) {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

/// The panes a host listed (`list` prints one JSON per pane).
pub fn parse_panes(text: &str) -> Vec<PaneInfo> {
    text.lines().filter_map(parse_pane).collect()
}

/// One listed pane; `None` for a notice or a blank line.
pub fn parse_pane(line: &str) -> Option<PaneInfo> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    value.get("pane")?;
    Some(pane_info(&value))
}

fn pane_info(value: &Value) -> PaneInfo {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let num = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let optional = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    PaneInfo {
        id: num("pane"),
        space: num("space"),
        tab: num("tab"),
        title: text("title"),
        cwd: text("cwd"),
        agent: optional("agent"),
        state: optional("state"),
        transcript: optional("transcript"),
        session_id: optional("session_id"),
        space_name: text("space_name"),
        label: text("label"),
        branch: text("branch"),
        parent: value.get("parent").and_then(Value::as_u64),
    }
}

/// One line of a host's events.
pub fn parse_event(line: &str) -> Option<PaneEvent> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    let ev = value.get("ev")?.as_str()?.to_string();
    if ev == "ready" {
        return Some(PaneEvent {
            ev,
            ..PaneEvent::default()
        });
    }
    let pane = value.get("pane")?.as_u64()?;
    let ask = value
        .get("ask")
        .filter(|ask| ask.is_object())
        .map(|ask| Ask {
            kind: ask["kind"].as_str().unwrap_or("permission").to_string(),
            tool: ask["tool"].as_str().unwrap_or_default().to_string(),
            text: ask["text"].as_str().unwrap_or_default().to_string(),
            options: ask["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|option| option.as_str().map(str::to_string))
                .collect(),
            input: match &ask["input"] {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            },
        });
    Some(PaneEvent {
        ev,
        pane,
        info: pane_info(&value),
        ask,
        initial: value.get("initial") == Some(&Value::Bool(true)),
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_hint_at_the_end_of_the_prompt_line_is_not_the_draft() {
        // Claude Code 2.1.336, right after a Ctrl+U: empty box, hint at the right.
        let rule = format!("─ ✿ waiting for input {}", "─".repeat(58));
        let empty = format!("{rule}\n›{}ctrl+y to paste deleted text\n", " ".repeat(49));
        assert_eq!(draft_from_screen(&empty).as_deref(), Some(""));
        let typed = format!(
            "{rule}\n› hola{}ctrl+y to paste deleted text\n",
            " ".repeat(44)
        );
        assert_eq!(draft_from_screen(&typed).as_deref(), Some("hola"));
        // A draft that only says the words, with no gap before them, stays.
        let said = format!("{rule}\n› ctrl+y to paste deleted text\n");
        assert_eq!(
            draft_from_screen(&said).as_deref(),
            Some("ctrl+y to paste deleted text")
        );
        // A draft of several lines: `ctrl+g to edit in Nvim` right of its last row.
        let lines = format!(
            "{rule}\n› linea uno\n  linea dos{}ctrl+g to edit in Nvim\n",
            " ".repeat(40)
        );
        assert_eq!(
            draft_from_screen(&lines).as_deref(),
            Some("linea uno\nlinea dos")
        );
    }
    /// zanagsu: an image pasted in zterm: the box's chip comes back as
    /// `[Image #1]` without zterm's caps, and the badge row names its hash.
    #[test]
    fn an_image_chip_reads_without_caps() {
        let rule = "─".repeat(60);
        let screen = rule + "\n \u{F02E9} imagen fe1c6f43\n› \u{E0B6}[Image #1]\u{E0B4} hola\n";
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some("[Image #1] hola")
        );
        assert_eq!(
            super::image_hashes_from_screen(&screen),
            vec!["fe1c6f43".to_string()]
        );
    }

    /// zanagsu: a pasted path's thumbnail rows between the rule and the prompt
    /// line still leave a box to read.
    #[test]
    fn a_box_with_a_thumbnail_is_still_the_box() {
        let rule = "\u{2500}".repeat(40);
        let thumb = "\u{10EEEE}\u{0305}\u{10EEEE}\u{030D}  ";
        let screen = format!(
            "hola\n{rule}\n{thumb}\n{thumb}\n\u{203a} hola como estas? video\n main | AUTO\n"
        );
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some("hola como estas? video")
        );
    }

    /// zanagsu: paste-thumbs' badge row over the thumbnails (one or more
    /// images pasted) is part of the box too, with or without thumbnails.
    #[test]
    fn a_box_with_image_badges_is_still_the_box() {
        let rule = format!(
            "\u{2500} \u{273f}waiting for input {}",
            "\u{2500}".repeat(40)
        );
        let badges = "\u{F02E9} imagen b375299f    \u{F02E9} imagen 7ab85ac8";
        let thumb = "\u{10EEEE}\u{0305}\u{10EEEE}\u{030D}  ";
        let prompt = "\u{203a} que onda todo bien? [Image #1] [Image #2]";
        let screen = format!("hola\n{rule}\n{badges}\n{thumb}\n{thumb}\n{prompt}\n main | AUTO\n");
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some("que onda todo bien? [Image #1] [Image #2]")
        );
        let screen = format!("hola\n{rule}\n{badges}\n{prompt}\n main | AUTO\n");
        assert!(super::draft_from_screen(&screen).is_some());
        // Thumbnails cut short end in a `↓ 2 more` row, then a blank one.
        let screen = format!(
            "hola\n{rule}\n{badges}\n{thumb}\n{thumb}\n\u{2193} 2 more\n\n{prompt}\n main | AUTO\n"
        );
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some("que onda todo bien? [Image #1] [Image #2]")
        );
        // A plain text row there is still no box.
        let screen = format!("hola\n{rule}\nnot a badge\n{prompt}\n");
        assert_eq!(super::draft_from_screen(&screen), None);
    }

    /// zanagsu: a word longer than a row (a URL, a path) is cut where the row
    /// ends and comes back whole; a row wrapped by word, even one ending at
    /// the edge, gets its space back. Screens as Claude Code 2.1.335 drew
    /// them in an 80-column pane.
    #[test]
    fn a_long_word_cut_by_the_row_comes_back_whole() {
        let rule = format!(
            "\u{2500} \u{273f} waiting for input {}",
            "\u{2500}".repeat(57)
        );
        let foot = " 0 \u{2502} AUTO                 claude-haiku-5-5 \u{b7} medium";
        let tens = "abcdefghij".repeat(12);
        let url = format!("mirá https://example.com/{tens}/fin");
        let (first, rest) = url.split_at(url.char_indices().nth(76).unwrap().0);
        let screen = format!("{rule}\n\u{203a} {first}\n  {rest}\n{foot}\n");
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some(url.as_str())
        );
        // A full row of short words wrapped by word: the space comes back.
        let words = "uno dos tres cuatro cinco seis siete ocho nueve diez once doce trece";
        let full = format!("{words} catorce");
        assert_eq!(full.chars().count() + 2, 80 - 2);
        let screen = format!("{rule}\n\u{203a} {full}\n  quince dieciseis\n{foot}\n");
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some(format!("{full} quince dieciseis").as_str())
        );
    }

    /// zanagsu: `zterm read --visible --exact` keeps the cursor row's trailing
    /// spaces: a draft ending in a space reads with it; an empty box is still
    /// empty (#74).
    #[test]
    fn the_cursor_rows_trailing_space_is_the_drafts() {
        let rule = "\u{2500}".repeat(40);
        let screen = format!("{rule}\n\u{203a} hola \n main | AUTO\n");
        assert_eq!(super::draft_from_screen(&screen).as_deref(), Some("hola "));
        let screen = format!("{rule}\n\u{203a} uno\n  dos  \n main | AUTO\n");
        assert_eq!(
            super::draft_from_screen(&screen).as_deref(),
            Some("uno\ndos  ")
        );
        let screen = format!("{rule}\n\u{203a} \n main | AUTO\n");
        assert_eq!(super::draft_from_screen(&screen).as_deref(), Some(""));
    }

    /// zanagsu: a quoted `>` line under a rule high on the screen is no box
    /// (the box is hidden by a dialog); the same line at the bottom is.
    #[test]
    fn a_quote_high_on_the_screen_is_no_box() {
        let rule = "\u{2500}".repeat(40);
        let dialog = "  Do you want to proceed?\n  \u{276f} 1. Yes\n  2. No\n".repeat(4);
        let screen = format!("{rule}\n> citado en la respuesta\n{dialog}");
        assert_eq!(super::draft_from_screen(&screen), None);
        let screen = format!("{rule}\n> hola\n main | AUTO\n");
        assert_eq!(super::draft_from_screen(&screen).as_deref(), Some("hola"));
    }

    use super::*;

    #[test]
    fn a_listed_pane_keeps_what_the_rail_shows() {
        let line = r#"{"pane":7,"space":2,"space_name":"gs","tab":1,"agent":"claude","state":"working","title":"zterm","cwd":"/home/x/dev","label":"fix tabs","branch":"feat/gs-tabs","transcript":"/tmp/a.jsonl","session_id":"abc"}"#;
        let pane = parse_pane(line).expect("a pane");
        assert_eq!(pane.id, 7);
        assert_eq!(pane.agent.as_deref(), Some("claude"));
        assert_eq!(pane.state.as_deref(), Some("working"));
        assert_eq!(pane.transcript.as_deref(), Some("/tmp/a.jsonl"));
        assert_eq!(pane.branch, "feat/gs-tabs");
        assert!(parse_pane("{\"ev\":\"ready\"}").is_none());
        assert!(parse_pane("not json").is_none());
    }

    #[test]
    fn a_state_event_carries_the_ask_it_waits_on() {
        let line = r#"{"ev":"state","pane":7,"agent":"claude","state":"ask","ask":{"kind":"permission","tool":"Bash","text":"permission to use Bash","input":"ls"},"transcript":"/tmp/a.jsonl"}"#;
        let event = parse_event(line).expect("an event");
        assert_eq!(event.state(), Some("ask"));
        assert_eq!(event.info.transcript.as_deref(), Some("/tmp/a.jsonl"));
        let ask = event.ask.expect("an ask");
        assert_eq!(ask.kind, "permission");
        assert_eq!(ask.tool, "Bash");
        assert_eq!(ask.input, "ls");
        // A question lists its options.
        let line = r#"{"ev":"state","pane":7,"state":"ask","ask":{"kind":"question","text":"Which?","options":["a","b"]}}"#;
        let event = parse_event(line).expect("an event");
        assert_eq!(
            event.ask.expect("an ask").options,
            vec!["a".to_string(), "b".to_string()]
        );
        // ready, open and close are events without a state.
        assert_eq!(parse_event(r#"{"ev":"ready"}"#).unwrap().ev, "ready");
        assert!(
            parse_event(r#"{"ev":"close","pane":7}"#)
                .unwrap()
                .state()
                .is_none()
        );
        assert!(parse_event("garbage").is_none());
    }

    #[test]
    fn an_unknown_host_is_an_error_not_a_silence() {
        assert!(from_config("tmux", "x").is_err());
        assert_eq!(from_config("zterm", "x").unwrap().kind(), "zterm");
    }

    /// A capture of Claude Code 2.1.334's bottom screen (a 200-column pane):
    /// the box's rule with its badge, the prompt line and the rows the draft
    /// wraps onto, and the session's footer. `zterm read --visible` trims a
    /// row's right edge, so a wrapped row ends where the box does.
    const WRAPPED: &str = concat!(
        "● Autocompact unchanged for Opus 5.5 · /autocompact auto to use 400k\n\n",
        "─ ✿ waiting for input ──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\n",
        "\n",
        "›\u{a0}word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word\n",
        "  word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word word\n",
        "  word word word word word word word word word word word word word word word word word word word word word word\n",
        " zanagsu-follow-native ±1 │ AUTO                                                                                                 claude-opus-5-5 · medium │ $0.000 │ 5h ▱▱▱▱▱▱▱▱ 5% · week ▰▱▱▱▱▱▱▱ 17%\n"
    );

    /// The same pane, after Esc Esc: the box's prompt line carries nothing but
    /// the `›` and the box's own space.
    const EMPTY: &str = concat!(
        "\n",
        "─ ✿ waiting for input ──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\n",
        "\n",
        "›\u{a0}\n",
        " zanagsu-follow-native ±1 │ AUTO                                                                                                 claude-opus-5-5 · medium │ $0.000 │ 5h ▱▱▱▱▱▱▱▱ 5% · week ▰▱▱▱▱▱▱▱ 17%\n",
        "\n"
    );

    /// The box an older Claude Code draws: the rule over the draft, the rule
    /// that closes it, and the `? for shortcuts` hint under the box. This
    /// draft is one the person broke: no row fills the box.
    const MULTILINE: &str = concat!(
        "● Fixed the parser.\n",
        "\n",
        "────────────────────────────────────────────────────────────\n",
        "› apply this to the pane host:\n",
        "  fn draft(&self) -> Option<String> {\n",
        "      self.read()?\n",
        "  }\n",
        "────────────────────────────────────────────────────────────\n",
        "  ? for shortcuts\n"
    );

    /// Claude Code 2.1.334 (80 columns, no closing rule) with a draft the
    /// person broke with Shift+Enter: an indented line and an empty one.
    const MULTILINE_OPEN: &str = concat!(
        "\n",
        "─ ✿ waiting for input ──────────────────────────────────────────────────────────\n",
        "\n",
        "›\u{a0}uno\n",
        "  dos\n",
        "    tres indentado\n",
        "\n",
        "  cinco tras blanco\n",
        " 0 │ AUTO                                             claude-haiku-5-5 · medium\n"
    );

    #[test]
    fn a_draft_of_several_lines_comes_back_whole_without_a_closing_rule() {
        assert_eq!(
            draft_from_screen(MULTILINE_OPEN).as_deref(),
            Some("uno\ndos\n  tres indentado\n\ncinco tras blanco")
        );
        // The hint Claude Code draws over the prompt line meanwhile is box.
        let hinted = MULTILINE_OPEN.replacen(
            "\n\n›",
            "\n                                                        ctrl+g to edit in Nvim\n›",
            1,
        );
        assert_eq!(
            draft_from_screen(&hinted).as_deref(),
            Some("uno\ndos\n  tres indentado\n\ncinco tras blanco")
        );
        // A draft that says it does not end there.
        let said = MULTILINE_OPEN.replacen("  dos\n", "  dos, how to edit in vim\n", 1);
        assert_eq!(
            draft_from_screen(&said).as_deref(),
            Some("uno\ndos, how to edit in vim\n  tres indentado\n\ncinco tras blanco")
        );
    }

    /// Claude Code's own trust dialog: a rule, then options picked with `❯`.
    const DIALOG: &str = concat!(
        "\n",
        "────────────────────\n",
        " Accessing workspace:\n",
        "\n",
        " /tmp/gsg-draft\n",
        "\n",
        " Quick safety check: is this a project you trust?\n",
        "\n",
        " ❯ No, exit\n",
        "   Yes, I trust this folder\n",
        "\n",
        " Enter to confirm · Esc to cancel\n"
    );

    #[test]
    fn a_wrapped_draft_comes_back_as_the_one_line_it_is() {
        let draft = draft_from_screen(WRAPPED).expect("the box's draft");
        assert!(draft.starts_with("word word"), "{draft:?}");
        assert!(draft.ends_with("word"), "{draft:?}");
        assert!(
            !draft.contains('\n'),
            "its wrapped rows are one line: {draft:?}"
        );
        assert!(
            !draft.starts_with('\u{a0}'),
            "the box's own space is no text"
        );
        assert_eq!(draft.matches("word").count(), 100, "{draft:?}");
        assert!(
            !draft.contains("wordword"),
            "a wrap keeps its space: {draft:?}"
        );
        // The empty box under the same rules holds nothing.
        assert_eq!(draft_from_screen(EMPTY).as_deref(), Some(""));
    }

    #[test]
    fn the_lines_of_a_draft_are_kept_as_the_person_broke_them() {
        assert_eq!(
            draft_from_screen(MULTILINE).as_deref(),
            Some(
                "apply this to the pane host:\nfn draft(&self) -> Option<String> {\n    self.read()?\n}"
            )
        );
    }

    #[test]
    fn a_hint_under_the_box_is_not_part_of_the_draft() {
        let screen = WRAPPED.replace(
            " zanagsu-follow-native",
            "  ctrl+y to paste deleted text · ✓ Update installed · Restart to update\n zanagsu-follow-native",
        );
        let draft = draft_from_screen(&screen).expect("the box's draft");
        assert!(!draft.contains("paste deleted"), "{draft:?}");
        assert_eq!(draft.matches("word").count(), 100);
    }

    /// zanagsu: a real capture (Claude Code 2.1.334, 159 columns) of the
    /// prompt the user wrote in zterm: word-wrapped over four rows, two video
    /// paths drawn as chips (their badge row and thumbnails above the prompt
    /// line, a blank row between) and the transcript hint under the box. The
    /// desktop read it as only its first rows ("...sinocrnizado por ejemplo"),
    /// so pushes from the composer never matched the box and it kept the text
    /// after the prompt was sent.
    #[test]
    fn a_word_wrapped_draft_with_chips_comes_back_whole() {
        let screen = include_str!("../tests/screens/wrapped-chips.txt");
        let draft = draft_from_screen(screen).expect("the box's draft");
        assert!(
            draft.starts_with("corregir porque no me deja borrar"),
            "{draft:?}"
        );
        assert!(
            draft.contains("no esta bien sinocrnizado por ejemplo"),
            "{draft:?}"
        );
        assert!(
            draft.contains("que aparecen y desaparecen en el desktop"),
            "{draft:?}"
        );
        assert!(
            draft.ends_with("en el dekstop dice tres cosas"),
            "{draft:?}"
        );
        assert!(
            !draft.contains('\n'),
            "its wrapped rows are one line: {draft:?}"
        );
        assert!(!draft.contains("Transcript"), "{draft:?}");
        // The same box once sent: empty, under the turn's band.
        let sent = screen
            .lines()
            .map(|line| match line {
                l if l.starts_with('\u{203a}') => "\u{203a}\u{a0}",
                l if l.starts_with("  ") && !l.contains("Transcript") => "",
                l => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let sent = sent.replace("waiting for input", "working\u{2026}");
        assert_eq!(draft_from_screen(&sent).as_deref(), Some(""));
    }

    /// zanagsu: Claude Code 2.1.334 after a Ctrl+U (the desktop clears a long
    /// draft so): its hint sits between the rule and the prompt line. The box
    /// read as absent, so the desktop stopped pushing and the pane's box
    /// overwrote what the person typed next in the composer.
    #[test]
    fn a_hint_over_the_prompt_line_is_still_the_box() {
        let rule = format!(
            "\u{2500} \u{273f} waiting for input {}",
            "\u{2500}".repeat(60)
        );
        let hint = format!("{}ctrl+y to paste deleted text", " ".repeat(50));
        let footer = " 0 \u{2502} AUTO          claude-haiku-5-5 \u{b7} medium";
        let empty = format!("\n{rule}\n{hint}\n\u{203a}\u{a0}\n{footer}\n");
        assert_eq!(draft_from_screen(&empty).as_deref(), Some(""));
        let typed = format!("\n{rule}\n{hint}\n\u{203a}\u{a0}hola\n{footer}\n");
        assert_eq!(draft_from_screen(&typed).as_deref(), Some("hola"));
    }

    #[test]
    fn a_screen_that_is_not_the_box_has_no_draft() {
        assert_eq!(draft_from_screen(DIALOG), None);
        assert_eq!(draft_from_screen("hello\nworld\n"), None);
        assert_eq!(draft_from_screen(""), None);
    }
}
