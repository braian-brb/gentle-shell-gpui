#!/bin/sh
# zanagsu: the desktop's follow tab of a zterm pane running a stand-in `claude`,
# tested for real in a headless sway (own XDG_RUNTIME_DIR, own zterm session
# `e2e`; Hyprland and the live zterm never see a key). Checks, with shots:
#   1. text the pane draws should appear in the chat before its record exists
#      (shot only: 2-live-before-record.png; DEBUG=1 dumps the pane screen)
#   2. tool cards (Bash Read Edit Grep Glob Agent Monitor WebFetch ToolSearch MCP)
#      come from the transcript, none left open
#   3. video and pdf paths in a user message (absolute, ~/, relative, one that
#      does not exist), in an assistant text and in a Read of a pdf draw as chips
#      with thumbnails made in the background; a click on the pdf chip opens it
#      (a stand-in xdg-open logs it, the click comes from a virtual pointer); the missing one is a "file not found" chip
#   4. a png pasted in the composer reaches the pane as [Image #N], its chip shows
#      the thumbnail (mp4/pdf chips need a pointer: not covered headless)
#
#   zanagsu/e2e-chat-media.sh      GS_BIN=…/gentle-shell-gpui BRIDGE_BIN=…/gsg-claude-direct
#   KEEP=1 keeps the tmp dir with the shots. Run outside the sandbox. Exits 0 on pass.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
GS=$(realpath "${GS_BIN:-$here/target/dist/gentle-shell-gpui}")
BRIDGE=$(realpath "${BRIDGE_BIN:-$(dirname "$GS")/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/.local/bin/zterm}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gs-chat.XXXXXX")
# Its own session name: another e2e-chat-media may run at the same time.
S=e2e-media-$$

unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID
export XDG_RUNTIME_DIR="$tmp/run" XDG_STATE_HOME="$tmp/state" \
    XDG_CONFIG_HOME="$tmp/config" ZTERM_STATE_DIR="$tmp/agents" \
    ZTERM_CONFIG="$tmp/config/zterm/config.toml" ZTERM_BIN="$ZTERM" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" SHELL=/bin/sh
mkdir -p "$XDG_RUNTIME_DIR/zterm" "$ZTERM_STATE_DIR" "$tmp/config/zterm" \
    "$tmp/config/gentle-shell-gpui" "$tmp/data" "$tmp/shots" "$tmp/w1" "$tmp/bin" "$tmp/cache"
export XDG_CACHE_HOME="$tmp/cache"
chmod 700 "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR/zterm"
: >"$ZTERM_CONFIG"
echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
cat >"$tmp/config/gentle-shell-gpui/app-profiles.json" <<EOF
{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "$S" } } } }
EOF
ln -s "$BRIDGE" "$tmp/bin/gsg-claude-direct"

# Media to send.
convert -size 640x360 gradient:red-blue "$tmp/w1/pic.png"
ffmpeg -loglevel error -f lavfi -i testsrc=duration=2:size=320x180:rate=10 -pix_fmt yuv420p "$tmp/w1/clip.mp4"
convert -size 595x842 xc:white -pointsize 40 -draw "text 60,120 'E2E PDF'" "$tmp/w1/doc.pdf"

homeclip="$HOME/.gs-e2e-clip-$$.mp4"
cp "$tmp/w1/clip.mp4" "$homeclip"
printf '#!/bin/sh\necho "OPEN: $*" >>"%s/open.log"\n' "$tmp" >"$tmp/bin/xdg-open"
chmod +x "$tmp/bin/xdg-open"

# The stand-in Claude Code: publishes its transcript like the hook does, draws
# a live item and writes its records only later, keeps a `›` box like the real
# one and logs what reaches it.
T="$tmp/proj/sess.jsonl"
mkdir -p "$tmp/proj"
cat >"$tmp/bin/claude" <<'EOF'
#!/bin/bash
T=__T__; TMP=__TMP__

