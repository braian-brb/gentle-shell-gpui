#!/bin/sh
# zanagsu: the follow tab shows what a REAL Claude Code pane is drawing, live.
# Headless sway + a zterm session of its own (never the real ones), the
# desktop pointed at it, a pane running `claude --model claude-haiku-5-5`.
# A prompt asks for 60 numbered lines (`LIVE-<n>: ...`, no tools); the script
# times when the first one is on the pane (`zterm read --visible`, every
# 100 ms) against when the bridge emits it to the desktop (GSG_FOLLOW_TRACE,
# a wall-clock log of each event), and checks the real record then replaces
# the live block without duplicating or skipping it. Two more turns follow:
# a text before a Write of 200 lines (the text never leaves while the tool's
# arguments stream) and 25 lines with a message typed 1.5 s into them (the
# answer once, the live text never frozen longer than MAX_FREEZE).
#
# USES THE REAL CLAUDE ACCOUNT (HOME is the real one, for its login) and one
# haiku turn of ~60 lines per run. It leaves a session file under
# ~/.claude/projects for its temp dir; the script removes it.
#
#   zanagsu/e2e-live.sh        (target/dist/gentle-shell-gpui + gsg-claude-direct)
#   GS_BIN=… BRIDGE_BIN=… ZTERM_BIN=… MAX_MS=250 MAX_FREEZE=500  KEEP=1 (keeps tmp + shots)
#   FRAMES=1 saves each screen read of the pane under $tmp/frames (fixtures).
# Groups (each its own process and scaffold, one case each, on a fresh pane):
#   zanagsu/e2e-live.sh 1   the 60 live lines (latency, once, no blink)
#   zanagsu/e2e-live.sh 2   #27: a text, then a Write of 200 lines
#   zanagsu/e2e-live.sh 3   #28: 25 lines, a message typed 1.5 s into them
#   zanagsu/e2e-live.sh     all three, in series, in one scaffold
#
# Run outside Claude Code's sandbox (sway wants /dev/dri). Exits 0 when it passes.
set -eu
G=${1:-all}
case $G in all|1|2|3) ;; *) echo "usage: $0 [1|2|3]"; exit 2 ;; esac
run() { [ "$G" = all ] || [ "$G" = "$1" ]; }

here=$(cd "$(dirname "$0")/.." && pwd)
GS=$(realpath "${GS_BIN:-$here/target/dist/gentle-shell-gpui}")
BRIDGE=$(realpath "${BRIDGE_BIN:-$(dirname "$GS")/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
MAX_MS=${MAX_MS:-250}
MAX_FREEZE=${MAX_FREEZE:-500}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gs-live.XXXXXX")
S=e2e-live-$$

# Nothing may point at the live session; and none of Claude Code's own env,
# or the pane's claude would think it is a child session and save no transcript.
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
for v in $(env | sed -n 's/^\(CLAUDE[A-Za-z_]*\)=.*/\1/p'); do unset "$v"; done
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/config/zterm/config.toml" ZTERM_BIN="$ZTERM" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" SHELL=/bin/sh \
    GSG_FOLLOW_TRACE="$tmp/trace.log"
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$tmp/config/zterm" \
    "$tmp/config/gentle-shell-gpui" "$tmp/data" "$tmp/shots" "$tmp/w1" "$tmp/bin"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"
# The bridge makes the trace at its first event (and appends): a group whose
# first turn starts before any (2 and 3, started on a free machine) read no
# file and died at `wc -l` in 5 s.
: >>"$tmp/trace.log"
echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
cat >"$tmp/config/gentle-shell-gpui/app-profiles.json" <<EOT
{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "$S" } } } }
EOT
ln -s "$BRIDGE" "$tmp/bin/gsg-claude-direct"
export PATH="$tmp/bin:$PATH"
w1=$(cd "$tmp/w1" && pwd -P)
proj="$HOME/.claude/projects/$(echo "$w1" | tr '/.' '--')"

