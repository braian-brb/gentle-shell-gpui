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
#
# HOT_DAILY=1 is the daily desktop's own build (zanagsu/update.sh): target
# dir target/hot-daily, and `install` copies base + libs + app into
# target/hot-daily/live, the only dir the daily desktop runs from and
# watches (`run` with HOT_DAILY=1). Dev builds and the e2e (target/hot) never
# touch it.
#   HOT_DAILY=1 sh zanagsu/hot-app.sh install
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
# HOT_PROFILE=dev|hot (hot: optimized deps, see [profile.hot]).
# HOT_METADATA=new|const: new = fresh -C metadata per app build (full
# rebuild, safe TypeIds); const = incremental (needs the gpui fix).
# HOT_LINKER=lld|cc: lld links the dylibs faster. Changing PROFILE or
# LINKER rebuilds the deps once (their own dir per profile).
# HOT_CRATE_TYPE=dylib|cdylib: cdylib skips the crate metadata nobody reads
# (the base dlopens it): about half the reload time.
crate_type=${HOT_CRATE_TYPE:-dylib}
profile=${HOT_PROFILE:-dev} metadata=${HOT_METADATA:-new} linker=${HOT_LINKER:-cc}
flags="-C prefer-dynamic"
[ "$linker" = lld ] && flags="$flags -C link-arg=-fuse-ld=lld"
if [ "${HOT_DAILY:-}" = 1 ]; then
    profile=hot crate_type=cdylib
    export CARGO_TARGET_DIR="$here/target/hot-daily" RUSTFLAGS="$flags"
else
    export CARGO_TARGET_DIR="$here/target/hot" RUSTFLAGS="$flags"
fi
# HOT_METADATA=const builds against the patched gpui (zanagsu/hot-gpui.patch:
# generations, App/Window::hot_reset). The root Cargo.toml/Cargo.lock never
# learn it: the patch goes in by --config and the lock with the patched path
# lives in target/hot/Cargo.lock, swapped in only while cargo runs (cargo
# stable has no --lockfile-path).
patch=""
basecfg="--check-cfg cfg(gentle_hot_gen)"
if [ "$metadata" = const ]; then
    sh "$here/zanagsu/hot-gpui-patch.sh"
    patch="patch.crates-io.gpui-pre.path=\"$here/crates/hot/target/gpui-pre\""
    basecfg="$basecfg --cfg gentle_hot_gen"
fi
cargo_hot() {
    if [ -z "$patch" ]; then sub=$1; shift; (cd "$here" && cargo "$sub" --locked "$@"); return; fi
    lock=$CARGO_TARGET_DIR/Cargo.lock
    mkdir -p "$CARGO_TARGET_DIR"
    # A run killed mid-build left the hot lock in place: put the root one back.
    [ -f "$lock.swapped" ] && cp "$CARGO_TARGET_DIR/Cargo.lock.root" "$here/Cargo.lock"
    cp "$here/Cargo.lock" "$CARGO_TARGET_DIR/Cargo.lock.root"
    touch "$lock.swapped"
    [ -f "$lock" ] && cp "$lock" "$here/Cargo.lock"
    trap 'cp "$CARGO_TARGET_DIR/Cargo.lock.root" "$here/Cargo.lock"' EXIT INT TERM
    st=0
    sub=$1; shift; (cd "$here" && cargo "$sub" --config "$patch" "$@") || st=$?
    cp "$here/Cargo.lock" "$lock"
    cp "$CARGO_TARGET_DIR/Cargo.lock.root" "$here/Cargo.lock"
    trap - EXIT INT TERM
    rm -f "$lock.swapped"
    return $st
}
if [ "$profile" = dev ]; then out=$CARGO_TARGET_DIR/debug; else out=$CARGO_TARGET_DIR/$profile; fi
# What runs: the build dir, or the daily install.
live=$out
[ "${HOT_DAILY:-}" = 1 ] && live=$CARGO_TARGET_DIR/live
app() {
    # The [lib] is rlib only (the daily build never links a dylib): the dylib
    # comes from `cargo rustc --crate-type`.
    # A fresh -C metadata per build: otherwise its types keep the old build's
    # TypeIds and old observers read new globals with the old layout.
    meta=""
    [ "$metadata" = new ] && meta="-C metadata=hot$(date +%s%N)"
    cargo_hot rustc -q --profile "$profile" -p gentle-shell-gpui --lib --features hot --crate-type "$crate_type" -- $meta
}
case "${1:-}" in
app) app ;;
install)
    # The new set goes into a copy beside live, swapped in with one atomic
    # exchange (renameat2): a failed copy leaves live whole, never a mix of
    # builds. A running base keeps its mapped copies; it sees the new app's
    # mtime on its next look.
    [ "${HOT_DAILY:-}" = 1 ] || { echo "hot-app.sh: install is for HOT_DAILY=1" >&2; exit 2; }
    mkdir -p "$live"
    next="$live.next"
    rm -rf "$next"
    cp -a "$live" "$next" || { rm -rf "$next"; exit 1; }
    for f in sysroot libhot_deps.so hot-app-base libgentle_shell_gpui.so; do
        cp "$out/$f" "$next/.$f.new" && mv -f "$next/.$f.new" "$next/$f" || { rm -rf "$next"; exit 1; }
    done
    mv --exchange -T "$next" "$live" || { rm -rf "$next"; exit 1; }
    rm -rf "$next"
    ;;
run)
    # The desktop and everything it spawns (agents, its terminal, builds run
    # there) get their own scope: inside the compositor's cgroup, systemd-oomd
    # killed the whole Hyprland session when they ate RAM+swap.
    if [ -z "${GSG_SCOPED:-}" ] && systemd-run --user --scope --quiet true >/dev/null 2>&1; then
        GSG_SCOPED=1 exec systemd-run --user --scope --quiet --collect --slice=app.slice --unit="gsg-desktop-$$" sh "$0" "$@"
    fi
    unset GSG_SCOPED
    # Arguments go to the base (the daily desktop passes --profile zanagsu).
    # The build leaves its sysroot beside the base (a launch from the
    # compositor may have no rustc on PATH).
    shift
    sysroot=$(cat "$live/sysroot" 2>/dev/null || rustc --print sysroot 2>/dev/null || true)
    LD_LIBRARY_PATH="$live/deps:$live:$sysroot/lib/rustlib/x86_64-unknown-linux-gnu/lib"
    export LD_LIBRARY_PATH
    # The daily desktop (GSG_HOT_DIST = target/dist's binary) never stays
    # closed: a base that can't even start goes back to the normal binary.
    if [ -n "${GSG_HOT_DIST:-}" ] && ! "$live/hot-app-base" --base-id >/dev/null 2>&1; then
        d=$GSG_HOT_DIST; unset LD_LIBRARY_PATH GSG_HOT_DIST HOT_DAILY
        GSG_HOT=0 exec "$d" "$@"
    fi
    exec "$live/hot-app-base" "$@"
    ;;
*)
    # Same package and features as app(): any other selection resolves some dep
    # differently and rebuilds libhot_deps.so under another hash.
    cargo_hot rustc -q --profile "$profile" -p gentle-shell-gpui --features hot --bin hot-app-base -- $basecfg
    rustc --print sysroot > "$out/sysroot"
    app
    ;;
esac
