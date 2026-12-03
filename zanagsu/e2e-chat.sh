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
#   zanagsu/e2e-chat.sh            every case (target/dist/gsg-claude-direct)
#   zanagsu/e2e-chat.sh b d        only those cases
#   BRIDGE_BIN=… ZTERM_BIN=…  KEEP=1 (keeps the tmp dir: out.jsonl, trace.log, sim.txt per case)
#
# Deterministic (no model, no network); ~1 min. Run outside Claude Code's
# sandbox (zterm --server). Exits 0 when every case passes.
set -u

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
    printf '%s\n' "$1" | jq -c --arg u "u$uid" '. + {uuid:$u, isSidechain:(.isSidechain // false), sessionId:"fake", timestamp:(now|todate)}' >>"$J"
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
    finish 1.5 DNUM-1 "DNUM-3 fin" DRESP-B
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
}

all="text_before_tool card_over_text fast_answer_then_message fast_answer_then_desktop_prompt done_before_final_answer compact_summary"
red=""
for c in ${*:-$all}; do
    if (open_case "$c"; "case_$c"); then echo "ok    $c"; else red="$red $c"; fi
done
[ -z "$red" ] || { echo "e2e-chat: RED ($red )"; exit 1; }
echo "e2e-chat: green"
