#!/bin/sh
# zanagsu: zterm's Alt keys in the desktop with the sidebar mirroring zterm,
# tested for real: a headless sway (its own XDG_RUNTIME_DIR, Hyprland never
# sees it), a zterm session `e2e` of its own and the desktop pointed at it.
# Keys go in with wtype; zterm's own CLI (`ls`, `read`) says what closed and
# where the typing landed (focus on a zterm pane, not on a stray desktop tab).
#
#   zanagsu/e2e-zterm-keys.sh                 (target/debug/gentle-shell-gpui)
#   zanagsu/e2e-zterm-keys.sh a|b             one half (a: 1 1b 2 3 4; b: 5 6 7 8, gate steps
#                                             zterm-keys:a and zterm-keys:b)
#   GS_BIN=target/dist/gentle-shell-gpui zanagsu/e2e-zterm-keys.sh
#   ZTERM_BIN=/path/zterm  KEEP=1 (keeps the tmp dir with the shots)
#
# Run outside Claude Code's sandbox (sway wants /dev/dri). Exits 0 when it passes.
set -eu
G=${1:-all}
case $G in all|a|b) ;; *) echo "usage: $0 [a|b]"; exit 2 ;; esac
run() { [ "$G" = all ] || [ "$G" = "$1" ]; }

here=$(cd "$(dirname "$0")/.." && pwd)
GS=$(realpath "${GS_BIN:-$here/target/debug/gentle-shell-gpui}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gs-e2e.XXXXXX")
# Its own session name per run: pgrep below matches by pane number, and
# another worktree may be running this same e2e at once.
S=e2e-$$

# Nothing may point at the live session: Hyprland, zterm, the user's config.
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/config/zterm/config.toml" ZTERM_BIN="$ZTERM" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" SHELL=/bin/sh
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$tmp/config/zterm" \
    "$tmp/config/gentle-shell-gpui" "$tmp/data" "$tmp/shots" "$tmp/w1" "$tmp/w2" "$tmp/w3"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"
# Alt+A runs `claude` in zterm: a stand-in that prints its arguments and waits.
mkdir -p "$tmp/bin"
# With $tmp/state-on it also says "claude idle" like the SessionStart hook (step 7).
cat >"$tmp/bin/claude" <<EOF
#!/bin/sh
# Its pid, for cleanup: the session going away does not take this along.
echo \$\$ >>"$tmp/fake.pids"
echo "FAKE-CLAUDE \$*"
[ -e "$tmp/state-on" ] && ZTERM_AGENT_PID=\$\$ "$HOME/.local/bin/zterm-agent-state" claude idle </dev/null
sleep 600 &
echo \$! >>"$tmp/fake.pids"
wait
EOF
chmod +x "$tmp/bin/claude"
export PATH="$tmp/bin:$PATH"
# Past the welcome screen, straight to the workspace.
echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
cat >"$tmp/config/gentle-shell-gpui/app-profiles.json" <<EOF
{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "$S" } } } }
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
    tail -n 30 "$tmp/gs.log" 2>/dev/null | sed 's/^/gs| /'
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
shot() { grim "$tmp/shots/$1.png" 2>/dev/null && echo "shot: $tmp/shots/$1.png" || true; }
# Each wtype call is a new virtual keyboard with its own keymap and the
# app drops the first event that comes with it: a pause before the keys.
key() { wtype -s 100 "$@"; sleep 0.1; } # the pause lets the new virtual keyboard settle; checks wait with until_is
# Type a marker in whatever has focus and say which zterm pane got it.
typed_in() {
    # A lost wtype under load (each call is a new virtual keyboard and the app
    # drops its first event) is what makes this say "none": type the marker
    # again, up to three tries, before calling it lost.
    t=0
    while [ $t -lt 3 ]; do
        t=$((t + 1))
        [ $t -gt 1 ] && echo "note typed_in $1: try $t" >&2
        wtype -s 300 "echo $1" -k Return; sleep 0.8
        for p in $(z ls | jq -r .pane); do
            z read "$p" 2>/dev/null | grep -q "^$1\$" && { echo "$p"; return; }
        done
    done
    echo none
}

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
(cd "$tmp/w1" && exec "$GS") >"$tmp/gs.log" 2>&1 &
pids="$pids $!"
n=0
while [ "$(windows)" = 0 ]; do
    n=$((n + 1)); [ $n -gt 300 ] && fail "the desktop opened no window in 30 s"
    sleep 0.1
