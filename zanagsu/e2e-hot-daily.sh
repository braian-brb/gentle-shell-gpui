#!/bin/sh
# zanagsu: the DAILY hot desktop (target/dist exec'ing the installed base,
# ZANAGSU.md patch 16) in a headless sway, on a throwaway copy of the repo
# layout ($tmp/repo: zanagsu/hot-app.sh, target/dist, target/hot-daily/live)
# with a throwaway HOME and data dir: the real target/hot-daily is never
# written. Checks: second-launch requests (`workspace …`, gentle-open,
# gentle-browser, gentle-device) reach the app and act, also after a reload;
# the shims point at target/dist's binary; a terminal of the app has none of
# the base's variables; a relaunch for a new base waits while a terminal runs
# a command (the exec would cut it) and goes once it ends; closing the window
# ends the process. No keys sent. Processes are found among the base's own
# descendants and killed by pid (never pkill: other e2e may run beside).
#
#   sh zanagsu/e2e-hot-daily.sh      KEEP=1 keeps the tmp dir
#   HOT_A=… HOT_B=… HOT_SALT=… sh zanagsu/e2e-hot-daily.sh
#       builds made ahead (hot-app.sh prebuild DIR: DIR/A, DIR/B, DIR/salt;
#       each waited for by its .ready). Without them the e2e runs the same
#       prebuild in its tmp dir, in the background while the steps with A run.
#
# Needs target/dist/gentle-shell-gpui built from this tree. Run outside
# Claude Code's sandbox (sway wants /dev/dri). Exits 0 on PASS.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/hot-daily-e2e.XXXXXX")
pids=""
cleanup() {
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
    case ${repo:-} in "$tmp"/* | "") ;; *) if [ "${KEEP:-}" ]; then echo "kept: $repo"; else rm -rf "$repo"; fi ;; esac
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*"
    tail -n 30 "$tmp/base.log" 2>/dev/null | sed 's/^/base| /'
    KEEP=1
    exit 1
}
export HOT_PROFILE=hot HOT_LINKER=lld HOT_CRATE_TYPE=cdylib
# The throwaway repo copy (the 160 MB launcher, the hot base and its libs:
# ~400 MB, ~650 MB while an install copies live) goes beside the gate's
# prebuilds (btrfs: cp reflinks, page cache the kernel can drop) instead of
# $tmp: /tmp is tmpfs, RAM that can only go to swap, and three hot lanes
# held ~1.2 GB of it on a machine already swapping (lost keys everywhere).
if [ -n "${HOT_A:-}" ] && [ -d "$(dirname "$HOT_A")" ]; then
    repo=$(mktemp -d "$(dirname "$(dirname "$HOT_A")")/e2e-repo.XXXXXX")
else
    repo=$tmp/repo
fi
live=$repo/target/hot-daily/live
# Two app builds (A launches, B is the reload) and a salted base (the
# relaunch). One build serves every mark: the app reads its title from
# GENTLE_HOT_MARK_FILE at mount; the reload is confirmed by the title and
# the base's "reloaded build N" line.
if [ -z "${HOT_A:-}" ]; then
    sh "$here/zanagsu/hot-app.sh" prebuild "$tmp/pre" >"$tmp/prebuild.log" 2>&1 &
    pids="$pids $!"
    HOT_A=$tmp/pre/A HOT_B=$tmp/pre/B HOT_SALT=$tmp/pre/salt
fi
mark=$tmp/mark
export GENTLE_HOT_MARK_FILE="$mark"
ready() {
    n=0
    until [ -f "$1/.ready" ]; do
        [ -f "$1/.failed" ] && { tail -n 30 "$tmp/prebuild.log" 2>/dev/null; fail "the build $1 failed"; }
        n=$((n + 1)); [ $n -gt 9000 ] && fail "the build $1 was not ready in 900 s"
        sleep 0.1
    done
}
# The id the build baked in (hot-app.sh HOT_BUILD_ID, its .id): the title
# is "<mark> <id>", so it proves which build is mounted.
id_of() { cat "$1/.id" 2>/dev/null || true; }
# The app goes into the copy as update.sh's install does (hot-app.sh
# install): a copy of live beside it, swapped in with one exchange, and the
# old folder deleted. The running base's /proc/self/exe then points into the
# deleted folder: a base that asked it again for the .so never reloaded.
install_app() {
    rm -rf "$live.next"
    cp -a "$live" "$live.next"
    cp "$1/libgentle_shell_gpui.so" "$live.next/.app.new"
    mv -f "$live.next/.app.new" "$live.next/libgentle_shell_gpui.so"
    mv --exchange -T "$live.next" "$live"
    rm -rf "$live.next"
}

echo "== build A ($HOT_A, mark: hot-daily d1)"
ready "$HOT_A"
echo "hot-daily d1" >"$mark"
id_a=$(id_of "$HOT_A"); [ -n "$id_a" ] || fail "no build id in $HOT_A/.id (hot-app.sh prebuild bakes one per build)"
# The tree's own launcher (gate.sh's GS_BIN: target/gate in the main checkout).
gs=${GS_BIN:-$here/target/dist/gentle-shell-gpui}
[ -x "$gs" ] || fail "no $gs"
mkdir -p "$repo/zanagsu" "$repo/target/dist" "$live"
cp "$here/zanagsu/hot-app.sh" "$repo/zanagsu/"
cp "$gs" "$repo/target/dist/gentle-shell-gpui"
for f in sysroot libhot_deps.so hot-app-base libgentle_shell_gpui.so; do cp "$HOT_A/$f" "$live/$f"; done
real_daily_before=$(ls -l --time-style=+%s.%N "$here/target/hot-daily/live" 2>/dev/null | md5sum)

# DBUS too: the base's notify-send (failed reloads, a pending relaunch)
# must not reach the real desktop.
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK LD_LIBRARY_PATH GSG_HOT_DIST GSG_HOT HOT_DAILY \
    DBUS_SESSION_BUS_ADDRESS GS_RELOAD_CAP_SECS
export XDG_RUNTIME_DIR="$tmp/run"
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
printf 'output HEADLESS-1 resolution 1200x800\ndefault_border none\nxwayland disable\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
pids="$pids $!"
n=0
while ! ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock >/dev/null 2>&1; do
    n=$((n + 1)); [ $n -gt 50 ] && { tail "$tmp/sway.log"; fail "sway did not start"; }
    sleep 0.1
done
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)")
export WAYLAND_DISPLAY SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -n1)
win() { swaymsg -t get_tree | jq -c '[.. | objects | select(.pid? and .pid > 0)] | map({id, pid, name})'; }
# The base's descendants, and the first one whose command line is $1.
descendants() { for k in $(cat /proc/"$1"/task/*/children 2>/dev/null); do echo "$k"; descendants "$k"; done; }
pid_of() { for p in $(descendants "$base"); do [ "$(tr '\0' ' ' </proc/"$p"/cmdline 2>/dev/null)" = "$1 " ] && echo "$p"; done | head -n1; }

