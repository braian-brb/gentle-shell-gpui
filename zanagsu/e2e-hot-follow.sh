#!/bin/sh
# zanagsu: the follow tab of a REAL Claude Code pane under the DAILY hot
# desktop (the mode the live desktop runs; the other e2e run GSG_HOT=0).
# Scaffold of e2e-hot-daily.sh (a throwaway copy of the repo layout: target/
# dist exec'ing the base installed in target/hot-daily/live, the tree's own
# hot build from target/hot) plus e2e-draft.sh's (headless sway, a zterm
# session of its own, keys only to the headless desktop).
#
#   1. the desktop follows the pane; typed in the composer -> the box holds it
#   2. a hot reload (new app build installed as update.sh does): same window,
#      the box keeps the draft, the composer mirrors again (typed after the
#      reload -> the box), and the follow tab's bridge is the new build's
#      (the old one ended, not parked: #94)
#   3. a multiline draft (Shift+Enter) -> two rows in the box; erased with
#      Backspace -> the box is empty again
#   4. a prompt sent from the composer while the turn runs (mid-turn): the
#      chat gets it once (two user message_end for two prompts), the turns
#      end, its answer comes
#   5. /clear in the pane, then a prompt -> the bridge hands over the new
#      conversation (session_replaced) before the answer and leaves no turn
#      open (a NOTE says whether it came right at /clear: today it waits for
#      the next pane state)
#
# USES THE REAL CLAUDE ACCOUNT (haiku): three short turns.
#   GS_BIN=… BRIDGE_BIN=… ZTERM_BIN=…  KEEP=1
#   HOT_FOLLOW_GROUP=a  only 1, 1b, 2, 3 (no turns)
#   HOT_FOLLOW_GROUP=b  only 1, 4, 5 (real turns, no reload)
#   HOT_A=… HOT_B=…     builds made ahead (hot-app.sh prebuild DIR: DIR/A,
#       DIR/B, each waited for by its .ready). Without them A builds first
#       and B in the background while the steps with A run.
# Run outside Claude Code's sandbox (sway wants /dev/dri). Exits 0 on PASS.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
GS=$(realpath "${GS_BIN:-$here/target/dist/gentle-shell-gpui}")
BRIDGE=$(realpath "${BRIDGE_BIN:-$(dirname "$GS")/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gs-hotf.XXXXXX")
S=hotf$$

# Nothing may point at the live session (nor its D-Bus: the base's
# notify-send), none of Claude Code's own env, and nothing of the gate's
# GSG_HOT=0: this e2e runs the hot path on purpose.
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK DBUS_SESSION_BUS_ADDRESS \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID \
    LD_LIBRARY_PATH GSG_HOT_DIST GSG_HOT HOT_DAILY GS_RELOAD_CAP_SECS
for v in $(env | sed -n 's/^\(CLAUDE[A-Za-z_]*\)=.*/\1/p'); do unset "$v"; done
export HOT_PROFILE=hot HOT_LINKER=lld HOT_CRATE_TYPE=cdylib
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/config/zterm/config.toml" ZTERM_BIN="$ZTERM" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" SHELL=/bin/sh \
    GSG_FOLLOW_TRACE="$tmp/trace.log" GENTLE_SHELL_GPUI_WAYLAND=1
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$tmp/config/zterm" \
    "$tmp/config/gentle-shell-gpui" "$tmp/data" "$tmp/shots" "$tmp/w1" "$tmp/bin"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"
echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
cat >"$tmp/config/gentle-shell-gpui/app-profiles.json" <<EOT
{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "$S" }, "share_draft": true } } }
EOT
ln -s "$BRIDGE" "$tmp/bin/gsg-claude-direct"
export PATH="$tmp/bin:$PATH"
w1=$(cd "$tmp/w1" && pwd -P)

