#!/bin/sh
# zanagsu: what a follow tab shows of a Claude Code pane, case by case, with
# no Claude Code at all: a zterm session of its own (never the real ones), a
# pane running a stand-in (e2e-chat/fakecc.sh) that draws the screens and sets
# the agent state the case asks for, a hand-written .jsonl as its transcript,
# and the real bridge (gsg-claude-direct --follow-pane) reading both. Its
# stdout goes through e2e-chat/sim.js, a copy of the app's transcript model
# (crates/core/src/transcript.rs), which says when each text showed, vanished
# and came back, and how many times it is in the final chat.
#
#   zanagsu/e2e-chat.sh            every case: groups 1-4 as 4 processes in
#                                  parallel (target/dist/gsg-claude-direct);
#                                  SERIAL=1 runs them in series in this one
#   zanagsu/e2e-chat.sh 1|2|3|4    one group (each its own zterm server):
#                                  1 text_before_tool .. stop_hooks_duration,
#                                  2 late_turn_duration .. open_with_card,
#                                  3 two_row_header .. typed_after_short,
#                                  4 background_agent_idle .. monitor_event_notice
#   zanagsu/e2e-chat.sh b d        only those cases
#   BRIDGE_BIN=… ZTERM_BIN=…  KEEP=1 (keeps the tmp dir: out.jsonl, trace.log, sim.txt per case)
#
# Deterministic (no model, no network); ~1 min. Run outside Claude Code's
# sandbox (zterm --server). Exits 0 when every case passes.
set -u

# The groups (see the header). With no argument, the 4 run side by side.
g1="text_before_tool card_over_text fast_answer_then_message fast_answer_then_desktop_prompt done_before_final_answer compact_summary stop_hooks_duration"
g2="late_turn_duration stop_hook_goes_on interrupt_keeps_live_text thinking_keeps_live_text kept_then_text_and_tool record_before_screen open_with_card"
g3="two_row_header image_prompt queue_keeps_prompt open_after_steer image_keeps_box typed_after_short"
g4="background_agent_idle jobs_running_finished md_numbers_and_code jobs_row_and_compact monitor_event_notice monitor_queued_notice"
if [ $# = 0 ] && [ -z "${SERIAL:-}" ]; then
    pd=$(mktemp -d /tmp/gs-chatp.XXXXXX)
    for g in 1 2 3 4; do sh "$0" $g >"$pd/$g.log" 2>&1 & eval "p$g=\$!"; done
    rc=0
    for g in 1 2 3 4; do eval "wait \$p$g" || rc=1; sed "s/^/[$g] /" "$pd/$g.log"; done
    rm -rf "$pd"
    [ $rc = 0 ] || { echo "e2e-chat: RED (see the groups above)"; exit 1; }
    echo "e2e-chat: green (4 groups)"; exit 0
fi
case "${1:-}" in 1) set -- $g1 ;; 2) set -- $g2 ;; 3) set -- $g3 ;; 4) set -- $g4 ;; esac

