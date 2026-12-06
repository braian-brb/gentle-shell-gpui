#!/bin/sh
# zanagsu: the gate before merging a branch into `zanagsu` (and before swapping
# it into the live desktop). Runs every app e2e, each in its own headless sway
# (Hyprland never sees them), and fails if any fails. A fix that breaks an
# older fix shows up here instead of in the user's hands.
#
#   sh zanagsu/gate.sh            all of them (e2e-hot-follow spends three
#                                 short haiku turns of the real account)
#   sh zanagsu/gate.sh sync live  only e2e-sync.sh and e2e-live.sh
#   sh zanagsu/gate.sh hot-ui     an e2e outside the lanes: a lane of its own
#                                 (a name with no zanagsu/e2e-<name>.sh is RED)
#   sh zanagsu/gate.sh rapido     for a small change that touches neither
#                                 crates/ nor the hot live reload: sync, live,
#                                 chat-media, draft:b and chat, no hot prebuild;
#                                 the full gate is still due before merging.
#
# Rendering of the e2e: software (lavapipe + pixman) when GATE_GPU is unset;
# GATE_GPU=1 runs them on the real GPU.
#
# Fixed checkout: it tests the COMMITTED HEAD of the tree it is called from
# (a tree with uncommitted changes to tracked files is RED: they would go
# untested; GATE_DIRTY_OK=1 tests HEAD anyway, with a warning). Under a
# flock it moves a detached worktree (~/Dev/gentle-shell-gpui-gate, or
# -gate-2 / -gate-3 when another gate holds that one: a pool, so the gates
# of two sessions run at once; GATE_SLOTS=n, GATE_DIR=... for one checkout;
# created on first use) to that sha with `git checkout
# --detach -f` (only the files that changed are rewritten, so cargo's mtimes
# stay right), builds there and runs that tree's e2e. Its target is seeded once
# (reflink copy of target/release and target/hot from this tree or the main
# checkout, else a cold build). GATE_HERE=1: the old mode, build and run in
# the calling tree itself (main checkout: into target/gate, so a red tree
# never replaces the bridge the live desktop launches from target/dist).
#
# Build: `cargo build --release` with incremental on, the workspace crates at
# opt-level 0 and claude-direct at 3 (dependencies stay at 3): seconds per
# change. The binaries land in <target>/release (in_cargo_target knows it).
# GS_BIN=... or GATE_NO_BUILD=1 skips the build. GATE_BUILD_JOBS=n (cargo -j).
# GATE_BUILD_ONLY=1: only that build (same fixed checkout, target-dir and flags),
# then exit 0/1 with no lanes: warms the gate's build ahead (by hand; the
# integration queue that used it is gone), so the real gate's build after it
# is incremental (~1 s).
#
# Hot builds: `hot-app.sh prebuild <target>/hot/pre` starts beside the cargo
# build (A + salted base in parallel, then B); e2e-hot-daily and
# e2e-hot-follow get them as HOT_A/HOT_B/HOT_SALT and wait for each .ready,
# so they build nothing themselves and can run at once. Only a hot-daily or
# hot-follow step starts it (rapido, draft, chat: none), and one at a time on
# the machine (flock $state/prebuild.lock): a second gate waits and reuses
# that prebuild's .key when it matches, instead of compiling again.
# Lanes: they run side by side (see par below); the steps of one lane run in order. draft,
# live and hot-follow run split in groups (name:group), one process each.
# A step listed in $alone leaves its lane and runs after the lanes, alone.
# Half the CPUs' worth of lanes run at once, fewer with load on the machine
# already (GATE_PAR=<n> fixes how many). Any red step gets ONE more run, alone, after the lanes
# ("ok (reintento a solas)"; GATE_NO_RETRY=1: none). GATE_JOBS=1: everything
# in series.
# Reuse: a step green before for the same tree and the same zterm, Claude Code,
# settings, hooks and toolchain is not run again (~/.local/state/zanagsu-gate/
# green.tsv); all of them green already: "gate: green (reused)" in < 1 s.
# GATE_FORCE=1 runs everything.
# Background: the last line of stdout is the verdict, and the result lands
# atomically in ~/.local/state/zanagsu-gate/result/<sha> (and $GATE_RESULT):
# from Claude Code, Bash with run_in_background and wait for its notification;
# elsewhere `inotifywait -e moved_to <state>/result`. Never a sleep loop.
# Logs: one dir per run ($TMPDIR/gate.XXXXXX, symlink $TMPDIR/gate-last); one
# line per run in ~/.local/state/zanagsu-gate/times.tsv. Run outside Claude
# Code's sandbox. A fix for a bug the user saw adds its case to the e2e of
# that area, so the gate keeps it fixed.
set -u

# zanagsu: software Vulkan and pixman unless GATE_GPU=1, so the e2e never take the GPU from the live desktop.
# The e2e that type into a window and read it back (draft, sync, zterm-keys, chat, hot-follow)
# keep the real GPU: with pixman the frame is slow enough that the desktop's own mirror race loses
# characters and the lane goes red for a reason that has nothing to do with the change
# (gates 40312863 and 6a29533d: hot-follow "erased: the box holds 'x'").
gpu_e2e="draft sync zterm-keys chat hot-follow"
if [ "${GATE_GPU-}" != 1 ] && [ -f /usr/share/vulkan/icd.d/lvp_icd.json ]; then
    export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
    export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
    export WLR_RENDERER=pixman