pids=""
base=""
cleanup() {
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    for p in $base $pids; do kill "$p" 2>/dev/null || true; done
    rm -rf "$HOME/.claude/projects/$(echo "$w1" | tr '/.' '--')"
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
    case ${repo:-} in "$tmp"/* | "") ;; *) if [ "${KEEP:-}" ]; then echo "kept: $repo"; else rm -rf "$repo"; fi ;; esac
}
trap cleanup EXIT
trap 'echo "GOT TERM $(date +%T.%N)"; ps -eo pid,ppid,pgid,etimes,args --sort=-start_time | head -70 | cut -c1-220; exit 143' TERM
z() { "$ZTERM" "$@" --session "$S"; }
shot() { grim "$tmp/shots/$1.png" 2>/dev/null && echo "shot: $tmp/shots/$1.png" || true; }
fail() {
    echo "FAIL: $*"; shot fail
    echo "--- screen"; z read "$pane" --visible 2>&1 | tail -n 12 || true
    tail -n 40 "$tmp/base.log" 2>/dev/null | sed 's/^/base| /'
    tail -n 15 "$tmp/trace.log" 2>/dev/null | sed 's/^/trace| /'
    KEEP=1; exit 1
}
wait_for() { n=0; lim=$(($1 * 10)); shift; until "$@" >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt $lim ] && return 1; sleep 0.1; done; }
win() { swaymsg -t get_tree | jq -r '[.. | objects | select(.pid? and .pid > 0)][0].name // empty'; }
is_title() { [ "$(win)" = "$1" ]; }
# The box's draft as the screen shows it (e2e-draft.sh's reader).
box() {
    z read "$pane" --visible 2>/dev/null | sed "s/\xc2\xa0/ /g; s/\xee\x82\xb6//g; s/\xee\x82\xb4//g; s/   \\+ctrl+[a-z] to [a-z].*\$//" | awk '
        /^›/ { on = 1; sub(/^› ?/, ""); t = $0; next }
        on && /^  [^ ]/ && !/Transcript|for shortcuts|paste deleted|⏵/ { sub(/^  /, ""); t = t " " $0; next }
        on { on = 0 }
        END { print t }' | tr -s ' ' | sed 's/^ *//; s/ *$//'
}
is_box() { [ "$(box)" = "$1" ]; }
box_settles() {
    wait_for 4 is_box "$1" || fail "$2: the box holds '$(box)', wanted '$1'"
    sleep 2
    is_box "$1" || fail "$2: the box went back to '$(box)' after holding '$1'"
}
bs() { i=0; set --; while [ $i -lt "$n_bs" ]; do set -- "$@" -k BackSpace; i=$((i + 1)); done; wtype -s 30 "$@"; }
# The bridge following this session's pane (the session name is this run's).
bridge_pid() { p=$(pgrep -f "gsg-claude-direct .*--host-session $S --follow-pane $pane( |\$)" | head -n1); [ -n "$p" ] && echo "$p"; }
turn_over() { z read "$pane" --visible | grep -q 'waiting for input' && is_box ""; }
# Trace lines from line $1 on.
since() { sed -n "$1,\$p" "$tmp/trace.log" 2>/dev/null; }
lines() { wc -l <"$tmp/trace.log" 2>/dev/null || echo 0; }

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
group=${HOT_FOLLOW_GROUP:-ab}
# One build serves every mark: the app reads its title from
# GENTLE_HOT_MARK_FILE at mount.
mark=$tmp/mark
export GENTLE_HOT_MARK_FILE="$mark"
if [ -z "${HOT_A:-}" ]; then
    HOT_A=$tmp/pre/A HOT_B=$tmp/pre/B
    mkdir -p "$HOT_A" "$HOT_B"
    (
        built() { if HOT_COPY_TO=$1 && export HOT_COPY_TO && shift && "$@"; then touch "$HOT_COPY_TO/.ready"; else touch "$HOT_COPY_TO/.failed"; exit 1; fi; }
        export HOT_BUILD_ID=A-$$
        built "$HOT_A" sh "$here/zanagsu/hot-app.sh"
        export HOT_BUILD_ID=B-$$
        case $group in *a*) built "$HOT_B" sh "$here/zanagsu/hot-app.sh" app ;; esac
    ) >"$tmp/prebuild.log" 2>&1 &
    pids="$pids $!"
fi
ready() {
    n=0
    until [ -f "$1/.ready" ]; do
        [ -f "$1/.failed" ] && { tail -n 30 "$tmp/prebuild.log" 2>/dev/null; fail "the build $1 failed"; }
        n=$((n + 1)); [ $n -gt 9000 ] && fail "the build $1 was not ready in 900 s"
        sleep 0.1
    done
}
install_app() {
    rm -rf "$live.next"
    cp -a "$live" "$live.next"
    cp "$1/libgentle_shell_gpui.so" "$live.next/.app.new"
    mv -f "$live.next/.app.new" "$live.next/libgentle_shell_gpui.so"
    mv --exchange -T "$live.next" "$live"
    rm -rf "$live.next"
}

