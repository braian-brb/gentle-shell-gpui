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
    (cd "$here" && cargo rustc -q --locked -p gentle-shell-gpui --lib --features hot --crate-type dylib)
    # Same package set and features as the base build would not matter here:
    # this graph already holds hot-deps, so its hash matches the base's.
}
case "${1:-}" in
app) app ;;
run)
    sysroot=$(rustc --print sysroot)
    LD_LIBRARY_PATH="$out/deps:$out:$sysroot/lib/rustlib/x86_64-unknown-linux-gnu/lib" exec "$out/hot-app-base"
    ;;
*)
    (cd "$here" && cargo build -q --locked -p hot-deps -p gentle-shell-gpui --features gentle-shell-gpui/hot --bin hot-app-base)
    app
    ;;
esac
