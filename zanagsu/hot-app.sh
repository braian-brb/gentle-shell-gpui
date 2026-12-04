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
#   sh zanagsu/hot-app.sh prebuild DIR   the e2e's builds, ahead (gate.sh):
#       DIR/A (base + app) and DIR/salt (a new base, HOT_BASE_SALT, built in
#       target/hot/salt) in parallel, then DIR/B (the app again, another
#       -C metadata). Each dir gets .ready (or .failed) when done; the e2e
#       (HOT_A= HOT_B= HOT_SALT=) wait for it. The e2e's mark is not baked
#       in (the app reads it from GENTLE_HOT_MARK_FILE at mount), but each
#       build bakes its own id (A-<run>, B-<run>, salt-<run>, in DIR/X/.id):
#       the title is "<mark> <id>", so an e2e knows which .so is mounted.
#
# HOT_BUILD_ID=ID bakes ID into the app (GENTLE_HOT_MARK, appended to the
# title after the mark file's text) and HOT_COPY_TO gets it as .id.
#
# HOT_TARGET_DIR overrides target/hot; HOT_COPY_TO=DIR copies what was built
# into DIR, under the same flock as the build (another e2e's build in the
# same target dir can't swap the .so between build and copy).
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
# HOT_DAILY=1 links with lld unless told otherwise, as update.sh does: the
# linker goes in RUSTFLAGS, and a daily build with the other one (a bare
# `HOT_DAILY=1 sh zanagsu/hot-app.sh app`) compiled a second copy of every
# dep in target/hot-daily (344 s) for an app the lld-built base runs.
crate_type=${HOT_CRATE_TYPE:-dylib}
linker=${HOT_LINKER:-cc}
[ "${HOT_DAILY:-}" = 1 ] && linker=${HOT_LINKER:-lld}
profile=${HOT_PROFILE:-dev} metadata=${HOT_METADATA:-new}
flags="-C prefer-dynamic"
[ "$linker" = lld ] && flags="$flags -C link-arg=-fuse-ld=lld"
# The target dir reaches cargo as --target-dir and the flags as RUSTFLAGS on
# each cargo call, never exported: CARGO_TARGET_DIR in rustc's environment
# enters sccache's key (0 hits between target dirs, 47 of 63 without it),
# and `run` handed both to the daily desktop and all it spawns (bridges, its
# zterm, a shell there: 18 zterm and 17 bridges had them): a cargo build
# there would land in target/hot-daily with -C prefer-dynamic, and rebuild
# the next normal target dir it touched.
unset CARGO_TARGET_DIR RUSTFLAGS
if [ "${HOT_DAILY:-}" = 1 ]; then
    profile=hot crate_type=cdylib
    tdir="$here/target/hot-daily"
else
    tdir="${HOT_TARGET_DIR:-$here/target/hot}"
fi
case "${1:-}" in
app | "")
    if [ -z "${HOT_APP_LOCKED:-}" ]; then
        mkdir -p "$tdir"
        HOT_APP_LOCKED=1 exec flock "$tdir/.hot-app.lock" sh "$0" "$@"
    fi
    ;;