echo "== build A ($HOT_A, mark: hot-follow h1)"
ready "$HOT_A"
echo "hot-follow h1" >"$mark"
# The title is "<mark> <id>": the id the build baked in (hot-app.sh
# HOT_BUILD_ID, its .id) proves which build is mounted.
id_a=$(cat "$HOT_A/.id" 2>/dev/null || true); [ -n "$id_a" ] || fail "no build id in $HOT_A/.id (hot-app.sh bakes one per build)"
mkdir -p "$repo/zanagsu" "$repo/target/dist" "$live"
cp "$here/zanagsu/hot-app.sh" "$repo/zanagsu/"
cp "$GS" "$repo/target/dist/gentle-shell-gpui"
for f in sysroot libhot_deps.so hot-app-base libgentle_shell_gpui.so; do cp "$HOT_A/$f" "$live/$f"; done

echo "== up"
"$ZTERM" --server --session "$S" --cwd "$w1" 2>>"$tmp/zterm.log" &
pids="$pids $!"
wait_for 6 z ls || fail "zterm server did not start"
pane=$(z ls | jq -r .pane | head -n1)
printf 'output HEADLESS-1 resolution 1400x1000\ndefault_border none\nxwayland disable\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
pids="$pids $!"
wait_for 6 sh -c "ls $XDG_RUNTIME_DIR/wayland-* >/dev/null" || fail "sway did not start"
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)")
export WAYLAND_DISPLAY SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -n1)
(cd "$w1" && GSG_DRAFT_TRACE=1 exec "$repo/target/dist/gentle-shell-gpui" --profile zanagsu) >"$tmp/base.log" 2>&1 &
base=$!
wait_for 120 is_title "hot-follow h1 $id_a" || fail "no window titled 'hot-follow h1 $id_a' in 120 s: '$(win)'"
[ "$(readlink "/proc/$base/exe")" = "$live/hot-app-base" ] || fail "pid $base is not the installed hot base: $(readlink "/proc/$base/exe")"
sleep 3
wtype -s 300 -k Escape; sleep 0.4

echo "== 1. real claude (haiku) in pane $pane, followed; typed in the composer -> the box"
z send "$pane" "XDG_CONFIG_HOME=$HOME/.config XDG_STATE_HOME=$HOME/.local/state WAYLAND_DISPLAY=$WAYLAND_DISPLAY claude --model claude-haiku-5-5" >/dev/null
z keys "$pane" Enter >/dev/null
wait_for 40 sh -c "$ZTERM read $pane --visible --session $S | grep -q 'waiting for input'" || fail "claude did not reach its prompt"
wait_for 15 bridge_pid || fail "the desktop never followed pane $pane"
old_bridge=$(bridge_pid)
# Waited for, not slept through: under load the composer takes longer to
# come up empty and a fixed 3 s failed the run for it.
wait_for 10 is_box "" || fail "the box is not empty at the start: '$(box)'"
# Under load (the gate's lanes, with the hot builds made ahead this case
# starts with the rest) a desktop that just came up dropped its first keys
# (e2e-draft.sh's warm_up): a probe char, again every 4 s until the box shows
# it; six misses fail (keys that never arrive are the bug).
starts_x() { case "$(box)" in x*) return 0 ;; esac; return 1; }
i=0
until wtype -s 300 x && wait_for 4 starts_x; do
    i=$((i + 1)); [ $i -ge 6 ] && fail "1: 6 probe chars never reached the box"
done
[ $i = 0 ] || echo "note: 1: the box took the probe char at try $((i + 1))"
# The erase is still the warm-up: its backspaces were dropped too once (the
# box kept 'x', no draft-trace push after them), so up to three tries before
# it counts. Its own counter: bs() leaves i at n_bs, which ended this loop
# after the first try (hot-follow:a/b red on "probe erased", 04/12).
e=0
until n_bs=8 && bs && wait_for 4 is_box ""; do
    e=$((e + 1)); [ $e -ge 3 ] && break
done
box_settles "" "1: probe erased"
wtype -s 300 "hola hot"
box_settles "hola hot" "1 typed"
shot 1-typed

case $group in *a*) ;; *)
    n_bs=8; bs
    box_settles "" "1 erased"
    ;;
esac
case $group in *a*)
echo "== 1b. a zterm shell attached in a desktop tab that is not the shown one (#77)"
shell=$(z tab new --cwd "$w1" | jq -r .pane)
attaches() { pgrep -f "pane-attach $shell --session $S( |\$)" | wc -l; }
one_attach() { [ "$(attaches)" = 1 ]; }
# The desktop learns of the new tab from zterm's events: a fixed 1 s was
# not always enough under load, Alt+2 went to a tab the desktop did not have
# yet and nothing attached (hot-follow:a red 6 times on 03/12, green alone).
# Alt+2 again while nothing is attached (pressing it on the shown tab is a
# no-op); two attaches, or none after ~12 s, is still the #77 failure.
sleep 0.3
for _ in 1 2 3 4 5 6; do
    wtype -s 300 -M alt 2 -m alt
    wait_for 2 one_attach && break
    [ "$(attaches)" = 0 ] || break