mkdir -p "$tmp/home" "$tmp/data" "$tmp/folder" "$tmp/other"
# The terminal's "shell" (on a tty) writes its environment and runs a
# command in the foreground with job control (`set -m`: its own process
# group, the tty's foreground one, as fish or bash running `cargo build`),
# then idles as the session leader.
printf '#!/bin/sh\nif [ -t 0 ]; then env >"%s/term-env"; set -m; sleep 615; exec sleep 616; fi\nexec /bin/sh "$@"\n' "$tmp" >"$tmp/shenv"
chmod +x "$tmp/shenv"
state=$(jq -n --arg d "$tmp/folder" '{version: 1, current: 0, tabs_sidebar_width: 220, workspaces: [{name: "e2e", root: $d, active_tab: 0, tabs: [{layout: {leaf: {kind: "terminal", cwd: $d}}}]}]}')
mkdir -p "$tmp/data/gentle-shell-gpui"
echo "$state" >"$tmp/data/workspaces.json"
echo "$state" >"$tmp/data/gentle-shell-gpui/workspaces.json"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export HOME="$tmp/home" SHELL="$tmp/shenv" XDG_CONFIG_HOME="$tmp/home/.config" XDG_DATA_HOME="$tmp/home/.local/share" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" GENTLE_SHELL_GPUI_WAYLAND=1
dist=$repo/target/dist/gentle-shell-gpui
# The launch's URL (--prompt takes the same path, but opens an agent tab
# and the terminal check below wants the saved one): a relaunch for a
# new base (below) must not again.
"$dist" --profile zanagsu --open-url "http://127.0.0.1:9/launch-url" >"$tmp/base.log" 2>&1 &
base=$!
pids="$pids $base"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-daily d1 $id_a" ]; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "no window titled 'hot-daily d1 $id_a' in 120 s: $(win)"
    sleep 0.1
