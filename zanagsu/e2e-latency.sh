#!/bin/sh
# zanagsu: how late the follow bridge (gsg-claude-direct --follow-pane) tells
# the desktop what a pane's Claude Code does. No desktop and no Claude Code:
# an isolated zterm server (its own XDG_RUNTIME_DIR in /tmp, session
# e2e-latency-<pid>) runs a stand-in Claude Code in each pane that draws the
# screens and writes the .jsonl records this script asks for, at known times.
# The live zterm and Hyprland are never touched; no keys go anywhere but the
# fake panes.
#
#   1. pane -> delta    the pane draws a new line of the answer -> the bridge's
#                       first event carrying it (live block).
#   2. .jsonl -> event  a record lands in the transcript (text, tool call,
#                       tool result, queued prompt) -> the bridge's event.
#   3. prompt -> event  the app's RPC `prompt` -> the bridge's event for it:
#                       idle (the user message), mid-turn (`queue_update`),
#                       closing (the user message). Informative: the stand-in
#                       writes the record the moment the line reaches the pane,
#                       so Claude Code's own 200-240 ms (pane -> record) is not
#                       in it, and the app's local bubble (drawn by the app on
#                       Enter) is not measured here.
#   4. open             start -> the `get_messages` answer for a transcript
#                       of 5000 records (the bridge's half of opening a tab).
#   5. Esc -> turn end  the app's `abort` -> `agent_end`, Claude Code taking
#                       the Esc (its screen drops `esc to interrupt`).
#                       Informative.
#   6. open in the app  the pane becomes a Claude Code pane with those 5000
#                       records -> the desktop's first frame drawing them
#                       (GSG_PAINT_TRACE), in a headless sway. Includes the
#                       desktop noticing the pane and opening its follow tab,
#                       shown apart; the limit is on the tab's part (bridge
#                       open + the app reading and drawing the answer).
#                       Skipped (said so) without GS_BIN / target/dist's app
#                       or sway.
#
# Fails (exit 1) when the p95 of 1 or 2 is over LIMIT_MS (100), when the
# median of 4 is over OPEN_LIMIT_MS (200), when 6 is over APP_LIMIT_MS (500),
# or when an event never comes.
#
#   sh zanagsu/e2e-latency.sh            (target/dist/gsg-claude-direct, or
#                                         the one beside GS_BIN)
#   BR=/path/gsg-claude-direct  ZTERM_BIN=/path/zterm  N=30  KEEP=1
#
# Run outside Claude Code's sandbox (zterm --server).
set -u

