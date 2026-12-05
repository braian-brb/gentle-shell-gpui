#!/bin/sh
# zanagsu: synchronization zterm <-> desktop (zterm mirror, follow tabs, Alt+A),
# measured in real time. Same isolated scaffold as e2e-zterm-keys.sh (headless
# sway, zterm session `e2e-sync`, its own XDG_RUNTIME_DIR; no Hyprland, no live
# zterm session is ever touched; keys and clicks stay inside the scaffold).
#
#   zanagsu/e2e-sync.sh                     (target/debug/gentle-shell-gpui)
#   zanagsu/e2e-sync.sh a|b                 one half (a: 1 2 5 6 8 9 11; b: 3 4b 7 10 12 13 14,
#                                           gate steps sync:a and sync:b, each ~half the time)
#   GS_BIN=target/dist/gentle-shell-gpui zanagsu/e2e-sync.sh
#   ZTERM_BIN=/path/zterm  KEEP=1 (keeps the tmp dir with the shots)
#
# Exits 0 when it passes.
set -eu
G=${1:-all}
case $G in all|a|b) ;; *) echo "usage: $0 [a|b]"; exit 2 ;; esac
run() { [ "$G" = all ] || [ "$G" = "$1" ]; }

here=$(cd "$(dirname "$0")/.." && pwd)
GS=$(realpath "${GS_BIN:-$here/target/debug/gentle-shell-gpui}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
# The hook script of that zterm's checkout (target/release/zterm ->
# scripts/), else the installed one.
AGENT_STATE=$(dirname "$(realpath "$(command -v "$ZTERM")")")/../../scripts/zterm-agent-state
[ -x "$AGENT_STATE" ] || AGENT_STATE=$HOME/.local/bin/zterm-agent-state
AGENT_STATE=${ZTERM_AGENT_STATE:-$AGENT_STATE}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gs-e2e-sync.XXXXXX")
# Its own session name per run: pgrep below matches by it, and another
# worktree may be running this same e2e at once.
S=e2e-sync-$$
LIMIT_MS=${LIMIT_MS:-250}

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/config/zterm/config.toml" ZTERM_BIN="$ZTERM" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" SHELL=/bin/sh \
    GSG_LINK_DUMP="$tmp/link.json" GSG_LINK_CMD="$tmp/link.cmd"
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$tmp/config/zterm" \
    "$tmp/config/gentle-shell-gpui" "$tmp/data" "$tmp/shots" "$tmp/w1" "$tmp/w2" "$tmp/w3"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"
# Alt+A runs `claude` in zterm: a stand-in that prints its arguments and waits.
# With $tmp/state-on it also says "claude idle" like the SessionStart hook.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/claude" <<EOF
#!/bin/sh
# Its pid, for cleanup: the session going away does not take this along.
echo \$\$ >>"$tmp/fake.pids"
echo "FAKE-CLAUDE \$*"
[ -e "$tmp/state-on" ] && ZTERM_AGENT_PID=\$\$ "$AGENT_STATE" claude idle </dev/null
# "STATE x" typed into the pane sets its agent state, like the hooks would.
while read line; do
    echo "GOT \$line"
    case \$line in "STATE "*) ZTERM_AGENT_PID=\$\$ "$AGENT_STATE" claude "\${line#STATE }" </dev/null ;; esac
    # "CLEAR id": Claude Code's /clear, SessionStart (idle) with a new session.
    case \$line in "CLEAR "*) printf '{"hook_event_name":"SessionStart","source":"clear","session_id":"%s","transcript_path":"$tmp/%s.jsonl"}' "\${line#CLEAR }" "\${line#CLEAR }" | ZTERM_AGENT_PID=\$\$ "$AGENT_STATE" claude idle ;; esac
done
sleep 600 &
echo \$! >>"$tmp/fake.pids"
wait
EOF
chmod +x "$tmp/bin/claude"
export PATH="$tmp/bin:$PATH"
echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
cat >"$tmp/config/gentle-shell-gpui/app-profiles.json" <<EOF
{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "default" } } } }
EOF