done
# A first launch opens the folder picker: the keys pressed behind it are lost,
# so Escape goes first. The rail attaches its first pane only once a pane is
# shown (its first Alt+U, further down), so waiting for a pane-attach here can
# never be faster than the fixed wait it replaced: the wait is kept as the
# cheap way out, bounded at the 3 s the old sleep cost (30 polls), with Escape
# repeated every second because the app drops the first event of each new
# virtual keyboard.
n=0
until pgrep -f "pane-attach [0-9]+ --session $S( |\$)" >/dev/null; do
    key -k Escape
    n=$((n + 1)); [ $n -gt 30 ] && break
    sleep 0.1
done
echo "note pane-attach after $n polls"
# HOLD=N: keep it all up N seconds to drive by hand (source $tmp/env).
if [ "${HOLD:-}" ]; then
    env | grep -E "^(XDG_|WAYLAND_|SWAYSOCK|ZTERM_|GENTLE_)" | sed "s/^/export /" >"$tmp/env"
    echo "holding ${HOLD}s: . $tmp/env"; sleep "$HOLD"
fi
shot 0-up

# zterm numbers spaces by position (closing one renumbers the rest): checks
# go by pane, the space of a pane is asked each time.
alive() { z ls | jq -e --argjson p "$1" 'select(.pane == $p)' >/dev/null; }
space_of() { z ls | jq -r --argjson p "$1" 'select(.pane == $p) | .space'; }
first_pane_of() { z ls | jq -s -r --arg n "$1" '[.[] | select(.space_name == $n)][0].pane'; }
p1=$(first_pane_of w1); p2=$(first_pane_of dos); p3=$(first_pane_of tres)

if run a; then
echo "== 1. Alt+U shows space 1, typing lands in its pane ($p1)"
key -M alt u -m alt
got=$(typed_in E2E-UNO)
[ "$got" = "$p1" ] || fail "typed in pane $got, wanted space 1's pane $p1"
shot 1-space1

echo "== 1b. in a shell, Alt+D/W/V/F/S are readline's: they reach the shell, the layout stays"
panes() { z ls | jq -s length; }
before=$(panes)
# Up to 3 tries: under the gate's parallel lanes a new virtual keyboard can
# lose its first keys (the shell's read then gets an empty line). A swallowed
# Alt+W/V would still show in the space and pane counts checked below.
try=0
until z read "$p1" 2>/dev/null | grep -qF '^[d^[w^[v^[f^[s'; do
    try=$((try + 1)); [ $try -gt 3 ] && fail "Alt+D/W/V/F/S did not reach pane $p1's shell as ESC d/w/v/f/s (3 tries)"
    wtype -s 300 'read -r x; printf "%s\n" "$x" | cat -v' -k Return; sleep 0.8
    key -M alt dwvfs -m alt
    key -k Return
    n=0
    until z read "$p1" 2>/dev/null | grep -qF '^[d^[w^[v^[f^[s'; do
        n=$((n + 1)); [ $n -gt 30 ] && break
        sleep 0.1
    done
done
[ "$(spaces)" = 3 ] || fail "Alt+W in a shell closed a space ($(spaces) left)"
[ "$(panes)" = "$before" ] || fail "Alt+V/W in a shell changed the panes ($before -> $(panes))"
got=$(typed_in E2E-READLINE)
[ "$got" = "$p1" ] || fail "after Alt+D/W/V/F/S typed in pane $got, wanted $p1 (Alt+F/S moved the tab?)"
shot 1b-readline