here=$(cd "$(dirname "$0")/.." && pwd)
# The bridge beside GS_BIN when the gate names one, else this tree's dist.
if [ -n "${GS_BIN:-}" ]; then dist=$(dirname "$GS_BIN"); else dist=$here/target/dist; fi
BR=$(realpath "${BR:-$dist/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
AGENT_STATE=${ZTERM_AGENT_STATE:-$HOME/.local/bin/zterm-agent-state}
LIMIT_MS=${LIMIT_MS:-100}
OPEN_LIMIT_MS=${OPEN_LIMIT_MS:-200}
OPEN_RECORDS=${OPEN_RECORDS:-5000}
APP_LIMIT_MS=${APP_LIMIT_MS:-500}
N=${N:-30}
[ -x "$BR" ] || { echo "FAIL: no bridge at $BR (build target/dist first)"; exit 1; }
for tool in jq perl "$ZTERM" "$AGENT_STATE"; do
    command -v "$tool" >/dev/null || { echo "FAIL: $tool is needed"; exit 1; }
done

# /tmp, short: the zterm socket path must fit in SUN_LEN.
tmp=$(mktemp -d /tmp/gsl.XXXXXX)
S=e2e-latency-$$
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID GSG_FOLLOW_TRACE
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    ZTERM_STATE_DIR="$tmp/agents" ZTERM_CONFIG="$tmp/zterm.toml" \
    ZTERM_BIN="$ZTERM" SHELL=/bin/sh
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$XDG_STATE_HOME" "$tmp/w"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"

pids=""
cleanup() {
    for p in $pids; do kill "$p" 2>/dev/null; done
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1
    [ -n "${ZP:-}" ] && kill "$ZP" 2>/dev/null
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM
z() { "$ZTERM" "$@" --session "$S"; }
now() { date +%s%3N; }
red=""
fail() { echo "FAIL: $*"; red="$red x"; }

# The stand-in Claude Code: draws the screen files and sets the agent state
# the driver asks for through the fifo $1 ("SCREEN file" / "STATE s jsonl"),
# and writes the record of each line typed into the pane (a user record, or a
# queued prompt when $3/mode says `queue`), stamping each in $2. With $4 =
# raw it reads keys instead, and an Esc redraws the screen file named in
# $3/onesc (Claude Code stopping).
cat >"$tmp/fakecc.sh" <<EOF
#!/bin/sh
fifo=\$1 log=\$2 dir=\$3
mkfifo "\$fifo" 2>/dev/null
exec 3<>"\$fifo"
if [ "\${4:-}" = raw ]; then
  ( stty -icanon -echo min 1
    while c=\$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \n'); [ -n "\$c" ]; do
      [ "\$c" = 1b ] || continue
      echo "\$(date +%s%3N) esc" >>"\$log"
      [ -f "\$dir/onesc" ] && { printf '\033[H\033[2J'; cat "\$(cat "\$dir/onesc")"; }
    done ) </dev/tty &
else
( while IFS= read -r line; do
    t=\$(date +%s%3N); j=\$(cat "\$dir/jsonl")
    case \$(cat "\$dir/mode" 2>/dev/null) in
      queue) printf '{"type":"queue-operation","operation":"enqueue","content":"%s","sessionId":"fake","timestamp":"2026-01-01T00:00:00.000Z"}\n' "\$line" >>"\$j" ;;
      *) printf '{"type":"user","uuid":"p%s","isSidechain":false,"sessionId":"fake","timestamp":"2026-01-01T00:00:00.000Z","message":{"role":"user","content":"%s"}}\n' "\$t" "\$line" >>"\$j" ;;
    esac
    echo "\$t typed \$line" >>"\$log"
  done ) </dev/tty &
fi
while read -r cmd a b <&3; do
  case \$cmd in
    SCREEN) t=\$(date +%s%3N); printf '\033[H\033[2J'; cat "\$a"; echo "\$t screen \$a" >>"\$log" ;;
    STATE) printf '{"session_id":"fake-%s","transcript_path":"%s","hook_event_name":"X"}' "\$(basename "\$b" .jsonl)" "\$b" |
        ZTERM_AGENT_PID=\$\$ "$AGENT_STATE" claude "\$a" ;;
  esac
done
EOF