here=$(cd "$(dirname "$0")/.." && pwd)
lib=$here/zanagsu/e2e-chat
BR=$(realpath "${BRIDGE_BIN:-$here/target/dist/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
export ZTERM_AGENT_STATE="${ZTERM_AGENT_STATE:-$(dirname "$(command -v "$ZTERM")")/zterm-agent-state}"
[ -x "$BR" ] || { echo "FAIL: no bridge at $BR (build target/dist first)"; exit 1; }
[ -x "$ZTERM_AGENT_STATE" ] || { echo "FAIL: no $ZTERM_AGENT_STATE"; exit 1; }
# A short runtime dir: zterm's socket path must fit in sun_path.
tmp=$(mktemp -d /tmp/gs-chat.XXXXXX)
S=e2e-chat-$$

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
export XDG_RUNTIME_DIR="$tmp/run" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/zterm.toml" XDG_STATE_HOME="$tmp/state" SHELL=/bin/sh
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$XDG_STATE_HOME" "$tmp/work"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"

z() { "$ZTERM" "$@" --session "$S"; }
setsid "$ZTERM" --server --session "$S" --cwd "$tmp/work" >"$tmp/zterm.log" 2>&1 &
zp=$!
cleanup() {
    z --kill-session >/dev/null 2>&1 || "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    kill "$zp" 2>/dev/null || true
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
n=0
until z ls >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt 60 ] && { echo "FAIL: zterm server did not start"; exit 1; }; sleep 0.1; done

# ── One case: a pane, its transcript, the bridge following it ─────────────
open_case() {
    NAME=$1
    D=$tmp/$NAME
    mkdir -p "$D/scr"
    J=$D/t.jsonl
    : >"$J"
    F=$D/fifo
    P=$(z tab new --space 1 --cwd "$tmp/work" --run "sh $lib/fakecc.sh $F" | jq -r .pane)
    sleep 0.6
    uid=0
}
cmd() { printf '%s\n' "$*" >"$F"; }
# screen N <<text: the pane shows a header, the items, the rule and the box.
screen() {
    { echo " ✿ work  ~/w  rail"; echo; cat; echo; echo "─ ✿ working ───────────────────────────────────────────────"; echo; echo "› "; } >"$D/scr/$1"
    cmd SCREEN "$D/scr/$1"
}
rec() {
    uid=$((uid + 1))
    printf '%s\n' "$1" | jq -c --arg u "u$uid" '. + {uuid:$u, isSidechain:(.isSidechain // false), sessionId:"fake", timestamp:(.timestamp // (now|todate))}' >>"$J"
}
msg() { printf '{"type":"assistant","message":{"id":"%s","role":"assistant","model":"claude-haiku-5-5","content":[%s],"usage":{"input_tokens":1,"output_tokens":5}}}' "$1" "$2"; }
a_text() { rec "$(msg "$1" "{\"type\":\"text\",\"text\":\"$2\"}")"; }
a_think() { rec "$(msg "$1" '{"type":"thinking","thinking":"","signature":"x"}')"; }
a_tool() { rec "$(msg "$1" "{\"type\":\"tool_use\",\"id\":\"$2\",\"name\":\"Read\",\"input\":{\"file_path\":\"$3\"}}")"; }
a_mixed() { rec "$(msg "$1" "{\"type\":\"text\",\"text\":\"$2\"},{\"type\":\"tool_use\",\"id\":\"$3\",\"name\":\"Read\",\"input\":{\"file_path\":\"x\"}}")"; }
u_result() { rec "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"$1\",\"content\":\"ok\"}]}}"; }
u_prompt() { rec "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"$1\"}}"; }
u_interrupt() { rec '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}'; }
stop_summary() { rec '{"type":"system","subtype":"stop_hook_summary","hookCount":3,"preventedContinuation":false}'; }
turn_done() { rec "{\"type\":\"system\",\"subtype\":\"turn_duration\",\"durationMs\":${1:-1234}}"; }
start_bridge() {
    mkfifo "$D/in"
    (sleep 120 >"$D/in") &
    KEEPER=$!
    GSG_FOLLOW_TRACE=$D/trace.log setsid "$BR" --host zterm --host-session "$S" --follow-pane "$P" <"$D/in" >"$D/out.jsonl" 2>"$D/err.log" &
    BRP=$!
    sleep 0.8
}
# rpc JSON: a command from the app, as its stdin line.
rpc() { printf '%s\n' "$1" >"$D/in"; }
# finish SECONDS NEEDLE...: the bridge goes, the app model reads what it said.
finish() {
    sleep "${1:-1}"
    shift
    kill "$BRP" "$KEEPER" 2>/dev/null
    z close "$P" >/dev/null 2>&1
    node "$lib/sim.js" "$D/out.jsonl" "$D/trace.log" "$@" >"$D/sim.txt" 2>&1
    SUM=$(sed -n 's/^SUMMARY //p' "$D/sim.txt")
}
# expect JQ MESSAGE: the summary (sim.js) must satisfy JQ.
expect() { printf '%s' "$SUM" | jq -e "$1" >/dev/null 2>&1 || bad "$2"; }
# out_expect JQ MESSAGE: the bridge's events (slurped out.jsonl) must satisfy JQ.
out_expect() { jq -e -s "$1" "$D/out.jsonl" >/dev/null 2>&1 || bad "$2"; }
bad() {
    echo "FAIL  $NAME: $1"
    sed 's/^/      sim| /' "$D/sim.txt" | grep -v SUMMARY
    grep -v -e rate_limit -e extension_ui "$D/trace.log" 2>/dev/null | sed 's/^/      trace| /'
    exit 1
}

# ── The cases ─────────────────────────────────────────────────────────────

# #1 / #22: the text before a tool shows live; Claude Code draws `▎ • Write {}`
# under it for 3 s while its .jsonl holds nothing (the text record comes with
# the tool_use). The text never leaves, no assistant message ends empty.
case_text_before_tool() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
▎ ❁ Working… 1s
● PASO-W: voy a escribir big.txt
T
    sleep 0.7
    screen 2 <<'T'
▎ ✾ Working… 2s
● PASO-W: voy a escribir big.txt
▎ • Write {}
T
    sleep 3
    a_think m1; a_text m1 "PASO-W: voy a escribir big.txt"; a_tool m1 t1 big.txt
    sleep 0.5; u_result t1
    screen 3 <<'T'
● PASO-W: voy a escribir big.txt
▎  write big.txt                                     ✓ 0.1s
● HECHO-W
T
    sleep 0.6; a_text m2 "HECHO-W"; turn_done; cmd STATE done "$J"
    finish 1 PASO-W HECHO-W
    expect '.needles["PASO-W"].gone == [] and .needles["PASO-W"].count == 1' "the text before the tool vanished (or is twice)"
    out_expect 'map(select(.type == "message_end" and .message.role == "assistant" and (.message.content | length) == 0)) | length == 0' "an assistant message ended empty"
    expect '.emptyAssistant == 0' "an empty assistant item is left in the chat"
}

# #4 / #23: the tool card (`▎  write grande.txt`) is drawn before the text's
# record: it never replaces the live text.
case_card_over_text() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
❯ hola

● PASO-1: voy a escribir el archivo grande.
T
    sleep 0.8
    screen 2 <<'T'
❯ hola

● PASO-1: voy a escribir el archivo grande.

▎  write grande.txt
T
    sleep 1.5
    a_text m1 "PASO-1: voy a escribir el archivo grande."; a_tool m1 t1 grande.txt
    sleep 0.6; u_result t1
    screen 3 <<'T'
● PASO-1: voy a escribir el archivo grande.

▎  write grande.txt                                     ✓ 0.1s

● LISTO-1 terminado.
T
    sleep 0.6; a_text m2 "LISTO-1 terminado."; turn_done; cmd STATE done "$J"
    finish 1 PASO-1 LISTO-1
    expect '.needles["PASO-1"].gone == [] and .needles["PASO-1"].count == 1' "the card took the text's place"
    out_expect 'map(select(.assistantMessageEvent.content? // "" | test("▸|write grande"))) | length == 0' "the card went out as live text"
}

# #3 / #24: a fast answer, then another message right away (typed in zterm):
# the answer once, as many turn ends as turns.
case_fast_answer_then_message() {
    u_prompt "MSG-A"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
▎ MSG-A
● NUM-1
  NUM-2
  NUM-
T
    sleep 0.6
    cmd STATE done "$J"
    sleep 0.1
    screen 2 <<'T'
▎ MSG-A
● NUM-1
  NUM-2
  NUM-3
  NUM-4
  NUM-5
T
    sleep 0.3
    cmd STATE working "$J"
    sleep 0.3
    a_text m1 'NUM-1\nNUM-2\nNUM-3\nNUM-4\nNUM-5'; turn_done; u_prompt "MSG-B"
    sleep 0.5
    a_text m2 "RESP-B"; turn_done; cmd STATE done "$J"
    finish 1.5 NUM-1 NUM-5 RESP-B
    expect '.needles["NUM-1"].count == 1 and .needles["NUM-5"].count == 1' "the answer is in the chat more than once (or never whole)"
    out_expect 'map(select(.type == "agent_end")) | length == 2' "not one agent_end per turn (2)"
}

# #3 (desktop side): the same, but the next message is sent from the app
# while the pane already went done and the record is late.
case_fast_answer_then_desktop_prompt() {
    u_prompt "MSG-A"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
▎ MSG-A
● DNUM-1
  DNUM-2
T
    sleep 0.6
    cmd STATE done "$J"
    sleep 0.1
    screen 2 <<'T'
▎ MSG-A
● DNUM-1
  DNUM-2
  DNUM-3 fin
T
    sleep 0.3
    rpc '{"id":"p1","type":"prompt","message":"MSG-B"}'
    sleep 0.4
    a_text m1 'DNUM-1\nDNUM-2\nDNUM-3 **fin**'; turn_done; u_prompt "MSG-B"
    sleep 0.5
    a_text m2 "DRESP-B"; turn_done; cmd STATE done "$J"
    finish 1.5 DNUM-1 DNUM-3 DRESP-B
    expect '.needles["DNUM-1"].count == 1' "the answer is in the chat more than once"
    expect '.needles["DNUM-1"].gone == []' "the answer blinked out"
    out_expect 'map(select(.type == "agent_end")) | length == 2' "not one agent_end per turn (2)"
}

# #5 / #25: the pane says done before its last answer is on screen and in the
# .jsonl: the final message ends before agent_settled, which has durationMs.
case_done_before_final_answer() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
● PASO-1: leo f1.txt
▎  read f1.txt                                     ✓ 0.0s
T
    a_text m1 "PASO-1: leo f1.txt"; a_tool m1 t1 f1.txt; u_result t1
    sleep 0.8
    cmd STATE done "$J"
    sleep 0.15
    screen 2 <<'T'
● PASO-1: leo f1.txt
▎  read f1.txt                                     ✓ 0.0s
● FIN: 7
T
    a_text m2 "FIN: 7"; stop_summary; turn_done 4321
    finish 1.5 PASO-1 "FIN: 7"
    out_expect '(map(.type == "message_end" and (.message.content | tostring | test("FIN: 7"))) | index(true)) as $f
        | (map(.type == "agent_settled") | index(true)) as $s | $f != null and $s != null and $f < $s' \
        "the final answer came after the turn ended"
    out_expect 'map(select(.type == "agent_settled")) | length == 1 and .[0].durationMs == 4321' "agent_settled without the turn's durationMs (or more than one)"
}

# #6 / #26: after /compact the summary (isCompactSummary) is no bubble.
case_compact_summary() {
    u_prompt "hola"; a_text m0 "hola!"; turn_done; cmd STATE done "$J"; start_bridge
    cmd STATE working "$J"; sleep 0.4
    rec '{"type":"system","subtype":"compact_boundary","content":"Conversation compacted","compactMetadata":{"trigger":"manual","preTokens":5000}}'
    rec '{"type":"user","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"role":"user","content":"This session is being continued from a previous conversation that ran out of context. RESUMEN-LARGO ..."}}'
    sleep 0.5; cmd STATE done "$J"
    finish 1.5 RESUMEN-LARGO
    out_expect 'map(select(.type == "message_start" and .message.role == "user" and (.message.content | tostring | test("RESUMEN-LARGO")))) | length == 0' "the compact summary is a user bubble"
    out_expect 'map(select(.type == "message_end" and .message.role == "notice" and .message.content == "Conversation compacted")) | length == 1' "no row for the compaction"
}

# #56: Claude Code writes its Stop hooks' summary (no duration) and then
# turn_duration: the turn ends once, with Claude Code's duration.
case_stop_hooks_duration() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
● RESP56 listo.
T
    sleep 0.5
    a_text m1 "RESP56 listo."; cmd STATE done "$J"
    sleep 0.2
    stop_summary; turn_done 5600
    finish 1 RESP56
    out_expect 'map(select(.type == "agent_settled")) | length == 1 and .[0].durationMs == 5600' "not one agent_settled with Claude Code's duration"
}

