#!/bin/sh
# zanagsu: the gate before merging a branch into `zanagsu` (and before swapping
# it into the live desktop). Runs every app e2e against target/dist, each in
# its own headless sway (Hyprland never sees them), and fails if any fails.
# A fix that breaks an older fix shows up here instead of in the user's hands.
#
#   sh zanagsu/gate.sh            all of them (~8-10 min; e2e-hot-follow spends
#                                 three short haiku turns of the real account)
#   sh zanagsu/gate.sh sync live  only e2e-sync.sh and e2e-live.sh
#
# Builds target/dist from this tree first (cargo is incremental: seconds when
# it is fresh); a stale dist gave false reds and false greens. GS_BIN=... or
# GATE_NO_BUILD=1 skips the build. In the main checkout (the one the live
# desktop runs from: its bridge is target/dist/gsg-claude-direct) it builds
# into target/gate instead, so a tree that turns out red never replaces the
# bridge the desktop launches. Run outside Claude Code's sandbox.
# Logs: $TMPDIR/gate-<name>.log. A fix for a bug the user saw adds its case to
# the e2e of that area, so the gate keeps it fixed.
set -u

here=$(cd "$(dirname "$0")/.." && pwd)
if [ -z "${GS_BIN:-}" ] && [ "${GATE_NO_BUILD:-}" != 1 ]; then
    t=$(date +%s)
    dir=$here/target
    if [ "$(git -C "$here" rev-parse --path-format=absolute --git-dir 2>/dev/null)" = \
        "$(git -C "$here" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" ]; then
        dir=$here/target/gate
        echo "note  main checkout: building into $dir (target/dist stays the live desktop's)"
    fi
    (cd "$here" && CARGO_TARGET_DIR=$dir cargo build -q --profile dist --locked -p gentle-shell-gpui -p claude-direct) >"${TMPDIR:-/tmp}/gate-build.log" 2>&1 ||
        { echo "FAIL  build: see ${TMPDIR:-/tmp}/gate-build.log"; echo "gate: RED ( build ) — do not merge into zanagsu nor swap the live desktop"; exit 1; }
    echo "ok    build ($(( $(date +%s) - t )) s)"
    GS_BIN=$dir/dist/gentle-shell-gpui
fi
GS_BIN=${GS_BIN:-$here/target/dist/gentle-shell-gpui}
[ -x "$GS_BIN" ] || { echo "FAIL: no $GS_BIN (build target/dist first)"; exit 1; }
export GS_BIN
# The bridge beside it (e2e-latency reads BR, the others BRIDGE_BIN).
BRIDGE_BIN=${BRIDGE_BIN:-$(dirname "$GS_BIN")/gsg-claude-direct}
BR=${BR:-$BRIDGE_BIN}
export BRIDGE_BIN BR
# target/dist/gentle-shell-gpui in profile zanagsu execs the hot base when
# target/hot-daily/live holds one (exec_hot_base): the e2e then drive the live
# hot build, not the tree being checked. GSG_HOT=0 keeps them on GS_BIN.
# The live desktop runs hot, though: e2e-hot-daily and e2e-hot-follow unset
# it themselves and run the tree's own hot build (target/hot) in a throwaway
# copy of the daily layout.
export GSG_HOT=0

# chat (e2e-chat.sh, fix/chat-1-stream) and latency (e2e-latency.sh,
# fix/chat-2-latencia) come with their branches: until they are merged a
# tree without them skips them, and says so.
optional="chat latency"
names=${*:-zterm-keys sync live chat-media hot-daily draft chat latency hot-follow}
logs=${TMPDIR:-/tmp}
red=""
skipped=""
for n in $names; do
    s=$here/zanagsu/e2e-$n.sh
    if [ ! -f "$s" ]; then
        case " $optional " in
        *" $n "*) echo "SKIP  $n: no zanagsu/e2e-$n.sh in this tree (comes with its branch)"; skipped="$skipped $n" ;;
        *) echo "FAIL: no $s"; red="$red $n" ;;
        esac
        continue
    fi
    t=$(date +%s)
    if sh "$s" >"$logs/gate-$n.log" 2>&1; then
        echo "ok    $n ($(( $(date +%s) - t )) s)"
    else
        echo "FAIL  $n ($(( $(date +%s) - t )) s): $(grep -m1 '^FAIL' "$logs/gate-$n.log" || tail -n1 "$logs/gate-$n.log")"
        echo "      log: $logs/gate-$n.log"
        red="$red $n"
    fi
done
[ -z "$red" ] || { echo "gate: RED ($red ) — do not merge into zanagsu nor swap the live desktop"; exit 1; }
if [ -n "$skipped" ]; then echo "gate: green, SKIPPED:$skipped"; else echo "gate: green"; fi
