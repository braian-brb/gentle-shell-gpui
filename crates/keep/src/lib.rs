//! zanagsu: what outlives a reload of the UI in the same process.
//!
//! With the hot setup the app crate is a dylib loaded again on every build;
//! this crate lives in the stable shared library, so its statics and types
//! are the same across reloads. A view being dropped by a reload parks its
//! live parts here under a persistent key (the tab/pane id), and the new
//! view with that key takes them back instead of starting fresh. Everything
//! parked must be made only of stable types (this crate, `pi-rpc`,
//! `alacritty_terminal`, std): never a type of the app crate.

use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub mod term;

static RELOADING: AtomicBool = AtomicBool::new(false);

/// The base sets this right before dropping the old root view, and clears it
/// once the new one is mounted. Off (the plain binary) nothing is parked.
pub fn set_reloading(on: bool) {
    RELOADING.store(on, Ordering::SeqCst);
}

/// Whether views being dropped now should park instead of ending.
pub fn reloading() -> bool {
    RELOADING.load(Ordering::SeqCst)
}

fn slots() -> &'static Mutex<HashMap<String, Box<dyn Any + Send>>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Box<dyn Any + Send>>>> = OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

/// Park `value` under `key`, replacing (and dropping) what was there.
pub fn park<T: Any + Send>(key: impl Into<String>, value: T) {
    let old = slots().lock().unwrap().insert(key.into(), Box::new(value));
    old.iter().for_each(|v| end(v.as_ref()));
}

/// Take back what was parked under `key`, if it is a `T`. A value of another
/// type stays parked.
pub fn take<T: Any + Send>(key: &str) -> Option<T> {
    let mut slots = slots().lock().unwrap();
    if !slots.get(key)?.is::<T>() {
        return None;
    }
    slots.remove(key)?.downcast::<T>().ok().map(|b| *b)
}

/// Drop everything still parked (nobody claimed it after a reload).
pub fn clear() {
    let all: Vec<_> = slots().lock().unwrap().drain().collect();
    all.iter().for_each(|(_, v)| end(v.as_ref()));
}

/// Dropping a parked terminal does not wake its pty thread: tell it to stop.
fn end(value: &(dyn Any + Send)) {
    if let Some(live) = value.downcast_ref::<term::Live>() {
        live.shutdown();
    }
}
