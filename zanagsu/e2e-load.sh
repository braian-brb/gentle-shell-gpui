#!/bin/sh
# zanagsu: what N agents cost the desktop, zterm and the follow bridges
# (gsg-claude-direct --follow-pane), working or quiet. The sibling of
# e2e-latency.sh, with its pieces: an isolated zterm server (its own
# XDG_RUNTIME_DIR in /tmp), stand-in agents in its panes and the desktop in a
# headless sway, opening its follow tabs (one real bridge each) as it does with
# real panes. The live zterm and Hyprland are never touched; no keys go
# anywhere.
#
# The stand-ins: pane i is a fake Claude Code, except every PI_EVERY-th (4th)
# which is a fake gs/Pi (agent `pi`, its session file named as the transcript:
# the desktop follows it with `--follow-format pi`). Each one has two modes,
# read from its `mode` file:
#   work   draws one more line of its answer every GAP_MS (130) ms (the last
#          12 rows, like Claude Code scrolling), and appends one transcript
#          record every REC_EVERY (8) lines (~1 s); its state is `working`.
#   quiet  state `done`, nothing drawn or written (it waits on inotify).
#
# For each N (NS, default "1 4 8 12"; panes are added, the desktop is the
# same) and each mode (MODES, default "all one none": every pane working,
# only pane 1 working, every pane quiet), after WARM s it measures REPS (3)
# windows of WINDOW (10) s each:
#   CPU (% of one core, /proc utime+stime) of the desktop, of what it reaped
#   (short-lived children: `zterm ls` and the like), the zterm server, the sum
#   of its bridges, the sum of the `zterm events` under them, and sway; RSS
#   (MB) of each group; frames asked and renders per second from the desktop's
#   GENTLE_SHELL_GPUI_DIAGNOSTICS recording; and, when pane 1 works, the pane ->
#   delta latency (p50/p95) of pane 1, read like e2e-latency.sh's phase 1 by
#   one more bridge on pane 1 (the observer: its CPU is left out of the sums).
# Each number is the median of the REPS windows; the TSV keeps every window.
# GPU is not measured: gpu_busy_percent is the whole system's (the live
# Hyprland included) and cannot be split by process.
#
#   sh zanagsu/e2e-load.sh                 (outside Claude Code's sandbox)
#   GS_BIN=/path/gentle-shell-gpui  BR=/path/gsg-claude-direct
#   ZTERM_BIN=/path/zterm (default ~/Dev/zterm-fluidez-base/target/release/zterm)
#   NS="1 8"  MODES="all one none"  WINDOW=10  REPS=3  WARM=4
#   GAP_MS=130  REC_EVERY=8  PI_EVERY=4  OUT=dir (table.txt + load.tsv)  KEEP=1
# Optional limits (off by default; exit 1 when crossed):
#   MAX_IDLE_CPU=1      CPU % (desktop + reaped + zterm + bridges + events)
#                       in mode none, any N
#   MAX_IDLE_FRAMES=0   frames asked per second in mode none, any N
#   MAX_LAT_RATIO=1.5   pane -> delta p95 with N=8 over N=1 (mode all)
set -u

here=$(cd "$(dirname "$0")/.." && pwd)
if [ -n "${GS_BIN:-}" ]; then dist=$(dirname "$GS_BIN"); else dist=$here/target/dist; fi
GS=$(realpath "${GS_BIN:-$dist/gentle-shell-gpui}")
BR=$(realpath "${BR:-$dist/gsg-claude-direct}")
ZTERM=${ZTERM_BIN:-$HOME/Dev/zterm-fluidez-base/target/release/zterm}
AGENT_STATE=${ZTERM_AGENT_STATE:-$HOME/.local/bin/zterm-agent-state}
NS=${NS:-1 4 8 12}
MODES=${MODES:-all one none}
WINDOW=${WINDOW:-10}
RECORD=${RECORD:-1}  # 0: no diagnostics recorder (it costs ~2-4 % of the desktop on its own); frames/renders show -
REPS=${REPS:-3}
WARM=${WARM:-4}
GAP_MS=${GAP_MS:-130}
REC_EVERY=${REC_EVERY:-8}
PI_EVERY=${PI_EVERY:-4}
for f in "$GS" "$BR" "$ZTERM"; do [ -x "$f" ] || { echo "FAIL: no $f"; exit 1; }; done
for tool in jq perl awk sway inotifywait "$AGENT_STATE"; do
    command -v "$tool" >/dev/null || { echo "FAIL: $tool is needed"; exit 1; }