# One fake pane per phase: D (its dir), J (its transcript), F (its fifo), P.
new_pane() {
    D=$tmp/$1; mkdir -p "$D/scr"; J=$D/t.jsonl; : >"$J"; F=$D/fifo
    echo "$J" >"$D/jsonl"
    P=$(z tab new --space 1 --cwd "$tmp/w" --run "sh $tmp/fakecc.sh $F $D/pane.log $D ${2:-}" | jq -r .pane)
    n=0; until [ -p "$F" ]; do n=$((n + 1)); [ $n -gt 50 ] && { echo "FAIL: pane $P never ran the stand-in"; exit 1; }; sleep 0.05; done
}
cmd() { printf '%s\n' "$*" >"$F"; }
# screen NAME <<text: Claude Code's header, the items, its rule and its box.
screen() {
    { echo " ✿ work  ~/w  rail"; echo; cat; echo; echo "─ ✿ working ───────────────────────────────────────────────${RULE:-}"; echo; echo "› "; } >"$D/scr/$1"
    cmd SCREEN "$D/scr/$1"
}
uid=0
rec() { uid=$((uid + 1)); printf '%s\n' "$1" | sed "s/^{/{\"uuid\":\"u$uid\",\"isSidechain\":false,\"sessionId\":\"fake\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",/" >>"$J"; }
a_text() { rec "{\"type\":\"assistant\",\"message\":{\"id\":\"$1\",\"role\":\"assistant\",\"model\":\"claude-haiku-5-5\",\"content\":[{\"type\":\"text\",\"text\":\"$2\"}],\"usage\":{\"input_tokens\":1,\"output_tokens\":5}}}"; }
a_tool() { rec "{\"type\":\"assistant\",\"message\":{\"id\":\"$1\",\"role\":\"assistant\",\"model\":\"claude-haiku-5-5\",\"content\":[{\"type\":\"tool_use\",\"id\":\"$2\",\"name\":\"Read\",\"input\":{\"file_path\":\"$3\"}}],\"usage\":{\"input_tokens\":1,\"output_tokens\":5}}}"; }
u_result() { rec "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"$1\",\"content\":\"$2\"}]}}"; }
u_prompt() { rec "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"$1\"}}"; }
enqueue() { rec "{\"type\":\"queue-operation\",\"operation\":\"enqueue\",\"content\":\"$1\"}"; }
turn_done() { rec '{"type":"system","subtype":"turn_duration","durationMs":1234}'; }

# The bridge for pane P, its stdout stamped (ms) into $D/out.ts as it comes;
# its stdin is fd 3 of this script.
start_bridge() {
    mkfifo "$D/in" "$D/out"
    perl -MTime::HiRes=time -ne '$|=1; printf "%d %s", time()*1000, $_' <"$D/out" >"$D/out.ts" &
    pids="$pids $!"
    "$BR" --host zterm --host-session "$S" --follow-pane "$P" <"$D/in" >"$D/out" 2>"$D/err.log" &
    BP=$!; pids="$pids $BP"
    exec 3>"$D/in"
}
stop_bridge() { exec 3>&-; sleep 0.2; kill "$BP" 2>/dev/null; z close "$P" >/dev/null 2>&1; }
rpc() { printf '%s\n' "$1" >&3; }
# The CPU (ms) the bridge and the zterm reads it waited for have used so far.
cpu_ms() { sed 's/^.*) //' "/proc/$1/stat" | awk -v hz="$(getconf CLK_TCK)" '{ print int(($12 + $13 + $14 + $15) * 1000 / hz) }'; }
# The stamp of the first event that carries $1 (empty when none did).
seen_at() { awk -v m="$1" 'index($0, m) { print $1; exit }' "$D/out.ts"; }
# wait_seen MARK: up to 3 s for an event carrying MARK.
wait_seen() { n=0; until [ -n "$(seen_at "$1")" ]; do n=$((n + 1)); [ $n -gt 60 ] && return 1; sleep 0.05; done; }
# sample FILE MARK SINCE: the ms from SINCE to the event carrying MARK.
sample() {
    at=$(seen_at "$2")
    if [ -z "$at" ]; then echo "  no event carried $2"; missing=$((missing + 1)); return; fi
    echo $((at - $3)) >>"$1"
}
stats() {
    sort -n "$1" | awk '{ a[NR] = $1; s += $1 } END {
        if (NR == 0) { print "n=0"; exit }
        i = int(NR * 0.95); if (i < NR * 0.95) i++
        printf "n=%d media=%d p50=%d p95=%d max=%d\n", NR, s / NR, a[int((NR + 1) / 2)], a[i], a[NR] }'
}
p95() { stats "$1" | sed -n 's/.* p95=\([0-9]*\).*/\1/p'; }
p50() { stats "$1" | sed -n 's/.* p50=\([0-9]*\).*/\1/p'; }
gaps="0.083 0.131 0.197 0.059 0.163 0.109 0.227 0.071"
gap() { i=$(($1 % 8)); set -- $gaps; shift $i; sleep "$1"; }

echo "== up: zterm $S ($ZTERM), bridge $BR"
setsid "$ZTERM" --server --session "$S" --cwd "$tmp/w" >"$tmp/zterm.log" 2>&1 &
ZP=$!
n=0; until z ls >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt 60 ] && { echo "FAIL: zterm server did not start"; exit 1; }; sleep 0.1; done

# --- 1. pane -> delta ---------------------------------------------------
new_pane pane
u_prompt "escribí"; cmd STATE working "$J"; sleep 0.3
start_bridge; sleep 1
missing=0
body=""
cpu0=$(cpu_ms "$BP"); w0=$(now)
k=1
while [ $k -le "$N" ]; do
    m=$(printf 'LIVE-%03d:' $k)
    line="$m una línea más de la respuesta que se escribe"
    if [ $k = 1 ]; then body="● $line"; else body="$body
  $line"; fi
    # The pane shows the answer's last 12 rows (it scrolls like a real one).
    printf '%s\n' "$body" | tail -n 12 | screen $k
    gap $k
    k=$((k + 1))