# #56 (late): the turn ended (CLOSE_WAIT) before turn_duration: the duration
# reaches the turn's footer when it lands.
case_late_turn_duration() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
● RESP56B listo.
T
    sleep 0.5
    a_text m1 "RESP56B listo."; cmd STATE done "$J"
    sleep 2.5
    stop_summary; turn_done 7700
    finish 1 RESP56B
    expect '(.settles | length) == 1 and .settles[0].durationMs == 7700' "the late duration did not reach the turn's footer"
}

# #55: the Stop hooks ran but one sent Claude Code on: the pane draws more
# for longer than CLOSE_WAIT; the turn ends once, after the last answer.
case_stop_hook_goes_on() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
● PRIMERO55 hecho.
T
    sleep 0.5
    a_text m1 "PRIMERO55 hecho."; cmd STATE done "$J"; stop_summary
    sleep 0.5
    cmd STATE working "$J"
    for i in 1 2 3 4; do
        screen "2$i" <<T
● PRIMERO55 hecho.

● SIGUE55 parte $i
T
        sleep 0.6
    done
    a_text m2 "SIGUE55 parte 4"; cmd STATE done "$J"; stop_summary; turn_done 9900
    finish 1 PRIMERO55 SIGUE55
    out_expect 'map(select(.type == "agent_settled")) | length == 1 and .[0].durationMs == 9900' "the turn ended more than once (or without its duration)"
    out_expect '(map(.type == "message_end" and (.message.content | tostring | test("SIGUE55"))) | index(true)) as $f
        | (map(.type == "agent_settled") | index(true)) as $s | $f != null and $s != null and $f < $s' "the turn ended before Claude Code was done"
}

