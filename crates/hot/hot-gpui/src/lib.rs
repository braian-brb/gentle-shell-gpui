//! GPUI as one shared library: the base binary and every UI build link this
//! `libhot_gpui.so`, so entities, windows and type ids are the same in both.
pub use gpui;
pub use gpui_platform;

/// The fingerprint of the shared base (16 hex digits, see `build.rs`).
pub const BASE_ID: &str = env!("HOT_BASE_ID");

/// `BASE_ID` as bytes, for the UI's `HOT_UI_BASE_ID` static.
pub const fn base_id() -> [u8; 16] {
    let b = BASE_ID.as_bytes();
    let mut out = [0u8; 16];
    let mut i = 0;
    while i < 16 && i < b.len() {
        out[i] = b[i];
        i += 1;
    }
    out
}
