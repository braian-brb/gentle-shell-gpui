#!/bin/sh
# zanagsu: the desktop composer and the input box of the REAL Claude Code pane
# its tab follows, as one draft (draft.rs + pane-host draft_from_screen).
# Same isolated scaffold as e2e-live.sh (headless sway, zterm session of its
# own, never Hyprland nor the live zterm); keys go to the headless desktop.
#
#   0. the desktop closed and reopened while the pane shows Claude Code's
#      welcome (no transcript yet): case 1 runs on the reopened desktop
#      (bug 03/12 15:55: nothing typed reached the box)
#   1. typed in the composer -> the box holds it
#   2. Backspace in the composer -> the box loses those chars and they do not
#      come back (bug 02/12: "no me deja borrar")
#   3. a draft long enough to wrap in the box, then Backspace: the same
#   4. text written in zterm's box -> the composer takes it (checked by typing
#      one more char in the composer: the box must be that text + the char)
#   5. typed while the box is hidden (Ctrl+R) -> not overwritten
#   6. an [Image #1] chip pasted in zterm, then typed and erased from the
#      composer (the live case of the bug: Backspace never erased); the
#      composer shows it as its own image (chip + thumbnail, from the file
#      paste-thumbs saved), never as text with zterm's caps U+E0B6/U+E0B4
#   7. that image + text typed in the composer, sent from the desktop with a
#      fast Enter (before the push): the session's jsonl has the user message
#      with an image block, not the text `[Image #1]` alone
#   8. an image pasted in zterm + one pasted in the composer, sent: two image
#      blocks in one user message (numbers never collide, none is lost)
#   9. typed in the composer and in zterm within one push -> zterm's text stays
#      (the bug wiped it only while the composer had the keyboard in the
#      active window; a headless window never counts as active, so this case
#      guards the path where the box wins and the unit test
#      a_box_this_side_never_saw_is_somebody_elses the keyboard one)
#  10. typed here while a dialog hides the box (Ctrl+R), then text written in
#      zterm as it closes -> zterm's text stays (bug: pushed over)
#  11. /copy sent from the composer runs here and empties the box; the
#      composer mirrors again after it (bug: /copy stayed in the box for good)
#  12. !echo sent from the composer runs in the pane's own box (bash mode):
#      the transcript has it and the box is back to normal (bug: "bash is not
#      supported by a followed pane")
#  13. a tail typed fast that is `--release` reaches the box (bug #32: zterm took
#      it as its own option, the push failed for good; `--submit` sent a
#      half-typed box)
#  14. a draft of 4 lines (Shift+Enter) shows in the box as its 4 lines, and
#      typing on adds only the end (bug #40: `[Pasted text #1 +3 lines]`,
#      pasted again on every pause)
#  15. a long paste that starts with `!`, sent: a prompt to the model, not a
#      bash command (bug #34: the pane ran it in its shell)
#  16. a long paste in zterm's box, then typed on in the composer: the paste
#      stays (bug #31: the push typed over it with Ctrl+U)
#  17. a prompt stopped right after it was sent: what Claude Code gives back to
#      its box comes back to the composer (bug #65: the desktop kept hiding
#      it as "just sent" and the next send wiped it). Skipped when the
#      model answered before the stop.
#  18. a draft ending in a space, typed on and erased: one space between the
#      words, never two nor none (bug #74: zterm reads the box trimmed)
#
# Groups (each its own process, its own scaffold, starting on an empty box):
#   sh zanagsu/e2e-draft.sh a    cases 0-6 (no turns)
#   sh zanagsu/e2e-draft.sh b    cases 7-8 (pastes its own image chip first)
#   sh zanagsu/e2e-draft.sh c    cases 9-13
#   sh zanagsu/e2e-draft.sh d    cases 14-19 (each case leaves the box empty: c ran 70 s as one)
#   sh zanagsu/e2e-draft.sh      all of them, in series, in one scaffold
# USES THE REAL CLAUDE ACCOUNT (haiku): cases 7 and 8 send two short turns.
#   GS_BIN=… BRIDGE_BIN=… ZTERM_BIN=…  KEEP=1
# Run outside Claude Code's sandbox (sway wants /dev/dri). Exits 0 when it passes.
set -eu
G=${1:-all}
case $G in all|a|b|c|d) ;; *) echo "usage: $0 [a|b|c|d]"; exit 2 ;; esac
run() { [ "$G" = all ] || [ "$G" = "$1" ]; }

