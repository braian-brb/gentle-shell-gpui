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
mkdir -p "$tmp/home" "$tmp/data" "$tmp/folder/b"
# A saved layout with two terminal tabs (the second in folder/b runs
# `sleep 614`), the second active: it is built first, then ctrl-1 shows the
# first, so at the reload the second is a tab not shown. One terminal; its "shell" (only the one on a tty) is
# `sleep 613`, so its pid tells whether the reload kept the terminal alive.
printf '#!/bin/sh\nif [ -t 0 ]; then case $PWD in */b) exec sleep 614;; esac; exec sleep 613; fi\nexec /bin/sh "$@"\n' >"$tmp/sh613"
chmod +x "$tmp/sh613"
state=$(jq -n --arg d "$tmp/folder" '{version: 1, current: 0, tabs_sidebar_width: 220, workspaces: [{name: "e2e", root: $d, active_tab: 0, tabs: [{layout: {split: {axis: "horizontal", ratio: 0.5, first: {leaf: {kind: "terminal", cwd: $d}}, second: {leaf: {kind: "terminal", cwd: ($d + "/b")}}}}}]}]}')
mkdir -p "$tmp/data/gentle-shell-gpui"
echo "$state" >"$tmp/data/workspaces.json"
echo "$state" >"$tmp/data/gentle-shell-gpui/workspaces.json"
sleeper() { pgrep -f "^sleep ${1:-613}\$" | head -n1; }
# Keys only inside this sway; gpui may drop a new wtype's first key.
# gpui only takes keys with the window focused: ask this sway for it first.
key() {
    swaymsg -q "[pid=$base] focus" 2>/dev/null || true
    sleep 0.2
    wtype -k Shift_L; sleep 0.3; wtype -M ctrl -k "$1" -m ctrl
}
RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
    HOME="$tmp/home" SHELL="$tmp/sh613" XDG_CONFIG_HOME="$tmp/home/.config" XDG_DATA_HOME="$tmp/home/.local/share" \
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
n=0
until [ "$(sleeper 614)" ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "no terminal running sleep 614 in 30 s"
    sleep 0.1
done
other_before=$(sleeper 614)
# Both panes of the one tab are built at start: no key needed (gpui
# sometimes dropped wtype's keys and the test failed before any reload).
n=0
until [ "$(sleeper)" ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "no terminal running sleep 613 in 30 s"
    sleep 0.1
done
term_before=$(sleeper)
echo "terminal process before: $term_before"
echo "tab not shown, process before: $other_before"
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
sleep 2
term_after=$(sleeper)
echo "terminal process after:  $term_after"
[ "$term_after" = "$term_before" ] || fail "the terminal did not survive (sleep 613: $term_before -> $term_after)"
other_after=$(sleeper 614)
echo "tab not shown, process after:  $other_after"
[ "$other_after" = "$other_before" ] || fail "the tab not shown lost its terminal (sleep 614: $other_before -> $other_after)"
sleep 1
other_shown=$(sleeper 614)
echo "after showing it:            $other_shown (sleep 614 count: $(pgrep -fc "^sleep 614\$"))"
[ "$other_shown" = "$other_before" ] && [ "$(pgrep -fc "^sleep 614\$")" = 1 ] || fail "showing the tab started another terminal"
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
echo "PASS: same pid ($base), same window id ($(echo "$after" | jq ".[0].id")), same terminal processes ($term_before shown, $other_before not shown, then shown), title and pixels changed"

# RELOADS=N: N-1 more in-place reloads, same checks each time.
i=3
while [ "$i" -le "$(( ${RELOADS:-1} + 1 ))" ]; do
    echo "== reload $((i - 1)) (mark: hot-app v$i)"
    t0=$(date +%s.%N)
    GENTLE_HOT_MARK="hot-app v$i" sh "$here/zanagsu/hot-app.sh" app || fail "rebuild v$i"
    n=0
    until [ "$(win | jq -r '.[0].name // empty')" = "hot-app v$i" ]; do
        n=$((n + 1)); [ $n -gt 1200 ] && fail "the title did not change to v$i in 120 s: $(win)"
        sleep 0.1
    done
    echo "swap seen $(awk -v a="$(date +%s.%N)" -v b="$t0" 'BEGIN{printf "%.1f", a-b}') s after the rebuild started"
    sleep 2
    kill -0 "$base" 2>/dev/null || fail "hot-app-base died at reload v$i"
    [ "$(sleeper)" = "$term_before" ] || fail "v$i: the terminal did not survive"
    [ "$(sleeper 614)" = "$other_before" ] && [ "$(pgrep -fc "^sleep 614\$")" = 1 ] || fail "v$i: the second terminal did not survive"
    now=$(win)
    [ "$(echo "$now" | jq length)" = 1 ] && [ "$(echo "$now" | jq '.[0].id')" = "$(echo "$before" | jq '.[0].id')" ] || fail "v$i: window changed: $now"
    i=$((i + 1))
done
! grep -n "panicked" "$tmp/base.log" || fail "panic in the log"
echo "PASS: $(( ${RELOADS:-1} )) reloads, no panic in the log"

# zanagsu: focus changes during and after a reload, with a second window on
# the output (foot): the reset must leave gpui's focus/activation state
# usable (a missing gpui global panicked on the first focus change).
echo "== focus + second window"
foot -a hot-e2e-foot -T hot-e2e-foot sleep 600 >/dev/null 2>&1 &
foot_pid=$!
pids="$pids $foot_pid"
n=0
until [ "$(win | jq "map(select(.pid == $foot_pid)) | length")" = 1 ]; do
    n=$((n + 1)); [ $n -gt 100 ] && fail "no second window (foot) in 10 s"
    sleep 0.1
done
focused() { swaymsg -t get_tree | jq -r '[.. | objects | select(.focused? == true) | .pid] | .[0] // empty'; }
j=100
for phase in during after; do
    j=$((j + 1))
    echo "-- reload with the focus moving ($phase the swap), mark: hot-app f$j"
    GENTLE_HOT_MARK="hot-app f$j" sh "$here/zanagsu/hot-app.sh" app >"$tmp/build-f$j.log" 2>&1 &
    build=$!
    n=0
    until [ "$(win | jq -r ".[] | select(.pid == $base) | .name")" = "hot-app f$j" ]; do
        n=$((n + 1)); [ $n -gt 2400 ] && fail "the title did not change to f$j in 120 s: $(win)"
        # during: the focus flips between the two windows all along;
        # after: the base stays unfocused (foot holds the focus) until it swapped.
        if [ "$phase" = during ] && [ $((n % 3)) = 0 ]; then
            swaymsg -q "[pid=$(( (n / 3) % 2 == 0 ? base : foot_pid ))] focus" 2>/dev/null || true
        elif [ "$phase" = after ]; then
            swaymsg -q "[pid=$foot_pid] focus" 2>/dev/null || true
        fi
        sleep 0.05
    done
    wait "$build" || fail "rebuild f$j"
    sleep 0.5
    for k in 1 2 3 4; do
        swaymsg -q "[pid=$foot_pid] focus"; sleep 0.2
        swaymsg -q "[pid=$base] focus"; sleep 0.2
    done
    [ "$(focused)" = "$base" ] || fail "f$j: the base window does not take the focus back"
    wtype -k Shift_L; sleep 0.3; wtype -k Escape; sleep 0.5
    kill -0 "$base" 2>/dev/null || fail "hot-app-base died after focus changes (f$j)"
    [ "$(sleeper)" = "$term_before" ] || fail "f$j: the terminal did not survive"
    [ "$(win | jq length)" = 2 ] || fail "f$j: expected the app and foot: $(win)"
    [ "$(win | jq ".[] | select(.pid == $base) | .id")" = "$(echo "$before" | jq '.[0].id')" ] || fail "f$j: the app window changed"
    ! grep -n "panicked" "$tmp/base.log" || fail "f$j: panic in the log"
    echo "PASS f$j: focus moved $phase the swap, same window, keys go in, no panic"
done
kill "$foot_pid" 2>/dev/null || true
n=0
until [ "$(win | jq length)" = 1 ]; do
    n=$((n + 1)); [ $n -gt 50 ] && fail "foot did not close"
    sleep 0.1
done
kill -0 "$base" 2>/dev/null || fail "hot-app-base died when the second window closed"
echo "PASS: focus during/after reloads and a second window"
[ "${SKIP_SALT:-}" ] && exit 0
echo "== rebuild everything with another base fingerprint (HOT_BASE_SALT, mark: hot-app v3)"
HOT_BASE_SALT="e2e-$$" GENTLE_HOT_MARK="hot-app salt" sh "$here/zanagsu/hot-app.sh" || fail "rebuild with salt"
n=0
until [ "$(win | jq -r '.[0].name // empty')" = "hot-app salt" ]; do
    n=$((n + 1)); [ $n -gt 1200 ] && fail "no relaunched window titled 'hot-app salt' in 120 s: $(win)"
    sleep 0.1
done
relaunched=$(win)
grep -q 'hot-app-base: .*relaunching: exec' "$tmp/base.log" || fail "no relaunch line in the log"
[ "$(echo "$relaunched" | jq length)" = 1 ] || fail "not exactly one window after the relaunch"
grep 'hot-app-base:' "$tmp/base.log" | sed 's/^/base| /'
echo "PASS 2 (relaunch): window $(echo "$after" | jq '.[0].id') -> $(echo "$relaunched" | jq '.[0].id')"
echo "== leave target/hot without the salt"
GENTLE_HOT_MARK="hot-app v1" sh "$here/zanagsu/hot-app.sh" || fail "build without salt"
