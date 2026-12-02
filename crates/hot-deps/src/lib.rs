//! zanagsu: GPUI, the Kit and gentle-keep as one shared library (see Cargo.toml).
pub use gentle_keep;
pub use pi_rpc;
pub use gpui_kit;
pub use libloading;

/// The fingerprint of what cannot reload in place (16 hex digits, build.rs).
pub const BASE_ID: &str = env!("HOT_BASE_ID");

/// `BASE_ID` as bytes, for the app's `HOT_UI_BASE_ID` static.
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
