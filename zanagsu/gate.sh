#!/bin/sh
# zanagsu: the gate before merging a branch into `zanagsu` (and before swapping
# it into the live desktop). Runs every app e2e against target/dist, each in
# its own headless sway (Hyprland never sees them), and fails if any fails.
# A fix that breaks an older fix shows up here instead of in the user's hands.
#
#   sh zanagsu/gate.sh            all of them (~4-5 min)
#   sh zanagsu/gate.sh sync live  only e2e-sync.sh and e2e-live.sh
#
# Builds target/dist from this tree first (cargo is incremental: seconds when
# it is fresh); a stale dist gave false reds and false greens. GS_BIN=... or
# GATE_NO_BUILD=1 skips the build. Run outside Claude Code's sandbox.
# Logs: $TMPDIR/gate-<name>.log. A fix for a bug the user saw adds its case to
# the e2e of that area, so the gate keeps it fixed.
set -u

here=$(cd "$(dirname "$0")/.." && pwd)
if [ -z "${GS_BIN:-}" ] && [ "${GATE_NO_BUILD:-}" != 1 ]; then
    t=$(date +%s)
    (cd "$here" && cargo build -q --profile dist --locked -p gentle-shell-gpui -p claude-direct) >"${TMPDIR:-/tmp}/gate-build.log" 2>&1 ||
        { echo "FAIL  build: see ${TMPDIR:-/tmp}/gate-build.log"; echo "gate: RED ( build ) — do not merge into zanagsu nor swap the live desktop"; exit 1; }
    echo "ok    build ($(( $(date +%s) - t )) s)"
fi
GS_BIN=${GS_BIN:-$here/target/dist/gentle-shell-gpui}
[ -x "$GS_BIN" ] || { echo "FAIL: no $GS_BIN (build target/dist first)"; exit 1; }
export GS_BIN
# target/dist/gentle-shell-gpui in profile zanagsu execs the hot base when
# target/hot-daily/live holds one (exec_hot_base): the e2e then drive the live
# hot build, not the tree being checked. GSG_HOT=0 keeps them on GS_BIN
# (e2e-hot-daily unsets it itself, it tests that path on purpose).
export GSG_HOT=0

names=${*:-zterm-keys sync live chat-media hot-daily draft}
logs=${TMPDIR:-/tmp}
red=""
for n in $names; do
    s=$here/zanagsu/e2e-$n.sh
    [ -f "$s" ] || { echo "FAIL: no $s"; red="$red $n"; continue; }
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
echo "gate: green"
