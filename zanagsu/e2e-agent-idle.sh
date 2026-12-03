#!/bin/sh
# zanagsu: zterm #86 — an agent left `working` whose pane gives no output and
# takes no input for 120 s is reported as `idle` by `ls` and `events` (an Esc
# does not run Stop, a hook that broke), and one that keeps printing stays
# `working`. Server only: no window, no desktop app.
#
# Its own short XDG_RUNTIME_DIR under /tmp, its own ZTERM_STATE_DIR and its own
# session `e2e-idle-$$`: the live zterm session and Hyprland are never touched.
#
#   zanagsu/e2e-agent-idle.sh
#   ZTERM_BIN=~/Dev/zterm-chat-4/target/release/zterm zanagsu/e2e-agent-idle.sh
#   KEEP=1 keeps the tmp dir; WAIT / EV_WAIT (seconds) move the two deadlines.
#
# What it proves: two panes say `working` from a stand-in agent's hook; the
# quiet one must come back `idle` (a real change with `zterm events` saying it)
# while the one printing a line per second is still `working`. Takes about
# 3 minutes — the 120 s threshold plus zterm's 60 s sweep tick — so it is not
# part of gate.sh. Exits 0 when it passes.
set -eu

ZTERM=$(realpath "${ZTERM_BIN:-$HOME/.local/bin/zterm}")
# The hook script of that zterm's checkout (target/release/zterm -> scripts/),
# else the installed one.
AGENT_STATE=$(dirname "$ZTERM")/../../scripts/zterm-agent-state
[ -x "$AGENT_STATE" ] || AGENT_STATE=$HOME/.local/bin/zterm-agent-state
AGENT_STATE=${ZTERM_AGENT_STATE:-$AGENT_STATE}
[ -x "$AGENT_STATE" ] || { echo "FAIL: no zterm-agent-state at $AGENT_STATE"; exit 1; }
# A short path: the session socket lives under $XDG_RUNTIME_DIR.
tmp=/tmp/g86r-$$
rm -rf "$tmp"
mkdir -p "$tmp/run/zterm" "$tmp/agents" "$tmp/bin" "$tmp/w1" "$tmp/wq" "$tmp/wt"
chmod 700 "$tmp/run" "$tmp/run/zterm"
: >"$tmp/zterm.toml"
# Its own session name per run, so another worktree running this at once is
# another session, and the cleanup kills only this one.
S=e2e-idle-$$
WAIT=${WAIT:-190}
EV_WAIT=${EV_WAIT:-200}

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/zterm.toml" SHELL=/bin/sh

# The stand-in agent: its hook says `working` for its own pid (what the pane's
# foreground process is), then it either stays quiet or prints a line a second.
cat >"$tmp/bin/claude" <<EOF
#!/bin/sh
ZTERM_AGENT_PID=\$\$ "$AGENT_STATE" claude working </dev/null
case "\${1:-}" in
quiet) exec sleep 600 ;;
chatty) while :; do echo tick; sleep 1; done ;;
esac
EOF
chmod +x "$tmp/bin/claude"
export PATH="$tmp/bin:$PATH"

pids=""
cleanup() {
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*"
    echo "--- zterm ls"; z ls 2>/dev/null || true
    echo "--- events (state)"; grep '"ev":"state"' "$tmp/events.jsonl" 2>/dev/null | tail -n 6 || true
    tail -n 20 "$tmp/zterm.log" 2>/dev/null | sed 's/^/zterm| /'
    KEEP=1
    exit 1
}
z() { "$ZTERM" "$@" --session "$S"; }
state_of() { z ls 2>/dev/null | jq -r --argjson p "$1" 'select(.pane == $p) | .state // "none"'; }
agent_of() { z ls 2>/dev/null | jq -r --argjson p "$1" 'select(.pane == $p) | .agent // "none"'; }
idle_event() { jq -c --argjson p "$1" 'select(.ev == "state" and .pane == $p and .state == "idle" and (.initial != true))' "$tmp/events.jsonl" 2>/dev/null | head -n 1; }

echo "== up: zterm $S ($ZTERM)"
"$ZTERM" --server --session "$S" --cwd "$tmp/w1" >"$tmp/zterm.log" 2>&1 &
pids="$pids $!"
n=0
until z ls >/dev/null 2>&1; do
    n=$((n + 1)); [ $n -gt 100 ] && fail "zterm server did not start"
    sleep 0.1
done
"$ZTERM" events --session "$S" >"$tmp/events.jsonl" 2>"$tmp/events.err" &
pids="$pids $!"

pq=$(z tab new --space 1 --cwd "$tmp/wq" --run 'claude quiet' | jq -r .pane)
pt=$(z tab new --space 1 --cwd "$tmp/wt" --run 'claude chatty' | jq -r .pane)
[ -n "$pq" ] && [ -n "$pt" ] || fail "the two tabs came back without a pane ($pq, $pt)"
echo "   quiet: $pq, printing: $pt"
t0=$(date +%s)
n=0
while [ "$(state_of "$pq")" != working ] || [ "$(state_of "$pt")" != working ]; do
    n=$((n + 1))
    [ $(( $(date +%s) - t0 )) -gt 20 ] && fail "setup: panes say $(state_of "$pq") / $(state_of "$pt"), wanted working (agent $(agent_of "$pq") / $(agent_of "$pt"))"
    sleep 0.5
done
echo "   both say working ($(( $(date +%s) - t0 )) s after the tabs opened)"

echo "== 1. the quiet working pane comes back idle once it has been silent for 120 s (limit ${WAIT} s)"
while :; do
    st=$(state_of "$pq")
    [ "$st" = idle ] && break
    el=$(( $(date +%s) - t0 ))
    [ "$el" -ge "$WAIT" ] && fail "pane $pq is still «$st» ${el} s after it opened, with no output and no input: this zterm has no #86 (120 s)"
    sleep 2
done
el=$(( $(date +%s) - t0 ))
[ "$(agent_of "$pq")" = claude ] || fail "the quiet pane $pq lost its agent ($(agent_of "$pq")) instead of going idle"
echo "   idle ${el} s after the tab opened, agent $(agent_of "$pq") still there"

echo "== 2. the pane that keeps printing a line per second is still working"
[ "$(state_of "$pt")" = working ] || fail "pane $pt prints every second and says «$(state_of "$pt")», wanted working"
echo "   $pt still working while $pq is idle"

echo "== 3. zterm events emitted the pass to idle (not the initial snapshot)"
while :; do
    ev=$(idle_event "$pq")
    [ -n "$ev" ] && break
    el=$(( $(date +%s) - t0 ))
    [ "$el" -ge "$EV_WAIT" ] && fail "zterm events never said pane $pq went idle (${el} s; limit ${EV_WAIT})"
    sleep 2
done
echo "   $ev"
[ -z "$(idle_event "$pt")" ] || fail "zterm events also said the printing pane $pt went idle: $(idle_event "$pt")"

echo "OK: a working agent silent for 120 s is idle (ls and events) and one that prints keeps working (zterm $ZTERM)"