# #2: the live text, then an Esc's record before the text's: the text stays.
case_interrupt_keeps_live_text() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
● CORTADO2 una respuesta que se corta
T
    sleep 0.8
    u_interrupt
    finish 1 CORTADO2
    expect '.needles["CORTADO2"].gone == [] and .needles["CORTADO2"].count == 1' "the cut answer left the chat"
    expect '.emptyAssistant == 0' "an empty assistant item is left in the chat"
}

# #7: a thinking record lands while the text is live: the text never leaves.
case_thinking_keeps_live_text() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
❯ hola

● TEXTO7 el texto vivo
T
    sleep 0.9
    a_think m1
    sleep 0.6
    a_text m1 "TEXTO7 el texto vivo"
    sleep 0.4
    turn_done; cmd STATE done "$J"
    finish 1 TEXTO7
    expect '.needles["TEXTO7"].gone == [] and .needles["TEXTO7"].count == 1' "the thinking took the live text away"
    expect '(.items | map(select(startswith("assistant"))) | length) == 1' "more than one assistant item for one message"
}

# #62: the turn ends with the text live; its record lands late as text +
# tool_use: the text once.
case_kept_then_text_and_tool() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
▎ ❁ Working… 1s
● RESP62 la respuesta corta
T
    sleep 1.0
    turn_done; cmd STATE done "$J"
    sleep 0.8
    a_mixed m1 "RESP62 la respuesta corta" t9
    finish 1 RESP62
    expect '.needles["RESP62"].count == 1 and .needles["RESP62"].most == 1 and .needles["RESP62"].gone == []' "the answer is twice (or vanished)"
}

