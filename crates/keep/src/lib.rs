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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Which mount of the app this is: the base bumps it right before mounting a
/// build (0 in the plain binary, never bumped). A background loop of the app
/// (theme poller, power poller, diagnostics sampler) keeps the value it
/// started with and ends once another build is mounted: the daily desktop
/// has no hot reset, so an old build's detached tasks ran forever, one more
/// set per reload.
pub fn mount_generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// The base, right before each mount.
pub fn next_mount_generation() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// A parked value and how to end it when nobody takes it back. The closure
/// may be code of an old build: old builds are never unloaded.
struct Parked {
    value: Box<dyn Any + Send>,
    end: Box<dyn Fn(&(dyn Any + Send)) + Send>,
}

impl Parked {
    fn end(self) {
        (self.end)(self.value.as_ref());
    }
}

fn slots() -> &'static Mutex<HashMap<String, Parked>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Parked>>> = OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

/// Park `value` under `key` with what ends it (a terminal's or an agent's
/// shutdown) if nobody takes it back; replaces (and ends) what was there.
pub fn park_with<T: Any + Send>(
    key: impl Into<String>,
    value: T,
    end: impl Fn(&T) + Send + 'static,
) {
    let parked = Parked {
        value: Box::new(value),
        end: Box::new(move |v| v.downcast_ref::<T>().iter().for_each(|v| end(v))),
    };
    let old = slots().lock().unwrap().insert(key.into(), parked);
    old.into_iter().for_each(Parked::end);
}

/// Park `value` under `key`; dropping is all it needs to end.
pub fn park<T: Any + Send>(key: impl Into<String>, value: T) {
    park_with(key, value, |_| {});
}

/// Take back what was parked under `key`, if it is a `T`. A value of another
/// type stays parked.
pub fn take<T: Any + Send>(key: &str) -> Option<T> {
    let mut slots = slots().lock().unwrap();
    if !slots.get(key)?.value.is::<T>() {
        return None;
    }
    slots.remove(key)?.value.downcast::<T>().ok().map(|b| *b)
}

/// End what is parked under a key `wanted` says no to: its tab was closed or
/// is not in the restored layout. What a tab not built yet will take stays.
pub fn retain(wanted: impl Fn(&str) -> bool) {
    let gone: Vec<_> = {
        let mut slots = slots().lock().unwrap();
        let keys: Vec<_> = slots.keys().filter(|k| !wanted(k)).cloned().collect();
        keys.iter().filter_map(|k| slots.remove(k)).collect()
    };
    gone.into_iter().for_each(Parked::end);
}

/// End everything still parked.
pub fn clear() {
    retain(|_| false);
}

/// A lock for tests that use the process-wide `set_reloading`.
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// zanagsu: process-wide values of the hot app that no layout owns (the
/// instance channel, target/dist's binary, the once-per-process flags):
/// `retain` and `clear` never end them. Stable types only, as above.
pub mod process {
    use std::any::Any;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    type Slots = Mutex<HashMap<String, Box<dyn Any + Send + Sync>>>;

    fn slots() -> &'static Slots {
        static SLOTS: OnceLock<Slots> = OnceLock::new();
        SLOTS.get_or_init(Default::default)
    }

    /// Sets `key` (replacing what was there).
    pub fn set<T: Any + Send + Sync>(key: &str, value: T) {
        slots()
            .lock()
            .unwrap()
            .insert(key.to_string(), Box::new(value));
    }

    /// A copy of `key`'s value, if it is a `T`.
    pub fn get<T: Any + Send + Sync + Clone>(key: &str) -> Option<T> {
        slots()
            .lock()
            .unwrap()
            .get(key)?
            .downcast_ref::<T>()
            .cloned()
    }
}

/// Values kept for the life of the process on the UI thread only, with no
/// `Send` bound (GPUI types such as the Kit's key bindings hold `Rc`s). Stable
/// types only, as above.
pub mod ui_thread {
    use std::any::Any;
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static SLOTS: RefCell<HashMap<String, Box<dyn Any>>> = RefCell::new(HashMap::new());
    }

    /// Sets `key` (replacing what was there).
    pub fn set<T: Any>(key: &str, value: T) {
        SLOTS.with(|slots| slots.borrow_mut().insert(key.to_string(), Box::new(value)));
    }

    /// A copy of `key`'s value, if it is a `T`.
    pub fn get<T: Any + Clone>(key: &str) -> Option<T> {
        SLOTS.with(|slots| slots.borrow().get(key)?.downcast_ref::<T>().cloned())
    }
}