fi

# A lane is one word; its steps are separated by commas. A step is an e2e name
# (zanagsu/e2e-<name>.sh) or <name>:<arg> (zanagsu/e2e-<name>.sh <arg>, for an
# e2e split in groups). The order here is also the order of the final table.
lanes=${GATE_LANES:-"hot-daily hot-follow:a hot-follow:b zterm-keys:a zterm-keys:b sync:a sync:b live:1 live:2 live:3 chat-media draft:a draft:b draft:c draft:d chat latency"}
# Steps (by name) that run under nice -n 10.
niced=""
# Steps that run after the lanes, one by one and with nothing else
# (GATE_ALONE="sync ..."; the name alone takes sync:a and sync:b): none.
# sync (e2e-sync, 250 ms limits) was here: it
# failed every parallel run beside the lanes with a real Claude Code (1-10 s
# late) until the rail went event-driven (zterm's events wake the Workspace,
# 100ed465); since then it passes in its lane (3 of 3 full runs, 03/12) and
# a red one is retried alone like any other step.
alone=${GATE_ALONE-}
# Steps that leave the lanes only because of the prebuild's own builds, not
# the lanes: they start as soon as the prebuild is done, beside what is left.
after_pre=""
# chat (e2e-chat.sh) and latency (e2e-latency.sh) came with their branches: a
# tree without them skips them, and says so.
optional="chat latency"


t0=$(date +%s)
run=""
src=$(cd "$(dirname "$0")/.." && pwd)
state=${XDG_STATE_HOME:-$HOME/.local/state}/zanagsu-gate
mkdir -p "$state"
sha=$(git -C "$src" rev-parse HEAD)
short=${sha%${sha#????????}}
# Whose gate this is: the lock owners (below) and the green.tsv rows say it.
rama=$(git -C "$src" rev-parse --abbrev-ref HEAD 2>/dev/null)
sid=${CLAUDE_CODE_SESSION_ID:-}
# A note on the user's zclaim board when it is there: a nicety, never a
# reason to stop (no set -e here, and the exit code is ignored anyway).
command -v zclaim >/dev/null 2>&1 && zclaim take gate:gentle-shell-gpui --why "gate $short" >/dev/null 2>&1 || :
# The final result, written atomically (tmp + mv) so a waiter never reads half
# of it: $state/result/<sha> always, and $GATE_RESULT when set. One line:
# "green|red <sha> <total s> <logs> <red steps>". Launch the gate in the
# background and wait for the file (inotifywait -e moved_to, or Claude Code's
# run_in_background notification): never a `until grep ...; do sleep` loop.
write_result() {
    mkdir -p "$state/result"
    for f in "$state/result/$sha" ${GATE_RESULT:+"$GATE_RESULT"}; do
        printf '%s %s %s %s%s\n' "$1" "$short" "$(( $(date +%s) - t0 ))" "${run:--}" "${2:+ $2}" >"$f.tmp.$$" &&
            mv -f "$f.tmp.$$" "$f"
    done
}
red_exit() { write_result red "$1"; echo "gate: RED ($1 ) — do not merge into zanagsu nor swap the live desktop"; exit 1; }
dirty=$(git -C "$src" status --porcelain --untracked-files=no)
has() { case " $1 " in *" $2 "*) return 0 ;; esac; return 1; }

# The presets, before the parse below: rapido is the small gate for a change
# outside crates/ and the hot live reload (the lanes it picks bring no hot one,
# so no hot prebuild starts), and it replaces whatever else was asked for.
case " $* " in
*" rapido "*) set -- sync live chat-media draft:b chat ;;
esac