esac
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
    if [ -z "$patch" ]; then sub=$1; shift; (cd "$here" && RUSTFLAGS="$flags" cargo "$sub" --locked --target-dir "$tdir" "$@"); return; fi
    lock=$tdir/Cargo.lock
    mkdir -p "$tdir"
    # A run killed mid-build left the hot lock in place: put the root one back.
    [ -f "$lock.swapped" ] && cp "$tdir/Cargo.lock.root" "$here/Cargo.lock"
    cp "$here/Cargo.lock" "$tdir/Cargo.lock.root"
    touch "$lock.swapped"
    [ -f "$lock" ] && cp "$lock" "$here/Cargo.lock"
    trap 'cp "$tdir/Cargo.lock.root" "$here/Cargo.lock"' EXIT INT TERM
    st=0
    sub=$1; shift; (cd "$here" && RUSTFLAGS="$flags" cargo "$sub" --config "$patch" --target-dir "$tdir" "$@") || st=$?
    cp "$here/Cargo.lock" "$lock"
    cp "$tdir/Cargo.lock.root" "$here/Cargo.lock"
    trap - EXIT INT TERM
    rm -f "$lock.swapped"
    return $st
}
if [ "$profile" = dev ]; then out=$tdir/debug; else out=$tdir/$profile; fi
# What runs: the build dir, or the daily install.
live=$out
[ "${HOT_DAILY:-}" = 1 ] && live=$tdir/live
# metadata=new: the app's incremental cache is never reused under a fresh
# metadata (and leaves ~600 MB per build): off for this package only, base
# included (same profile, so the base build doesn't rebuild it back). Not
# CARGO_INCREMENTAL=0: that changes every workspace crate's fingerprint and
# rebuilds gentle-core, pi-rpc… (and hot-deps) on each switch.
noinc=""
[ "$metadata" = new ] && noinc="--config profile.$profile.package.gentle-shell-gpui.incremental=false"
app() {
    # The [lib] is rlib only (the daily build never links a dylib): the dylib
    # comes from `cargo rustc --crate-type`.
    # A fresh -C metadata per build: otherwise its types keep the old build's
    # TypeIds and old observers read new globals with the old layout.
    meta=""
    [ "$metadata" = new ] && meta="-C metadata=hot$(date +%s%N)"
    # HOT_BUILD_ID: only the app's own build sees it (option_env! is tracked:
    # a new id rebuilds the app, never the base nor hot-deps).
    if [ -n "${HOT_BUILD_ID:-}" ]; then
        GENTLE_HOT_MARK=$HOT_BUILD_ID cargo_hot rustc $noinc -q --profile "$profile" -p gentle-shell-gpui --lib --features hot --crate-type "$crate_type" -- $meta
    else
        cargo_hot rustc $noinc -q --profile "$profile" -p gentle-shell-gpui --lib --features hot --crate-type "$crate_type" -- $meta
    fi
}
# HOT_COPY_TO: the files $@ of the build into that dir (one rename each).
copy_to() {
    [ -n "${HOT_COPY_TO:-}" ] || return 0
    mkdir -p "$HOT_COPY_TO"
    for f in "$@"; do cp "$out/$f" "$HOT_COPY_TO/.$f.new" && mv -f "$HOT_COPY_TO/.$f.new" "$HOT_COPY_TO/$f"; done
    if [ -n "${HOT_BUILD_ID:-}" ]; then echo "$HOT_BUILD_ID" >"$HOT_COPY_TO/.id"; else rm -f "$HOT_COPY_TO/.id"; fi
}
case "${1:-}" in
app) app && copy_to libgentle_shell_gpui.so ;;
prebuild)
    dir=${2:?usage: hot-app.sh prebuild DIR}
    mkdir -p "$dir"
    dir=$(cd "$dir" && pwd)
    rm -rf "$dir/A" "$dir/B" "$dir/salt"
    mkdir -p "$dir/A" "$dir/B" "$dir/salt"
    # The salted base rebuilds hot-deps under another hash: in a dir of its
    # own, seeded from target/hot by reflink (no copy on btrfs) so only what
    # the salt touches builds.
    salt=$tdir/salt
    rm -rf "$salt"
    mkdir -p "$salt/${out##*/}"
    [ -d "$out/deps" ] && flock "$tdir/.hot-app.lock" \
        cp -r --reflink=auto --preserve=timestamps "$out/deps" "$out/build" "$out/.fingerprint" "$salt/${out##*/}/"
    built() { if "$@"; then touch "$HOT_COPY_TO/.ready"; else touch "$HOT_COPY_TO/.failed"; return 1; fi; }
    run_id="$$-$(date +%s)"
    (export HOT_COPY_TO="$dir/A" HOT_BUILD_ID="A-$run_id"; built sh "$0") &
    a=$!
    (export HOT_COPY_TO="$dir/salt" HOT_TARGET_DIR="$salt" HOT_BASE_SALT="pre-$run_id" HOT_BUILD_ID="salt-$run_id"; built sh "$0") &
    s=$!
    st=0
    wait "$a" || st=1
    [ $st = 0 ] && { (export HOT_COPY_TO="$dir/B" HOT_BUILD_ID="B-$run_id"; built sh "$0" app) || st=1; } || touch "$dir/B/.failed"
    wait "$s" || st=1
    exit $st
    ;;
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
    cargo_hot rustc $noinc -q --profile "$profile" -p gentle-shell-gpui --features hot --bin hot-app-base -- $basecfg
    rustc --print sysroot > "$out/sysroot"
    app
    copy_to sysroot libhot_deps.so hot-app-base libgentle_shell_gpui.so
    ;;
esac