pids=""
cleanup() {
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    rm -rf "$proj"
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
z() { "$ZTERM" "$@" --session "$S"; }
shot() { grim "$tmp/shots/$1.png" 2>/dev/null && echo "shot: $tmp/shots/$1.png" || true; }
now() { date +%s%3N; }
fail() {
    echo "FAIL: $*"; shot fail
    echo "--- screen"; z read "$pane" --visible 2>&1 | tail -n 14 || true
    echo "--- trace"; tail -n 12 "$tmp/trace.log" 2>/dev/null || true
    tail -n 15 "$tmp/gs.log" 2>/dev/null | sed 's/^/gs| /'
    KEEP=1; exit 1
}
wait_for() { n=0; lim=$(($1 * 10)); shift; until "$@" >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt $lim ] && return 1; sleep 0.1; done; }

echo "== up"
"$ZTERM" --server --session "$S" --cwd "$w1" 2>>"$tmp/zterm.log" &
pids="$pids $!"
wait_for 6 z ls || fail "zterm server did not start"
pane=$(z ls | jq -r .pane | head -n1)
printf 'output HEADLESS-1 resolution 1400x1000\ndefault_border none\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
pids="$pids $!"
wait_for 6 sh -c "ls $XDG_RUNTIME_DIR/wayland-* >/dev/null" || fail "sway did not start"
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)")
export WAYLAND_DISPLAY SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -n1)
(cd "$w1" && exec "$GS") >"$tmp/gs.log" 2>&1 &
pids="$pids $!"
wait_for 30 sh -c "[ \"\$(swaymsg -t get_tree | jq '[.. | objects | select(.pid? and .pid > 0)] | length')\" != 0 ]" || fail "no desktop window"
sleep 3
wtype -s 300 -k Escape; sleep 0.4

