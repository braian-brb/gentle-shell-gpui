//! `HOT_BASE_ID`: the fingerprint of what cannot reload in place (this shared
//! GPUI dylib, the base and the types they pass, the lockfile, the compiler and
//! its flags). The base only mounts a `libhot_ui.so` with its own fingerprint;
//! with another one it relaunches itself with the new binary.
//! `HOT_BASE_SALT` goes in too, so the e2e can force a new base without edits.
use std::hash::{DefaultHasher, Hash, Hasher};

fn main() {
    let mut h = DefaultHasher::new();
    for f in ["build.rs", "Cargo.toml", "src/lib.rs", "../hot-base/src/main.rs", "../hot-base/Cargo.toml", "../Cargo.lock"] {
        println!("cargo:rerun-if-changed={f}");
        std::fs::read(f).unwrap_or_default().hash(&mut h);
    }
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = std::process::Command::new(rustc).arg("-vV").output().map(|o| o.stdout);
    version.unwrap_or_default().hash(&mut h);
    for k in ["PROFILE", "TARGET", "OPT_LEVEL", "CARGO_ENCODED_RUSTFLAGS", "HOT_BASE_SALT"] {
        println!("cargo:rerun-if-env-changed={k}");
        std::env::var(k).ok().hash(&mut h);
    }
    println!("cargo:rustc-env=HOT_BASE_ID={:016x}", h.finish());
}