done

tmp=$(mktemp -d /tmp/gsload.XXXXXX)
OUT=${OUT:-$tmp/out}
mkdir -p "$OUT"
S=e2e-load-$$
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE SWAYSOCK \
    ZTERM_SESSION ZTERM_PANE ZTERM_AGENT_ID ZTERM_AGENT_PID GSG_FOLLOW_TRACE \
    GENTLE_SHELL_GPUI_DIAGNOSTICS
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
    if [ "${KEEP:-}" ]; then echo "kept: $tmp"; else
        [ "$OUT" = "$tmp/out" ] && { cp -r "$OUT" "/tmp/gsload-out-$$"; echo "results: /tmp/gsload-out-$$"; }
        rm -rf "$tmp"
    fi
}
trap cleanup EXIT
trap 'exit 1' INT TERM
z() { "$ZTERM" "$@" --session "$S"; }
now() { date +%s%3N; }
red=""
fail() { echo "FAIL: $*"; red="$red x"; }
hz=$(getconf CLK_TCK)
page_kb=$(($(getconf PAGESIZE) / 1024))

# The stand-in agent: $1 its dir (jsonl, mode, pane.log), $2 cc|pi, $3 its
# number. The screen is Claude Code's shape (header, answer, rule, box).
cat >"$tmp/fakeagent.sh" <<EOF
#!/bin/sh
D=\$1 kind=\$2 id=\$3
J=\$(cat "\$D/jsonl")
agent=claude; [ "\$kind" = pi ] && agent=pi
gap=\$(awk 'BEGIN { printf "%.3f", $GAP_MS / 1000 }')
state() {
  printf '{"session_id":"fake-%s","transcript_path":"%s","hook_event_name":"X"}' "\$id" "\$J" |
    ZTERM_AGENT_PID=\$\$ "$AGENT_STATE" "\$agent" "\$1"
}
last= k=0 body= prev=s1
while :; do
  m=\$(cat "\$D/mode")
  if [ "\$m" != "\$last" ]; then
    case \$m in work) state working ;; *) state done ;; esac
    last=\$m
  fi
  if [ "\$m" != work ]; then
    inotifywait -qq -t 5 -e close_write -e moved_to "\$D" >/dev/null 2>&1
    continue
  fi
  k=\$((k + 1)); mk=\$(printf 'P%02dL%06d' "\$id" "\$k")
  line="\$mk una línea más de la respuesta que se va escribiendo"
  if [ -z "\$body" ]; then body="● \$line"; else body=\$(printf '%s\n  %s\n' "\$body" "\$line" | tail -n 12); fi
  t=\$(date +%s%3N)
  printf '\033[H\033[2J ✿ work  ~/w  rail\n\n%s\n\n─ ✿ working ─────────────────────────────────────────\n\n› \n' "\$body"
  echo "\$t \$mk" >>"\$D/pane.log"
  if [ \$((k % $REC_EVERY)) = 0 ]; then
    if [ "\$kind" = pi ]; then
      printf '{"type":"message","id":"a%s","parentId":"%s","timestamp":"2026-12-01T00:00:00.000Z","message":{"role":"assistant","content":[{"type":"text","text":"%s dicho en el texto"}],"api":"x","provider":"nan","model":"m","usage":{"input":1,"output":2},"stopReason":"stop","timestamp":%s}}\n' "\$k" "\$prev" "\$mk" "\$k" >>"\$J"
      prev=a\$k
    else
      printf '{"type":"assistant","uuid":"u%s","isSidechain":false,"sessionId":"fake-%s","timestamp":"2026-01-01T00:00:00.000Z","message":{"id":"m%s","role":"assistant","model":"claude-haiku-5-5","content":[{"type":"text","text":"%s dicho en el texto"}],"usage":{"input_tokens":1,"output_tokens":5}}}\n' "\$k" "\$id" "\$k" "\$mk" >>"\$J"
    fi
  fi
  sleep "\$gap"
done
EOF

