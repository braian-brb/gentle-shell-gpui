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
    crate::park(key(id), live);
}

/// Take back the live terminal parked under `id`.
pub fn take(id: &str) -> Option<Live> {
    crate::take(&key(id))
}
