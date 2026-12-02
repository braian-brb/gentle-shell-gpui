#!/bin/sh
# zanagsu: in-place reload with a CONSTANT -C metadata (incremental builds),
# made safe by the patched gpui (zanagsu/hot-gpui.patch, crates/hot/README.md):
# at every reload the base calls App::hot_reset, which stops the old build's
# tasks and drops its app-wide callbacks, globals and frame state.
# v1 -> v2 (bigger State and ProbeState) -> v3 -> v4, all with cargo's own
# constant metadata; then v5 with a new -C metadata, to compare reload times.
# Headless sway with its own XDG_RUNTIME_DIR; wtype sends keys ONLY to it.
#
#   sh zanagsu/e2e-hot-gen.sh   KEEP=1 keeps the tmp dir
#
# Run outside Claude Code's sandbox (sway wants /dev/dri).
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
H=$here/crates/hot
tmp=$(mktemp -d "${TMPDIR:-/tmp}/hot-gen-e2e.XXXXXX")
pids=""
cleanup() {
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*"
    tail -n 30 "$tmp/base.log" 2>/dev/null | sed 's/^/base| /'
    KEEP=1
    exit 1
}

sh "$here/zanagsu/hot-gpui-patch.sh"
echo "== build (UI text: hot-ui v1)"
(cd "$H" && env -u HOT_UI_TEXT cargo build -q) || fail "build"

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK
export XDG_RUNTIME_DIR="$tmp/run"
mkdir -p "$XDG_RUNTIME_DIR"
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

title() { swaymsg -t get_tree | jq -r '[.. | objects | select(.pid? and .pid > 0)] | .[0].name // empty'; }
wins() { swaymsg -t get_tree | jq '[.. | objects | select(.pid? and .pid > 0)] | length'; }
sysroot=$(rustc --print sysroot)
LD_LIBRARY_PATH="$H/target/debug/deps:$sysroot/lib/rustlib/x86_64-unknown-linux-gnu/lib" \
    "$H/target/debug/hot-base" >"$tmp/base.log" 2>&1 &
