#!/bin/sh
# zanagsu: proof that a GPUI UI reloads IN PLACE (crates/hot): a headless sway
# (its own XDG_RUNTIME_DIR, Hyprland never sees it) runs hot-base, the UI is
# rebuilt with another text, and the same process keeps the same window while
# what it draws changes. Then the base fingerprint changes (HOT_BASE_SALT, see
# hot-gpui/build.rs) and the base must relaunch itself with the new binary
# (exec: same pid, a close and a new window) showing the new UI. No keys are
# sent anywhere.
#
#   sh zanagsu/e2e-hot-ui.sh        KEEP=1 keeps the tmp dir with the shots
#
# Run outside Claude Code's sandbox (sway wants /dev/dri). Exits 0 when the
# window survived the reload and the relaunch showed the new UI, 1 when not.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
H=$here/crates/hot
tmp=$(mktemp -d "${TMPDIR:-/tmp}/hot-ui-e2e.XXXXXX")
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
(cd "$H" && env -u HOT_UI_TEXT -u HOT_BASE_SALT cargo build -q) || fail "build"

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

echo "== rebuild the UI (text: hot-ui v2)"
t0=$(date +%s.%N)
(cd "$H" && HOT_UI_TEXT="hot-ui v2" env -u HOT_BASE_SALT cargo build -q -p hot-ui) || fail "rebuild"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-ui v2" ]; do
    n=$((n + 1)); [ $n -gt 200 ] && fail "the title did not change in 20 s: $(win)"
    sleep 0.1
done
sleep 1
after=$(win)
echo "after:  $after (swap seen $(awk -v a="$(date +%s.%N)" -v b="$t0" 'BEGIN{printf "%.1f", a-b-1}') s after the rebuild started)"
grim "$tmp/shots/2.png"

kill -0 "$base" 2>/dev/null || fail "hot-base died"
[ "$(echo "$before" | jq length)" = 1 ] && [ "$(echo "$after" | jq length)" = 1 ] || fail "not exactly one window"
[ "$(echo "$before" | jq '.[0].id')" = "$(echo "$after" | jq '.[0].id')" ] || fail "window id changed"
[ "$(echo "$after" | jq '.[0].pid')" = "$base" ] || fail "window pid is not hot-base's"
news=$(grep -c '"change": *"new"' "$tmp/events.jsonl" || true)
closes=$(grep -c '"change": *"close"' "$tmp/events.jsonl" || true)
echo "window events: new=$news close=$closes"
[ "$news" = 1 ] && [ "$closes" = 0 ] || fail "the reload closed or opened a window"
[ "$(md5sum <"$tmp/shots/1.png")" != "$(md5sum <"$tmp/shots/2.png")" ] || fail "the drawing did not change"
grep 'hot-base:' "$tmp/base.log" | sed 's/^/base| /'
# Info for the report (HOT_DLCLOSE=1 tries to unload the old build).
echo "UI builds still mapped in hot-base: $(grep 'hot-ui-' "/proc/$base/maps" | awk '{print $6}' | sort -u | wc -l)"
echo "PASS 1 (in place): same pid ($base), same window id ($(echo "$after" | jq '.[0].id')), title and pixels changed"

echo "== rebuild everything with another base fingerprint (HOT_BASE_SALT, text: hot-ui v3)"
(cd "$H" && HOT_BASE_SALT="e2e-$$" HOT_UI_TEXT="hot-ui v3" cargo build -q) || fail "rebuild with salt"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-ui v3" ]; do
    n=$((n + 1)); [ $n -gt 600 ] && fail "no relaunched window titled 'hot-ui v3' in 60 s: $(win)"
    sleep 0.1
done
sleep 1
relaunched=$(win)
echo "relaunched: $relaunched"
grim "$tmp/shots/3.png"
[ "$(echo "$relaunched" | jq length)" = 1 ] || fail "not exactly one window after the relaunch"
news=$(grep -c '"change": *"new"' "$tmp/events.jsonl" || true)
closes=$(grep -c '"change": *"close"' "$tmp/events.jsonl" || true)
echo "window events: new=$news close=$closes"
newpid=$(echo "$relaunched" | jq '.[0].pid')
[ "$newpid" != "$base" ] || { [ "$news" = 2 ] && [ "$closes" = 1 ]; } || fail "no relaunch: same pid and no close+new"
[ "$(echo "$relaunched" | jq '.[0].id')" != "$(echo "$after" | jq '.[0].id')" ] || fail "same window id: it did not relaunch"
grep -q 'hot-base: .*relaunching: exec' "$tmp/base.log" || fail "no relaunch line in the log"
[ "$(md5sum <"$tmp/shots/2.png")" != "$(md5sum <"$tmp/shots/3.png")" ] || fail "the drawing did not change after the relaunch"
grep 'hot-base:' "$tmp/base.log" | sed 's/^/base| /'
echo "PASS 2 (relaunch): pid $base -> $newpid, window id $(echo "$after" | jq '.[0].id') -> $(echo "$relaunched" | jq '.[0].id'), title and pixels changed"