# Pane i: its dir, transcript (Claude Code's or Pi's shape) and stand-in.
add_pane() {
    i=$1; D=$tmp/p$i; mkdir -p "$D"; kind=cc
    [ $((i % PI_EVERY)) = 0 ] && kind=pi
    echo quiet >"$D/mode"
    if [ $kind = pi ]; then
        J=$tmp/w/pi-$i.jsonl
        printf '%s\n' '{"type":"session","version":3,"id":"h1","timestamp":"2026-12-01T00:00:00.000Z","cwd":"/w"}' \
            '{"type":"message","id":"s1","parentId":null,"timestamp":"2026-12-01T00:00:00.000Z","message":{"role":"user","content":[{"type":"text","text":"trabajá"}],"timestamp":0}}' >"$J"
    else
        J=$tmp/w/cc-$i.jsonl
        printf '{"type":"user","uuid":"u0","isSidechain":false,"sessionId":"fake-%s","timestamp":"2026-01-01T00:00:00.000Z","message":{"role":"user","content":"trabajá"}}\n' "$i" >"$J"
    fi
    echo "$J" >"$D/jsonl"; echo $kind >"$D/kind"
    P=$(z tab new --space 1 --cwd "$tmp/w" --run "sh $tmp/fakeagent.sh $D $kind $i" | jq -r .pane)
    echo "$P" >"$D/pane"
}
set_mode() { # MODE: write each pane's mode file
    j=1
    while [ $j -le "$cur" ]; do
        case $1 in
            all) mm=work ;;
            one) if [ $j = 1 ]; then mm=work; else mm=quiet; fi ;;
            *) mm=quiet ;;
        esac
        echo $mm >"$tmp/p$j/m.tmp"; mv "$tmp/p$j/m.tmp" "$tmp/p$j/mode"
        j=$((j + 1))
    done
}

