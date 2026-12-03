#!/bin/sh
# zanagsu e2e-chat: a stand-in Claude Code for a zterm pane. It draws the
# screens and sets the agent state the driver asks for through the fifo $1
# (lines "SCREEN <file>" / "STATE <state> <transcript>"), as the hooks would.
fifo=$1
state_bin=${ZTERM_AGENT_STATE:-$HOME/.local/bin/zterm-agent-state}
mkfifo "$fifo" 2>/dev/null
exec 3<>"$fifo"
while read -r cmd a b <&3; do
    case $cmd in
    SCREEN) printf '\033[H\033[2J'; cat "$a" ;;
    STATE) printf '{"session_id":"fake-%s","transcript_path":"%s","hook_event_name":"X"}' "$(basename "$b" .jsonl)" "$b" |
        ZTERM_AGENT_PID=$$ "$state_bin" claude "$a" ;;
    esac
done