echo "== 2. Alt+Shift+X closes zterm's space 1, space 2 ($p2) shows and has focus"
key -M alt -M shift x -m shift -m alt
# A key that can be lost is pressed once more when zterm did nothing: that
# is what tells a dropped key from a bug.
until_is 2 spaces || { key -M alt -M shift x -m shift -m alt; until_is 2 spaces || fail "Alt+Shift+X: zterm still has $(spaces) spaces (key pressed twice)"; }
alive "$p1" && fail "Alt+Shift+X left pane $p1 open"
alive "$p2" && alive "$p3" || fail "Alt+Shift+X closed another space"
got=$(typed_in E2E-DOS)
[ "$got" = "$p2" ] || fail "after Alt+Shift+X typed in pane $got, wanted space 2's pane $p2"
sleep 1.5 # the desktop reads the renumbered spaces
shot 2-alt-shift-x

echo "== 3. Alt+2 goes to zterm's tab 2 of the shown space, Alt+Shift+W closes it"
s2=$(space_of "$p2")
z tab new --space "$s2" --cwd "$tmp/w2" >/dev/null
until_is 2 tabs_of "$s2" || fail "zterm did not add a tab"
p2b=$(z ls | jq -r --argjson s "$s2" --argjson p "$p2" 'select(.space == $s and .pane != $p) | .pane' | head -n1)
sleep 1
key -M alt 2 -m alt
got=$(typed_in E2E-TAB)
if [ "$got" != "$p2b" ]; then # the Alt+2 itself may have been dropped
    key -M alt 2 -m alt
    got=$(typed_in E2E-TAB2)
fi
[ "$got" = "$p2b" ] || fail "Alt+2 typed in pane $got, wanted tab 2's pane $p2b (shown space drifted?)"
key -M alt -M shift w -m shift -m alt
until_is 1 tabs_of "$s2" || { key -M alt -M shift w -m shift -m alt; until_is 1 tabs_of "$s2" || fail "Alt+Shift+W: space 2 still has $(tabs_of "$s2") tabs (key pressed twice)"; }
alive "$p2b" && fail "Alt+Shift+W left pane $p2b open"
[ "$(spaces)" = 2 ] || fail "Alt+Shift+W closed a space"
got=$(typed_in E2E-TRAS)
[ "$got" = "$p2" ] || fail "after Alt+Shift+W typed in pane $got, wanted $p2"
shot 3-alt-shift-w

echo "== 4. Alt+Q closes space 2 too, space 3 ($p3) shows and has focus"
key -M alt q -m alt
until_is 1 spaces || { key -M alt q -m alt; until_is 1 spaces || fail "Alt+Q: zterm still has $(spaces) spaces (key pressed twice)"; }
alive "$p2" && fail "Alt+Q left pane $p2 open"
got=$(typed_in E2E-TRES)
[ "$got" = "$p3" ] || fail "after Alt+Q typed in pane $got, wanted space 3's pane $p3"
shot 4-alt-q

fi
# Group b alone: 5-8 count spaces from case 4's end (only space 3, shown and
# focused). zterm closes spaces 1 and 2 itself (no keys), then Alt+U shows it.
if [ "$G" = b ]; then
    z close "$p1" >/dev/null; z close "$p2" >/dev/null
    until_is 1 spaces || fail "setup: zterm still has $(spaces) spaces after closing panes $p1 and $p2"
    sleep 1 # the desktop reads the renumbered spaces
    key -M alt u -m alt
    got=$(typed_in E2E-TRES)
    if [ "$got" != "$p3" ]; then # the Alt+U itself may have been dropped
        key -M alt u -m alt
        got=$(typed_in E2E-TRES2)
    fi
    [ "$got" = "$p3" ] || fail "setup: after Alt+U typed in pane $got, wanted space 3's pane $p3"
fi
if run b; then

echo "== 5. Alt+A from space 3's shell opens the agent in zterm, in that space and folder"
s3=$(space_of "$p3")
key -M alt a -m alt
until_is 2 tabs_of "$s3" || { key -M alt a -m alt; until_is 2 tabs_of "$s3" || fail "Alt+A: zterm space $s3 still has $(tabs_of "$s3") tab(s), no agent pane (key pressed twice)"; }
pa=$(z ls | jq -r --argjson s "$s3" --argjson p "$p3" 'select(.space == $s and .pane != $p) | .pane' | head -n1)
n=0
until z read "$pa" 2>/dev/null | grep -q "FAKE-CLAUDE --model claude-opus-5-5 --effort medium"; do
    n=$((n + 1)); [ $n -gt 60 ] && fail "pane $pa does not run claude --model claude-opus-5-5 --effort medium"
    sleep 0.1
