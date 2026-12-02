#!/bin/sh
# zanagsu: the REAL app reloads in place (zanagsu/hot-app.sh): a headless sway
# (its own XDG_RUNTIME_DIR, Hyprland never sees it) runs hot-app-base with a
# throwaway HOME and data dir, the app is rebuilt with another window title
# (GENTLE_HOT_MARK), and the same process must keep the same window. No keys
# are sent anywhere.
#
#   sh zanagsu/e2e-hot-app.sh        KEEP=1 keeps the tmp dir with the shots
#
# Run outside Claude Code's sandbox (sway wants /dev/dri). Exits 0 when the
# window survived the reload, 1 when not.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/hot-app-e2e.XXXXXX")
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

echo "== build (mark: hot-app v1)"
GENTLE_HOT_MARK="hot-app v1" sh "$here/zanagsu/hot-app.sh" || fail "build"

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
mkdir -p "$tmp/home" "$tmp/data" "$tmp/folder"
RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
    HOME="$tmp/home" XDG_CONFIG_HOME="$tmp/home/.config" XDG_DATA_HOME="$tmp/home/.local/share" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" GENTLE_HOT_FOLDER="$tmp/folder" \
    sh "$here/zanagsu/hot-app.sh" run >"$tmp/base.log" 2>&1 &
base=$!
pids="$pids $base"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-app v1" ]; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "no window titled 'hot-app v1' in 120 s: $(win)"
    sleep 0.1
done
sleep 1
before=$(win)
echo "before: $before (hot-app-base pid $base)"
grim "$tmp/shots/1.png"

echo "== rebuild the app (mark: hot-app v2)"
t0=$(date +%s.%N)
GENTLE_HOT_MARK="hot-app v2" sh "$here/zanagsu/hot-app.sh" app || fail "rebuild"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-app v2" ]; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "the title did not change in 120 s: $(win)"
    sleep 0.1
done
sleep 1
after=$(win)
echo "after:  $after (swap seen $(awk -v a="$(date +%s.%N)" -v b="$t0" 'BEGIN{printf "%.1f", a-b-1}') s after the rebuild started)"
grim "$tmp/shots/2.png"

kill -0 "$base" 2>/dev/null || fail "hot-app-base died"
[ "$(echo "$before" | jq length)" = 1 ] && [ "$(echo "$after" | jq length)" = 1 ] || fail "not exactly one window"
[ "$(echo "$before" | jq '.[0].id')" = "$(echo "$after" | jq '.[0].id')" ] || fail "window id changed"
[ "$(echo "$after" | jq '.[0].pid')" = "$base" ] || fail "window pid is not hot-app-base's"
news=$(grep -c '"change": *"new"' "$tmp/events.jsonl" || true)
closes=$(grep -c '"change": *"close"' "$tmp/events.jsonl" || true)
echo "window events: new=$news close=$closes"
[ "$news" = 1 ] && [ "$closes" = 0 ] || fail "the reload closed or opened a window"
[ "$(md5sum <"$tmp/shots/1.png")" != "$(md5sum <"$tmp/shots/2.png")" ] || fail "the drawing did not change"
grep 'hot-app-base:' "$tmp/base.log" | sed 's/^/base| /'

echo "app builds still mapped: $(grep 'hot-app-' "/proc/$base/maps" | awk '{print $6}' | sort -u | wc -l)"
echo "PASS: same pid ($base), same window id ($(echo "$after" | jq '.[0].id')), title and pixels changed"