echo "== real claude (haiku) in pane $pane"
# The pane's claude gets the real XDG dirs (the user's mods and their layout
# live there); the desktop and zterm keep the tmp ones.
z send "$pane" "XDG_CONFIG_HOME=$HOME/.config XDG_STATE_HOME=$HOME/.local/state claude --model claude-haiku-5-5 --permission-mode acceptEdits" >/dev/null
z keys "$pane" Enter >/dev/null
wait_for 40 sh -c "$ZTERM read $pane --visible --session $S | grep -q 'waiting for input'" || fail "claude did not reach its prompt"
# turn N PROMPT DONE_RE: send PROMPT, wait until the pane shows DONE_RE (an
# answer line, `● …`, so the prompt's own echo is not it) and waits for input
# again. Sets $from (the trace's first line of this turn).
turn() {
    from=$(($(wc -l <"$tmp/trace.log") + 1))
    z send "$pane" "$2" >/dev/null
    z keys "$pane" Enter >/dev/null
    wait_for 120 sh -c "$ZTERM read $pane --visible --session $S | grep -qE '$3' && $ZTERM read $pane --visible --session $S | grep -q 'waiting for input'" || fail "turn $1 did not end in 2 min"
}
since() { sed -n "$from,\$p" "$tmp/trace.log"; }
# settled_after NEEDLE: the turn's last answer (its message_end) goes before
# the turn's end (agent_settled).
settled_after() {
    last=$(since | grep -an " message_end .*$1" | tail -n1 | cut -d: -f1)
    [ -n "$last" ] || fail "$2: no message_end with $1"
    early=$(since | sed -n "1,${last}p" | grep -ac ' agent_settled ' || true)
    [ "$early" = 0 ] || fail "$2: the turn ended (agent_settled) before its last answer's message_end"
}
# recorded NEEDLE: Claude Code wrote an answer with NEEDLE to its transcript
# (the .jsonl the bridge tails; the prompts also hold the needles, so only
# assistant text counts).
recorded() {
    cat "$proj"/*.jsonl 2>/dev/null | jq -r 'select(.type == "assistant") | .message.content
        | if type == "array" then .[] | select(.type == "text") | .text else tostring end' 2>/dev/null |
        grep -aqF -- "$1"
}
# record_in SECS NEEDLE: the real record (6-11 s after the pane) is written in
# Claude Code's transcript and the bridge ended a message with NEEDLE since
# $from; then a margin where nothing more may come. Waiting for the trace's
# FIRST message_end with NEEDLE was not enough: with the answer ended twice
# (the live block closed "kept" ~1 s after the pane, then its record ended it
# again) the first one is the kept one, and the count ran before the second.
record_in() {
    wait_for "$1" recorded "$2" || return 1
    wait_for 10 sh -c "sed -n \"$from,\\\$p\" \"$tmp/trace.log\" | grep -aq \" message_end .*$2\"" || return 1
    sleep 3
}
from=1

if run 1; then
sleep 1
z send "$pane" "Escribí 60 líneas con el formato 'LIVE-<n>: <una frase corta>' (n de 1 a 60), sin usar tools ni nada más." >/dev/null
z keys "$pane" Enter >/dev/null
t_send=$(now)
t_pane=""; t_idle=""; n=0
while [ $n -lt 1200 ]; do
    n=$((n + 1))
    t=$(now)
    scr=$(z read "$pane" --visible 2>/dev/null) || scr=""
    [ -z "${FRAMES:-}" ] || { mkdir -p "$tmp/frames"; printf '%s\n' "$scr" >"$tmp/frames/$n-$t.txt"; }
    if [ -z "$t_pane" ] && printf '%s\n' "$scr" | grep -q 'LIVE-1:'; then
        t_pane=$t
        sleep 0.4; shot 1a-live-0.4s; sleep 1; shot 1b-live-1.5s; sleep 1.5; shot 1c-live-3s
    fi
    if [ -n "$t_pane" ] && printf '%s\n' "$scr" | grep -q 'LIVE-60:' && printf '%s\n' "$scr" | grep -q 'waiting for input'; then t_idle=$t; break; fi
    sleep 0.1
done
[ -n "$t_pane" ] || fail "the answer never reached the pane"
[ -n "$t_idle" ] || fail "the turn did not end in 2 min"
echo "   pane showed LIVE-1 $((t_pane - t_send)) ms after the prompt; turn done $((t_idle - t_send)) ms"
record_in 20 LIVE- || fail "the answer never got its record (no message_end with LIVE- in 20 s)"
shot 2-after-record

# The bridge's own log: wall-clock ms, event, chars, first 40 chars.
grep -a ' message_update ' "$tmp/trace.log" | grep -a 'LIVE-' | head -n 3 | sed 's/^/   trace| /'
t_bridge=$(grep -a ' message_update ' "$tmp/trace.log" | grep -a 'LIVE-' | head -n1 | cut -d' ' -f1)
[ -n "$t_bridge" ] || fail "the bridge never emitted live text (trace has no live message_update with LIVE-)"
delta=$((t_bridge - t_pane))
echo "   pane -> bridge: $delta ms (limit $MAX_MS)"
[ "$delta" -le "$MAX_MS" ] || fail "text reached the desktop bridge $delta ms after the pane (> $MAX_MS)"

# One message for the answer: every message_start gets its message_end, the
# final one holds LIVE-1..LIVE-60 once, and nothing live comes after it.
starts=$(grep -ac ' message_start ' "$tmp/trace.log" || true)
ends=$(grep -ac ' message_end ' "$tmp/trace.log" || true)
final=$(grep -an ' message_end .*LIVE-' "$tmp/trace.log" | cut -d: -f1)
echo "   message_start=$starts message_end=$ends final message_end with LIVE at trace lines: $(echo $final)"
[ "$starts" = "$ends" ] || fail "message_start ($starts) != message_end ($ends): a live message was left open or doubled"
[ "$(echo "$final" | wc -w)" = 1 ] || fail "the answer was closed more than once"
after=$(sed -n "$((final + 1)),\$p" "$tmp/trace.log" | grep -ac 'LIVE-' || true)
[ "$after" = 0 ] || fail "$after events with the answer after its record replaced the live block"
# The live text never blinks: from its first line on screen to the record
# that replaces it, the block is not emptied (`text_end chars=0`) nor its
# message closed and opened again (a redraw that left the item off one read
# of the pane took it away and brought it back: the user saw it blink).
first=$(grep -an ' message_update .*LIVE-' "$tmp/trace.log" | head -n1 | cut -d: -f1)
blinks=$(sed -n "${first},$((final - 1))p" "$tmp/trace.log" | grep -aEc ' message_update text_end chars=0 | message_end | message_start ' || true)
[ "$blinks" = 0 ] || fail "the live answer blinked $blinks times before its record (trace lines $first-$final: emptied, closed or reopened)"
# The turn ends after its last answer: no agent_settled between its start
# and the answer's final message_end (CC's Stop hook sets the pane done
# before the record lands).
early=$(sed -n "1,${final}p" "$tmp/trace.log" | grep -ac ' agent_settled ' || true)
[ "$early" = 0 ] || fail "the turn ended (agent_settled) before its answer's final message_end"
chars=$(sed -n "${final}p" "$tmp/trace.log" | sed 's/.* chars=\([0-9]*\) .*/\1/')
echo "   final answer: $chars chars"
# The desktop itself: where the answer's first lines go (under the prompt
# bubble), in the shot taken while it streamed (1b, 1.5 s after the pane showed
# it), must have text pixels (mean of a thresholded crop; empty is ~0).
ink() { magick "$tmp/shots/$1.png" -crop 1090x100+50+170 -colorspace Gray -threshold 30% -format '%[fx:mean]' info: 2>/dev/null || echo 0; }
live_ink=$(ink 1b-live-1.5s); end_ink=$(ink 2-after-record)
echo "   desktop ink under Working... at 1.5 s (answer area): $live_ink (after the record: $end_ink)"
awk -v a="$live_ink" -v b="$end_ink" 'BEGIN { exit !(a > 0.005) }' || fail "the bridge emitted the live text but the desktop drew none of it (a live-marked message must draw while it streams: crates/app view.rs, transcript live_item)"
echo "   ok: live text reached the bridge $delta ms after the pane (limit $MAX_MS), once, never blinking, with its record replacing it"
fi

if run 2; then
echo "== #27: a text, then a Write of 200 lines"
# haiku a veces deja LISTO-27 como segundo párrafo de la misma respuesta (sin ●): vale
# cualquier renglón que empiece con LISTO-27 (la barra de scroll cierra la fila); el pedido ('LISTO-27'. con comillas) no entra.
turn 27 "Primero escribí una sola línea 'ANTES-27: voy a crear el archivo'. Después usá la tool Write para crear big.txt con 200 líneas 'linea <n>' (n de 1 a 200). Al terminar respondé solo 'LISTO-27'." '^(● |  )LISTO-27( |$)'
record_in 20 LISTO-27 || fail "#27: no record with LISTO-27 in 20 s"
first=$(since | grep -an ' message_update .*ANTES-27' | head -n1 | cut -d: -f1)
[ -n "$first" ] || fail "#27: the text before the tool never showed live"
# Its record closes the message with the text (`message_end` with it) or
# adds the call to it: up to there the text is never emptied, closed without
# it or opened again.
upto=$(since | sed -n "$first,\$p" | grep -anE ' message_end | toolcall_start | tool_execution_start ' | head -n1)
[ -n "$upto" ] || fail "#27: the text before the tool never got its record"
case "$upto" in *message_end*ANTES-27* | *toolcall_start* | *tool_execution_start*) ;; *) fail "#27: the text's message closed without it: $upto" ;; esac
call=${upto%%:*}
since | grep -aq ' toolcall_start \| tool_execution_start ' || fail "#27: the Write call never reached the desktop"
gone=$(since | sed -n "$first,$((first + call - 2))p" | grep -aEc ' message_update text_end chars=0 | message_end | message_start ' || true)
since | sed -n "$first,$((first + call - 1))p" | head -n 40 | sed 's/^/   trace| /'
[ "$gone" = 0 ] || fail "#27: the text before the tool left the chat $gone times before its record (emptied, closed or reopened)"
twice=$(since | grep -ac ' message_end .*ANTES-27' || true)
[ "$twice" = 1 ] || fail "#27: the text before the tool ended $twice times (not once)"
settled_after LISTO-27 "#27"
echo "   ok: the text stayed while the Write's arguments streamed, and ended once"
fi