base=$!
pids="$pids $base"
n=0
until [ "$(title)" = "hot-ui v1" ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "no window titled 'hot-ui v1' in 30 s"
    sleep 0.1
done
sleep 1

key() { wtype -k Shift_L -s 300 -M ctrl -k "$1" -m ctrl; sleep 0.7; }
keys() { key p; key g; sleep 1; }
c() { tail -n +"$1" "$tmp/base.log" | grep -cF -- "$2" || true; }
now() { date +%s%N; }

# rebuild <text> [cargo args...]: rebuilds hot-ui and waits for the new title;
# prints the reload time (build start -> new build mounted) in ms.
rebuild() {
    t=$1; shift
    s=$(now)
    (cd "$H" && HOT_UI_TEXT="$t" cargo "$@" -q -p hot-ui ${extra:-}) || fail "rebuild $t"
    b=$(now)
    n=0
    until [ "$(title)" = "$t" ]; do
        n=$((n + 1)); [ $n -gt 400 ] && fail "title '$t' did not show in 40 s"
        sleep 0.05
    done
    e=$(now)
    echo "reload to '$t': build $(( (b - s) / 1000000 )) ms, total $(( (e - s) / 1000000 )) ms"
}

echo "== v1: ctrl-p, ctrl-g"
keys
[ "$(c 1 'hot-ui[hot-ui v1] ping (view handler)')" = 1 ] || fail "v1 ping did not fire once"
[ "$(c 1 'hot-ui[hot-ui v1] globalping')" = 1 ] || fail "v1 globalping did not fire once"

echo "== reload 1: v2 (bigger State and ProbeState), constant metadata"
rebuild "hot-ui v2" build
sleep 1.5
m=$(($(wc -l <"$tmp/base.log") + 1))
keys
sleep 1
v1ping=$(c "$m" 'hot-ui[hot-ui v1] ping'); v2ping=$(c "$m" 'hot-ui[hot-ui v2] ping')
v1gp=$(c "$m" 'hot-ui[hot-ui v1] globalping'); v2gp=$(c "$m" 'hot-ui[hot-ui v2] globalping')
v1app=$(c "$m" 'hot-ui[hot-ui v1] tick (app task'); v1obs=$(c "$m" 'hot-ui[hot-ui v1] observe_global (app')
v1view=$(c "$m" 'hot-ui[hot-ui v1] tick (view task)'); v1vobs=$(c "$m" 'hot-ui[hot-ui v1] observe_global (view)')
echo "after reload, ctrl-p (view on_action):  v1=$v1ping v2=$v2ping"
echo "after reload, ctrl-g (cx.on_action):    v1=$v1gp v2=$v2gp"
echo "after reload, v1 app task ticks:        $v1app"
echo "after reload, v1 app observe_global:    $v1obs"
echo "after reload, v1 view task / observer:  $v1view / $v1vobs"
echo "after reload, v2 app observe_global:    $(tail -n +"$m" "$tmp/base.log" | grep -F 'hot-ui[hot-ui v2] observe_global (app' | tail -n1)"

echo "== reloads 2 and 3: v3, v4 (constant metadata)"
rebuild "hot-ui v3" build
sleep 1
rebuild "hot-ui v4" build
sleep 1
echo "== reload 4: v5 with a new -C metadata (the old way)"
extra="-- -C metadata=hotnew$$" rebuild "hot-ui v5" rustc
sleep 1.5
s1=$(c 1 'hot-base: stable tick')
sleep 1.2
s2=$(c 1 'hot-base: stable tick')

grep -E 'hot-base: pid|mount:|probe' "$tmp/base.log" | sed 's/^/base| /'
echo "stable ticks of the base: $s1 then $s2 (1.2 s later); windows: $(wins)"
kill -0 "$base" 2>/dev/null || fail "hot-base died"
[ "$(wins)" = 1 ] || fail "not exactly one window"
[ "$v1ping" = 0 ] && [ "$v2ping" = 1 ] || fail "ctrl-p after reload: v1=$v1ping v2=$v2ping (want 0/1)"
[ "$v1gp" = 0 ] && [ "$v2gp" = 1 ] || fail "ctrl-g after reload: v1=$v1gp v2=$v2gp (want 0/1)"
[ "$v1app" = 0 ] || fail "the v1 detached app task still ticks ($v1app)"
[ "$v1obs" = 0 ] || fail "the v1 app observe_global still runs ($v1obs)"
[ "$v1vobs" = 0 ] || fail "the v1 view observer still runs"
old=0
for v in 1 2 3 4; do old=$((old + $(c "$m" "hot-ui[hot-ui v$v] tick (app task") )); done
last=$(grep -n 'mount:' "$tmp/base.log" | tail -n1 | cut -d: -f1)
late=$(tail -n +"$last" "$tmp/base.log" | grep -E 'hot-ui\[hot-ui v[1-4]\] (tick|observe_global)' | grep -c . || true)
echo "lines of v1..v4 tasks/observers after mounting v5: $late"
[ "$late" = 0 ] || fail "old builds still run after the last reload"
grep -F 'pad=1' "$tmp/base.log" | grep -F 'hot-ui v2' && fail "v2 read with an old layout"
grep -E 'hot-ui\[hot-ui v2\] observe_global.*pad=1|hot-ui\[hot-ui v1\] observe_global.*pad=64' "$tmp/base.log" && fail "a global was read with another build's layout"
grep -F 'ok=false' "$tmp/base.log" && fail "an element state was read with another build's layout"
[ "$(grep -c 'probe element state' "$tmp/base.log")" -ge 2 ] || fail "the probe element did not report"
[ "$s2" -gt "$s1" ] || fail "the stable task of the base stopped"
grep -qF 'panicked' "$tmp/base.log" && fail "panic"
tid() { grep -F "hot-ui[hot-ui $1] mount:" "$tmp/base.log" | grep -o "TypeId(State)=[^ ]*"; }
echo "TypeId(State): v1 $(tid v1) | v2 $(tid v2) | v5 $(tid v5)"
echo "PASS: constant metadata, 4 reloads in one window: old tasks, observers, actions and element state gone, stable task alive"