# Every process: "pid ppid comm utime+stime cutime+cstime rss_kb".
snap() {
    for f in /proc/[0-9]*/stat; do
        read -r line 2>/dev/null <"$f" || continue
        fl=-
        case $line in *"(gsg-claude-dir"*)
            tr "\\0" " " 2>/dev/null <"${f%/stat}/cmdline" | grep -q -- --follow-pane && fl=F ;;
        esac
        printf "%s %s\n" "$fl" "$line"
    done | awk -v pk="$page_kb" '{
        fl = $1; sub(/^[^ ]+ /, ""); pid = $1; c = index($0, ") "); comm = substr($0, index($0, "(") + 1, c - index($0, "(") - 1)
        split(substr($0, c + 2), a, " ")
        printf "%s %s %s %d %d %d %s\n", pid, a[2], comm, a[12] + a[13], a[14] + a[15], a[22] * pk, fl }'
}
# group SNAP: "pid group" for the processes this run measures.
group() {
    awk -v gs="$GSP" -v zt="$ZP" -v sw="$SWP" -v obs="${OBP:-0}" '
        { par[$1] = $2; comm[$1] = $3; fol[$1] = $7 }
        END {
            for (p in par) {
                g = ""
                if (p == gs) g = "desk"; else if (p == zt) g = "zterm"; else if (p == sw) g = "sway"
                else {
                    q = p; up = ""; hit = 0
                    while (q in par && q != 1 && q != 0) {
                        if (q == obs) { up = "obs"; break }
                        if (comm[q] ~ /^gsg-claude-dir/ && up == "") up = "br"
                        if (par[q] == gs) { hit = 1; if (up == "") up = "deskchild"; break }
                        q = par[q]
                    }
                    if (up != "obs" && !hit) up = ""
                    if (up == "obs") g = "obs"
                    else if (up == "br" && comm[p] ~ /^gsg-claude-dir/ && fol[p] == "F") g = "bridges"
                    else if (up == "br" && comm[p] == "zterm") g = "events"
                    else if (up == "br") g = "brother"
                    else if (up == "deskchild") g = "deskchild"
                }
                if (g != "") print p, g
            }
        }' "$1"
}
# window: measure one window of WINDOW s; prints the TSV row's numbers.
window() {
    snap >"$tmp/s0"; t0=$(now)
    timeout "$WINDOW" tail -f /dev/null
    snap >"$tmp/s1"; t1=$(now)
    group "$tmp/s1" >"$tmp/g1"
    # CPU %: per group, the utime+stime the processes alive at both ends used;
    # "reaped" is the desktop's cutime+cstime (children that ended); a
    # bridge counts its own and its reaped children's (each `zterm read`).
    awk -v hz="$hz" -v ms=$((t1 - t0)) '
        FILENAME == ARGV[1] { c0[$1] = $4; r0[$1] = $5; next }
        FILENAME == ARGV[2] { g[$1] = $2; next }
        ($1 in g) { k = g[$1]; rss[k] += $6; n[k]++
            if ($1 in c0) cpu[k] += $4 - c0[$1]
            if (k == "desk" && ($1 in r0)) reap += $5 - r0[$1]
            if (k == "bridges" && ($1 in r0)) cpu[k] += $5 - r0[$1] }
        END {
            f = 100000 / hz / ms
            printf "%.2f\t%.2f\t%.2f\t%.2f\t%.2f\t%.2f\t%.2f\t%d\t%.1f\t%.1f\t%.1f\t%.1f\t%.1f\n",
                cpu["desk"] * f, reap * f, cpu["zterm"] * f, cpu["bridges"] * f, cpu["events"] * f,
                (cpu["brother"] + cpu["deskchild"]) * f, cpu["sway"] * f, n["bridges"],
                rss["desk"] / 1024, rss["zterm"] / 1024, (rss["bridges"] + rss["events"]) / 1024,
                rss["sway"] / 1024, cpu["obs"] * f }' "$tmp/s0" "$tmp/g1" "$tmp/s1"
    # Frames asked and renders per second: the diagnostics samples inside.
    jq -rs --argjson a "$t0" --argjson b "$t1" '
        [ .[] | select(.t? and .t > $a + 500 and .t <= $b + 500) | .app ] as $s
        | if ($s | length) == 0 then "-\t-" else
          "\(([$s[] | [.frames[]?] | add // 0] | add / ($s | length)) * 10 | round / 10)\t\(([$s[] | [.renders[]?] | add // 0] | add / ($s | length)) * 10 | round / 10)" end' \
        "$DIAG" 2>/dev/null || printf -- '-\t-\n'
    # pane -> delta of pane 1 (only when it works): each line drawn in the
    # window against the observer's first event carrying it.
    awk -v a="$t0" -v b="$t1" '
        FILENAME == ARGV[1] { if ($1 >= a && $1 < b - 1000) t[$2] = $1; next }
        { if ($1 < a) next; for (m in t) if (!(m in seen) && index($0, m)) seen[m] = $1 }
        END { for (m in t) if (m in seen) print seen[m] - t[m]; else print "miss" }' \
        "$tmp/p1/pane.log" "$tmp/obs.ts" >"$tmp/lat"
    grep -c miss "$tmp/lat" >"$tmp/miss"
    cp "$tmp/lat" "$OUT/lat-$N-$M-$r.txt"
    grep -v miss "$tmp/lat" | sort -n | awk '{ a[NR] = $1 } END {
        if (NR == 0) { printf "-\t-\t0\n"; exit }
        i = int(NR * 0.95); if (i < NR * 0.95) i++
        printf "%d\t%d\t%d\n", a[int((NR + 1) / 2)], a[i], NR }'
    printf "%s\t%s\n" "$t0" "$t1"
}

echo "== up: zterm $S ($ZTERM), desktop $GS, bridge $BR"
setsid "$ZTERM" --server --session "$S" --cwd "$tmp/w" >"$tmp/zterm.log" 2>&1 &
ZP=$!
n=0; until z ls >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt 60 ] && { echo "FAIL: zterm server did not start"; exit 1; }; sleep 0.1; done
# The desktop of e2e-latency.sh's phase 6, recording diagnostics.
mkdir -p "$tmp/config/gentle-shell-gpui" "$tmp/data"
echo '{ "onboarding": { "done": true }, "themeDecorations": "hidden" }' >"$tmp/data/settings.json"
printf '{ "profiles": { "zanagsu": { "pane_host": { "kind": "zterm", "session": "%s" } } } }\n' "$S" \
    >"$tmp/config/gentle-shell-gpui/app-profiles.json"