# #54: the record lands before the pane draws the text: no second copy, no
# empty row.
case_record_before_screen() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
▎ ❁ Working… 1s
T
    sleep 0.6
    a_text m1 "NUEVO54 texto que ya esta en el registro"
    sleep 0.6
    screen 2 <<'T'
▎ ❁ Working… 2s
● NUEVO54 texto que ya esta en el registro
T
    sleep 0.9
    a_tool m1 t1 x.txt
    sleep 0.6
    turn_done; cmd STATE done "$J"
    finish 1 NUEVO54
    expect '.needles["NUEVO54"].count == 1 and .needles["NUEVO54"].most == 1' "the text showed twice"
    expect '(.items | map(select(startswith("assistant"))) | length) == 1' "the tool call went to a row of its own"
    expect '.emptyAssistant == 0' "an empty assistant item is left in the chat"
}

# #10: the tab opens while Claude Code writes a tool's arguments: the text
# above the card shows from the start.
case_open_with_card() {
    u_prompt "hola"; cmd STATE working "$J"
    screen 1 <<'T'
❯ hola

● TEXTO10 lo que dije antes de la tool

▎ • Write {}
T
    sleep 0.5
    start_bridge
    sleep 0.6
    shown=$(grep -c 'text_end .*TEXTO10' "$D/trace.log" 2>/dev/null || true)
    a_text m1 "TEXTO10 lo que dije antes de la tool"; a_tool m1 t1 big.txt
    sleep 0.5
    turn_done; cmd STATE done "$J"
    finish 1 TEXTO10
    [ "${shown:-0}" -ge 1 ] || bad "the text above the card did not show when the tab opened"
    expect '.needles["TEXTO10"].count == 1 and .needles["TEXTO10"].gone == []' "the text is twice or vanished"
}

# #11: a two-row pane header over an answer whose ● scrolled off the top:
# the header is no text, and the answer does not blink.
case_two_row_header() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
 ✿ w  /tmp/lv0/w                                                    rail »
   k                                        »
  LARGA-1 primera linea
  LARGA-2 segunda linea
  LARGA-3 tercera linea
  LARGA-4 cuarta linea
T
    sleep 0.7
    screen 2 <<'T'
 ✿ w  /tmp/lv0/w                                                    rail »
   k                                        »
  LARGA-3 tercera linea
  LARGA-4 cuarta linea
  LARGA-5 quinta linea
  LARGA-6 sexta linea
T
    sleep 0.7
    a_text m1 "LARGA-1 LARGA-2 LARGA-3 LARGA-4 LARGA-5 LARGA-6"
    sleep 0.4
    turn_done; cmd STATE done "$J"
    finish 1 LARGA-1
    grep -q 'text_end .*»' "$D/trace.log" && bad "the header went out as live text"
    expect '.needles["LARGA-1"].gone == [] and .needles["LARGA-1"].count == 1' "the answer blinked"
}

# #58: a prompt with an image (blocks, not a string) leaves the queue label
# and opens the turn even when the pane's state is late.
case_image_prompt() {
    u_prompt "hola"; a_text m0 "hola!"; turn_done; cmd STATE done "$J"; start_bridge
    rec '{"type":"queue-operation","operation":"enqueue","content":"mira IMG58"}'
    sleep 0.4
    rec '{"type":"user","message":{"role":"user","content":[{"type":"text","text":"mira IMG58"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}}]}}'
    sleep 0.6
    finish 0.5 IMG58
    out_expect 'map(select(.type == "queue_update")) | last | .steering == []' "the image prompt still counts as queued"
    out_expect 'map(select(.type == "agent_start")) | length == 1' "the image prompt opened no turn"
}

# #59: a queue removal that names no waiting prompt (Claude Code takes back
# a reminder of its own) leaves the person's prompt counted.
case_queue_keeps_prompt() {
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    rec '{"type":"queue-operation","operation":"enqueue","content":"ESPERA59"}'
    sleep 0.3
    rec '{"type":"queue-operation","operation":"remove","content":"Current todo list:\n1. [done] algo"}'
    sleep 0.4
    finish 0.5 ESPERA59
    out_expect 'map(select(.type == "queue_update")) | last | .steering == ["ESPERA59"]' "the waiting prompt left the queue label"
}