pids=""
cleanup() {
    [ -f "$tmp/fake.pids" ] && kill $(cat "$tmp/fake.pids") 2>/dev/null || true
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*"
    shot fail
    echo "--- zterm ls"; z ls || true
    echo "--- procs"; procs || true
    tail -n 30 "$tmp/gs.log" 2>/dev/null | sed 's/^/gs| /'
    if [ "${HOLD:-}" ]; then env | grep -E "^(WAYLAND|XDG|ZTERM|SWAYSOCK|PATH=)" | sed "s/^/export /" >"$tmp/env"; echo "holding: $tmp/env"; sleep "$HOLD"; fi
    KEEP=1
    exit 1
}
z() { "$ZTERM" "$@" --session "$S"; }
spaces() { z ls 2>/dev/null | jq -s '[.[].space] | unique | length'; }
tabs_of() { z ls | jq -s --argjson s "$1" '[.[] | select(.space == $s) | .tab] | unique | length'; }
# Wait up to 6 s for `$2` to print `$1`.
until_is() {
    want=$1; shift; n=0
    while [ "$("$@")" != "$want" ]; do
        n=$((n + 1)); [ $n -gt 60 ] && return 1
        sleep 0.1
    done
}
# rwait: like until_is but a hard limit of $1 ms; 0 ok, 1 too slow, prints ms.
rwait() {
    want=$1; limit=$2; shift 2
    t0=$(date +%s%N); n=0
    # 50 ms between reads: at 100 ms a change was seen up to 100 ms late.
    while [ "$("$@")" != "$want" ]; do
        n=$((n + 1)); [ $n -gt 600 ] && { echo 30000; return 1; }
        sleep 0.05
    done
    ms=$(( ($(date +%s%N) - t0) / 1000000 ))
    echo "$ms"
    [ "$ms" -le "$limit" ]
}
shot() { grim "$tmp/shots/$1.png" 2>/dev/null && echo "shot: $tmp/shots/$1.png" || true; }
procs() { pgrep -af "gsg-claude-direct|gentle-shell-gpui" | grep -F -- "--host-session $S " || true; }
# 1 when a follow bridge for $1 runs here, 0 when not (so rwait checks it).
# Only the desktop's own children are looked at (the bridges are): pgrep -f
# reads every process's cmdline on the machine, 40-130 ms with the gate's
# 15 lanes and half the RAM in swap (a swapped-out process pages its argv
# back in to be read), and that came on top of the change it measured: the
# 250 ms limits failed in the lanes at 272/327 ms and passed alone.
follow_pids() {
    for c in $(cat /proc/"$gs_pid"/task/*/children 2>/dev/null); do
        { tr '\0' ' ' </proc/"$c"/cmdline; echo; } 2>/dev/null
    done | grep -qE "gsg-claude-direct .*--host-session $S .*--follow-pane $1( |\$)" && echo 1 || echo 0
}
# The ms from $2 (uptime_ms, taken at the change) to the start of pane $1's
# follow bridge, waiting up to 30 s for it to show. The time is the bridge's
# own start (/proc/<pid>/stat, boot clock like /proc/uptime, 10 ms ticks), not
# when a read saw it: reading a cmdline takes that process's mmap lock, and a
# bridge paging itself in from swap held it for seconds (03/12: bridge pid 23
# after the fake claude's, "took 29074 ms"; 2747 and 7496 ms before).
uptime_ms() { awk '{printf "%d", $1 * 1000}' /proc/uptime; }
follow_ms() {
    n=0
    until [ "$(follow_pids "$1")" = 1 ]; do
        n=$((n + 1)); [ $n -gt 600 ] && { echo 30000; return 1; }
        sleep 0.05
    done
    for c in $(cat /proc/"$gs_pid"/task/*/children 2>/dev/null); do
        tr '\0' ' ' </proc/"$c"/cmdline 2>/dev/null | grep -qE "gsg-claude-direct .*--host-session $S .*--follow-pane $1( |\$)" || continue
        st=$(sed 's/.*) //' /proc/"$c"/stat | cut -d' ' -f20)
        ms=$(( st * 1000 / $(getconf CLK_TCK) - $2 ))
        [ "$ms" -lt 0 ] && ms=0
        echo "$ms"; [ "$ms" -le "$LIMIT_MS" ]; return
    done
    echo 30000; return 1
}
attached() { pgrep -f "pane-attach $1 --session $S( |\$)" >/dev/null && echo yes || echo no; }
agent_of() { z ls | jq -r --argjson p "$1" 'select(.pane == $p) | .agent // "none"'; }
key() { wtype -s 100 "$@"; sleep 0.1; } # the pause lets the new virtual keyboard settle; checks wait with until_is
typed_in() {
    # A lost wtype under load (each call is a new virtual keyboard and the
    # app drops its first event) is not what step 5 measures: when the marker
    # does not show, type it again (03/12: "typed in none", green alone).
    t=0
    while [ $t -lt 3 ]; do
        t=$((t + 1))
        wtype -s 300 "echo $1" -k Return
        n=0
        while [ $n -lt 12 ]; do
            for p in $(z ls | jq -r .pane); do
                z read "$p" 2>/dev/null | grep -q "^$1$" && { echo "$p"; return; }
            done
            n=$((n + 1)); sleep 0.3
        done
    done
    echo none
}
# A desktop rename (Alt+Shift+N/R field, then the text).
ren() { wtype -s 300 -M alt -M shift "$1" -m shift -m alt -s 500 "$2" -s 300 -k Return; }