here=$(cd "$(dirname "$0")/.." && pwd)
GS=$(realpath "${GS_BIN:-$here/target/dist/gentle-shell-gpui}")
BRIDGE=$(realpath "${BRIDGE_BIN:-$(dirname "$GS")/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gs-draft.XXXXXX")
# Its own session name: another e2e-draft (another worktree) may run at the
# same time, and the bridge is told apart by it below.
S=e2e-draft-$$

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
for v in $(env | sed -n 's/^\(CLAUDE[A-Za-z_]*\)=.*/\1/p'); do unset "$v"; done
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/config/zterm/config.toml" ZTERM_BIN="$ZTERM" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" SHELL=/bin/sh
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
cleanup() {
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    rm -rf "$HOME/.claude/projects/$(echo "$w1" | tr '/.' '--')"
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
z() { "$ZTERM" "$@" --session "$S"; }
shot() { grim "$tmp/shots/$1.png" 2>/dev/null && echo "shot: $tmp/shots/$1.png" || true; }
fail() {
    z read "${pane:-}" --visible >"$tmp/screen.txt" 2>&1 || true
    # A mod that throws over the box (Claude Code prints "threw while drawn")
    # takes the whole AbovePrompt site down: no image badge, no band. That's a
    # mod or a stale binpatch of Claude Code, not the desktop; say so up front
    # (03/12: an old binpatch broke Image in 2.1.336 and #6 read as a desktop bug).
    threw=$(grep -a -m1 -oE '(hooks: )?[^ ]+( \([A-Za-z]+\))? threw while drawn[^;]*' "$tmp/screen.txt" || true)
    [ -n "$threw" ] && set -- "$* [Claude Code: $threw; check cc-binpatch status and the mod, not the desktop]"
    echo "FAIL: $*"; shot fail
    echo "--- screen"; z read "${pane:-}" --visible 2>&1 | tail -n 30 || true
    tail -n 15 "$tmp/gs.log" 2>/dev/null | sed 's/^/gs| /'
    KEEP=1; exit 1
}
wait_for() { n=0; lim=$(($1 * 10)); shift; until "$@" >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt $lim ] && return 1; sleep 0.1; done; }
# The box's draft as the screen shows it: the `›` row and the wrapped rows
# under it (two-space padded) up to the footer, joined, spaces squeezed.
# zterm draws an image chip between two round caps (U+E0B6, U+E0B4): dropped.
box() {
    z read "$pane" --visible 2>/dev/null | sed "s/\xc2\xa0/ /g; s/\xee\x82\xb6//g; s/\xee\x82\xb4//g" | awk '
        # Claude Code 2.1.336 draws its hints (ctrl+y after a Ctrl+U, ctrl+g under several lines) at the right end of a box row.
        /^›/ { on = 1; sub(/^› ?/, ""); sub(/   +ctrl\+[a-z] to (paste deleted text|edit in .+?) *$/, ""); t = $0; next }
        on && /^  [^ ]/ && !/Transcript|for shortcuts|paste deleted|⏵/ { sub(/^  /, ""); sub(/   +ctrl\+[a-z] to (paste deleted text|edit in .+?) *$/, ""); t = t " " $0; next }
        on { on = 0 }
        END { print t }' | tr -s ' ' | sed 's/^ *//; s/ *$//'
}
is_box() { [ "$(box)" = "$1" ]; }
box_has() { box | grep -qF -- "$1"; }
# The box must hold $1 within 4 s and still hold it $3 s later (default 1: the
# push cycle is 700 ms, draft.rs; 2 right after a message was sent).
box_settles() {
    wait_for 4 is_box "$1" || fail "$2: the box holds '$(box)', wanted '$1'"
    sleep "${3:-1}"
    is_box "$1" || fail "$2: the box went back to '$(box)' after holding '$1'"
}
bs() { i=0; set --; while [ $i -lt "$n_bs" ]; do set -- "$@" -k BackSpace; i=$((i + 1)); done; wtype -s 30 "$@"; }
# The box's backspaces are dropped under load (04/12: the box kept the draft's
# tail with no push after them: 'es', 'esc', 'alta', 'co'), so an erase sends
# the burst once and, if the box did not shrink, sends 8 more up to 4 times.
shorter() { [ "$(box | wc -c)" -lt "$1" ]; }
erase() {
    left=$1
    e=0
    while ! is_box "" && [ "$e" -lt 4 ]; do
        n=$(box | wc -c)
        n_bs=$left; bs
        left=8
        wait_for 2 shorter "$n"
        e=$((e + 1))
    done
    box_settles "" "$2"
}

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
(cd "$w1" && GSG_DRAFT_TRACE=1 exec "$GS") >"$tmp/gs.log" 2>&1 &
gs_pid=$!
pids="$pids $gs_pid"
wait_for 30 sh -c "[ \"\$(swaymsg -t get_tree | jq '[.. | objects | select(.pid? and .pid > 0)] | length')\" != 0 ]" || fail "no desktop window"
sleep 3
wtype -s 300 -k Escape; sleep 0.4