# #63/#64: the tab opens right after a steer: the answer before it is the
# history's, not a live item to draw again.
case_open_after_steer() {
    u_prompt "hola"; a_text m1 "RESPA63 la respuesta de antes"
    rec '{"type":"attachment","attachment":{"type":"queued_command","prompt":"STEER63 y ahora esto","commandMode":"prompt"}}'
    cmd STATE working "$J"
    screen 1 <<'T'
❯ hola

▎ ❁ Working… 3s
● RESPA63 la respuesta de antes
T
    sleep 0.4
    start_bridge
    sleep 1.2
    finish 0.5 RESPA63
    grep -q 'text_end .*RESPA63' "$D/trace.log" && bad "the answer before the steer was drawn live again"
    return 0
}

# #37: a prompt with an image from the app while zterm's box holds what the
# person typed there: that text is not emptied (nor glued to the prompt).
case_image_keeps_box() {
    u_prompt "hola"; a_text m0 "hola!"; turn_done; cmd STATE done "$J"
    { echo " ✿ work  ~/w  rail"; echo; echo "● hola!"; echo; echo "─ ✿ done ──────────────────────────────────────────────────"; echo; echo "› ESCRITO37 en la caja"; } >"$D/scr/1"
    cmd SCREEN "$D/scr/1"
    sleep 0.4
    start_bridge
    rpc '{"id":"p37","type":"prompt","message":"mira esto","images":[{"type":"image","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAwS2OUAAAAABJRU5ErkJggg==","mimeType":"image/png"}]}'
    sleep 1.5
    finish 0.3 ESCRITO37
    out_expect 'map(select(.type == "response" and .id == "p37")) | length == 1 and .[0].success == false' "the prompt went over the person's text in the box"
    out_expect 'map(select(.type == "agent_start")) | length == 0' "a turn opened for a prompt not sent"
}