done
[ "$(z ls | jq -r --argjson p "$pa" 'select(.pane == $p) | .cwd')" = "$tmp/w3" ] || fail "agent pane $pa not in $tmp/w3"
sleep 1.5
shot 5-alt-a

echo "== 6. Alt+C makes a new space in the same folder; Alt+A there opens its own agent, not space 3's"
key -M alt c -m alt
until_is 2 spaces || { key -M alt c -m alt; until_is 2 spaces || fail "Alt+C: zterm has $(spaces) spaces, wanted 2 (key pressed twice)"; }
pn=$(z ls | jq -r --argjson p "$p3" --argjson a "$pa" 'select(.pane != $p and .pane != $a) | .pane' | head -n1)
sn=$(space_of "$pn")
sleep 1.5 # the desktop reads the new space and opens its shell
key -M alt a -m alt
until_is 2 tabs_of "$sn" || { key -M alt a -m alt; until_is 2 tabs_of "$sn" || fail "Alt+A in the new space $sn: $(tabs_of "$sn") tab(s), no agent of its own (key pressed twice)"; }
[ "$(tabs_of "$(space_of "$p3")")" = 2 ] || fail "Alt+A in the new space changed space 3's tabs"
sleep 1.5
shot 6-alt-a-new-space

echo "== 7. claude typed in a shell tab: the tab turns into its chat before any prompt"
known=$(z ls | jq -r .pane)
key -M alt c -m alt
until_is 3 spaces || { key -M alt c -m alt; until_is 3 spaces || fail "Alt+C: zterm has $(spaces) spaces, wanted 3 (key pressed twice)"; }
pc=$(z ls | jq -r .pane | grep -vxF "$known" | head -n1)
attached() { pgrep -f "pane-attach $1 --session $S( |\$)" >/dev/null && echo yes || echo no; }
agent_of() { z ls | jq -r --argjson p "$1" 'select(.pane == $p) | .agent // "none"'; }
until_is yes attached "$pc" || fail "the new space's shell (pane $pc) is not shown as a terminal"
sleep 1.5
: >"$tmp/state-on"
wtype -s 300 "claude" -k Return
until_is claude agent_of "$pc" || fail "zterm does not list pane $pc as claude (agent $(agent_of "$pc"))"
until_is no attached "$pc" || fail "pane $pc runs claude (idle, no prompt yet) and the desktop still shows its terminal, not the chat"
sleep 1
shot 7-claude-in-shell

echo "== 8. the same before Claude Code's hook has said anything: its process is enough"
known=$(z ls | jq -r .pane)
key -M alt c -m alt
until_is 4 spaces || { key -M alt c -m alt; until_is 4 spaces || fail "Alt+C: zterm has $(spaces) spaces, wanted 4 (key pressed twice)"; }
pq=$(z ls | jq -r .pane | grep -vxF "$known" | head -n1)
until_is yes attached "$pq" || fail "the new space's shell (pane $pq) is not shown as a terminal"
sleep 1.5
rm -f "$tmp/state-on"
wtype -s 300 "claude" -k Return
t0=$(date +%s%N)
until_is no attached "$pq" || fail "pane $pq runs claude (no hook yet) and the desktop still shows its terminal, not the chat"
echo "   chat $(( ($(date +%s%N) - t0) / 1000000 )) ms after Enter"
[ "$(agent_of "$pq")" = none ] || fail "step 8 is not testing the no-hook path: zterm lists pane $pq as $(agent_of "$pq")"
sleep 1
shot 8-claude-no-hook
fi

[ "$G" = all ] && echo "OK: Alt+U, Alt+D/W/V/F/S to the shell, Alt+Shift+X, Alt+2, Alt+Shift+W, Alt+Q, Alt+A, Alt+A in a new space and claude typed in a shell (with and without its hook) act on zterm and keep focus on its pane"
[ "$G" = all ] || echo "OK: group $G"