done
sleep 0.6
cpu=$(( $(cpu_ms "$BP") - cpu0 )); wall=$(( $(now) - w0 ))
k=1
while [ $k -le "$N" ]; do
    m=$(printf 'LIVE-%03d:' $k)
    t=$(awk -v f="$D/scr/$k" '$3 == f { print $1; exit }' "$D/pane.log")
    sample "$tmp/1.ms" "$m" "$t"
    k=$((k + 1))
done
stop_bridge
echo "1. pane -> delta:   $(stats "$tmp/1.ms")"
echo "   bridge CPU while the pane works: $cpu ms in $wall ms ($((cpu * 100 / wall))%)"
[ $missing = 0 ] || fail "1: $missing screen lines never reached the desktop"
[ "$(p95 "$tmp/1.ms")" -le "$LIMIT_MS" ] 2>/dev/null || fail "1: pane -> delta p95 $(p95 "$tmp/1.ms") ms > $LIMIT_MS ms"

# --- 2. .jsonl -> event -------------------------------------------------
new_pane records
u_prompt "leé"; cmd STATE working "$J"; screen empty </dev/null; sleep 0.3
start_bridge; sleep 1
missing=0
: >"$D/times"
k=1
while [ $k -le "$N" ]; do
    m=$(printf 'R%03dZ' $k)
    t=$(now)
    case $((k % 4)) in
        1) a_text "m$k" "$m dicho en el texto" ;;
        2) a_tool "m$k" "t$k" "/w/$m.txt" ;;
        3) u_result "t$((k - 1))" "$m leído" ;;
        0) enqueue "$m en la cola" ;;
    esac
    echo "$m $t" >>"$D/times"
    gap $k
    k=$((k + 1))
done
sleep 0.6
while read -r m t; do sample "$tmp/2.ms" "$m" "$t"; done <"$D/times"
# #60: get_messages is the conversation as it grew, not the one at opening.
rpc '{"id":"g2","type":"get_messages"}'
wait_seen '"command":"get_messages"'
grep '"command":"get_messages"' "$D/out.ts" | grep -q 'R001Z' || fail "2: get_messages answered the conversation of when the tab opened"
# #61: the same file rewritten shorter is another conversation, not the old
# chat read again as new messages.
before=$(grep -c . "$D/out.ts")
keep=$J; J=$D/short.jsonl; : >"$J"; a_text m900 "SHRUNK-Z otra conversación"; mv "$J" "$keep"; J=$keep
wait_seen SHRUNK-Z
tail -n +$((before + 1)) "$D/out.ts" | grep -q '"session_replaced"' || fail "2: a transcript rewritten shorter was not taken as another conversation"
stop_bridge
echo "2. .jsonl -> event: $(stats "$tmp/2.ms")"
[ $missing = 0 ] || fail "2: $missing records never reached the desktop"
[ "$(p95 "$tmp/2.ms")" -le "$LIMIT_MS" ] 2>/dev/null || fail "2: .jsonl -> event p95 $(p95 "$tmp/2.ms") ms > $LIMIT_MS ms"

# --- 3. prompt -> event (informative) -----------------------------------
new_pane prompt
u_prompt "hola"; a_text m0 "hola"; turn_done; cmd STATE done "$J"; screen empty </dev/null; sleep 0.3
start_bridge; sleep 1
missing=0
for k in 1 2 3 4; do
    # Idle: the prompt is the user's message.
    echo idle >"$D/mode"
    t=$(now); rpc "{\"id\":\"i$k\",\"type\":\"prompt\",\"message\":\"IDLE-$k-Z\"}"
    wait_seen "IDLE-$k-Z"; sample "$tmp/3i.ms" "IDLE-$k-Z" "$t"
    cmd STATE working "$J"; sleep 0.2
    # Mid-turn: Claude Code queues it (the app's `N queued`).
    echo queue >"$D/mode"
    t=$(now); rpc "{\"id\":\"q$k\",\"type\":\"prompt\",\"message\":\"MID-$k-Z\"}"
    wait_seen "MID-$k-Z"; sample "$tmp/3q.ms" "MID-$k-Z" "$t"
    # Closing: the pane is done with its answer still live.
    printf '● ANSWER-%s la respuesta en pantalla\n' $k | screen "a$k"; sleep 0.4
    cmd STATE done "$J"; sleep 0.15
    echo idle >"$D/mode"
    t=$(now); rpc "{\"id\":\"c$k\",\"type\":\"prompt\",\"message\":\"CLOSE-$k-Z\"}"
    wait_seen "CLOSE-$k-Z"; sample "$tmp/3c.ms" "CLOSE-$k-Z" "$t"
    a_text "c$k" "ANSWER-$k la respuesta en pantalla"; turn_done
    screen empty </dev/null; cmd STATE done "$J"; sleep 0.4
