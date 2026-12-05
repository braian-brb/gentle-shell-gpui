//! zanagsu: `HOT_BASE_ID`, the fingerprint of what cannot reload in place
//! (this dylib, gentle-keep, the base, the lockfile, the compiler and its
//! flags; port of crates/hot/hot-gpui/build.rs). The base only mounts an app
//! build with its own fingerprint; another one relaunches the base.
use std::hash::{DefaultHasher, Hash, Hasher};

fn main() {
    let mut h = DefaultHasher::new();
    for f in [
        "build.rs",
        "Cargo.toml",
        "src/lib.rs",
        "../keep/Cargo.toml",
        "../keep/src/lib.rs",
        "../keep/src/term.rs",
        "../pi-rpc/Cargo.toml",
        "../app/src/bin-hot-app-base.rs",
        "../../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={f}");
        std::fs::read(f).unwrap_or_default().hash(&mut h);
    }
    // The vendored crates (gpui-pre-wgpu: the renderer) are built into this
    // dylib but change neither Cargo.lock nor the files above: without them a
    // renderer change mounted the new app over the old libhot_deps.so.
    println!("cargo:rerun-if-changed=../../vendor");
    let mut vendored = Vec::new();
    let mut dirs = vec![std::path::PathBuf::from("../../vendor")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                vendored.push(path);
            }
        }
    }
    vendored.sort();
    for path in vendored {
        path.hash(&mut h);
        std::fs::read(&path).unwrap_or_default().hash(&mut h);
    }
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = std::process::Command::new(rustc)
        .arg("-vV")
        .output()
        .map(|o| o.stdout);
    version.unwrap_or_default().hash(&mut h);
    for k in [
        "PROFILE",
        "TARGET",
        "OPT_LEVEL",
        "CARGO_ENCODED_RUSTFLAGS",
        "HOT_BASE_SALT",
    ] {
        println!("cargo:rerun-if-env-changed={k}");
        std::env::var(k).ok().hash(&mut h);
    }
    println!("cargo:rustc-env=HOT_BASE_ID={:016x}", h.finish());
}