printf 'output HEADLESS-1 resolution 1400x900\ndefault_border none\n' >"$tmp/sway.conf"
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$tmp/sway.conf" >"$tmp/sway.log" 2>&1 &
SWP=$!; pids="$pids $SWP"
n=0; until ls "$XDG_RUNTIME_DIR"/wayland-* >/dev/null 2>&1; do n=$((n + 1)); [ $n -gt 50 ] && { echo "FAIL: headless sway did not start"; exit 1; }; sleep 0.1; done
wl=$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -n1)
(cd "$tmp/w" && WAYLAND_DISPLAY=$(basename "$wl") XDG_CONFIG_HOME="$tmp/config" \
    GENTLE_SHELL_GPUI_DATA_DIR="$tmp/data" GSG_HOT=0 GENTLE_SHELL_GPUI_DIAGNOSTICS=$RECORD \
    PATH="$(dirname "$BR"):$PATH" exec "$GS") >"$tmp/gs.log" 2>&1 &
GSP=$!; pids="$pids $GSP"
DIAG=/dev/null
[ "$RECORD" = 0 ] || { n=0; until DIAG=$(find "$tmp" -name "diagnostics-*.jsonl" 2>/dev/null | head -n1) && [ -n "$DIAG" ]; do
    n=$((n + 1)); [ $n -gt 100 ] && { echo "FAIL: the desktop did not start recording (gs.log: $tmp/gs.log)"; exit 1; }; sleep 0.1
done; }

cur=0
tsv=$OUT/load.tsv
printf 'n\tmode\trep\tdesk_cpu\treaped_cpu\tzterm_cpu\tbridges_cpu\tevents_cpu\tother_cpu\tsway_cpu\tbridges\tdesk_rss\tzterm_rss\tbridges_rss\tsway_rss\tobs_cpu\tframes_s\trenders_s\tlat_p50\tlat_p95\tlat_n\tt0\tt1\tlat_miss\n' >"$tsv"
for N in $NS; do
    while [ $cur -lt "$N" ]; do cur=$((cur + 1)); add_pane $cur; done
    # Every pane followed: the desktop has one bridge per pane.
    n=0
    while :; do
        snap >"$tmp/s"; nb=$(group "$tmp/s" | awk '$2 == "bridges"' | wc -l)
        [ "$nb" -ge "$N" ] && break
        n=$((n + 1)); [ $n -gt 150 ] && { fail "N=$N: the desktop opened $nb follow tabs, not $N"; break; }
        sleep 0.2
    done
    # The observer: one more bridge on pane 1, its events stamped.
    [ -n "${OBP:-}" ] || {
        mkfifo "$tmp/obs.in" "$tmp/obs.out"
        perl -MTime::HiRes=time -ne '$|=1; printf "%d %s", time()*1000, $_' <"$tmp/obs.out" >"$tmp/obs.ts" &
        pids="$pids $!"
        "$BR" --host zterm --host-session "$S" --follow-pane "$(cat "$tmp/p1/pane")" <"$tmp/obs.in" >"$tmp/obs.out" 2>"$tmp/obs.err" &
        OBP=$!; pids="$pids $OBP"
        exec 3>"$tmp/obs.in"
    }
    for M in $MODES; do
        set_mode "$M"
        timeout "$WARM" tail -f /dev/null
        r=1
        while [ $r -le "$REPS" ]; do
            row=$(window | paste -s -d '\t')
            printf '%s\t%s\t%s\t%s\t%s\n' "$N" "$M" "$r" "$row" "$(cat "$tmp/miss")" >>"$tsv"
            echo "  N=$N $M #$r: $row"
            r=$((r + 1))
        done
    done
done
set_mode none
[ "$RECORD" = 0 ] || cp "$DIAG" "$OUT/diagnostics.jsonl"

# The table: medians (and min-max of the summed CPU) over the windows.
awk -F'\t' 'NR > 1 {
    k = $1 "\t" $2; if (!(k in seen)) { seen[k] = 1; order[++nk] = k }
    n[k]++; i = n[k]
    for (c = 4; c <= 24; c++) v[k, c, i] = $c
    tot[k, i] = $4 + $5 + $6 + $7 + $8 + $9
}
function med(k, c,    m, a, j, x, t) { m = n[k]; for (j = 1; j <= m; j++) a[j] = v[k, c, j]
    for (j = 2; j <= m; j++) { x = a[j]; t = j - 1; while (t >= 1 && (a[t] == "-" ? -1 : a[t] + 0) > (x == "-" ? -1 : x + 0)) { a[t + 1] = a[t]; t-- } a[t + 1] = x }
    return a[int((m + 1) / 2)] }
