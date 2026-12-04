#!/bin/sh
# zanagsu: a worktree that builds warm. A new worktree compiled its ~900
# deps from zero (about 3 min, every time); on btrfs a reflink copy of a warm
# target/<profile> takes seconds and shares the disk, and cargo then
# rebuilds only what differs (fingerprints don't depend on the folder).
#
#   sh zanagsu/wt.sh NAME [BRANCH] [BASE]   new worktree ~/Dev/gentle-shell-gpui-wt/NAME
#       on a new BRANCH (default zanagsu-NAME) from BASE (default zanagsu),
#       seeded. An existing BRANCH is checked out instead.
#   sh zanagsu/wt.sh seed [DIR]             seed an existing worktree (default: here)
#
# Each profile comes from the worktree of this repo that built it last
# (newest target/<profile>/.fingerprint), or from WT_FROM=DIR. A profile the
# worktree already has is left alone. WT_PROFILES lists them (default
# "debug dist"; hot, hot-daily and gate are big and per-run: not copied).
# `git worktree add` writes .git/worktrees: outside Claude Code's sandbox.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
profiles=${WT_PROFILES:-debug dist}

seed() {
    dst=$(cd "$1" && pwd)
    mkdir -p "$dst/target"
    for p in $profiles; do
        if [ -e "$dst/target/$p" ]; then
            echo "wt: target/$p already there, kept"
            continue
        fi
        src=${WT_FROM:-}
        if [ -z "$src" ]; then
            best=0
            for w in $(git -C "$dst" worktree list --porcelain | sed -n 's/^worktree //p'); do
                if [ "$w" = "$dst" ]; then continue; fi
                f="$w/target/$p/.fingerprint"
                if [ ! -d "$f" ]; then continue; fi
                t=$(stat -c %Y "$f")
                if [ "$t" -gt "$best" ]; then best=$t src=$w; fi
            done
        fi
        if [ -z "$src" ] || [ ! -d "$src/target/$p" ]; then
            echo "wt: no warm target/$p to copy"
            continue
        fi
        t0=$(date +%s)
        # Under cargo's build lock: not halfway through someone's build.
        tmp="$dst/target/.seed-$p"
        rm -rf "$tmp"
        flock -s -w 300 "$src/target/$p/.cargo-build-lock" \
            cp -a --reflink=always "$src/target/$p" "$tmp"
        mv "$tmp" "$dst/target/$p"
        echo "wt: target/$p from $src ($(($(date +%s) - t0)) s)"
    done
}

case "${1:-}" in
"" | -h | --help) sed -n '2,16p' "$0"; exit 0 ;;
seed) seed "${2:-.}" ;;
*)
    name=$1 branch=${2:-zanagsu-$1} base=${3:-zanagsu}
    main=$(git -C "$here" worktree list --porcelain | sed -n '1s/^worktree //p')
    dir="$(dirname "$main")/gentle-shell-gpui-wt/$name"
    if git -C "$here" show-ref -q --verify "refs/heads/$branch"; then
        git -C "$here" worktree add -q "$dir" "$branch"
    else
        git -C "$here" worktree add -q -b "$branch" "$dir" "$base"
    fi
    seed "$dir"
    echo "$dir"
    ;;
esac