if run 3; then
echo "== #28: 25 lines, a message typed 1.5 s into them"
from=$(($(wc -l <"$tmp/trace.log") + 1))
# ("Escribí" is also "I wrote": haiku once answered that the 25 lines never
# arrived, and no answer held L28-1. An imperative with no past reading.)
z send "$pane" "Generá 25 líneas con el formato 'L28-<n>: <una frase de unas diez palabras>' (n de 1 a 25), sin tools." >/dev/null
z keys "$pane" Enter >/dev/null
t_first=""; t_last=""; n=0
while [ $n -lt 1200 ]; do
    n=$((n + 1))
    t=$(now)
    scr=$(z read "$pane" --visible 2>/dev/null) || scr=""
    [ -z "${FRAMES:-}" ] || { mkdir -p "$tmp/frames28"; printf '%s\n' "$scr" >"$tmp/frames28/$n-$t.txt"; }
    if [ -z "$t_first" ] && printf '%s\n' "$scr" | grep -q 'L28-1:'; then t_first=$t; fi
    if [ -n "$t_first" ] && [ -z "${sent:-}" ] && [ $((t - t_first)) -ge 1500 ]; then
        z send "$pane" "MSG-28: cuando termines respondé solo OK-28" >/dev/null
        z keys "$pane" Enter >/dev/null
        sent=$t
    fi
    if [ -z "$t_last" ] && printf '%s\n' "$scr" | grep -q 'L28-25:'; then t_last=$t; fi
    if [ -n "$t_last" ] && printf '%s\n' "$scr" | grep -q '● OK-28' && printf '%s\n' "$scr" | grep -q 'waiting for input'; then break; fi
    sleep 0.1