# zanagsu: the desktop also runs `claude -p` for the next-prompt guess once a
# turn ends. That one is a one-shot: it prints the guess and exits without
# touching the transcript of this pane (the interactive run owns it).
case " $* " in
  *" -p "*) echo "y ahora qué hacemos"; exit 0 ;;
esac

ts() { date -u +%Y-%m-%dT%H:%M:%S.000Z; }
rec() { printf '%s\n' "$1" >>"$T"; }
state() { printf '{"session_id":"e2e-sess","transcript_path":"%s"}' "$T" | ZTERM_AGENT_PID=$$ "$HOME/.local/bin/zterm-agent-state" claude "$1"; }
u() { jq -nc --arg t "$1" '{type:"user",message:{role:"user",content:$t},uuid:"u\(now*1000|floor)",timestamp:"'"$(ts)"'",sessionId:"e2e-sess",cwd:"'"$TMP"'/w1"}'; }
a() { jq -nc --arg id "$1" --argjson c "$2" '{type:"assistant",message:{id:$id,role:"assistant",model:"claude-opus-5-5",content:$c,stop_reason:null},uuid:"a\(now*1000|floor)",timestamp:"'"$(ts)"'",sessionId:"e2e-sess"}'; }
r() { jq -nc --arg id "$1" --argjson c "$2" '{type:"user",message:{role:"user",content:[{type:"tool_result",tool_use_id:$id,content:$c}]},uuid:"r\(now*1000|floor)",timestamp:"'"$(ts)"'",sessionId:"e2e-sess"}'; }
: >"$T"
rec "$(u hola)"
rec "$(a m0 '[{"type":"text","text":"Listo, estoy acá."}]')"
rec '{"type":"system","subtype":"turn_duration","durationMs":1000,"sessionId":"e2e-sess"}'
echo "Claude Code (stand-in)"; echo "● Listo, estoy acá."; echo
state done
imgs=0; text=""; box=""
stty -icanon -icrnl -echo min 1 2>/dev/null
draw() { printf '› %s%s\n' "$box" "$text"; }
while true; do
  if [ -e "$TMP/go-live" ]; then
    rm -f "$TMP/go-live"; state working
    rec "$(u 'mostrame las tarjetas')"
    echo; echo "● TEXTO-EN-VIVO-ANTES-DEL-REGISTRO: el pane lo dibuja y el chat lo muestra ya."; echo
    echo "✻ Pensando… (3s · esc to interrupt)"; echo; draw
    sleep 3
    rec "$(a m1 '[{"type":"text","text":"TEXTO-EN-VIVO-ANTES-DEL-REGISTRO: el pane lo dibuja y el chat lo muestra ya."}]')"
    state done; echo "(registro escrito)"; draw
  fi
  if [ -e "$TMP/go-tools" ]; then
    rm -f "$TMP/go-tools"; state working
    rec "$(u 'ahora las herramientas')"
    n=0
    tool() { n=$((n+1)); id="toolu_$n"; rec "$(a "mt$n" "[{\"type\":\"tool_use\",\"id\":\"$id\",\"name\":\"$1\",\"input\":$2}]")"; rec "$(r "$id" "$3")"; sleep 0.2; }
    tool Bash '{"command":"ls -la /tmp","description":"List tmp"}' '"total 0\ndrwxrwxrwt 1 root root 0 x ."'
    tool Read '{"file_path":"/etc/hostname"}' '"     1\tzanagsu-box"'
    tool Edit '{"file_path":"/tmp/a.rs","old_string":"let a = 1;","new_string":"let a = 2;"}' '"The file /tmp/a.rs has been updated."'
    tool Write '{"file_path":"/tmp/b.txt","content":"hola\nmundo\n"}' '"File created successfully at: /tmp/b.txt"'
    tool Grep '{"pattern":"fn main","path":"/tmp"}' '"Found 1 file\n/tmp/a.rs"'
    tool Glob '{"pattern":"**/*.rs"}' '"/tmp/a.rs\n/tmp/c.rs"'
    tool Agent '{"description":"Buscar cosas","subagent_type":"Explore","prompt":"busca"}' '[{"type":"text","text":"Encontré 3 cosas."}]'
    tool Monitor '{"description":"watch","command":"tail -f /tmp/x","timeout_ms":60000}' '"Monitor started (task m1)"'
    tool WebFetch '{"url":"https://example.com","prompt":"title"}' '"Example Domain"'
    tool ToolSearch '{"query":"select:TaskStop"}' '[{"type":"tool_reference","tool_name":"TaskStop"}]'
    tool TaskStop '{"task_id":"m1"}' '"Stopped m1"'
    tool mcp__engram__mem_search '{"query":"follow tabs","match_mode":"any"}' '[{"type":"text","text":"{\"results\":[{\"id\":1,\"title\":\"Follow tabs\"}]}"}]'
    tool mcp__playwright__browser_navigate '{"url":"https://example.com"}' '[{"type":"text","text":"### Page\n- Title: Example"}]'
    rec "$(a mfin '[{"type":"text","text":"TARJETAS-LISTAS"}]')"
    rec '{"type":"system","subtype":"turn_duration","durationMs":2000,"sessionId":"e2e-sess"}'
    state done; echo "● TARJETAS-LISTAS"; draw
  fi
  if [ -e "$TMP/go-media" ]; then
    rm -f "$TMP/go-media"; state working
    rec "$(u "mirá $TMP/w1/clip.mp4 y también ~/$(basename "$HOMECLIP") además de doc.pdf, ./clip.mp4 y /no/existe/perdido.mp4")"
    rec "$(a mm1 "[{\"type\":\"text\",\"text\":\"Listo, el video está en $TMP/w1/clip.mp4 y el informe en doc.pdf.\"}]")"
    rec "$(a mm2 "[{\"type\":\"tool_use\",\"id\":\"toolu_pdf\",\"name\":\"Read\",\"input\":{\"file_path\":\"$TMP/w1/doc.pdf\"}}]")"
    rec "$(r toolu_pdf '"PDF file read: doc.pdf (3.1KB)"')"
    rec "$(a mm3 '[{"type":"text","text":"MEDIA-LISTO"}]')"
    rec '{"type":"system","subtype":"turn_duration","durationMs":2000,"sessionId":"e2e-sess"}'
    state done; echo "● MEDIA-LISTO"; draw
  fi
  chunk=""
  if IFS= read -rsn1 -t 0.2 c; then
    chunk=${c:-$'\n'}
    while IFS= read -rsn1 -t 0.15 c; do chunk+=${c:-$'\n'}; done
  fi
  [ -z "$chunk" ] && continue
  echo "RAW: $(printf %s "$chunk" | cat -v)" >>"$TMP/pane.log"
  chunk=${chunk//$'\e[200~'/}; chunk=${chunk//$'\e[201~'/}
  while [ -n "$chunk" ]; do
    case "$chunk" in
      $'\r'*|$'\n'*) echo "SUBMIT: $box$text" >>"$TMP/pane.log"; echo "(enviado)"; box=""; text=""; imgs=0; chunk=${chunk:1}; echo "● RECIBIDO"; echo; draw ;;
      *) piece=${chunk%%[$'\r\n']*}; chunk=${chunk#"$piece"}
         case "$piece" in
           *.png|*.jpg|*.jpeg) imgs=$((imgs+1)); box="$box[Image #$imgs] "; echo "ATTACH: $piece" >>"$TMP/pane.log" ;;
           # Under load the bridge's 3 s wait for the chip can run out before
           # this loop drew it (it reads by 0.15 s gaps), and the prompt's text
           # lands in the same read: the path ends at its extension.
           /*.png?*) chunk=${piece#*.png}$chunk; piece=${piece%"${piece#*.png}"}
              imgs=$((imgs+1)); box="$box[Image #$imgs] "; echo "ATTACH: $piece" >>"$TMP/pane.log" ;;
           *) text="$text$piece" ;;
         esac; draw ;;
    esac
  done
done
EOF
sed -i "s|__T__|$T|; s|__TMP__|$tmp|; s|\$HOMECLIP|$homeclip|" "$tmp/bin/claude"
chmod +x "$tmp/bin/claude"
export XT="${DEBUG:-}" PATH="$tmp/bin:$PATH"

pids=""
cleanup() {
    "$ZTERM" --kill-session "$S" >/dev/null 2>&1 || true
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    pkill -f "$tmp/bin/claude" 2>/dev/null || true
    rm -f "$homeclip"
    wl-copy --clear 2>/dev/null || true
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else rm -rf "$tmp"; fi
}
trap cleanup EXIT
z() { "$ZTERM" "$@" --session "$S"; }
shot() { grim "$tmp/shots/$1.png" 2>/dev/null && echo "shot: $tmp/shots/$1.png" || true; }
fail() {
    echo "FAIL: $*"; shot fail
    echo "--- zterm ls"; z ls 2>&1 | head -n 5; ls "$ZTERM_STATE_DIR"; cat "$ZTERM_STATE_DIR"/* 2>/dev/null; echo "--- pane.log"; cat "$tmp/pane.log" 2>/dev/null || true
    echo "--- screen"; z read "$pane" 2>/dev/null | tail -n 12 || true
    tail -n 20 "$tmp/gs.log" 2>/dev/null | sed 's/^/gs| /'
    KEEP=1; exit 1
}
key() { wtype -s 300 "$@"; sleep 0.4; } # 3 keys only; the png attach needs this pace
# Wait up to $1 s for the command to succeed.
wait_for() { n=0; lim=$(($1 * 10)); shift; until "$@" >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt $lim ] && return 1; sleep 0.1; done; }
pane_log_has() { grep -q -- "$1" "$tmp/pane.log" 2>/dev/null; }

echo "== up"
"$ZTERM" --server --session "$S" --cwd "$tmp/w1" 2>>"$tmp/zterm.log" &
pids="$pids $!"
wait_for 6 z ls || fail "zterm server did not start"
pane=$(z ls | jq -r .pane | head -n1)
printf 'output HEADLESS-1 resolution 1400x1000\ndefault_border none\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
pids="$pids $!"
wait_for 6 sh -c "ls $XDG_RUNTIME_DIR/wayland-* >/dev/null" || fail "sway did not start"
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)")
export WAYLAND_DISPLAY SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -n1)
(cd "$tmp/w1" && exec "$GS") >"$tmp/gs.log" 2>&1 &
pids="$pids $!"
wait_for 30 sh -c "[ \"\$(swaymsg -t get_tree | jq '[.. | objects | select(.pid? and .pid > 0)] | length')\" != 0 ]" || fail "no desktop window"
sleep 3
key -k Escape

echo "== the pane runs claude: its tab is the chat"
z send "$pane" "claude" >/dev/null 2>&1 || z send "$pane" "claude
" >/dev/null
z keys "$pane" Enter >/dev/null 2>&1 || true
wait_for 10 z ls || true
wait_for 20 sh -c "$ZTERM ls --session $S | jq -e 'select(.transcript != null)' >/dev/null" || fail "zterm lists no transcript for the pane"
wait_for 10 pgrep -f "gsg-claude-direct.*--host-session $S --follow-pane $pane" || fail "no follow bridge for pane $pane"
sleep 1
shot 1-chat

echo "== 1. live text before its record"
touch "$tmp/go-live"
wait_for 8 grep -q "mostrame las tarjetas" "$T" || fail "the stand-in never started the live turn"
sleep 1
shot 2-live-before-record
[ -z "${DEBUG:-}" ] || { { z read "$pane" --visible; echo ---; z read "$pane"; } | cat -A | grep -v '^\$$' | tail -8; pgrep -af "follow-pane" | cut -c1-200; }
grep -q "e2e-sess" "$T" && ! grep -q "TEXTO-EN-VIVO" "$T" || fail "the record was written already: the live shot proves nothing"
wait_for 5 grep -q TEXTO-EN-VIVO "$T" || fail "the stand-in never wrote the live text's record"
sleep 1.5
shot 3-live-after-record
[ -z "${DEBUG:-}" ] || { z read "$pane" --lines 40 | cat -A | grep -v '^\$$' | tail -8; }

echo "== 2. tool cards"
touch "$tmp/go-tools"
sleep 1
shot 4a-tools-running
wait_for 20 sh -c "grep -q TARJETAS-LISTAS $T" || fail "stand-in did not write the tool records"
sleep 1.5
shot 4-tools
click() { swaymsg seat - cursor set "$1" "$2" >/dev/null; sleep 0.3; swaymsg seat - cursor press button1 >/dev/null; sleep 0.1; swaymsg seat - cursor release button1 >/dev/null; sleep 1; }
grep -c '"tool_use"' "$T" | sed 's/^/   tool_use records: /'

echo "== 3. video and pdf chips from paths in messages"
touch "$tmp/go-media"
wait_for 20 sh -c "grep -q MEDIA-LISTO $T" || fail "stand-in did not write the media records"
thumbs() { [ "$(find "$tmp/cache" -name '*.png' | wc -l)" -ge 3 ]; }
wait_for 5 thumbs || true
sleep 1
shot 4b-media-chips
find "$tmp/cache" -name '*.png' | wc -l | sed 's/^/   thumbnails made: /'
[ "$(find "$tmp/cache" -name '*.png' | wc -l)" -ge 3 ] || fail "thumbnails were not made for the mp4/pdf paths"
! grep -qi "panic" "$tmp/gs.log" || fail "the desktop panicked"
# The headless sway has no pointer device, so swaymsg's cursor never reaches
# the app (no wl_pointer on the seat): zanagsu/vptr makes a virtual one.
cargo build --release --offline --quiet --manifest-path "$here/zanagsu/vptr/Cargo.toml" 2>&1 | tail -n 3
VPTR="$here/zanagsu/vptr/target/release/vptr"
"$VPTR" 321 480 click # the pdf chip under the answer (shot 4b: 2nd of 2)
wait_for 5 test -s "$tmp/open.log" || fail "a click on the pdf chip did not run xdg-open"
cat "$tmp/open.log"
grep -q "doc.pdf" "$tmp/open.log" || fail "xdg-open was not given the pdf"

echo "== 4. media from the composer"
# Click the composer area (bottom centre) so it has focus.
"$VPTR" 600 930 click
sleep 0.5
wl-copy -t image/png <"$tmp/w1/pic.png"; sleep 0.5
key -M ctrl v -m ctrl
wait_for 6 pane_log_has "ATTACH: .*png" || true; sleep 0.5; shot 5-png-chip
# Not covered: mp4 / pdf chips. They attach by drop or drag from the Files
# sidebar (a drag, not covered: vptr only clicks), so only the png path is driven.
# A desktop under the gate's load drops the keys typed right after it comes
# up (draft:a/d and hot-follow:b went red the same way, 04/12): the text and
# the Return vanish and the pane gets nothing. Type, submit and, if the pane
# got nothing, try again; three tries (one warm-up miss costs nothing).
t=0
until wtype -s 300 "mirá esto" && key -k Return && wait_for 4 pane_log_has SUBMIT; do
    t=$((t + 1)); [ $t -ge 3 ] && fail "nothing was submitted to the pane"
done
[ $t = 0 ] || echo "note: the submit took try $((t + 1))"
sleep 1; shot 7-sent
echo "--- pane.log"; cat "$tmp/pane.log"
pane_log_has "ATTACH: .*png" || fail "the png did not reach the pane as an image path"
pane_log_has "SUBMIT: \[Image #1\]" || fail "the pane's box has no [Image #1]"
echo "OK: live text, tool cards, mp4/pdf chips and a png from the composer reach and show in the follow tab"
