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
# They come from the main checkout, else the worktree that built the first one last
# (newest target/<profile>/.fingerprint), or from WT_FROM=DIR. A profile the
# worktree already has is left alone. WT_PROFILES lists them (default
# "debug dist"; hot, hot-daily and gate are big and per-run: not copied).
# `git worktree add` writes .git/worktrees: outside Claude Code's sandbox.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
profiles=${WT_PROFILES:-debug dist}

# Prints $1 if its target/$2 can seed $dst: built, not building right now
# (its lock would hold the copy for minutes), same Cargo.lock.
usable() {
    if [ "$1" = "$dst" ] || [ ! -d "$1/target/$2/.fingerprint" ]; then return; fi
    l="$1/target/$2/.cargo-build-lock"
    if [ -f "$l" ] && ! flock -n -s "$l" true; then return; fi
    if cmp -s "$1/Cargo.lock" "$dst/Cargo.lock"; then echo "$1"; fi
}

# The usable worktree whose target/$1 was built last.
warmest() {
    best=0 out=""
    for w in $(git -C "$dst" worktree list --porcelain | sed -n 's/^worktree //p'); do
        if [ -z "$(usable "$w" "$1")" ]; then continue; fi
        t=$(stat -c %Y "$w/target/$1/.fingerprint")
        if [ "$t" -gt "$best" ]; then best=$t out=$w; fi
    done
    echo "$out"
}

seed() {
    dst=$(cd "$1" && pwd)
    first=${profiles%% *}
    # The main checkout first: a worktree on another branch may have built
    # other features or crates (one cost 20+ deps); then the warmest.
    src=${WT_FROM:-$(usable "$(git -C "$dst" worktree list --porcelain | sed -n "1s/^worktree //p")" "$first")}
    src=${src:-$(warmest "$first")}
    if [ -z "$src" ]; then echo "wt: no warm target/$first to copy"; return; fi
    src=$(cd "$src" && pwd)
    t0=$(date +%s)
    # Its own btrfs subvolume: snapper snapshots /home every hour and a
    # snapshot stops there, so a deleted target is freed at once (not a week
    # later, when the last snapshot holding it expires).
    if [ ! -e "$dst/target" ]; then btrfs subvolume create "$dst/target" >/dev/null 2>&1 || mkdir -p "$dst/target"; fi
    for p in $profiles; do
        if [ -e "$dst/target/$p" ]; then echo "wt: target/$p already there, kept"; continue; fi
        # A profile the source lacks comes from where it was built last (its
        # workspace crates rebuild once: the mtimes follow the source's).
        from=$src
        if [ ! -d "$from/target/$p" ]; then from=$(warmest "$p"); fi
        if [ -z "$from" ]; then echo "wt: no warm target/$p to copy"; continue; fi
        # Under cargo's build lock: not halfway through someone's build.
        tmp="$dst/target/.seed-$p" lock="$from/target/$p/.cargo-build-lock"
        rm -rf "$tmp"
        if [ -f "$lock" ]; then
            flock -s -w 300 "$lock" cp -a --reflink=always "$from/target/$p" "$tmp"
        else
            cp -a --reflink=always "$from/target/$p" "$tmp"
        fi
        mv "$tmp" "$dst/target/$p"
        echo "wt: target/$p from $from"
    done
    # Cargo rebuilds a workspace crate whose files are newer than its last
    # build, and a fresh checkout makes them all newer: a file identical to
    # the source's takes the source's mtime, one that differs keeps its own.
    (cd "$dst" && git ls-files -z | S=$src xargs -0 sh -c \
        'for f; do [ -f "$S/$f" ] && cmp -s "$S/$f" "$f" && touch -h -r "$S/$f" "$f"; done; true' sh)
    echo "wt: seeded from $src ($(($(date +%s) - t0)) s)"
    # rustc's incremental cache doesn't survive the move to another folder:
    # the first edit would rebuild the app crate in ~30 s instead of ~5 s
    # (and the first cargo test its test build in ~30 s more).
    # A background build and test build (nice 10, cargo's lock
    # orders it with yours) pays that now. WT_WARM=0 skips it.
    if [ "${WT_WARM:-1}" = 1 ] && [ -d "$dst/target/debug" ]; then
        (cd "$dst" && for f in crates/*/src/lib.rs crates/*/src/main.rs; do
            if [ -f "$f" ]; then touch "$f"; fi
        done
        setsid nohup sh -c "cargo build -q --locked -p gentle-shell-gpui && cargo test -q --locked -p gentle-shell-gpui --lib --no-run" >target/.wt-warm.log 2>&1 &)
        echo "wt: warming target/debug in the background (target/.wt-warm.log)"
    fi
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