echo "== real claude (haiku) in pane $pane"
# E2E_PLUGIN_DIRS: Claude Code loads its mods from these dirs (a mod branch's
# worktree) instead of settings.json's CLAUDE_CODE_PLUGIN_DIRS.
cc_flags=
if [ -n "${E2E_PLUGIN_DIRS:-}" ]; then
    jq -n --arg d "$E2E_PLUGIN_DIRS" '{env: {CLAUDE_CODE_PLUGIN_DIRS: $d}}' >"$tmp/cc-settings.json"
    cc_flags="--settings $tmp/cc-settings.json"
fi
z send "$pane" "XDG_CONFIG_HOME=$HOME/.config XDG_STATE_HOME=$HOME/.local/state WAYLAND_DISPLAY=$WAYLAND_DISPLAY claude $cc_flags --model claude-haiku-5-5" >/dev/null
z keys "$pane" Enter >/dev/null
wait_for 40 sh -c "$ZTERM read $pane --visible --session $S | grep -q 'waiting for input'" || fail "claude did not reach its prompt"
wait_for 15 sh -c "pgrep -f 'gsg-claude-direct.*--host-session $S --follow-pane $pane( |\$)'" || fail "the desktop never followed pane $pane"
sleep 3
is_box "" || fail "the box is not empty at the start: '$(box)'"
shot 0-up
# A desktop that just came up (or was reopened) under load (the gate's lanes)
# dropped its first keys: no draft-trace at all, the box untouched (c: case 9
# 'desde zterm' never erased; a: case 1 typed into nothing). A probe char
# first, again every 4 s until the box shows it, so each group's first case
# starts on a composer that already pushes. Six misses (24 s) fail: the bug
# of case 0 (03/12 15:55) was keys that NEVER reached the box.
starts_x() { case "$(box)" in x*) return 0 ;; esac; return 1; }
warm_up() {
    i=0
    until wtype -s 300 x && wait_for 4 starts_x; do
        i=$((i + 1)); [ $i -ge 6 ] && fail "$1: 6 probe chars never reached the box"
    done
    [ $i = 0 ] || echo "note: $1: the box took the probe char at try $((i + 1))"
    # The erase too: under load its backspaces were dropped (the box kept 'x'
    # with no draft-trace push after them; draft:b/d red, 04/12), so up to
    # three tries, like e2e-hot-follow.sh. Its own counter: bs() uses i.
    e=0
    until n_bs=8 && bs && wait_for 4 is_box ""; do
        e=$((e + 1)); [ $e -ge 3 ] && break
    done
    box_settles "" "$1: probe erased"
}
case $G in b | c | d) warm_up "warm-up" ;; esac