function medt(k,    m, a, j, x, t, lo, hi) { m = n[k]; for (j = 1; j <= m; j++) a[j] = tot[k, j]
    for (j = 2; j <= m; j++) { x = a[j]; t = j - 1; while (t >= 1 && a[t] > x) { a[t + 1] = a[t]; t-- } a[t + 1] = x }
    return sprintf("%.1f (%.1f-%.1f)", a[int((m + 1) / 2)], a[1], a[m]) }
END {
    printf "%-3s %-5s %-19s %6s %6s %6s %6s %6s %6s | %6s %6s %6s %6s | %7s %8s | %6s %6s %5s\n",
        "N", "mode", "CPU% total(min-max)", "desk", "reap", "zterm", "bridge", "events", "sway",
        "rssD", "rssZ", "rssB", "rssS", "frames", "renders", "p50", "p95", "miss"
    for (o = 1; o <= nk; o++) { k = order[o]; split(k, kk, "\t")
        printf "%-3s %-5s %-19s %6s %6s %6s %6s %6s %6s | %6s %6s %6s %6s | %7s %8s | %6s %6s %5s\n",
            kk[1], kk[2], medt(k), med(k, 4), med(k, 5), med(k, 6), med(k, 7), med(k, 8), med(k, 10),
            med(k, 12), med(k, 13), med(k, 14), med(k, 15), med(k, 17), med(k, 18), med(k, 19), med(k, 20), med(k, 24) }
    print "CPU in % of one core (total = desk + reap + zterm + bridges + events + other under bridges; sway apart);"
    print "RSS in MB (rssB = bridges + their zterm events); frames asked and renders per second (diagnostics);"
    print "p50/p95: pane 1 -> delta in ms (its observer bridge); median of the windows."
}' "$tsv" | tee "$OUT/table.txt"

# Optional limits.
lim() { awk -F'\t' -v m="$1" -v c="$2" 'NR > 1 && $2 == m { a[$1] = a[$1] " " $c } END { for (k in a) print k, a[k] }' "$tsv" |
    while read -r nn vals; do printf '%s %s\n' "$nn" "$(printf '%s\n' $vals | sort -n | awk '{ a[NR] = $1 } END { print a[int((NR + 1) / 2)] }')"; done; }
if [ -n "${MAX_IDLE_CPU:-}" ]; then
    awk -F'\t' 'NR > 1 && $2 == "none" { print $1, $4 + $5 + $6 + $7 + $8 + $9 }' "$tsv" | sort -k1,1n -k2,2n |
        awk '{ a[$1] = a[$1] " " $2 } END { for (k in a) { n = split(a[k], v, " "); print k, v[int((n + 1) / 2)] } }' |
        while read -r nn v; do awk -v v="$v" -v l="$MAX_IDLE_CPU" 'BEGIN { exit !(v > l) }' && echo "over: N=$nn idle CPU $v% > $MAX_IDLE_CPU%"; done >"$tmp/over"
    [ -s "$tmp/over" ] && { cat "$tmp/over"; fail "idle CPU over MAX_IDLE_CPU"; }
fi
if [ -n "${MAX_IDLE_FRAMES:-}" ]; then
    lim none 17 | while read -r nn v; do
        [ "$v" != - ] && awk -v v="$v" -v l="$MAX_IDLE_FRAMES" 'BEGIN { exit !(v > l) }' && echo "over: N=$nn idle frames $v/s > $MAX_IDLE_FRAMES"
    done >"$tmp/over"
    [ -s "$tmp/over" ] && { cat "$tmp/over"; fail "idle frames over MAX_IDLE_FRAMES"; }
fi
if [ -n "${MAX_LAT_RATIO:-}" ]; then
    l1=$(lim all 20 | awk '$1 == 1 { print $2 }'); l8=$(lim all 20 | awk '$1 == 8 { print $2 }')
    if [ -n "$l1" ] && [ -n "$l8" ] && [ "$l1" != - ] && [ "$l8" != - ]; then
        awk -v a="$l8" -v b="$l1" -v l="$MAX_LAT_RATIO" 'BEGIN { exit !(a > b * l) }' &&
            fail "pane -> delta p95 with 8 agents $l8 ms > $MAX_LAT_RATIO x $l1 ms with 1"
    else
        echo "MAX_LAT_RATIO: needs N=1 and N=8 in mode all"
    fi
fi

[ -z "$red" ] || { KEEP=1; exit 1; }
echo "ok: load ($OUT)"