done
[ -n "$t_first" ] || fail "#28: the answer never reached the pane"
[ -n "${sent:-}" ] || fail "#28: the answer ended before 1.5 s: no message typed mid-answer"
[ -n "$t_last" ] || fail "#28: the pane never showed L28-25"
record_in 20 OK-28 || fail "#28: no record with OK-28 in 20 s"
copies=$(since | grep -ac ' message_end .*L28-1:' || true)
[ "$copies" = 1 ] || fail "#28: the answer ended $copies times (not once)"
settled_after L28-1: "#28"
# The live text keeps up while the pane draws: the longest gap between two
# live updates (or to the pane's last line) from the first line to the last.
freeze=$(since | grep -a ' message_update text_\(end\|delta\) ' | awk -v a="$t_first" -v b="$t_last" '
    $1 >= a - 1000 && $1 <= b { if (p && $1 - p > m) m = $1 - p; p = $1 }
    END { if (p && b - p > m) m = b - p; print m + 0 }')
echo "   pane drew L28-1..25 in $((t_last - t_first)) ms; message typed at +$((sent - t_first)) ms; longest live gap $freeze ms (limit $MAX_FREEZE)"
[ "$freeze" -le "$MAX_FREEZE" ] || fail "#28: the live text froze $freeze ms while the pane drew (> $MAX_FREEZE)"
fi
echo "OK ($G): live e2e"
