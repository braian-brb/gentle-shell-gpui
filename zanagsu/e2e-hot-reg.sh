#!/bin/sh
# zanagsu: how the old and the new build of a reloaded GPUI UI coexist
# (crates/hot/README.md, "Protocolo de recarga"): actions and key bindings,
# a global whose layout changes, tasks and observe_global. Headless sway with
# its own XDG_RUNTIME_DIR; wtype sends keys ONLY to that sway.
#
#   sh zanagsu/e2e-hot-reg.sh   KEEP=1 keeps the tmp dir, HOT_META=0 skips v3
#
# Run outside Claude Code's sandbox (sway wants /dev/dri).
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
H=$here/crates/hot
tmp=$(mktemp -d "${TMPDIR:-/tmp}/hot-reg-e2e.XXXXXX")
pids=""
cleanup() {
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*"
    tail -n 20 "$tmp/base.log" 2>/dev/null | sed 's/^/base| /'
    KEEP=1
    exit 1
}

echo "== build (UI text: hot-ui v1)"
(cd "$H" && env -u HOT_UI_TEXT cargo build -q) || fail "build"

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK
export XDG_RUNTIME_DIR="$tmp/run"
mkdir -p "$XDG_RUNTIME_DIR" "$tmp/shots"
chmod 700 "$XDG_RUNTIME_DIR"
printf 'output HEADLESS-1 resolution 1200x800\ndefault_border none\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
pids="$pids $!"
n=0
while ! ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock >/dev/null 2>&1; do
    n=$((n + 1)); [ $n -gt 50 ] && { tail "$tmp/sway.log"; fail "sway did not start"; }
    sleep 0.1
done
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)")
export WAYLAND_DISPLAY SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -n1)
# Every window event from here on: a reload must add no close and no new.
swaymsg -m -t subscribe '["window"]' >"$tmp/events.jsonl" 2>&1 &
pids="$pids $!"

win() { swaymsg -t get_tree | jq -c '[.. | objects | select(.pid? and .pid > 0)] | map({id, pid, name})'; }
sysroot=$(rustc --print sysroot)
LD_LIBRARY_PATH="$H/target/debug/deps:$sysroot/lib/rustlib/x86_64-unknown-linux-gnu/lib" \
    "$H/target/debug/hot-base" >"$tmp/base.log" 2>&1 &
base=$!
pids="$pids $base"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-ui v1" ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "no window titled 'hot-ui v1' in 30 s: $(win)"
    sleep 0.1
done
sleep 1
before=$(win)
echo "before: $before (hot-base pid $base)"
grim "$tmp/shots/1.png"

# Keys go only to this headless sway (its WAYLAND_DISPLAY), never to Hyprland.
# Each wtype is a new virtual keyboard and GPUI may drop its first key:
# a harmless Shift first, then one combo per call.
key() { wtype -k Shift_L -s 300 -M ctrl -k "$1" -m ctrl; sleep 0.7; }
keys() { key p; key g; sleep 1; }
c() { tail -n +"$1" "$tmp/base.log" | grep -cF -- "$2" || true; }

echo "== v1: ctrl-p, ctrl-g"
keys
[ "$(c 1 'hot-ui[hot-ui v1] ping (view handler)')" = 1 ] || fail "v1 ping did not fire once"

echo "== rebuild the UI (text: hot-ui v2, bigger State)"
(cd "$H" && HOT_UI_TEXT="hot-ui v2" cargo build -q -p hot-ui) || fail "rebuild"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-ui v2" ]; do
    n=$((n + 1)); [ $n -gt 200 ] && fail "the title did not change in 20 s: $(win)"
    sleep 0.1
done
sleep 1.5
m=$(($(wc -l <"$tmp/base.log") + 1))
echo "== v2: ctrl-p, ctrl-g"
keys
sleep 1
v1ping=$(c "$m" 'hot-ui[hot-ui v1] ping'); v2ping=$(c "$m" 'hot-ui[hot-ui v2] ping')
v1gp=$(c "$m" 'hot-ui[hot-ui v1] globalping'); v2gp=$(c "$m" 'hot-ui[hot-ui v2] globalping')
echo "after reload, ctrl-p (view on_action):  v1=$v1ping v2=$v2ping"
echo "after reload, ctrl-g (cx.on_action):    v1=$v1gp v2=$v2gp"
echo "after reload, v1 app task ticks:        $(c "$m" 'hot-ui[hot-ui v1] tick (app task')"
echo "after reload, v1 view task ticks:       $(c "$m" 'hot-ui[hot-ui v1] tick (view task)')  ended: $(c 1 'hot-ui[hot-ui v1] tick (view task) ends')"
echo "after reload, v1 app observe_global:    $(c "$m" 'hot-ui[hot-ui v1] observe_global (app')  e.g. $(tail -n +"$m" "$tmp/base.log" | grep -F 'hot-ui[hot-ui v1] observe_global (app' | tail -n1)"
echo "after reload, v1 view observe_global:   $(c "$m" 'hot-ui[hot-ui v1] observe_global (view)')"
echo "after reload, v2 view observe_global:   $(tail -n +"$m" "$tmp/base.log" | grep -F 'hot-ui[hot-ui v2] observe_global (view)' | tail -n1)"

if [ "${HOT_META:-1}" = 1 ]; then
    echo "== rebuild v3 with its own -C metadata (only the hot-ui crate)"
    (cd "$H" && HOT_UI_TEXT="hot-ui v3" cargo rustc -q -p hot-ui -- -C metadata=hotbuild3) || fail "rebuild v3"
    n=0
    until [ "$(win | jq -r '.[0].name // empty')" = "hot-ui v3" ]; do
        n=$((n + 1)); [ $n -gt 200 ] && fail "v3 title did not show in 20 s: $(win)"
        sleep 0.1
    done
    sleep 1
fi
grep -E 'hot-base:|mount:' "$tmp/base.log" | sed 's/^/base| /'
kill -0 "$base" 2>/dev/null || fail "hot-base died"
[ "$v1ping" = 0 ] && [ "$v2ping" = 1 ] || fail "ctrl-p after reload: v1=$v1ping v2=$v2ping (want 0/1)"
[ "$(c 1 'hot-ui[hot-ui v1] tick (view task) ends')" = 1 ] || fail "the v1 view task did not end"
[ "$(c "$m" 'hot-ui[hot-ui v1] observe_global (view)')" = 0 ] || fail "the v1 view observer still runs"
tid() { grep -F "hot-ui[hot-ui $1] mount:" "$tmp/base.log" | grep -o "TypeId(State)=[^ ]*"; }
echo "TypeId(State): v1 $(tid v1) | v2 $(tid v2) | v3 $(tid v3)"
[ "${HOT_META:-1}" = 0 ] || [ "$(tid v2)" != "$(tid v3)" ] || fail "-C metadata did not change the TypeId"
echo "PASS: one window, ctrl-p runs only the new build's handler, view-owned tasks/observers of v1 died"