done
# Same pid all along: dist -> sh hot-app.sh run -> hot-app-base (execs).
comm=$(cat "/proc/$base/comm")
echo "window up, pid $base runs $comm ($(readlink "/proc/$base/exe"))"
[ "$(readlink "/proc/$base/exe")" = "$live/hot-app-base" ] || fail "pid $base is not the installed base"

toolbin=$(find "$tmp/data" -path '*toolchain/bin' -type d | head -n1)
[ -n "$toolbin" ] || fail "no toolchain/bin in the data dir"
echo "== shims ($toolbin)"
for s in gentle-open gentle-browser gentle-device gentle-screen; do
    grep -q "exec '$dist' " "$toolbin/$s" || fail "$s does not run target/dist: $(cat "$toolbin/$s")"
done
cat "$toolbin/gentle-open"
for ext in gentle-browser.ts gentle-screen.ts; do
    f=$(find "$tmp/data" -name "$ext" | head -n1)
    grep -q "$dist" "$f" || fail "$ext does not name target/dist"
done
echo "PASS: shims and extensions name $dist"

echo "== terminal environment"
n=0
until [ -s "$tmp/term-env" ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "the terminal never started"
    sleep 0.1
done
if grep -E '^(LD_LIBRARY_PATH|GSG_HOT_DIST|HOT_PROFILE|HOT_DAILY|GSG_HOT|GENTLE_HOT_PREPARED)=' "$tmp/term-env"; then
    fail "the terminal inherited the base's variables"
fi
echo "PASS: no LD_LIBRARY_PATH/GSG_HOT_DIST/HOT_PROFILE/HOT_DAILY/GSG_HOT in a terminal"

requests() {
    tag=$1
    echo "-- requests ($tag)"
    "$dist" workspace create "w-$tag" "$tmp/other" || fail "$tag: workspace create"
    "$dist" workspace list --json >"$tmp/list-$tag.json" || fail "$tag: workspace list"
    jq -e --arg n "w-$tag" '.. | objects | select(.name? == $n)' "$tmp/list-$tag.json" >/dev/null ||
        fail "$tag: workspace w-$tag not listed: $(cat "$tmp/list-$tag.json")"
    "$dist" workspace current --json | grep -q "w-$tag" || fail "$tag: create did not switch"
    "$dist" workspace switch e2e || fail "$tag: switch back"
    timeout 10 "$toolbin/gentle-open" "http://127.0.0.1:9/open-$tag" || fail "$tag: gentle-open"
    timeout 30 "$toolbin/gentle-browser" tabs >"$tmp/tabs-$tag.json" || fail "$tag: gentle-browser tabs: $(cat "$tmp/tabs-$tag.json")"
    grep -q "open-$tag" "$tmp/tabs-$tag.json" || fail "$tag: the opened page is not among the tabs: $(cat "$tmp/tabs-$tag.json")"
    # `close` only needs the app to take the request (list waits for the
    # device hub, off in a fresh profile).
    timeout 20 "$toolbin/gentle-device" close e2e-none >"$tmp/dev-$tag.txt" 2>&1 || fail "$tag: gentle-device close: $(cat "$tmp/dev-$tag.txt")"
    kill -0 "$base" || fail "$tag: the app died"
    echo "PASS ($tag): workspace create/list/current/switch, gentle-open + gentle-browser tabs ($(head -c 160 "$tmp/tabs-$tag.json")), gentle-device close"
}
requests first

echo "== --profile before the command"
"$dist" --profile zanagsu workspace current --json >"$tmp/current-profile.json" || fail "--profile X workspace current"
jq -e . "$tmp/current-profile.json" >/dev/null || fail "--profile X workspace current printed no JSON: $(cat "$tmp/current-profile.json")"
"$dist" --profile=zanagsu workspace current --json | jq -e . >/dev/null || fail "--profile=X workspace current printed no JSON"
echo "PASS: --profile zanagsu workspace current --json -> $(head -c 120 "$tmp/current-profile.json")"

echo "== reload with build B ($HOT_B, mark: hot-daily d2)"
ready "$HOT_B"
echo "hot-daily d2" >"$mark"
id_b=$(id_of "$HOT_B"); [ -n "$id_b" ] && [ "$id_b" != "$id_a" ] || fail "build B's id '$id_b' (in $HOT_B/.id) is missing or the same as A's"
install_app "$HOT_B"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-daily d2 $id_b" ]; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "the title did not change to 'd2 $id_b' (build B mounted): $(win)"
    sleep 0.1
done
grep -q 'hot-app-base: reloaded build 2 in the same window' "$tmp/base.log" || fail "no 'reloaded build 2' line"
sleep 1
requests reload2
echo "== relaunch for a new base ($HOT_SALT, HOT_BASE_SALT, mark: hot-daily salt)"
launch_tabs=$(grep -o "launch-url" "$tmp/tabs-reload2.json" | wc -l)
ready "$HOT_SALT"
echo "hot-daily salt" >"$mark"
id_s=$(id_of "$HOT_SALT"); [ -n "$id_s" ] && [ "$id_s" != "$id_b" ] || fail "the salted build's id '$id_s' (in $HOT_SALT/.id) is missing or the same as B's"
busy=$(pid_of "sleep 615")
[ -n "$busy" ] || fail "the terminal's foreground command (sleep 615) is not running: $(descendants "$base" | xargs -r ps -o pid,pgid,tpgid,args -p)"
for f in sysroot libhot_deps.so hot-app-base libgentle_shell_gpui.so; do
    cp "$HOT_SALT/$f" "$live/.$f.new"
    mv -f "$live/.$f.new" "$live/$f"
done
# #35: the exec would end the terminal's command: the base waits and says so.
n=0
until grep -q 'relaunch pending (new base) until nothing runs here.*a terminal runs sleep' "$tmp/base.log"; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "no 'relaunch pending' line in 120 s with a terminal running sleep 615"
    sleep 0.1
done
sleep 3
kill -0 "$busy" || fail "the relaunch cut the terminal's command (pid $busy) instead of waiting"
[ "$(win | jq -r '.[0].name // empty')" = "hot-daily d2 $id_b" ] || fail "the window changed while a terminal ran a command: $(win)"
echo "PASS: relaunch pending while a terminal runs sleep 615 (pid $busy alive, window still d2)"
kill "$busy"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-daily salt $id_s" ]; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "no relaunched window titled 'hot-daily salt $id_s' in 120 s: $(win)"
    sleep 0.1
done
grep -q 'hot-app-base: nothing runs here any more: relaunching' "$tmp/base.log" || fail "the relaunch did not wait for the terminal"
grep -q 'hot-app-base: .*relaunching: exec' "$tmp/base.log" || fail "no relaunch line in the log"
grep -q 'relaunched for a new hot base; restoring the last workspace' "$tmp/base.log" || fail "the relaunch reused the launch's arguments"
sleep 1
requests relaunch
after_tabs=$(grep -o "launch-url" "$tmp/tabs-relaunch.json" | wc -l)
[ "$after_tabs" -le "$launch_tabs" ] || fail "the relaunch opened --open-url again ($launch_tabs -> $after_tabs tabs)"
echo "PASS: relaunch kept pid $base, did not repeat --open-url/--prompt (launch-url tabs $launch_tabs -> $after_tabs)"
! grep -n "panicked" "$tmp/base.log" || fail "panic in the log"

echo "== close the window"
# A terminal running a command makes closing ask first (may_close): end it
# (sleep 615, then the 616 its shell becomes), by pid.
for cmd in "sleep 615" "sleep 616"; do
    n=0
    until p=$(pid_of "$cmd") && [ -n "$p" ]; do n=$((n + 1)); [ $n -gt 100 ] && break; sleep 0.1; done
    [ -n "$p" ] && kill "$p"
done
sleep 1
swaymsg -q "[pid=$base] kill"
n=0
while kill -0 "$base" 2>/dev/null; do
    n=$((n + 1)); [ $n -gt 150 ] && fail "the process outlived its window by 15 s: $(win)"
    sleep 0.1
done
echo "PASS: closing the window ended pid $base"
[ "$(ls -l --time-style=+%s.%N "$here/target/hot-daily/live" 2>/dev/null | md5sum)" = "$real_daily_before" ] ||
    fail "the real target/hot-daily/live changed during the e2e"
grep 'hot-app-base:' "$tmp/base.log" | sed 's/^/base| /'
echo "PASS: daily hot desktop e2e"