# The most image blocks one user message of the pane's session carries.
proj="$HOME/.claude/projects/$(echo "$w1" | tr '/.' '--')"
images_sent() {
    cat "$proj"/*.jsonl 2>/dev/null | jq -s '[.[] | select(.type == "user") | .message.content
        | select(type == "array") | map(select(.type == "image")) | length] | max // 0'
}
turn_over() { z read "$pane" --visible | grep -q 'waiting for input' && is_box ""; }
has_chip() { box | grep -q "^\[Image #1\]"; }
# The composer took the box as the chip over the image file, with no caps.
has_image() { grep -a "draft-trace: composer" "$tmp/gs.log" | tail -n1 | grep -q '"\[Image #1\]" images 1$'; }
# The composer's newest draft, as the app traced it when it took the box's.
composer_has() { grep -a "draft-trace: composer" "$tmp/gs.log" | tail -n1 | grep -qF -- "$1"; }
# An image pasted in zterm's box (Claude Code reads the headless sway's
# clipboard), the composer taking it: case 6's start, group b's setup.
paste_chip() {
    swaymsg -q 'workspace 2'
    grim "$tmp/img.png"
    wl-copy --type image/png <"$tmp/img.png"
    z keys "$pane" ctrl+v >/dev/null
    wait_for 8 has_chip || fail "the image did not paste in the box: '$(box)'"
    chip=$(box)
    swaymsg -q 'workspace 1'
    wait_for 8 has_image || fail "the composer did not take the image: $(grep -a draft-trace "$tmp/gs.log" | tail -n3)"
}

if run a; then
echo "== 0. desktop reopened on the pane's welcome screen (no transcript yet)"
# Bug 03/12 15:55: the desktop reopened while its tab's pane showed a Claude
# Code just started (the welcome, «Waiting for the first message»); nothing
# typed in the composer ever reached the box. Case 1 runs on this desktop.
old_bridge=$(pgrep -f "gsg-claude-direct.*--host-session $S --follow-pane $pane( |\$)" | head -n1)
kill "$gs_pid"; wait "$gs_pid" 2>/dev/null || true
kill "$old_bridge" 2>/dev/null || true
(cd "$w1" && GSG_DRAFT_TRACE=1 exec "$GS") >>"$tmp/gs.log" 2>&1 &
gs_pid=$!
pids="$pids $gs_pid"
wait_for 30 sh -c "[ \"\$(swaymsg -t get_tree | jq '[.. | objects | select(.pid? and .pid > 0)] | length')\" != 0 ]" || fail "no desktop window after reopening"
wait_for 20 sh -c "pgrep -f 'gsg-claude-direct.*--host-session $S --follow-pane $pane( |\$)' | grep -vx '$old_bridge'" || fail "the reopened desktop never followed pane $pane"
sleep 3
is_box "" || fail "the box is not empty after reopening: '$(box)'"
z read "$pane" --visible | grep -q "Claude Code v" || fail "the pane is not on Claude Code's welcome screen"
warm_up "0. reopened desktop"

echo "== 1. typed in the composer -> the box"
wtype -s 300 "hola desde el desktop"
box_settles "hola desde el desktop" "typed"

echo "== 2. Backspace in the composer -> erased in the box, for good"
n_bs=8; bs
box_settles "hola desde el" "8 backspaces"
wtype -s 100 " x"
box_settles "hola desde el x" "typed after erasing"
n_bs=15; bs
box_settles "" "erased all"

echo "== 3. a draft that wraps in the box, then Backspace"
long="uno dos tres cuatro cinco seis siete ocho nueve diez once doce trece catorce quince dieciseis diecisiete dieciocho diecinueve veinte veintiuno veintidos veintitres veinticuatro veinticinco veintiseis veintisiete veintiocho veintinueve treinta treinta-y-uno treinta-y-dos treinta-y-tres"
wtype -s 300 "$long"
box_settles "$long" "long typed"
n_bs=12; bs
box_settles "$(printf %s "$long" | head -c $(( ${#long} - 12 )))" "long, 12 backspaces"
shot 3-long

echo "== 4. written in zterm -> the composer takes it"
n_bs=$(( ${#long} )); bs
box_settles "" "long erased"
# The person moves to zterm: the desktop window loses the keyboard.
swaymsg -q 'workspace 2'
z send "$pane" "desde zterm" >/dev/null
wait_for 8 box_has "desde zterm" || fail "4: zterm's text never reached the box: '$(box)'"
swaymsg -q 'workspace 1'
wait_for 8 composer_has "desde zterm" || fail "4: the composer never took zterm's text: $(grep -a draft-trace "$tmp/gs.log" | tail -n3)"
wtype -s 300 "!"
box_settles "desde zterm!" "composer after zterm wrote"

echo "== 5. typed in the composer while the box could not be read -> not overwritten"
# Ctrl+R (history search) hides the box: a push then finds no box and the
# desktop no longer knows what the box holds. The box coming back must not
# overwrite what the person typed meanwhile; their text goes to the pane.
z keys "$pane" ctrl+r >/dev/null
wait_for 3 sh -c "! $ZTERM read $pane --visible --session $S | grep -q '^›'" || fail "ctrl+r did not hide the box"
wtype -s 300 " abc"
sleep 1
z keys "$pane" Escape >/dev/null
wait_for 3 sh -c "$ZTERM read $pane --visible --session $S | grep -q '^›'" || fail "Escape did not bring the box back"
box_settles "desde zterm! abc" "composer typed while the box was hidden"

echo "== 6. an image pasted in zterm's box, then typed and erased from the composer"
# What the person has live: a [Image #1] chip in the box (pasted in zterm),
# then text typed and erased from the desktop. (Claude Code reads the headless
# sway's clipboard: it was started with its WAYLAND_DISPLAY.)
n_bs=20; bs
box_settles "" "case 5 erased"
paste_chip
caps=$(printf '\356\202\266\|\356\202\264')
! grep -a "draft-trace: composer" "$tmp/gs.log" | grep -q "$caps" || fail "the composer shows zterm's caps around the chip"
shot 6-image
wtype -s 300 " hola desde el desktop"
box_settles "$chip hola desde el desktop" "typed after the chip"
n_bs=8; bs
box_settles "$chip hola desde el" "8 backspaces after the chip"
shot 6-chip
fi

if run b; then
[ "$G" = b ] && paste_chip
echo "== 7. the box's image + composer text, sent from the desktop with a fast Enter"
wtype -s 20 " responde solo ok" -k Return
n=0; until [ "$(images_sent)" -ge 1 ]; do n=$((n + 1)); [ $n -gt 400 ] && break; sleep 0.1; done
[ "$(images_sent)" -ge 1 ] || fail "the sent message carries no image block: $(cat "$proj"/*.jsonl 2>/dev/null | jq -c 'select(.type == "user") | .message.content' | tail -n2)"
wait_for 60 turn_over || fail "the turn did not end"
shot 7-sent

echo "== 8. an image in zterm's box + one in the composer, sent: two images"
swaymsg -q 'workspace 2'
z keys "$pane" ctrl+v >/dev/null
has_any_chip() { box | grep -q '\[Image #'; }
wait_for 8 has_any_chip || fail "the second image did not paste in the box: '$(box)'"
sleep 2
swaymsg -q 'workspace 1'
sleep 1
grim "$tmp/img2.png"
wl-copy --type image/png <"$tmp/img2.png"; sleep 0.5
wtype -s 300 -M ctrl v -m ctrl; sleep 0.4
sleep 1.5
shot 8-two
wtype -s 20 " responde solo ok" -k Return
n=0; until [ "$(images_sent)" -ge 2 ]; do n=$((n + 1)); [ $n -gt 400 ] && break; sleep 0.1; done
[ "$(images_sent)" -ge 2 ] || fail "no message carries both images: $(cat "$proj"/*.jsonl 2>/dev/null | jq -c 'select(.type == "user") | .message.content | if type == "array" then map(.type) else . end' | tail -n3)"
wait_for 60 turn_over || fail "the second turn did not end"

fi

if run c; then
echo "== 9. typed in the composer and in zterm within one push"
# zterm writes first and the composer, which has the keyboard (so no read
# touches what this side knows), types right after: the push finds the box
# changed (BoxWins).
z send "$pane" "desde zterm" >/dev/null
sleep 0.3
wtype -s 1 "abc"
typed_both() { case "$(box)" in *"desde zterm"*abc*) return 0 ;; esac; return 1; }
wait_for 4 typed_both || true
case "$(box)" in *"desde zterm"*) ;; *) fail "9: zterm's text was wiped: '$(box)'" ;; esac
n_bs=30; bs
box_settles "" "9 erased from the composer"

echo "== 10. typed here behind a dialog, then zterm writes as it closes"
wtype -s 300 "previo"
box_settles "previo" "10 typed"
z keys "$pane" ctrl+r >/dev/null
wait_for 3 sh -c "! $ZTERM read $pane --visible --session $S | grep -q '^›'" || fail "10: ctrl+r did not hide the box"
wtype -s 300 " xyz"
sleep 1
z keys "$pane" Escape >/dev/null
z send "$pane" " zz" >/dev/null
wait_for 6 composer_has "previo zz" || fail "10: the composer never took zterm's text: $(grep -a draft-trace "$tmp/gs.log" | tail -n3)"
case "$(box)" in *zz*) ;; *) fail "10: zterm's text was replaced: '$(box)'" ;; esac
n_bs=20; bs
box_settles "" "10 erased from the composer"

echo "== 11. /copy runs here and empties the box"
wtype -s 300 "/copy"
box_settles "/copy" "11 typed"
wtype -s 300 -k Return
box_settles "" "11 /copy ran here" 2
wtype -s 300 "sigue"
box_settles "sigue" "11 mirrored after /copy"
n_bs=5; bs
box_settles "" "11 erased"

echo "== 12. !echo runs in the pane's box"
wtype -s 300 "!echo e2e-bang" -k Return
bang() { cat "$proj"/*.jsonl 2>/dev/null | grep -q 'bash-input>echo e2e-bang<'; }
wait_for 20 bang || fail "12: the pane never ran !echo: $(cat "$proj"/*.jsonl | jq -c 'select(.type == "user") | .message.content' | tail -n2)"
wait_for 10 sh -c "$ZTERM read $pane --visible --session $S | grep -q '^›'" || fail "12: the box stayed in bash mode"
grep -aq "not supported by a followed pane" "$tmp/gs.log" && fail "12: the bridge refused bash"
wtype -s 300 "otra"
box_settles "otra" "12 mirrored after !echo"

n_bs=4; bs
box_settles "" "12 erased"

echo "== 13. a tail that is --release reaches the box"
wtype -s 300 "cargo test "
box_settles "cargo test" "13 typed"
wtype -s 1 -k minus -k minus release
box_settles "cargo test --release" "13 --release typed fast"
n_bs=20; bs
box_settles "" "13 erased"

fi

if run d; then
echo "== 14. a draft of 4 lines shows as its lines"
# Pasted into the composer: wtype's Shift+Return reaches the headless window
# as a plain key (no newline in the composer), and what is under test is the
# push of a draft with line breaks, not the composer's key.
printf 'linea uno\nlinea dos\nlinea tres\nlinea cuatro' | wl-copy; sleep 0.5
wtype -s 300 -M ctrl v -m ctrl
box_settles "linea uno linea dos linea tres linea cuatro" "14 four lines"
z read "$pane" --visible | grep -q 'Pasted text' && fail "14: the box folded the draft into a paste token"
wtype -s 100 " y mas"
box_settles "linea uno linea dos linea tres linea cuatro y mas" "14 typed on"
erase 60 "14 erased"

echo "== 15. a long paste starting with ! goes as a prompt"
printf '!echo e2e-paste-bang\nlinea 2\nlinea 3\nlinea 4\nlinea 5\nlinea 6: respondé solo ok' | wl-copy
sleep 0.5
wtype -s 300 -M ctrl v -m ctrl; sleep 1
wtype -s 300 -k Return
sent_bang() { cat "$proj"/*.jsonl 2>/dev/null | grep -q 'e2e-paste-bang'; }
wait_for 20 sent_bang || fail "15: the paste never reached the pane's transcript"
cat "$proj"/*.jsonl | grep -q 'bash-input>echo e2e-paste-bang' && fail "15: the pane ran the paste as a bash command"
wait_for 60 turn_over || fail "15: the turn did not end"

echo "== 16. a long paste in zterm's box survives typing in the composer"
swaymsg -q 'workspace 2'
z send "$pane" "$(seq 1 10 | sed 's/^/fila /')" >/dev/null
has_token() { box | grep -q 'Pasted text'; }
wait_for 4 has_token || fail "16: the paste did not fold in the box: '$(box)'"
sleep 1
swaymsg -q 'workspace 1'
sleep 1
wtype -s 300 " fin"
token_fin() { case "$(box)" in *"Pasted text"*fin) return 0 ;; esac; return 1; }
wait_for 4 token_fin || true
case "$(box)" in *"Pasted text"*fin) ;; *) fail "16: the paste in the box was typed over: '$(box)'" ;; esac
z keys "$pane" ctrl+e ctrl+u ctrl+u ctrl+u ctrl+u >/dev/null
box_settles "" "16 box emptied in zterm"
sleep 1

echo "== 17. a prompt stopped right after sending comes back to the composer"
stopped="escribi un poema muy largo sobre el mar e2e-stop"
wtype -s 5 "$stopped" -k Return
sleep 0.3
wtype -s 50 -k Escape -k Escape
wait_for 4 box_has e2e-stop || true
if box | grep -q 'e2e-stop'; then
    back() { grep -a "draft-trace: composer" "$tmp/gs.log" | tail -n1 | grep -q 'e2e-stop'; }
    wait_for 5 back || fail "17: the box holds the stopped prompt but the composer never took it: $(grep -a draft-trace "$tmp/gs.log" | tail -n2)"
    erase ${#stopped} "17 erased"
else
    echo "17 skipped: Claude Code did not give the prompt back (it answered first)"
    wait_for 60 turn_over || true
fi

echo "== 18. a draft ending in a space, typed on: only the end is added"
# zterm reads the box's rows trimmed: the space the box holds is not on
# screen. One space between the words, never two, none lost (box() squeezes
# spaces: the row is read as is).
row() { z read "$pane" --visible 2>/dev/null | sed "s/\xc2\xa0/ /g" | grep '^›' | sed 's/ *$//'; }
wtype -s 100 "con espacio "
is_row_sp() { [ "$(row)" = "› con espacio" ]; }
wait_for 4 is_row_sp || fail "18: the box row is '$(row)', wanted '› con espacio'"
wtype -s 100 "fin"
is_row() { [ "$(row)" = "› con espacio fin" ]; }
wait_for 4 is_row || fail "18: the box row is '$(row)', wanted '› con espacio fin'"
sleep 2
is_row || fail "18: the box row went to '$(row)'"
n_bs=4; bs
box_settles "con espacio" "18 erased to the space"
wtype -s 100 "x"
is_row_x() { [ "$(row)" = "› con espaciox" ]; }
wait_for 4 is_row_x || fail "18: after erasing the space the box row is '$(row)', wanted '› con espaciox'"
erase 12 "18 erased"

echo "== 19. a word fixed mid-draft: no kill key reaches the box (no ctrl+y hint)"
# The push of a change that is not at the end emptied the box with ctrl+u
# and retyped it: Claude Code then drew 'ctrl+y to paste deleted text' over
# the end of a long draft's row, and the composer took the hint glued into
# the text (04/12: «anteriormctrl+y to paste deleted text ahora…»).
long="mira claramente se ve que hay mucho lag y se ve raro anteriormente funcionaba mas fluido ahora la gpu esta alta"
wtype -s 5 "$long"
box_settles "$long" "19 typed"
wtype -s 50 -k Left -k Left -k Left -k Left
wtype -s 100 "muy "
box_settles "${long% alta} muy alta" "19 fixed mid-draft"
z read "$pane" --visible | grep -q 'to paste deleted text' &&
    fail "19: the box was emptied with a kill key (Claude Code shows its ctrl+y hint)"
pre="${long% alta} muy "
# The cursor sits in the middle of the draft: Backspace goes back to the start
# of the line and Delete takes the tail ('alta'). Under load a burst may be
# dropped, so the same two steps repeat once.
ends_empty() {
    n_bs=${#pre}; bs
    wtype -s 30 -k Delete -k Delete -k Delete -k Delete
    wait_for 3 is_box ""
}
ends_empty || {
    n_bs=8; bs
    wtype -s 30 -k Delete -k Delete -k Delete -k Delete
}
box_settles "" "19 erased"

fi

echo "OK ($G): composer <-> box draft (typed, erased for good, wrapped, zterm's text taken, typed text kept while the box was unknown, erased after an image chip, the box's image sent as an image, the box's and the composer's images sent together, zterm's text kept when both sides type, and after a dialog, /copy emptied, !cmd run in the pane, --release typed, 4 lines as lines, a paste starting with ! sent as a prompt, a long paste in the box kept, a stopped prompt back in the composer, a draft ending in a space typed on, a word fixed mid-draft without a kill key)"
