#!/bin/sh
# zanagsu: bring upstream's latest main under the zanagsu patches and rebuild.
# Never pushes. On a rebase conflict or a failed build the previous binary
# stays and notify-send says what broke.
set -u
cd "$(dirname "$0")/.." || exit 1
UPSTREAM=https://github.com/Gentleman-Programming/gentle-shell-gpui.git

back() {
  [ -n "${start:-}" ] && git checkout -q "$start" 2>/dev/null
  return 0
}

fail() {
  back
  echo "update.sh: $1" >&2
  command -v notify-send >/dev/null && notify-send "gentle-shell-gpui (zanagsu)" "$1"
  exit 1
}

[ -z "$(git status --porcelain --untracked-files=no)" ] || fail "uncommitted changes; nothing done"
# Where to come back to: the branch, or the commit when detached.
start=$(git symbolic-ref -q --short HEAD || git rev-parse HEAD)
# https without the user's insteadOf (the sandbox may hide ~/.ssh).
GIT_CONFIG_GLOBAL=/dev/null git fetch "$UPSTREAM" main:refs/remotes/origin/main ||
  fail "git fetch failed"
git switch -q zanagsu || fail "can't switch to the zanagsu branch"
old=$(git rev-parse HEAD)
if ! git rebase origin/main; then
  stuck=$(git log -1 --format='%h %s' REBASE_HEAD 2>/dev/null)
  git rebase --abort
  fail "rebase conflict at ${stuck:-?}; aborted, previous binary kept"
fi
if ! cargo build --profile dist --locked -p gentle-shell-gpui; then
  git reset -q --hard "$old"
  fail "build failed on $(git rev-parse --short origin/main); branch back to ${old%${old#???????}}, previous binary kept"
fi
back
echo "update.sh: built target/dist/gentle-shell-gpui on $(git rev-parse --short origin/main)"