echo "== up: zterm $S, headless sway, desktop ($GS)"
"$ZTERM" --server --session "$S" --cwd "$tmp/w1" 2>>"$tmp/zterm.log" &
pids="$pids $!"
until_is 1 spaces || fail "zterm server did not start"
z space new --cwd "$tmp/w2" --name dos >/dev/null
z space new --cwd "$tmp/w3" --name tres >/dev/null
until_is 3 spaces || fail "zterm did not make 3 spaces"

printf 'output HEADLESS-1 resolution 1400x900\ndefault_border none\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
pids="$pids $!"
n=0
while ! ls "$XDG_RUNTIME_DIR"/wayland-* >/dev/null 2>&1; do
    n=$((n + 1)); [ $n -gt 50 ] && { cat "$tmp/sway.log"; fail "sway did not start"; }
    sleep 0.1
done
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)")
export WAYLAND_DISPLAY SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -n1)
windows() { swaymsg -t get_tree | jq '[.. | objects | select(.pid? and .pid > 0)] | length'; }
# #91: the profile says "default"; the session is the one zterm gave the
# desktop's environment, as when it is started from one of its panes.
(cd "$tmp/w1" && ZTERM_SESSION=$S exec "$GS") >"$tmp/gs.log" 2>&1 &
gs_pid=$!
pids="$pids $gs_pid"
n=0
while [ "$(windows)" = 0 ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "the desktop opened no window in 30 s"
    sleep 0.1
done
sleep 3
key -k Escape
shot 0-up

# What the desktop's rail and strip draw (GSG_LINK_DUMP, written on change).
dump_state() { jq -r --argjson p "$1" '.rows[] | select(.pane == $p) | .state // "none"' "$tmp/link.json" 2>/dev/null; }
dump_follow() { jq -r --argjson p "$1" '[.rows[] | select(.pane == $p) | .follow] | if length == 0 then "gone" else (.[0] | tostring) end' "$tmp/link.json" 2>/dev/null; }
dump_shown() { jq -r '.shown // "none"' "$tmp/link.json" 2>/dev/null; }
zterm_state() { z ls | jq -r --argjson p "$1" 'select(.pane == $p) | .state // "none"'; }
alive() { z ls | jq -e --argjson p "$1" 'select(.pane == $p)' >/dev/null; }
space_of() { z ls | jq -r --argjson p "$1" 'select(.pane == $p) | .space'; }
first_pane_of() { z ls | jq -s -r --arg n "$1" '[.[] | select(.space_name == $n)][0].pane'; }
p1=$(first_pane_of w1); p2=$(first_pane_of dos); p3=$(first_pane_of tres)
focused() { z ls | jq -r 'select(.focused) | .pane'; }
# Nothing the person did here: the desktop must not move zterm's focus.
[ -z "$(focused)" ] || fail "the desktop focused zterm pane $(focused) at startup"

# The stand-in claude says its states (4b, 7) only with state-on.
: >"$tmp/state-on"

if run a; then
echo "== 1. zterm tab with an agent appears in the desktop: follow tab in <= ${LIMIT_MS} ms"
out=$(z tab new --space 1 --cwd "$tmp/w1" --run 'claude --model claude-opus-5-5 --effort medium'); pa=$(echo "$out" | jq -r .pane)
t0=$(uptime_ms)
ms=$(follow_ms "$pa" "$t0") || fail "follow tab for zterm pane $pa took ${ms} ms (limit ${LIMIT_MS})"
echo "   follow tab for $pa: ${ms} ms"
n=0
until z read "$pa" 2>/dev/null | grep -q "FAKE-CLAUDE"; do
    n=$((n + 1)); [ $n -gt 60 ] && fail "pane $pa never printed FAKE-CLAUDE"
    sleep 0.1
done
sleep 1.5
shot 1-zterm-tab-agent

fi
if run a; then
echo "== 2. zterm closes that agent tab: the follow tab is gone in <= ${LIMIT_MS} ms"
t0=$(date +%s%N)
z close "$pa" >/dev/null
while [ "$(follow_pids "$pa")" = 1 ]; do
    sleep 0.05; [ $(( ($(date +%s%N) - t0) / 1000000 )) -gt 5000 ] && fail "follow tab for $pa still alive 5 s after zterm close"
done
ms=$(( ($(date +%s%N) - t0) / 1000000 ))
echo "   follow tab closed: ${ms} ms"
[ "$ms" -le "$LIMIT_MS" ] || fail "follow tab for $pa closed after ${ms} ms (limit ${LIMIT_MS})"
[ "$(tabs_of 1)" = 1 ] || fail "zterm space 1 still has $(tabs_of 1) tabs after close"
ms=$(rwait gone "$LIMIT_MS" dump_follow "$pa") || fail "the desktop rail still shows pane $pa ${ms} ms after zterm closed it"
echo "   rail dropped pane $pa: ${ms} ms"
sleep 0.5
[ -z "$(focused)" ] || fail "after zterm closed $pa the desktop focused zterm pane $(focused) by itself"
echo "   no focus sent at startup nor after zterm's close"

fi
if run b; then
echo "== 3. Alt+A in the current space (desktop): its agent opens in zterm <= 6 s"
s2=$(space_of "$p1")
out=$(z tab new --space "$s2" --cwd "$tmp/w1"); at=$(echo "$out" | jq -r .pane)
until_is 2 tabs_of "$s2" || fail "setup: no second tab in space $s2"
sleep 1.5
key -k Escape
sleep 0.5
key -M alt u -m alt; sleep 1
got=$(typed_in E2E-UNO)
[ "$got" = "$p1" ] || fail "Alt+U typed in pane $got, wanted $p1"
ms=$(rwait "$p1" "$LIMIT_MS" dump_shown) || fail "after Alt+U the desktop says it shows pane $(dump_shown), wanted $p1"
key -M alt 2 -m alt
got=$(typed_in E2E-TAB2)
[ "$got" = "$at" ] || fail "Alt+2 typed in pane $got, wanted $at"
ms=$(rwait "$at" "$LIMIT_MS" dump_shown) || fail "after Alt+2 the desktop says it shows pane $(dump_shown), wanted $at"
before_a=$(z ls | jq -r .pane)
key -M alt a -m alt
t0=$(date +%s%N)
# The key can be lost (a fresh virtual keyboard drops its first event): press
# it once more when zterm did nothing, which is what tells them apart.
until_is 3 tabs_of "$s2" || { key -M alt a -m alt; until_is 3 tabs_of "$s2" || fail "Alt+A: space $s2 has $(tabs_of "$s2") tabs, agent tab did not open (key pressed twice)"; }
echo "   Alt+A agent tab: $(( ($(date +%s%N) - t0) / 1000000 )) ms after keydown"
pa2=$(z ls | jq -r --argjson s "$s2" "select(.space == \$s) | .pane" | grep -vxF "$before_a" | head -n1)
n=0
until z read "$pa2" 2>/dev/null | grep -q "FAKE-CLAUDE --model claude-opus-5-5 --effort medium"; do
    n=$((n + 1)); [ $n -gt 60 ] && fail "pane $pa2 does not run claude"
    sleep 0.1
done
[ "$(z ls | jq -r --argjson p "$pa2" 'select(.pane == $p) | .cwd')" = "$tmp/w1" ] || fail "agent pane $pa2 not in $tmp/w2"
ms=$(follow_ms "$pa2" "$(uptime_ms)") || fail "follow tab for the Alt+A agent took ${ms} ms"
echo "   follow tab for Alt+A agent: ${ms} ms"
ms=$(rwait "$pa2" "$LIMIT_MS" focused) || fail "after Alt+A zterm has $(focused) focused, wanted the new agent $pa2 (${ms} ms)"
echo "   zterm focused the Alt+A agent: ${ms} ms"
sleep 1.5
shot 3-alt-a

fi
if run b; then
echo "== 4b. agent state (working/ask/done/idle) set in zterm is the desktop rail's in <= ${LIMIT_MS} ms"
for st in working ask done idle; do
    z send "$pa2" "STATE $st" --submit --force >/dev/null
    until_is "$st" zterm_state "$pa2" || fail "zterm never said $st for $pa2 (says $(zterm_state "$pa2"))"
    ms=$(rwait "$st" "$LIMIT_MS" dump_state "$pa2") || fail "the desktop rail says $(dump_state "$pa2") for $pa2 ${ms} ms after zterm said $st"
    echo "   $st: ${ms} ms"
done

fi
if run a; then
echo "== 5. zterm closes a shell's space: the desktop drops it <= 6 s (Alt+W then check)"
s3=$(space_of "$p3")
known=$(z ls | jq -r .pane)
key -M alt c -m alt
until_is 4 spaces || { key -M alt c -m alt; until_is 4 spaces || fail "Alt+C: zterm has $(spaces) spaces, wanted 4 (key pressed twice)"; }
pn=$(z ls | jq -r .pane | grep -vxF "$known" | head -n1)
sn=$(space_of "$pn"); echo "   new space pane: ${pn:-none} (space ${sn:-?})"; [ -n "$pn" ] || fail "Alt+C: no new pane found"
sleep 1.5
# Close from zterm's side (external change): the desktop must follow.
t0=$(date +%s%N)
z close "$pn" >/dev/null
n=0
while z ls | jq -e --argjson p "$pn" 'select(.pane == $p)' >/dev/null 2>&1; do
    n=$((n + 1)); [ $n -gt 30 ] && fail "zterm did not close $pn"
    sleep 0.1
done; echo "   (zterm close confirmed)"
ms=$(rwait gone "$LIMIT_MS" dump_follow "$pn") || fail "the desktop rail still shows pane $pn ${ms} ms after zterm closed its space"
echo "   rail dropped space $sn: ${ms} ms"
# the desktop still works: Alt+U then Alt+1 (space 1, tab 1) types in $p1
key -M alt u -m alt
key -M alt 1 -m alt
got=$(typed_in E2E-POS1)
[ "$got" = "$p1" ] || fail "after external close, Alt+U Alt+1 typed in $got, wanted $p1"
echo "   desktop still sane after external close (checked $(( ($(date +%s%N) - t0) / 1000000 )) ms after)"
shot 5-external-close

fi
if run a; then
echo "== 6. zterm space move renumbers; Alt+U (space 1) lands in the pane that is now first"
# A zterm before fix/chat-4-zterm has no `ev move`: the rail sees the move at
# its next read (500 ms), so the limit is that for it.
MOVE_MS=$LIMIT_MS
"$ZTERM" --help 2>&1 | grep -q "ev move" || { MOVE_MS=650; echo "   (this zterm has no ev move: limit ${MOVE_MS} ms)"; }
z space move "$(space_of "$p3")" 1 >/dev/null || fail "zterm space move failed"
until_is 1 space_of "$p3" || fail "pane $p3 is in space $(space_of "$p3") after the move, wanted 1"
ms=$(rwait "1" "$MOVE_MS" sh -c "jq -r --argjson p $p3 '.rows[] | select(.pane == \$p) | .space' '$tmp/link.json'") || fail "the desktop rail has pane $p3 out of space 1 ${ms} ms after the move (limit $MOVE_MS)"
echo "   rail renumbered: ${ms} ms"
key -M alt u -m alt
key -M alt 1 -m alt
got=$(typed_in E2E-MOVED)
[ "$got" = "$p3" ] || fail "after space move, Alt+U typed in $got, wanted the moved pane $p3"
shot 6-space-move

fi
# Group b alone: 7, 10, 12 and 14 count on case 6's move (tres first, w1 in
# space 2: Alt+I; space 2 tab 2 is case 3's tab); make it, unmeasured.
if [ "$G" = b ]; then
    z space move "$(space_of "$p3")" 1 >/dev/null || fail "setup: zterm space move failed"
    until_is 1 space_of "$p3" || fail "setup: pane $p3 is in space $(space_of "$p3") after the move"
    until_is 1 sh -c "jq -r --argjson p $p3 '.rows[] | select(.pane == \$p) | .space' '$tmp/link.json'" || fail "setup: the desktop rail never put pane $p3 in space 1"
fi
if run b; then
echo "== 7. a message typed in the desktop chat arrives to the zterm pane exactly once"
# Show the agent's tab: its space (w1, now 2 after the move: Alt+I), its tab.
key -M alt i -m alt
key -M alt "$(z ls | jq -r --argjson p "$pa2" 'select(.pane == $p) | .tab')" -m alt
ms=$(rwait "$pa2" "$LIMIT_MS" dump_shown) || fail "the desktop shows pane $(dump_shown), wanted the agent $pa2"
sleep 1
n=0
until [ "$(attached "$pa2")" = no ]; do
    n=$((n + 1)); [ $n -gt 60 ] && fail "the agent pane $pa2 is still shown as a terminal, not its chat"
    sleep 0.1
done
# The state hook said idle only with state-on, which we set; keep it set.
before=$(z ls | jq -r --argjson p "$pa2" 'select(.pane == $p) | .state')
# Text and Enter in one wtype: a second wtype is a new virtual keyboard, and
# its lone first key (Return) never reaches the window (it re-enters focus).
wtype -s 400 "E2E-ONCE-uno a message from the desktop" -s 500 -k Return
t0=$(date +%s%N)
n=0
# "GOT" is the stand-in reading the submitted line: the draft alone in the
# box does not count.
landed() { z read "$pa2" 2>/dev/null | grep -q "^GOT E2E-ONCE-uno"; }
until landed; do
    n=$((n + 1)); [ $n -gt 60 ] && fail "the zterm pane $pa2 never got the desktop message (state $before)"
    # Enter is the event a fresh virtual keyboard drops: press it again alone
    # (the draft is already in the box) before giving up.
    [ $n = 25 ] && wtype -s 300 -k Return
    sleep 0.1
done
echo "   message landed: $(( ($(date +%s%N) - t0) / 1000000 )) ms"
cnt=$(z read "$pa2" 2>/dev/null | grep -c "^GOT E2E-ONCE-uno")
[ "$cnt" = 1 ] || fail "the message arrived $cnt times to pane $pa2 (wanted once)"
sleep 1
shot 4-message-once

fi
if run a; then
echo "== 8. a rename in zterm (space, tab) is the desktop rail's in <= ${LIMIT_MS} ms"
dump_of() { jq -r --argjson p "$1" --arg k "$2" '.rows[] | select(.pane == $p) | .[$k] // "none"' "$tmp/link.json" 2>/dev/null; }
ls_of() { z ls | jq -r --argjson p "$1" --arg k "$2" 'select(.pane == $p) | .[$k] // "none"'; }
z space rename "$(space_of "$p1")" zt-uno >/dev/null || fail "zterm space rename failed"
ms=$(rwait zt-uno "$LIMIT_MS" dump_of "$p1" space_name) || fail "the desktop says space $(dump_of "$p1" space_name) for $p1 ${ms} ms after zterm renamed it"
echo "   space rename: ${ms} ms"
z tab rename "$p1" zt-tab >/dev/null || fail "zterm tab rename failed"
ms=$(rwait zt-tab "$LIMIT_MS" dump_of "$p1" name) || fail "the desktop names $p1 $(dump_of "$p1" name) ${ms} ms after zterm renamed its tab"
echo "   tab rename: ${ms} ms"

fi
if run a; then
echo "== 9. a rename in the desktop (Alt+Shift+N / Alt+Shift+R field; GSG_LINK_CMD) is zterm's in <= ${LIMIT_MS} ms"
key -M alt u -m alt
key -M alt 1 -m alt
until_is "$p3" dump_shown || fail "Alt+U Alt+1 shows $(dump_shown), wanted $p3"
ren n gs-space
ms=$(rwait gs-space "$LIMIT_MS" ls_of "$p3" space_name) || { key -k Escape; ren n gs-space; ms=$(rwait gs-space "$LIMIT_MS" ls_of "$p3" space_name) || fail "zterm says space $(ls_of "$p3" space_name) for $p3 ${ms} ms after the desktop renamed it (key pressed twice)"; }
echo "   space rename: ${ms} ms"
ren r gs-tab
ms=$(rwait gs-tab "$LIMIT_MS" ls_of "$p3" label) || { key -k Escape; ren r gs-tab; ms=$(rwait gs-tab "$LIMIT_MS" ls_of "$p3" label) || fail "zterm labels $p3 $(ls_of "$p3" label) ${ms} ms after the desktop renamed its tab (key pressed twice)"; }
echo "   tab rename: ${ms} ms"
echo "rename-tab --raro" >"$tmp/link.cmd"
ms=$(rwait --raro "$LIMIT_MS" ls_of "$p3" label) || fail "a tab name starting with -- did not reach zterm (label $(ls_of "$p3" label))"
echo "   tab rename to --raro (hook): ${ms} ms"

fi
if run b; then
echo "== 10. Alt+2 in the desktop focuses that pane in zterm in <= ${LIMIT_MS} ms"
key -M alt i -m alt
want=$(z ls | jq -s -r '[.[] | select(.space == 2 and .tab == 2)][0].pane')
t0=$(date +%s%N)
key -M alt 2 -m alt
until_is "$want" dump_shown || { key -M alt 2 -m alt; until_is "$want" dump_shown || fail "Alt+2 shows $(dump_shown) in the desktop, wanted $want (key pressed twice)"; }
ms=$(rwait "$want" "$LIMIT_MS" focused) || fail "after Alt+2 zterm has pane $(focused) focused, wanted $want (${ms} ms)"
echo "   zterm focus: $(( ($(date +%s%N) - t0) / 1000000 )) ms after Alt+2 (wtype -s 300 included)"
z focus "$p1" >/dev/null
ms=$(rwait "$p1" "$LIMIT_MS" dump_shown) || fail "after zterm focus $p1 the desktop shows $(dump_shown) (${ms} ms)"
echo "   desktop follows zterm focus: ${ms} ms"
sleep 1
[ "$(focused)" = "$p1" ] || fail "focus bounced: zterm has $(focused) focused, wanted $p1"
[ "$(dump_shown)" = "$p1" ] || fail "focus bounced: the desktop shows $(dump_shown), wanted $p1"
shot 10-focus

fi
if run a; then
echo "== 11. zterm makes a tab with --focus: the desktop shows it once listed, <= 2 s"
out=$(z tab new --space 2 --cwd "$tmp/w1" --run 'claude --model claude-opus-5-5' --focus); pf=$(echo "$out" | jq -r .pane)
ms=$(rwait "$pf" 2000 dump_shown) || fail "after zterm tab new --focus ($pf) the desktop shows $(dump_shown) (${ms} ms)"
echo "   desktop shows the new focused tab: ${ms} ms"
sleep 1
[ "$(focused)" = "$pf" ] || fail "zterm focus moved to $(focused) after following $pf"

fi
if run b; then
echo "== 12. Alt+X on a working agent's chat asks first: zterm keeps it until confirmed (#47)"
key -M alt i -m alt
key -M alt "$(z ls | jq -r --argjson p "$pa2" 'select(.pane == $p) | .tab')" -m alt
until_is "$pa2" dump_shown || fail "the desktop shows pane $(dump_shown), wanted the agent $pa2"
z send "$pa2" "STATE working" --submit --force >/dev/null
until_is working zterm_state "$pa2" || fail "zterm never said working for $pa2"
until_is working dump_state "$pa2" || fail "the desktop rail never said working for $pa2"
sleep 1.5
key -M alt x -m alt
sleep 1.5
shot 12-close-working
alive "$pa2" || fail "Alt+X closed the working agent $pa2 in zterm before the person confirmed"
key -k Escape
sleep 1
alive "$pa2" || fail "the working agent $pa2 is gone in zterm after Cancel"
[ "$(follow_pids "$pa2")" = 1 ] || fail "the chat of $pa2 closed after Cancel"
echo "   working agent kept while asking and after Cancel"

fi
if run b; then
echo "== 13. /clear in the agent (SessionStart idle, new session): zterm and the rail name the new .jsonl in <= ${LIMIT_MS} ms"
if grep -q 'working | ask | done | idle) want_stdin' "$AGENT_STATE"; then
    dump_tp() { jq -r --argjson p "$1" '.rows[] | select(.pane == $p) | .transcript // "none"' "$tmp/link.json" 2>/dev/null; }
    z send "$pa2" "CLEAR clear-a" --submit --force >/dev/null
    until_is "$tmp/clear-a.jsonl" dump_tp "$pa2" || fail "the desktop rail never named clear-a.jsonl for $pa2 ($(dump_tp "$pa2"))"
    "$ZTERM" events --pane "$pa2" --session "$S" | perl -MTime::HiRes=time -ne '$|=1; printf "%d %s", time()*1000, $_' >"$tmp/clear.ev" &
    pids="$pids $!"
    sleep 0.5
    t0=$(date +%s%3N)
    z send "$pa2" "CLEAR clear-b" --submit --force >/dev/null
    ms=$(rwait "$tmp/clear-b.jsonl" "$LIMIT_MS" dump_tp "$pa2") || fail "the desktop rail named clear-b.jsonl for $pa2 ${ms} ms after /clear (limit $LIMIT_MS; now: $(dump_tp "$pa2"))"
    ev=$(grep '"ev":"state"' "$tmp/clear.ev" | grep 'clear-b.jsonl' | head -n1 | cut -d' ' -f1)
    [ -n "$ev" ] || fail "zterm events gave no state with clear-b.jsonl after /clear in idle (the bridge needs it to switch)"
    echo "   zterm ev state with the new .jsonl: $((ev - t0)) ms (send included); rail: ${ms} ms"
    [ $((ev - t0)) -le "$LIMIT_MS" ] || fail "zterm's ev state for /clear came $((ev - t0)) ms after (limit $LIMIT_MS)"
else
    echo "   skipped: $AGENT_STATE does not read the idle hook's session (zterm before fix/chat-4-zterm)"
fi

fi
if run b; then
echo "== 14. the app restarts: the rail keeps the space it chose and the chat in front (#76)"
sel=$(jq -r '.selected' "$tmp/link.json"); front=$(dump_shown)
[ "$front" = "$pa2" ] || fail "before the restart the desktop shows $front, wanted the agent $pa2"
sleep 1.5 # the layout is saved 500 ms after a change
kill "$gs_pid"
until_is 0 windows || fail "the desktop did not close"
rm -f "$tmp/link.json"
(cd "$tmp/w1" && ZTERM_SESSION=$S exec "$GS") >>"$tmp/gs.log" 2>&1 &
gs_pid=$!
pids="$pids $gs_pid"
n=0
while [ "$(dump_shown)" != "$front" ]; do
    n=$((n + 1)); [ $n -gt 200 ] && fail "20 s after the restart the desktop shows $(dump_shown), wanted the chat of $pa2 in front as before"
    sleep 0.1
done
[ "$(jq -r '.selected' "$tmp/link.json")" = "$sel" ] || fail "after the restart the rail chose space $(jq -r '.selected' "$tmp/link.json"), wanted $sel as before"
shot 14-restarted
echo "   after the restart: space $sel chosen, the chat of $pa2 in front"

fi
echo "OK: sync measured (limit ${LIMIT_MS} ms per change): follow tab open, follow tab close, Alt+A agent + its follow tab, agent states, external close, space move, message once, rename both ways, focus both ways, no focus by itself, focus of a new tab, closing a working agent asks first, /clear names the new session, a restart keeps the rail's space and the chat in front"