done
stop_bridge
echo "3. prompt -> event (informative; no Claude Code delay, no app bubble):"
echo "   idle:     $(stats "$tmp/3i.ms")"
echo "   mid-turn: $(stats "$tmp/3q.ms")"
echo "   closing:  $(stats "$tmp/3c.ms")"
[ $missing = 0 ] || fail "3: $missing prompts never reached the desktop"

# --- 4. open a transcript of OPEN_RECORDS records -------------------------
new_pane open
# Records shaped like a real session's (prompt, text, tool call, result).
awk -v n="$OPEN_RECORDS" 'BEGIN {
    pad = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod "
    txt = pad pad pad pad pad pad pad pad; res = txt txt txt
    for (i = 1; i <= n; i++) {
        h = "\"uuid\":\"o" i "\",\"isSidechain\":false,\"sessionId\":\"fake\",\"timestamp\":\"2026-01-01T00:00:00.000Z\""
        k = i % 4
        if (k == 1) printf "{%s,\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"pregunta %d %s\"}}\n", h, i, pad
        else if (k == 2) printf "{%s,\"type\":\"assistant\",\"message\":{\"id\":\"m%d\",\"role\":\"assistant\",\"model\":\"claude-haiku-5-5\",\"content\":[{\"type\":\"text\",\"text\":\"respuesta %d %s\"}],\"usage\":{\"input_tokens\":10,\"output_tokens\":50}}}\n", h, i, i, txt
        else if (k == 3) printf "{%s,\"type\":\"assistant\",\"message\":{\"id\":\"m%d\",\"role\":\"assistant\",\"model\":\"claude-haiku-5-5\",\"content\":[{\"type\":\"tool_use\",\"id\":\"t%d\",\"name\":\"Read\",\"input\":{\"file_path\":\"/w/f%d.txt\"}}],\"usage\":{\"input_tokens\":10,\"output_tokens\":50}}}\n", h, i - 1, i, i
        else printf "{%s,\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t%d\",\"content\":\"%s\"}]}}\n", h, i - 1, res
    }
    print "{\"type\":\"system\",\"subtype\":\"turn_duration\",\"durationMs\":1000}"
}' >"$J"
cmd STATE done "$J"; sleep 0.5
for r in 1 2 3 4 5; do
    rm -f "$D/in" "$D/out"
    t=$(now)
    start_bridge
    rpc '{"id":"g1","type":"get_messages"}'
    n=0; until grep -q '"command":"get_messages"' "$D/out.ts" 2>/dev/null; do n=$((n + 1)); [ $n -gt 500 ] && break; sleep 0.01; done
    sample "$tmp/4.ms" '"command":"get_messages"' "$t"
    exec 3>&-; kill "$BP" 2>/dev/null; wait "$BP" 2>/dev/null
done
z close "$P" >/dev/null 2>&1
big=$J
echo "4. open $OPEN_RECORDS records ($(($(wc -c <"$J") / 1024)) KB) -> get_messages: $(stats "$tmp/4.ms")"
[ "$(p50 "$tmp/4.ms")" -le "$OPEN_LIMIT_MS" ] 2>/dev/null || fail "4: opening $OPEN_RECORDS records took $(p50 "$tmp/4.ms") ms (median) > $OPEN_LIMIT_MS ms"