# Keep only the steps asked for on the command line (by name or name:arg).
# An argument no step matches runs as a lane of its own: an e2e outside the
# lanes (agent-idle, hot-ui, ...) runs; a typo (no zanagsu/e2e-<name>.sh)
# is a FAIL in the table, never a green with nothing run.
if [ $# -gt 0 ]; then
    kept=""
    all=$(echo "$lanes" | tr , ' ')
    for lane in $lanes; do
        l=""
        for step in $(echo "$lane" | tr , ' '); do
            if has "$*" "$step" || has "$*" "${step%%:*}"; then l=${l:+$l,}$step; fi
        done
        [ -n "$l" ] && kept="$kept $l"
    done
    for a in "$@"; do
        m=""
        for step in $all; do
            [ "$a" = "$step" ] || [ "$a" = "${step%%:*}" ] && m=1
        done
        [ -n "$m" ] && continue
        if [ -f "$src/zanagsu/e2e-${a%%:*}.sh" ]; then echo "note  $a: not in the lanes, runs as a lane of its own"
        else echo "note  $a: no step and no zanagsu/e2e-${a%%:*}.sh (FAIL below)"; fi
        kept="$kept $a"
    done
    lanes=$kept
fi
order=$(echo "$lanes" | tr , ' ')

# Reuse: a step already green for this same tree and the same things from
# outside it is not run again (GATE_FORCE=1 runs everything). The key is the
# tree (HEAD^{tree}: a rebase or merge that lands the same files reuses too),
# the zterm and Claude Code binaries the e2e drive (path, size, mtime: zterm
# rebuilds in place), Claude Code's settings and the dots hooks it runs in
# draft/live/hot-follow, rustc, ~/.cargo/config.toml, sway and wtype. A gate
# whose binaries come from outside the tree (GS_BIN, BRIDGE_BIN, BR,
# GATE_NO_BUILD) or that tests a dirty working tree (GATE_HERE=1) neither
# reuses nor records. Every requested step green already: green in < 1 s.
fid() { for f in "$@"; do r=$(readlink -f "$f" 2>/dev/null) && stat -c '%n:%s:%Y' "$r" 2>/dev/null || echo "$f:-"; done; }
ckey=""
if [ -z "${GS_BIN:-}${BRIDGE_BIN:-}${BR:-}" ] && [ "${GATE_NO_BUILD:-}" != 1 ] &&
    ! { [ "${GATE_HERE:-}" = 1 ] && [ -n "$dirty" ]; }; then
    ckey=$( {
        git -C "$src" rev-parse 'HEAD^{tree}'
        fid "${ZTERM_BIN:-$HOME/.local/bin/zterm}" "$(command -v claude)" \
            "$HOME/.cargo/config.toml" "$(command -v sway)" "$(command -v wtype)"
        # Claude Code rewrites its settings.json on its own (feedback drafts,
        # ...): only what changes how it runs counts.
        jq -S -c "{hooks, enabledPlugins, env, permissions, model, modelSettings, effortLevel, tui}" "$HOME/.claude/settings.json" 2>/dev/null
        git -C "$HOME/Dev/zanagsu.dots" rev-parse HEAD:claude/hooks 2>/dev/null
        rustc -V 2>/dev/null
    } | sha1sum | cut -c1-16)
fi
greens=$state/green.tsv
reused=""
if [ -n "$ckey" ] && [ "${GATE_FORCE:-}" != 1 ] && [ -f "$greens" ]; then
    kept=""
    for lane in $lanes; do
        l=""
        for st in $(echo "$lane" | tr , ' '); do
            if grep -q "^$ckey	$st	" "$greens"; then reused="$reused $st"; else l=${l:+$l,}$st; fi
        done
        [ -n "$l" ] && kept="$kept $l"
    done
    lanes=$kept
fi
if [ -n "$reused" ] && [ -z "$lanes" ] && [ "${GATE_BUILD_ONLY:-}" != 1 ]; then
    run=""
    echo "---- gate $short: every step already green for this tree (key $ckey; GATE_FORCE=1 runs them again)"
    for st in $order; do
        printf '%-14s %s\n' "$st" "$(grep "^$ckey	$st	" "$greens" | tail -n1 | awk -F'\t' '{print "ok (reusado: " $3 " " $4 " s, " $5 ")"}')"
    done
    printf '%s\t%s\treused\t-\t-\t0\tgreen\t%s\n' "$(date '+%F %T')" "$short" "$(echo $order | sed 's/\([^ ]*\)/\1=reused/g')" >>"$state/times.tsv"
    write_result green
    echo "gate: green (reused)"
    exit 0
fi
[ -n "$reused" ] && echo "note  already green for this tree (key $ckey), not run again:$reused (GATE_FORCE=1 runs them)"
# The hot prebuild runs in the background: if the gate leaves early (a red
# build, ^C) it and its cargo/rustc children go with it, so it never lands a
# .ready or .key from a run that is gone.
prebuild_pid=""
killtree() { kids=$(pgrep -P "$1" 2>/dev/null); kill "$1" 2>/dev/null; for c in $kids; do killtree "$c"; done; }
stop_prebuild() { [ -z "$prebuild_pid" ] || killtree "$prebuild_pid"; prebuild_pid=""; }
# Beside each lock this gate holds, a one-line JSON saying which gate it is
# ("$state/gate.lock.owner", "$state/lanes/2.lock.owner", ...): a gate that
# waits on it can say who it waits for. A lock dies with its process, so every
# path written here is also removed by the traps (below); a lane subshell
# removes its own at the end. Written atomically: a waiter never reads half.
owners=""
lock_own() {
    o=$1.owner
    owners="$owners $o"
    printf '{"sha":"%s","rama":"%s","sid":"%s","pid":%s,"ts":%s}\n' \
        "$short" "$rama" "$sid" "$$" "$(date +%s)" >"$o.tmp.$$" && mv -f "$o.tmp.$$" "$o"
}
release_owners() { for o in $owners; do rm -f "$o"; done; owners=""; command -v zclaim >/dev/null 2>&1 && zclaim release gate:gentle-shell-gpui >/dev/null 2>&1 || :; }
trap 'stop_prebuild; release_owners' EXIT
trap 'stop_prebuild; release_owners; exit 130' INT
trap 'stop_prebuild; release_owners; exit 143' TERM

blog=$state/build.log
plog=$state/hot-prebuild.log
if [ "${GATE_HERE:-}" = 1 ]; then
    here=$src
    dir=$here/target
    if [ "$(git -C "$here" rev-parse --path-format=absolute --git-dir 2>/dev/null)" = \
        "$(git -C "$here" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" ]; then
        dir=$here/target/gate
        echo "note  main checkout: building into $dir (target/dist stays the live desktop's)"
    fi
else
    if [ -n "$dirty" ]; then
        if [ "${GATE_DIRTY_OK:-}" = 1 ]; then
            echo "WARN  $src has uncommitted changes: the gate tests HEAD ${sha%${sha#????????}}, not them (GATE_DIRTY_OK=1)"
        else
            echo "FAIL  $src has uncommitted changes to tracked files: the gate tests HEAD ${sha%${sha#????????}}, not them (commit them, or GATE_DIRTY_OK=1)"
            echo "$dirty" | head -n 10 | sed 's/^/      /'
            red_exit " dirty tree"
        fi
    fi
    # A pool of checkouts, each with its lock and its target: two sessions'
    # gates run side by side (in one checkout they took turns, each moving it
    # to its sha and rebuilding the other's release and hot prebuild: 219 and
    # 253 s for a 45 s gate). The first free slot is taken; with all busy,
    # the first to free up. GATE_SLOTS=n (3); GATE_DIR=... is one checkout.
    base=$HOME/Dev/gentle-shell-gpui-gate
    slot=""
    if [ -n "${GATE_DIR:-}" ]; then
        here=$GATE_DIR
        exec 9>"$state/gate.lock"
        flock -n 9 || { echo "note  another gate holds $state/gate.lock: waiting (dueño: $(cat "$state/gate.lock.owner" 2>/dev/null || echo desconocido))"; flock 9; }
        lock_own "$state/gate.lock"
    else
        said=""
        while :; do
            i=1
            while [ $i -le "${GATE_SLOTS:-3}" ]; do
                sfx=""; [ $i -gt 1 ] && sfx=-$i
                exec 9>"$state/gate$sfx.lock"
                if flock -n 9; then slot=$sfx; lock_own "$state/gate$sfx.lock"; break 2; fi
                i=$((i + 1))
            done
            if [ -z "$said" ]; then
                held=""
                j=1
                while [ $j -le "${GATE_SLOTS:-3}" ]; do
                    js=""; [ $j -gt 1 ] && js=-$j
                    [ -f "$state/gate$js.lock.owner" ] &&
                        held="$held $(cat "$state/gate$js.lock.owner" 2>/dev/null)"
                    j=$((j + 1))
                done
                echo "note  ${GATE_SLOTS:-3} gates running (every slot's lock is held): waiting${held:+ (dueños:$held)}"
                said=1
            fi
            sleep 1
        done
        here=$base$slot
    fi
    # A slot's own build logs.
    blog=$state/build$slot.log
    plog=$state/hot-prebuild$slot.log
    if [ ! -d "$here" ]; then
        git -C "$src" worktree add -q --detach "$here" "$sha" || { echo "FAIL  worktree add $here"; red_exit " checkout"; }
    fi
    git -C "$here" checkout -q --detach -f "$sha" && git -C "$here" clean -fdq ||
        { echo "FAIL  checkout $sha in $here"; red_exit " checkout"; }
    echo "note  fixed checkout $here at ${sha%${sha#????????}}"
    dir=$here/target
    # A btrfs subvolume, so snapper's hourly snapshots of /home leave it out.
    if [ ! -e "$dir" ]; then btrfs subvolume create "$dir" >/dev/null 2>&1 || mkdir -p "$dir"; fi
    # Seed once: reflink copies keep the mtimes, so cargo reuses what it can.
    main=$(cd "$(git -C "$src" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)
    for p in release hot; do
        [ -e "$dir/$p" ] && continue
        for from in "$base/target" "$src/target" "$main/target"; do
            [ "$from" = "$dir" ] && continue
            [ -d "$from/$p" ] || continue
            mkdir -p "$dir"
            cp -r --reflink=always --preserve=timestamps "$from/$p" "$dir/" &&
                { echo "note  seeded $dir/$p from $from/$p"; break; }
        done
    done
fi

# The hot e2e's builds, ahead and beside the release build (another target dir).
# Only a hot-daily or hot-follow step needs them: this was the critical path
# (hot-daily 9 s without the prebuild, 90-240 s with), and two gates building
# at once made them all 6-7x slower, so the prebuild runs under one lock.
need_pre=""
for st in $(echo "$lanes" | tr , ' '); do
    case ${st%%:*} in hot-daily | hot-follow) need_pre=1 ;; esac
done
[ -n "$need_pre" ] || echo "note  no hot-daily/hot-follow step: no hot prebuild"
if [ -n "$need_pre" ] && [ "${GATE_BUILD_ONLY:-}" != 1 ] && [ -f "$here/zanagsu/e2e-hot-daily.sh" ] && grep -q '^prebuild)' "$here/zanagsu/hot-app.sh"; then
    pre=$dir/hot/pre
    prebuild_lock=$state/prebuild.lock
    # The builds only differ by what goes into them: the same crates,
    # Cargo files, hot-app.sh and rustc as the last prebuild reuse its A,
    # B and salt (still two app builds of other -C metadata and another
    # base: what the e2e check). A gate on a commit that only touched
    # e2e scripts or docs skips the 40-85 s.
    key=$(git -C "$here" rev-parse HEAD:crates HEAD:Cargo.toml HEAD:Cargo.lock HEAD:zanagsu/hot-app.sh 2>/dev/null |
        tr '\n' ' ')$(rustc -V 2>/dev/null)
    # GATE_HERE=1 builds the working tree, not HEAD: dirty, the key
    # (HEAD's trees) says nothing about it, so no reuse and no .key.
    [ "${GATE_HERE:-}" = 1 ] && [ -n "$dirty" ] && key=""
    prebuild_ok() {
        [ -n "$key" ] && [ -f "$pre/A/.ready" ] && [ -f "$pre/B/.ready" ] && [ -f "$pre/salt/.ready" ] &&
            [ "$(cat "$pre/.key" 2>/dev/null)" = "$key" ]
    }
    if prebuild_ok; then
        echo "note  hot prebuild reused ($pre: same crates, Cargo files, hot-app.sh and rustc)"
    else
        # The lock is taken inside the background subshell, so this gate
        # builds its release meanwhile; a second gate waits there and then
        # reuses the .key the first left, if it matches.
        (
            exec 8>"$prebuild_lock"
            flock -n 8 || { echo "note  another gate is prebuilding ($prebuild_lock): waiting"; flock 8; }
            if prebuild_ok; then
                echo "note  hot prebuild reused after waiting ($pre: same crates, Cargo files, hot-app.sh and rustc)"
                exit 0
            fi
            rm -f "$pre/.key" "$pre/A/.ready" "$pre/B/.ready" "$pre/salt/.ready"
            if [ -n "$key" ]; then echo "note  hot prebuild started ($pre, log: $plog)"
            else echo "note  hot prebuild started ($pre, log: $plog; dirty tree under GATE_HERE=1: not reused later)"; fi
            cd "$here" && HOT_PROFILE=hot HOT_LINKER=lld HOT_CRATE_TYPE=cdylib \
                sh zanagsu/hot-app.sh prebuild "$pre" >"$plog" 2>&1 &&
                { [ -z "$key" ] || echo "$key" >"$pre/.key"; }
        ) 9>&- &
        prebuild_pid=$!
        # latency (31 s, response timings) went red beside the prebuild's own
        # builds in the 4 gates after 02:22 that had one, 8/23 against 7/57
        # without: it leaves the lanes and starts once the prebuild is done
        # (below), beside whatever lanes are still running. Waiting for the
        # lanes too was 31 s of an idle machine at the end of every gate on
        # crates/: in the 15:53 run (e57e92c0) B was ready 87 s in and the
        # lanes ended 13 s later.
        after_pre="$after_pre latency"
    fi
    export HOT_A=$pre/A HOT_B=$pre/B HOT_SALT=$pre/salt
fi

build_s=-
if [ -z "${GS_BIN:-}" ] && [ "${GATE_NO_BUILD:-}" != 1 ]; then
    t=$(date +%s)
    # Flags, never CARGO_TARGET_DIR/CARGO_BUILD_JOBS in the environment.
    (cd "$here" && cargo build -q --release --locked -j "${GATE_BUILD_JOBS:-$(nproc)}" --target-dir "$dir" \
        -p gentle-shell-gpui -p claude-direct \
        --config profile.release.incremental=true \
        --config 'profile.release.package.gentle-shell-gpui.opt-level=0' \
        --config 'profile.release.package.gentle-core.opt-level=0' \
        --config 'profile.release.package.gentle-keep.opt-level=0' \
        --config 'profile.release.package.pane-host.opt-level=0' \
        --config 'profile.release.package.pi-rpc.opt-level=0' \
        --config 'profile.release.package.claude-direct.opt-level=3') >"$blog" 2>&1 ||
        { echo "FAIL  build: see $blog"; red_exit " build"; }
    build_s=$(( $(date +%s) - t ))
    echo "ok    build ($build_s s)"
    [ "${GATE_BUILD_ONLY:-}" = 1 ] && exit 0
    GS_BIN=$dir/release/gentle-shell-gpui
fi
GS_BIN=${GS_BIN:-$here/target/dist/gentle-shell-gpui}
[ -x "$GS_BIN" ] || { echo "FAIL: no $GS_BIN"; exit 1; }
export GS_BIN
# The bridge beside it (e2e-latency reads BR, the others BRIDGE_BIN).
BRIDGE_BIN=${BRIDGE_BIN:-$(dirname "$GS_BIN")/gsg-claude-direct}
BR=${BR:-$BRIDGE_BIN}
export BRIDGE_BIN BR
# gentle-shell-gpui in profile zanagsu execs the hot base when
# target/hot-daily/live holds one (exec_hot_base): the e2e would then drive
# the live hot build, not the tree being checked. GSG_HOT=0 keeps them on
# GS_BIN. e2e-hot-daily and e2e-hot-follow unset it themselves and run the
# tree's own hot build (target/hot) in a throwaway copy of the daily layout.
export GSG_HOT=0

# A red e2e keeps its tmp dir (290-420 MB each, on tmpfs): 75 of them filled
# /tmp and the hot e2e then failed for lack of space, and tmpfs is RAM (4 GB
# of them with the machine already swapping made every e2e lose keys). Drop
# those over 30 min old; a step green in the end drops its own (below).
find "${TMPDIR:-/tmp}" -maxdepth 1 -type d -mmin +30 \( -name 'gs-hotf.*' -o -name 'gs-e2e*' -o -name 'gs-draft.*' \
    -o -name 'gs-live.*' -o -name 'gs-chat.*' -o -name 'hot-daily-e2e.*' -o -name 'gate.??????' \) \
    -exec rm -rf {} + 2>/dev/null
# The hot e2e's repo copies (e2e-repo.*, beside the prebuilds) a red run kept.
find "$dir/hot" -maxdepth 1 -type d -mmin +30 -name 'e2e-repo.*' -exec rm -rf {} + 2>/dev/null
run=$(mktemp -d "${TMPDIR:-/tmp}/gate.XXXXXX")
ln -sfn "$run" "${TMPDIR:-/tmp}/gate-last"
# The steps reused from an earlier green (above) get their row as "reused".
for st in $reused; do echo "reused $(grep "^$ckey	$st	" "$greens" | tail -n1 | cut -f4)" >"$run/$st.res"; done
# The $alone steps leave their lanes: they run after them (below). The
# $after_pre ones leave them too, but start once the prebuild is done.
after=""
pre_after=""
kept=""
for lane in $lanes; do
    l=""
    for step in $(echo "$lane" | tr , ' '); do
        if has "$alone" "${step%%:*}"; then after="$after $step"
        elif has "$after_pre" "${step%%:*}"; then pre_after="$pre_after $step"
        else l=${l:+$l,}$step; fi
    done
    [ -n "$l" ] && kept="$kept $l"
done
lanes=$kept
[ "${GATE_JOBS:-}" = 1 ] && lanes=$(echo $lanes | tr ' ' ,)

# One step: runs it, prints its line and leaves "<result> <secs>" in $run/<step>.res.
step() {
    name=${1%%:*}
    arg=""
    case $1 in *:*) arg=${1#*:} ;; esac
    s=$here/zanagsu/e2e-$name.sh
    log=$run/$1.log
    rm -f "$run/$1.res"
    if [ ! -f "$s" ]; then
        if has "$optional" "$name"; then
            echo "SKIP  $1: no zanagsu/e2e-$name.sh in this tree (comes with its branch)"; echo "skip 0" >"$run/$1.res"
        else
            echo "FAIL  $1: no $s"; echo "FAIL 0" >"$run/$1.res"
        fi
        return
    fi
    pre=""
    has "$niced" "$name" && pre="nice -n 10"
    # e2e-hot-follow takes its group in the environment, the others as $1.
    [ "$name" = hot-follow ] && [ -n "$arg" ] && { pre="$pre env HOT_FOLLOW_GROUP=$arg"; arg=""; }
    # Typing e2e: real GPU even when the rest runs on lavapipe/pixman (see gpu_e2e above).
    has "$gpu_e2e" "$name" && pre="$pre env -u VK_ICD_FILENAMES -u VK_DRIVER_FILES -u WLR_RENDERER"
    t=$(date +%s)
    # 9>&-: a daemon an e2e leaves behind must not keep holding the gate lock.
    if $pre sh "$s" $arg >"$log" 2>&1 9>&- 8>&- 7>&-; then
        echo "ok $(( $(date +%s) - t ))" >"$run/$1.res"
        echo "ok    $1 ($(( $(date +%s) - t )) s)"
    else
        echo "FAIL $(( $(date +%s) - t ))" >"$run/$1.res"
        echo "FAIL  $1 ($(( $(date +%s) - t )) s): $(grep -m1 '^FAIL' "$log" || tail -n1 "$log")"
        echo "      log: $log"
    fi
}

# How many lanes at once. With the machine free, all of them; with other
# builds or sessions already on the CPUs, fewer (the e2e that drive a real
# Claude Code or type into a window lose keys and time out when 14 lanes
# fight a loaded machine: draft, hot-follow, live). GATE_PAR=<n> fixes it.
n_lanes=$(echo $lanes | wc -w)
cpus=$(nproc)
# CPUs busy right now, from /proc/stat over half a second (the load average
# still counts the gate that ended a minute ago and held the next one to 4).
busy() { awk '/^cpu /{print $2+$3+$4+$7+$8, $5+$6}' /proc/stat; }
b0=$(busy); sleep 0.5; b1=$(busy)
load=$(echo "$b0 $b1" | awk -v c="$cpus" '{w=$3-$1; i=$4-$2; t=w+i; print (t > 0) ? int(c*w/t + 0.5) : 0}')
# Free machine: 3/4 of the CPUs in lanes (was half), not one lane per CPU. Each lane is a
# headless sway + zterm + desktop + a real Claude Code: 12 at once on 12 CPUs
# had 7 of 12 steps red on the first try (keys pressed twice, latency 471 ms,
# live text frozen 725 ms) and 117 s of retries (194 s in all); 6 at once on
# the same sha, 2 red and 40 s of retries (120 s in all), the lanes the same 80 s.
# 05/12, with sync split in a/b and the onboarding modal fixed (it ate the keys
# of chat-media and draft:a): 9 at once, 13 lanes in 55 s and 0 red; 6 at once
# 78 s; 13 at once a latency 226 ms > 200 and a stuck turn (110 s). So 3/4.
par=${GATE_PAR:-}
if [ -z "$par" ]; then
    par=$(( cpus * 3 / 4 ))
    [ "$par" -lt 4 ] && par=4
    if [ "$load" -gt 3 ]; then
        p2=$(( n_lanes * (cpus - load) / cpus ))
        [ "$p2" -lt 4 ] && p2=4
        [ "$p2" -lt "$par" ] && par=$p2
    fi
fi
[ "$par" -gt "$n_lanes" ] && par=$n_lanes
[ "$par" -lt 1 ] && par=1
[ "$par" -lt "$n_lanes" ] && echo "note  $load of $cpus CPUs busy: $par of $n_lanes lanes at once"
# One lock file per slot, shared by every gate on the machine (fd 8): a lane
# holds one while it runs. Two gates at once share the $par slots instead of
# running 15 lanes each (both measured a free machine at the start, ran 30
# lanes and retried 4-6 red ones alone: 250-280 s each).
mkdir -p "$state/lanes"
# The e2e of two gates share two slots on the machine (fd 7, like the lanes
# below: e2e.lock and e2e-2.lock, the first free one wins). On the real GPU
# only one: side by side, even sharing the lane slots, each gate had 3-8 steps
# red (keys lost, 250 ms limits) and retried them: 215-309 s each, against
# 45 s + 45 s in a row. On software Vulkan/pixman the e2e are not on the
# desktop's GPU any more, so two gates' lanes can overlap: what one e2e shares
# with another is already per-e2e (its own headless sway and XDG_RUNTIME_DIR,
# its own zterm, its own mktemp data dirs); only the CPU, the lane slots (fd 8)
# and the hot prebuild (its own lock) are shared, and `par` already drops the
# lanes when the machine is busy.
e2e_slots=1
if [ "${GATE_GPU-}" != 1 ] && { [ -n "${VK_ICD_FILENAMES-}" ] || [ "${WLR_RENDERER-}" = pixman ]; }; then e2e_slots=2; fi
tw=""
i=1
while :; do
    e2e_lock=$state/e2e.lock
    [ $i -gt 1 ] && e2e_lock=$state/e2e-$i.lock
    exec 7>"$e2e_lock"
    flock -n 7 && break
    i=$((i + 1))
    if [ $i -gt "$e2e_slots" ]; then
        i=1
        # Only when no slot is free at all (a free second slot is no wait).
        if [ -z "$tw" ]; then
            tw=$(date +%s)
            held=""
            j=1
            while [ $j -le "$e2e_slots" ]; do
                js=""; [ $j -gt 1 ] && js="-$j"
                [ -f "$state/e2e$js.lock.owner" ] &&
                    held="$held $(cat "$state/e2e$js.lock.owner" 2>/dev/null)"
                j=$((j + 1))
            done
            echo "note  another gate is running its e2e (every slot is held): waiting for it${held:+ (dueños:$held)}"
        fi
        sleep 0.3
    fi
done
[ -n "$tw" ] && echo "note  waited $(( $(date +%s) - tw )) s"
lock_own "$e2e_lock"
for lane in $lanes; do
    (
        # Its own owners list: this subshell removes only the lane lock's .owner.
        owners=""
        trap 'for o in $owners; do rm -f "$o"; done' EXIT
        i=1
        while :; do
            exec 8>"$state/lanes/$i.lock"
            flock -n 8 && break
            i=$((i + 1))
            [ $i -gt "$par" ] && { i=1; sleep 0.3; }
        done
        lock_own "$state/lanes/$i.lock"
        for st in $(echo "$lane" | tr , ' '); do step "$st"; done
        rm -f "$state/lanes/$i.lock.owner"
    ) &
done
# A step left the lanes because of the prebuild: its builds end first (the
# prebuild is not a child of this shell, so wait for its last .ready instead;
# a red one leaves none and its process going away ends the wait too). The
# lanes that need it wait for the same .ready, so waiting here hurries nobody.
if [ -n "$prebuild_pid" ]; then
    while kill -0 "$prebuild_pid" 2>/dev/null && [ ! -f "$pre/salt/.ready" ]; do sleep 1; done
    prebuild_pid=""
fi
# $after_pre (latency while a prebuild ran): beside the lanes that remain, not
# after them. Its output goes to a file so the lines of two steps never mix.
for st in $pre_after; do
    echo "note  $st: beside the lanes, once the prebuild is done"
    step "$st" >"$run/$st.out" 2>&1 &
done
wait
for st in $pre_after; do cat "$run/$st.out" 2>/dev/null; done
for st in $after; do
    echo "note  $st: after the lanes, alone"
    step "$st"
done

# res STEP: sets r and s from $run/STEP.res. No .res (its lane died before
# the step wrote it) is a FAIL, never the previous step's r and s.
res() {
    r=""; s=""
    [ -f "$run/$1.res" ] && read -r r s <"$run/$1.res"
    [ -n "$r" ] || { r=nores; s=-; }
}

# Retries: any red step once more after every lane is done. A step red only
# beside the others (latency's timings, a key lost under load) is green on
# its retry and the table says so. Two or more red: first one round together,
# at most GATE_RETRY_PAR (4) at once instead of 15 lanes, which turns most of
# them green (they were 5-7 per full gate on 04/12, 30 s each one by one:
# 150-183 s of the 204-241 s); what is still red then gets its retry alone,
# as before. A single red step goes straight to its retry alone. A real
# regression is red every time. GATE_NO_RETRY=1 keeps the first result.
t_lanes=$(date +%s)
reds=""
for st in $order; do
    [ "${GATE_NO_RETRY:-}" = 1 ] && break
    res "$st"
    [ "$r" = ok ] || [ "$r" = skip ] || [ "$r" = reused ] && continue
    reds="$reds $st"
done
rpar=${GATE_RETRY_PAR:-4}
if [ "$(echo $reds | wc -w)" -gt 1 ] && [ "$rpar" -gt 1 ]; then
    echo "note  red:$reds: one retry together ($rpar at once), after the lanes"
    for st in $reds; do
        mv "$run/$st.log" "$run/$st.first.log"
        (
            i=1
            while :; do
                exec 6>"$run/retry-$i.lock"
                flock -n 6 && break
                i=$((i + 1))
                [ $i -gt "$rpar" ] && { i=1; sleep 0.3; }
            done
            step "$st"
        ) &
    done
    wait
    still=""
    for st in $reds; do
        res "$st"
        if [ "$r" = ok ]; then echo "retry $s" >"$run/$st.res"; else still="$still $st"; mv "$run/$st.log" "$run/$st.retry1.log"; fi
    done
    reds=$still
fi
for st in $reds; do
    [ -f "$run/$st.first.log" ] || mv "$run/$st.log" "$run/$st.first.log"
    echo "note  $st red: one retry alone, after the lanes"
    step "$st"
    res "$st"
    [ "$r" = ok ] && echo "retry $s" >"$run/$st.res"
done
echo "note  lanes $(( t_lanes - t0 )) s, retries $(( $(date +%s) - t_lanes )) s"

total=$(( $(date +%s) - t0 ))
red=""
skipped=""
cols=""
echo "---- gate ${sha%${sha#????????}}: build $build_s s, total $total s (logs: $run)"
for st in $order; do
    res "$st"
    case $r in
    ok) txt="ok" ;;
    retry) txt="ok (reintento a solas)" ;;
    reused) txt="ok (reusado)" ;;
    skip) txt="SKIP"; skipped="$skipped $st" ;;
    nores) txt="FAIL (no .res: lane died)"; red="$red $st" ;;
    *) txt="FAIL"; red="$red $st" ;;
    esac
    printf '%-14s %-24s %s s\n' "$st" "$txt" "$s"
    # The e2e's notes (a warm-up that took retries, ...) under its row; not
    # rustc's panic hint (a CLI's broken pipe in hot-daily prints one).
    grep -a '^note:' "$run/$st.log" 2>/dev/null | grep -v 'RUST_BACKTRACE' | sed 's/^/               /'
    cols="$cols $st=$r:$s"
    # A step green on this run is green for this key (reuse, above); a skipped one
    # (load) is not: the next gate runs it.
    case $r in ok | retry) [ -z "$ckey" ] || printf "%s\t%s\t%s\t%s\t%s\t%s\t%s\n" "$ckey" "$st" "$r" "$s" "$(date "+%F %T") $short" "$rama" "$sid" >>"$greens" ;; esac
    # The tmp dir a red first run kept, once its retry is green.
    case $r in ok | retry)
        for k in $(sed -n 's/^kept: //p' "$run/$st.first.log" "$run/$st.retry1.log" "$run/$st.log" 2>/dev/null); do
            case $k in "${TMPDIR:-/tmp}"/gs-*.* | "${TMPDIR:-/tmp}"/hot-daily-e2e.* | "$dir"/hot/e2e-repo.*) rm -rf "$k" ;; esac
        done ;;
    esac
done
result=green
[ -n "$red" ] && result=red
printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$(date '+%F %T')" "${sha%${sha#????????}}" \
    "$( [ "${GATE_HERE:-}" = 1 ] && echo here || echo fixed )" "${GATE_JOBS:-lanes}" \
    "$build_s" "$total" "$result" "${cols# }" >>"$state/times.tsv"
[ -n "$red" ] || write_result green
[ -z "$red" ] || red_exit "$red"
if [ -n "$skipped" ]; then echo "gate: green, SKIPPED:$skipped"; else echo "gate: green"; fi