# Bug del vivo (captura 14:52 del 03/12): a short answer, its turn closed,
# a `› Message from @agent (ctrl+o to expand)` row under it; then a prompt
# with images typed in zterm. The turn's first seconds draw `✻ Elucidating…`
# with no `(…)`, so the box is the last `›`/rule row: the old answer is not
# the new turn's live text.
case_typed_after_short() {
    u_prompt "hola"; a_text m0 "hola!"; turn_done; cmd STATE done "$J"; start_bridge
    u_prompt "avisame"; cmd STATE working "$J"
    a_text m1 "DALE90 te aviso cuando termine."; turn_done; cmd STATE done "$J"
    sleep 0.4
    # A subagent's message opens a turn of its own: tools, another answer.
    u_prompt "SUBAG90 terminó"; cmd STATE working "$J"
    a_tool m2 t2 a.txt; u_result t2
    a_text m3 "MIENTRAS90 corre el gate final."; turn_done; cmd STATE done "$J"
    screen 1 <<'T'
▎ avisame
▎ ✿ done · 3s

● DALE90 te aviso cuando termine.

› Message from @general-purpose (ctrl+o to expand)

▎  read a.txt                                                   ✓ 0.1s

● MIENTRAS90 corre el gate final.
T
    sleep 0.4
    # The read when the turn opens catches Claude Code's repaint in course:
    # no item on it, so nothing old is remembered as settled.
    screen 2 <<'T'
▎ PREG90 en donde corre? [Image #3] [Image #4]
T
    sleep 0.3
    rec '{"type":"user","message":{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}},{"type":"text","text":"PREG90 en donde corre? [Image #3] [Image #4]"}]}}'
    cmd STATE working "$J"
    sleep 0.4
    screen 3 <<'T'
▎ avisame
▎ ✿ done · 3s

● DALE90 te aviso cuando termine.

› Message from @general-purpose (ctrl+o to expand)

▎  read a.txt                                                   ✓ 0.1s

● MIENTRAS90 corre el gate final.

▎ imagen 94889bc0  imagen ce27239a                    14:52 · 03/12/2026
▎ 
▎ PREG90 en donde corre? [Image #3] [Image #4]
▎ ✿ Working… 3s

✻ Elucidating…
T
    sleep 1.5
    finish 0.3 DALE90 MIENTRAS90
    expect '.needles["DALE90"].most == 1' "the old answer showed again as the new turn's live text"
    expect '.needles["MIENTRAS90"].most == 1' "the last answer showed again as the new turn's live text"
}

# Captura 15:17 del 03/12: Claude Code waits for input with a subagent alive
# in the background and lists it over its rule (`  ● main`, `  ○ general-
# purpose  …  2m 10s · ↓ 109.8k tokens`, a clock). Those rows are not the
# answer, and their clock does not keep the ended turn open.
case_background_agent_idle() {
    u_prompt "hola"; a_text m0 "hola!"; turn_done; cmd STATE done "$J"; start_bridge
    u_prompt "SUBAG91 terminó"; cmd STATE working "$J"
    sleep 0.3
    for s in 08 09 10 11 12 13 14 15; do
        [ "$s" = 10 ] && cmd STATE done "$J"
        screen "c$s" <<T
▎ SUBAG91 terminó

● RESP91 el gate ya terminó.

  ● main
  ○ general-purpose  Ejecutando e2e-chat        2m ${s}s · ↓ 109.8k tokens
T
        sleep 0.5
    done
    finish 0.3 RESP91 general-purpose
    expect '.needles["general-purpose"].most == 0' "the subagent's row went into the chat as answer text"
    out_expect 'map(select(.type == "agent_end")) | length == 1' "the turn stayed open while the subagent's clock ticked"
}

# ⚡2 with nothing running: two gates stopped with TaskStop read `running`.
# Three background commands: one finished (its task-notification), one
# stopped (TaskStop's own result, no notification), one still running. The
# last jobs list the app gets has 1 running (the chip's ⚡1, the card's
# «Running») and 2 ended (the card's «Finished»).
bg_bash() { rec "$(msg "m$1" "{\"type\":\"tool_use\",\"id\":\"t$1\",\"name\":\"Bash\",\"input\":{\"command\":\"sleep 99\",\"description\":\"Gate $1\",\"run_in_background\":true}}")"; rec "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t$1\",\"content\":\"Command running in background with ID: j$1. Output is being written to: /tmp/j$1.output\"}]}}"; }
case_jobs_running_finished() {
    u_prompt "gates"; bg_bash done; bg_bash stop; bg_bash live
    rec '{"type":"user","origin":{"kind":"task-notification"},"message":{"role":"user","content":"<task-notification>\n<task-id>jdone</task-id>\n<tool-use-id>tdone</tool-use-id>\n<status>completed</status>\n<summary>Background command \"Gate done\" completed (exit code 0)</summary>\n</task-notification>"}}'
    a_text m1 "listo"; turn_done; cmd STATE done "$J"; start_bridge
    # Live: the stop comes after the tab opened.
    u_prompt "pará el gate"; cmd STATE working "$J"
    rec "$(msg mk '{"type":"tool_use","id":"tkill","name":"TaskStop","input":{"task_id":"jstop"}}')"
    rec '{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tkill","content":"{\"message\":\"Successfully stopped task: jstop (sleep 99)\",\"task_id\":\"jstop\"}"}]},"toolUseResult":{"message":"Successfully stopped task: jstop (sleep 99)","task_id":"jstop","task_type":"local_bash"}}'
    a_text m2 "parado"; turn_done; cmd STATE done "$J"
    finish 1
    jobs='[.[] | select(.method == "setWidget") | .widgetLines[0] | fromjson? | select(.event == "jobs_update") | .data.jobs] | last'
    out_expect "$jobs | length == 3" "the jobs list does not have the three gates"
    out_expect "$jobs | map(select(.status == \"running\")) | length == 1" "running is not 1 (⚡1)"
    out_expect "$jobs | map(select(.status == \"running\") | .id) == [\"jlive\"]" "the running one is not the live gate"
    out_expect "$jobs | map(select(.status != \"running\")) | length == 2" "finished is not 2 (done + stopped)"
}

# The row over the composer (`◌ 1 running · Gate row 3m48s`) and «12% until
# auto-compact»: the jobs list carries the running gate with the start its
# record says, and get_session_stats the percent left as Claude Code counts
# it (950k used: past 200k the window is 1M, a 967k threshold: 2% left).
case_jobs_row_and_compact() {
    u_prompt "gate"
    rec '{"type":"assistant","timestamp":"2026-12-03T10:00:00.000Z","message":{"id":"mrow","role":"assistant","model":"claude-haiku-5-5","content":[{"type":"tool_use","id":"trow","name":"Bash","input":{"command":"sleep 99","description":"Gate row","run_in_background":true}}],"usage":{"input_tokens":1000,"cache_read_input_tokens":943000,"cache_creation_input_tokens":6000,"output_tokens":5}}}'
    rec '{"type":"user","timestamp":"2026-12-03T10:00:00.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"trow","content":"Command running in background with ID: jrow. Output is being written to: /tmp/jrow.output"}]}}'
    rec '{"type":"assistant","message":{"id":"mrow2","role":"assistant","model":"claude-haiku-5-5","content":[{"type":"text","text":"corriendo"}],"usage":{"input_tokens":1000,"cache_read_input_tokens":943000,"cache_creation_input_tokens":6000,"output_tokens":5}}}'
    turn_done; cmd STATE done "$J"; start_bridge
    rpc '{"id":"st1","type":"get_session_stats"}'
    finish 1
    jobs='[.[] | select(.method == "setWidget") | .widgetLines[0] | fromjson? | select(.event == "jobs_update") | .data.jobs] | last'
    out_expect "$jobs | map(select(.status == \"running\")) | .[0] | .id == \"jrow\" and .startedAt == 1796292000000" "the running gate or its start is not in the jobs list"
    out_expect 'map(select(.id == "st1")) | .[0].data.contextUsage.autoCompactLeft == 2' "get_session_stats does not say 2% until auto-compact"
}

# A Monitor's event is Claude Code's, not the person's: a small notice row
# (its summary), never a user bubble of tags; with or without `origin`.
case_monitor_event_notice() {
    u_prompt "vigilá"; a_text m1 "vigilando"; turn_done; cmd STATE done "$J"; start_bridge
    rec '{"type":"user","origin":{"kind":"task-notification","producer":"session-task"},"message":{"role":"user","content":"<task-notification>\n<task-id>bmon</task-id>\n<summary>Monitor event: \"MON93 gate\"</summary>\n<event>MON93 exit 0</event>\n</task-notification>"}}'
    rec '{"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>bmon</task-id>\n<summary>Monitor event: \"MON94 gate\"</summary>\n<event>MON94 exit 0</event>\n</task-notification>"}}'
    finish 1
    out_expect '[.[] | select(.type == "message_end" and .message.role == "notice") | .message.content] | (index("Monitor event: \"MON93 gate\"") != null) and (index("Monitor event: \"MON94 gate\"") != null)' "a Monitor event did not come as a notice row"
    out_expect '[.[] | select(.message.role? == "user") | .message.content | tostring | select(test("MON9"))] | length == 0' "a Monitor event came as a user message"
}

# A Monitor's event Claude Code took into a turn under a mode other than
# `task-notification` (a `queued_command` attachment, after its queue entry)
# is the same notice row, never dropped nor a user bubble.
case_monitor_queued_notice() {
    u_prompt "vigilá"; cmd STATE working "$J"; start_bridge
    note='<task-notification>\n<task-id>bmon</task-id>\n<summary>Monitor event: \"MON95 gate\"</summary>\n<event>MON95 exit 0</event>\n</task-notification>'
    rec "{\"type\":\"queue-operation\",\"operation\":\"enqueue\",\"content\":\"$note\"}"
    rec "{\"type\":\"attachment\",\"attachment\":{\"type\":\"queued_command\",\"commandMode\":\"prompt\",\"prompt\":\"$note\"}}"
    a_text m1 "vigilando"; turn_done; cmd STATE done "$J"
    finish 1
    out_expect '[.[] | select(.type == "message_end" and .message.role == "notice") | .message.content] | index("Monitor event: \"MON95 gate\"") != null' "the queued Monitor event did not come as a notice row"
    out_expect '[.[] | select(.message.role? == "user") | .message.content | tostring | select(test("MON9"))] | length == 0' "the queued Monitor event came as a user message"
}

# Captura 15:34 del 03/12: the answer shows live as the screen draws it
# (inline code without backticks, wrapped), then its record comes with the
# backticks. The chat ends with the record's text as written, once: never
# `6666 s` nor text eaten before an inline code (`y fae ) y faltan 6:`). The
# app's Markdown drew those by appending past the old length
# (an_answer_that_changed_its_start_is_drawn_whole in view_tests.rs).
case_md_numbers_and_code() {
    t1='MD92 live pasó (66 s).'
    t2='MD92b quedaron 3 (zterm-keys, sync, live) y faltan 6: `chat-media`, `hot-daily`…'
    u_prompt "hola"; cmd STATE working "$J"; start_bridge
    screen 1 <<'T'
▎ hola
● MD92 live pasó (66 s).
T
    sleep 0.7
    a_text m1 "$t1"
    screen 2 <<'T'
▎ hola
● MD92 live pasó (66 s).
● MD92b quedaron 3 (zterm-keys, sync, live) y faltan 6: chat-media,
  hot-daily…
T
    sleep 0.7
    a_text m2 "$t2"; turn_done; cmd STATE done "$J"
    finish 1 "$t1" "$t2" 6666 "fae )"
    expect ".needles[\"$t1\"].count == 1" "the answer with the number is not as written (or twice)"
    expect '.needles["MD92b quedaron 3 (zterm-keys, sync, live) y faltan 6: `chat-media`, `hot-daily`…"].count == 1' "the answer with inline code is not as written (or twice)"
    expect '.needles["6666"].most == 0 and .needles["fae )"].most == 0' "a number doubled or text eaten in the chat"
}

all="$g1 $g2 $g3 $g4"
red=""
for c in ${*:-$all}; do
    if (open_case "$c"; "case_$c"); then echo "ok    $c"; else red="$red $c"; fi
done
[ -z "$red" ] || { echo "e2e-chat: RED ($red )"; exit 1; }
echo "e2e-chat: green"
