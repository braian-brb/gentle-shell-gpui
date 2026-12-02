//! A terminal's live parts in stable types: the listener bridge (a channel
//! instead of an app type as the `Term`'s `EventListener`) and the parked
//! bundle a view leaves behind on a reload.

use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;

/// Forwards PTY/terminal events from the I/O thread over a channel.
#[derive(Clone)]
pub struct Listener(pub async_channel::Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.try_send(event);
    }
}

/// A running terminal: the grid, the PTY's I/O thread (which owns the PTY
/// and the child) and the receiving end of its events.
pub struct Live {
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub pty: EventLoopSender,
    pub events: async_channel::Receiver<Event>,
    /// The child's pid, when known.
    pub pid: Option<u32>,
    /// What the app.s idle probe was made of, to make it again.
    pub idle: Option<IdleParts>,
}

impl Live {
    /// Ends the child (a real close, not a reload).
    pub fn shutdown(&self) {
        let _ = self.pty.send(Msg::Shutdown);
    }
}

/// The parking key of a terminal.
pub fn key(id: &str) -> String {
    format!("term:{id}")
}

/// Park a live terminal under its id.
pub fn park(id: &str, live: Live) {
    crate::park_with(key(id), live, Live::shutdown);
}

/// Take back the live terminal parked under `id`.
pub fn take(id: &str) -> Option<Live> {
    crate::take(&key(id))
}

/// A shell idle probe in stable parts: a duplicate of the PTY's master side
/// (Unix), the shell's pid and its program name.
pub struct IdleParts {
    pub master: Option<std::fs::File>,
    pub pid: u32,
    pub name: std::ffi::OsString,
}

thread_local! {
    static NEXT_KEY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The key the next terminal built should use (a restored pane's).
pub fn set_next_key(key: Option<String>) {
    NEXT_KEY.with(|next| *next.borrow_mut() = key);
}

/// That key, once; a fresh one when none was set.
pub fn take_next_key() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    NEXT_KEY
        .with(|next| next.borrow_mut().take())
        .unwrap_or_else(|| {
            let n = N.fetch_add(1, Ordering::Relaxed);
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            format!("{}-{t:x}-{n}", std::process::id())
        })
}