# --- 5. Esc -> turn end (informative) ------------------------------------
new_pane esc raw
screen idle </dev/null
echo "$D/scr/idle" >"$D/onesc"
u_prompt "hola"; cmd STATE working "$J"; sleep 0.3
start_bridge; sleep 1
missing=0
for k in 1 2 3 4; do
    cmd STATE working "$J"
    printf '● ESC-%s la respuesta a medias\n' $k | RULE=" esc to interrupt ─" screen "w$k"
    sleep 0.5
    t=$(now); rpc "{\"id\":\"a$k\",\"type\":\"abort\"}"
    n=0; until awk -v t="$t" '$1 >= t && index($0, "\"agent_end\"") { f = 1 } END { exit !f }' "$D/out.ts"; do
        n=$((n + 1)); [ $n -gt 120 ] && break; sleep 0.05
    done
    at=$(awk -v t="$t" '$1 >= t && index($0, "\"agent_end\"") { print $1; exit }' "$D/out.ts")
    if [ -n "$at" ]; then echo $((at - t)) >>"$tmp/5.ms"; else echo "  no agent_end after Esc $k"; missing=$((missing + 1)); fi
    cmd STATE idle "$J"; sleep 0.3
done
stop_bridge
echo "5. Esc -> turn end (informative): $(stats "$tmp/5.ms")"
[ $missing = 0 ] || fail "5: $missing Esc never ended the turn"

# --- 6. open in the app ----------------------------------------------------
GS=${GS_BIN:-$dist/gentle-shell-gpui}
if [ ! -x "$GS" ] || ! command -v sway >/dev/null; then
    echo "6. open in the app: skipped (no $GS or no sway)"
else
    # The desktop of e2e-sync.sh: its own config and data, profile zanagsu on
    # this zterm session, the bridge beside it (PATH first), no hot base.
    mkdir -p "$tmp/config/gentle-shell-gpui" "$tmp/data"
    echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
    printf '{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "%s" } } } }\n' "$S" \
        >"$tmp/config/gentle-shell-gpui/app-profiles.json"
    printf 'output HEADLESS-1 resolution 1400x900\ndefault_border none\n' >"$tmp/sway.conf"
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
    pids="$pids $!"
    n=0; until ls "$XDG_RUNTIME_DIR"/wayland-* >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt 50 ] && break; sleep 0.1; done
    wl=$(ls "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null | grep -v lock | head -n1)
    if [ -z "$wl" ]; then
        fail "6: headless sway did not start"
    else
        (cd "$tmp/w" && WAYLAND_DISPLAY=$(basename "$wl") XDG_CONFIG_HOME="$tmp/config" \
            GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" GSG_HOT=0 GSG_PAINT_TRACE="$tmp/paint" GSG_FOLLOW_TRACE="$tmp/app-bridge.log" \
            PATH="$(dirname "$BR"):$PATH" exec "$GS") >"$tmp/gs.log" 2>&1 &
        pids="$pids $!"
        sleep 5
        new_pane app
        cp "$big" "$J"
        t=$(now); cmd STATE done "$J"
        n=0; until [ -s "$tmp/paint" ]; do n=$((n + 1)); [ $n -gt 300 ] && break; sleep 0.02; done
        if [ -s "$tmp/paint" ]; then
            read -r at items <"$tmp/paint"
            ms=$((at - t))
            # The bridge's first event comes once it read the transcript
            # (phase 4's time after its start): what is before it is the
            # desktop noticing the pane and starting the tab's bridge.
            first=$(awk '{ print $1; exit }' "$tmp/app-bridge.log" 2>/dev/null)
            first=${first:-$t}
            app=$((at - first + $(p50 "$tmp/4.ms")))
            echo "6. open in the app ($items): first frame drawing it $ms ms after the pane's state:"
            echo "   $((first - t - $(p50 "$tmp/4.ms"))) ms the desktop noticing the pane and starting its bridge (zterm link),"
            echo "   $app ms the tab opening: bridge open (phase 4 p50) + its answer read, loaded and drawn"
            [ "$app" -le "$APP_LIMIT_MS" ] || fail "6: the app drew the opened session $app ms after its bridge started (> $APP_LIMIT_MS ms)"
        else
            fail "6: the app never drew the pane's conversation (6 s)"
        fi
    fi
fi

[ -z "$red" ] || { KEEP=1; exit 1; }
echo "ok: latency"