done
one_attach || fail "1b: Alt+2 left $(attaches) pane-attach for the shell pane $shell (wanted 1)"
wtype -s 300 -M alt 1 -m alt; sleep 1
wait_for 4 is_box "hola hot" || fail "1b: back on the chat, the box holds '$(box)'"

echo "== 2. hot reload (build B $HOT_B, mark: hot-follow h2)"
ready "$HOT_B"
echo "hot-follow h2" >"$mark"
id_b=$(cat "$HOT_B/.id" 2>/dev/null || true); [ -n "$id_b" ] && [ "$id_b" != "$id_a" ] || fail "build B's id '$id_b' (in $HOT_B/.id) is missing or the same as A's"
install_app "$HOT_B"
wait_for 120 is_title "hot-follow h2 $id_b" || fail "the title did not change to 'h2 $id_b' (build B mounted): '$(win)'"
grep -q 'hot-app-base: reloaded build 2 in the same window' "$tmp/base.log" || fail "no 'reloaded build 2' line"
kill -0 "$base" || fail "the base died in the reload"
wait_for 10 sh -c "! kill -0 $old_bridge" || fail "the old build's bridge (pid $old_bridge) outlived the reload (parked across builds)"
wait_for 15 bridge_pid || fail "no bridge follows pane $pane after the reload"
new_bridge=$(bridge_pid)
[ "$new_bridge" != "$old_bridge" ] || fail "the follow tab kept the old build's bridge"
# #90: the reload keeps the tab in front: the chat, not the shell tab beside
# it (the follow tab is not in the saved layout, so it came back on the
# shell). No Alt+1 here: what is typed must land in the chat's composer.
# Waited for, not slept through: the adopted terminal and the mirror come a
# moment after the reload, longer with the gate's lanes on the machine.
wait_for 10 one_attach || fail "2: after the reload the shell pane $shell has $(attaches) pane-attach (wanted the parked one)"
wait_for 10 is_box "hola hot" || fail "2: the reload changed the box to '$(box)'"
wtype -s 300 " x"
box_settles "hola hot x" "2 typed after the reload, no Alt+1 (#90: the chat tab must still be in front, not the shell's)"
n_bs=10; bs
box_settles "" "2 erased"
shot 2-reloaded
# #77: the shell's terminal, parked in a tab not shown, is adopted again:
# showing it attaches nothing new.
one_attach || fail "2: after the reload the shell pane $shell has $(attaches) pane-attach (wanted the parked one)"
wtype -s 300 -M alt 2 -m alt
wait_for 8 one_attach || fail "2: showing the shell's tab after the reload left $(attaches) pane-attach for $shell (a second attach: the parked terminal was not adopted)"
wtype -s 300 -M alt 1 -m alt; sleep 1
echo "PASS: reload kept window and draft, composer mirrors, bridge $old_bridge -> $new_bridge"

echo "== 3. multiline draft (Shift+Enter)"
wtype -s 200 "linea uno" -M shift -k Return -m shift "linea dos"
# The screen with zterm's no-break spaces as spaces (the `›` row has one).
# Claude Code 2.1.336 draws a hint at the right end of a box row, past a gap
# (`linea uno      ctrl+g to edit in Nvim`): box, not text.
screen() { z read "$pane" --visible 2>/dev/null | sed 's/\xc2\xa0/ /g; s/   \+ctrl+[a-z] to [a-z].*$//'; }
two_rows() { screen | grep -q '^› linea uno *$' && screen | grep -q '^  linea dos *$'; }
wait_for 5 two_rows || fail "3: the box does not hold two rows: $(z read "$pane" --visible | grep -A2 '^›')"
sleep 2
two_rows || fail "3: the two rows did not stay: $(z read "$pane" --visible | grep -A2 '^›')"
shot 3-multiline
n_bs=19; bs
box_settles "" "3 multiline erased"
;; esac
if [ "$group" = a ]; then
    ! grep -n "panicked" "$tmp/base.log" || fail "panic in the log"
    echo "OK: hot follow group a (followed, reload kept draft and mirror with the new bridge, multiline)"
    exit 0
fi

