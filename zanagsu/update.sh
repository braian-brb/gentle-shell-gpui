#!/bin/sh
# zanagsu: bring upstream's latest main into the zanagsu patches. Never pushes.
#
# zanagsu is a merge history, so this does not rebase: it merges origin/main
# into its own branch, zanagsu-upstream-<sha>, in its own worktree
# (zanagsu/wt.sh), checks that it builds and merges that branch into zanagsu
# in the main checkout (a fast-forward unless zanagsu moved). The post-merge
# hook there (zanagsu.dots claude/integra/vivo.sh) installs the new live
# desktop and runs the gate in the background; a red gate is a desktop notice.
#
# On a conflict the worktree is left mid-merge: resolve there (ZANAGSU.md,
# "Updating"), commit, and run this again: it picks the branch up where it is.
# Outside the sandbox (fetch, wt.sh, the hook's build).
set -u
cd "$(dirname "$0")/.." || exit 1
UPSTREAM=https://github.com/Gentleman-Programming/gentle-shell-gpui.git

fail() {
  echo "update.sh: $1" >&2
  command -v notify-send >/dev/null && notify-send "gentle-shell-gpui (zanagsu)" "$1"
  exit 1
}

# https without the user's insteadOf (the sandbox may hide ~/.ssh).
GIT_CONFIG_GLOBAL=/dev/null git fetch "$UPSTREAM" main:refs/remotes/origin/main ||
  fail "git fetch failed"
up=$(git rev-parse --short=8 origin/main)
if git merge-base --is-ancestor origin/main refs/heads/zanagsu; then
  echo "update.sh: zanagsu already has origin/main ($up)"
  exit 0
fi
name=upstream-$up
branch=zanagsu-$name
dir=$(git rev-parse --path-format=absolute --git-common-dir)
dir=$(dirname "$dir")-wt/$name
if [ ! -d "$dir" ]; then
  git show-ref -q --verify "refs/heads/$branch" || git branch "$branch" refs/heads/zanagsu ||
    fail "can't create $branch"
  sh zanagsu/wt.sh "$name" "$branch" || fail "wt.sh failed for $branch"
fi
cd "$dir" || fail "no worktree at $dir"
# The backup: zanagsu as it was before this upstream.
git tag -f "pre-update-main-$up" refs/heads/zanagsu >/dev/null
if [ -e "$(git rev-parse --git-path MERGE_HEAD)" ]; then
  fail "$dir is still mid-merge: resolve, commit, run again"
fi
if ! git merge-base --is-ancestor origin/main HEAD; then
  if ! git merge --no-edit -m "merge: upstream main $up" origin/main; then
    fail "merge conflicts in $dir ($(git diff --name-only --diff-filter=U | wc -l) files); resolve there, commit, run again"
  fi
fi
cargo build --locked -p gentle-shell-gpui || fail "$branch does not build ($dir)"
main=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
[ "$(git -C "$main" branch --show-current)" = zanagsu ] || fail "$main is not on zanagsu"
git -C "$main" merge --no-edit "$branch" || fail "merging $branch into zanagsu failed in $main"
echo "update.sh: $branch merged into zanagsu; the live desktop builds in the background (vivo.sh ver)"
