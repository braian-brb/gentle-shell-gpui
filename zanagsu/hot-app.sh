#!/bin/sh
# zanagsu: builds the real app's hot mode into target/hot/debug: the base
# (hot-app-base), libhot_deps.so (GPUI + the Kit, shared) and the app as
# libgentle_shell_gpui.so. Running it again while the base runs reloads the
# app in the same window. `-C prefer-dynamic` gives one libstd for all
# (without it: "cannot satisfy dependencies so std only shows up once");
# its own target dir so the daily build's artifacts are untouched.
#
#   sh zanagsu/hot-app.sh          build base + app
#   sh zanagsu/hot-app.sh app      rebuild only the app (the reload)
#   sh zanagsu/hot-app.sh run      run the base (after a build)
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
export CARGO_TARGET_DIR="$here/target/hot" RUSTFLAGS="-C prefer-dynamic"
out=$CARGO_TARGET_DIR/debug
app() {
    # The [lib] is rlib only (the daily build never links a dylib): the dylib
    # comes from `cargo rustc --crate-type`.
    # A fresh -C metadata per build: otherwise its types keep the old build's
    # TypeIds and old observers read new globals with the old layout.
    (cd "$here" && cargo rustc -q --locked -p gentle-shell-gpui --lib --features hot --crate-type dylib -- -C metadata=hot$(date +%s%N))
}
case "${1:-}" in
app) app ;;
run)
    sysroot=$(rustc --print sysroot)
    LD_LIBRARY_PATH="$out/deps:$out:$sysroot/lib/rustlib/x86_64-unknown-linux-gnu/lib" exec "$out/hot-app-base"
    ;;
*)
    # Same package and features as app(): any other selection resolves some dep
    # differently and rebuilds libhot_deps.so under another hash.
    (cd "$here" && cargo rustc -q --locked -p gentle-shell-gpui --features hot --bin hot-app-base)
    app
    ;;
esac