echo "== 4. a prompt sent mid-turn from the composer"
start=$(( $(lines) + 1 ))
wtype -s 20 "escribi los numeros del 1 al 150, uno por linea, sin nada mas" -k Return
live_text() { since "$start" | grep -aq ' message_update '; }
wait_for 30 live_text || fail "4: the first turn never streamed"
z read "$pane" --visible | grep -q 'waiting for input' && fail "4: the turn was over before the mid-turn prompt"
wtype -s 20 "responde solo CHAU-E2E" -k Return
wait_for 120 turn_over || fail "4: the turns did not end"
sleep 3
answer() { since "$start" | grep -aq ' message_end chars=[0-9]* CHAU-E2E'; }
wait_for 20 answer || fail "4: the mid-turn prompt got no answer in the chat"
# A user message traces as a message_start right followed by a message_end
# chars=0 (no text blocks, no updates between); an assistant's, tool calls
# included, has updates between. Two prompts: two user messages (the
# mid-turn one missing or doubled is the bug).
users=$(since "$start" | grep -a ' message_' |
    awk 'prev ~ / message_start / && $2 == "message_end" && $3 == "chars=0" { n++ } { prev = $0 } END { print n + 0 }')
[ "$users" = 2 ] || fail "4: $users user messages in the chat for 2 prompts (the mid-turn one missing or doubled)"
shot 4-midturn
echo "PASS: mid-turn prompt once in the chat (2 user messages for 2 prompts), answered"

echo "== 5. /clear in the pane, then a prompt"
transcript() { z ls | jq -r --argjson p "$pane" 'select(.pane == $p) | .transcript // empty'; }
before=$(transcript)
start=$(( $(lines) + 1 ))
base_start=$(( $(wc -l <"$tmp/base.log") + 1 ))
z send "$pane" "/clear" >/dev/null
sleep 0.5
z keys "$pane" Enter >/dev/null
replaced() { since "$start" | grep -aq ' session_replaced '; }
wait_for 10 turn_over || fail "5: the pane is not idle after /clear"
# Known gap (not this e2e's to fix): the bridge switches transcripts on a
# zterm `state` event, and /clear leaves the pane in the same state: the
# chat keeps the old conversation until the next prompt.
if wait_for 5 replaced; then
    echo "   session_replaced right after /clear"
else
    echo "NOTE  5: no session_replaced within 5 s of /clear (zterm ls transcript: '$before' -> '$(transcript)'); it comes with the next prompt"
fi
# The composer mirrors the box (draft.rs): it held "/clear" while the box
# did, and its read of the emptied box can come late under load. Typed into
# a composer still holding it, the prompt went as "/clearresponde solo
# OK-E2E" (Claude Code: "Args from unknown skill: solo OK-E2E"; seen only on
# gate runs that rebuilt the hot prebuild). Wait for the composer to empty
# (its draft-trace), and fail if it keeps a draft the box no longer has.
composer_now() {
    since_base=$(sed -n "$base_start,\$p" "$tmp/base.log" 2>/dev/null | grep -a '^draft-trace: composer ' | tail -n1)
    printf '%s' "$since_base" | sed 's/^draft-trace: composer "\(.*\)" images [0-9]*$/\1/'
}
composer_empty() { [ -z "$(composer_now)" ]; }
wait_for 5 composer_empty || fail "5: the box is empty but the composer still holds '$(composer_now)' 5 s later (the box->composer mirror kept the old draft)"
wtype -s 20 "responde solo OK-E2E" -k Return
ok_answer() { since "$start" | grep -aq ' message_end chars=[0-9]* OK-E2E'; }
wait_for 60 ok_answer || fail "5: the prompt after /clear got no answer in the chat"
wait_for 30 turn_over || fail "5: the turn after /clear did not end"
sleep 3
at=$(since "$start" | grep -an ' session_replaced ' | tail -n1 | cut -d: -f1)
[ -n "$at" ] || fail "5: no session_replaced after /clear and a prompt (the chat still shows the old conversation)"
first_ok=$(since "$start" | grep -an ' message_end chars=[0-9]* OK-E2E' | head -n1 | cut -d: -f1)
[ "$at" -lt "$first_ok" ] || fail "5: session_replaced (trace line $at) came after the new answer (line $first_ok): it would wipe it"
opens=$(since "$start" | sed -n "$at,\$p" | grep -ac ' agent_start ' || true)
ends=$(since "$start" | sed -n "$at,\$p" | grep -ac ' agent_end ' || true)
[ "$opens" -le "$ends" ] || fail "5: a turn stayed open after /clear ($opens agent_start, $ends agent_end)"
echo "PASS: /clear + prompt: session_replaced before the answer, no open turn"
shot 5-clear
! grep -n "panicked" "$tmp/base.log" || fail "panic in the log"
echo "OK: hot follow (followed, reload kept draft and mirror with the new bridge, multiline, mid-turn once, /clear + prompt replaced with no open turn)"
