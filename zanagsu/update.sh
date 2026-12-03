#!/bin/sh
# zanagsu: bring upstream's latest main under the zanagsu patches and rebuild.
# Never pushes. On a rebase conflict, a failed build or a red gate the
# previous desktop stays and notify-send says what broke.
#
# The gate (zanagsu/gate.sh, every app e2e, ~5 min, outside the sandbox) runs
# on the new build before anything reaches the live desktop: a rebase git
# merged without a word can undo a zanagsu fix. UPDATE_SKIP_GATE=1 installs
# without it (the gate itself broken, an urgent upstream fix), and says so.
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
# The daily desktop's hot mode (ZANAGSU.md, patch 16): base + app built in
# target/hot-daily, then target/dist. Only when both built does anything
# reach what the running desktop watches (target/hot-daily/live); a failed
# dist build leaves target/dist as it was and installs no hot build either.
if ! HOT_DAILY=1 HOT_LINKER=${HOT_LINKER:-lld} sh zanagsu/hot-app.sh; then
  git reset -q --hard "$old"
  fail "hot build failed on $(git rev-parse --short origin/main); branch back to ${old%${old#???????}}, previous desktop kept"
fi
# A failed cargo build leaves target/dist's binary as it was.
if ! cargo build --profile dist --locked -p gentle-shell-gpui; then
  git reset -q --hard "$old"
  fail "build failed on $(git rev-parse --short origin/main); branch back to ${old%${old#???????}}, previous binary kept"
fi
# The claude profile's bridge, under the name the profile spawns, built
# before the gate (its e2e run it) and the install (app and bridge land
# together). Optional: a checkout without the crate just says so.
bridge() {
  [ -f crates/claude-direct/Cargo.toml ] || { echo "update.sh: no crates/claude-direct, the claude profile has no bridge"; return 0; }
  if ! cargo build --profile dist --locked -p claude-direct; then
    echo "update.sh: claude-direct failed to build; previous bridge kept" >&2
    return 0
  fi
  dst=target/dist/gsg-claude-direct
  src=$dst
  [ -f "$src" ] || src=target/dist/claude-direct
  if [ -f "$src" ]; then
    [ "$src" = "$dst" ] || cp "$src" "$dst"
    echo "update.sh: built $dst"
  else
    echo "update.sh: claude-direct built no binary; the claude profile has none" >&2
  fi
}
bridge
if [ "${UPDATE_SKIP_GATE:-}" = 1 ]; then
  echo "update.sh: UPDATE_SKIP_GATE=1: installing without the gate" >&2
  command -v notify-send >/dev/null && notify-send "gentle-shell-gpui (zanagsu)" "update without the gate (UPDATE_SKIP_GATE=1)"
elif ! GS_BIN="$PWD/target/dist/gentle-shell-gpui" sh zanagsu/gate.sh; then
  # target/dist already holds the new binaries (the live desktop launches
  # its bridge from there): build the previous tree's back.
  git reset -q --hard "$old"
  cargo build --profile dist --locked -p gentle-shell-gpui || echo "update.sh: could not rebuild the previous target/dist" >&2
  bridge
  fail "gate RED on $(git rev-parse --short origin/main) (logs: ${TMPDIR:-/tmp}/gate-*.log); branch back to ${old%${old#???????}}, nothing installed"
fi
HOT_DAILY=1 sh zanagsu/hot-app.sh install || fail "could not install target/hot-daily/live"
back
echo "update.sh: built target/dist/gentle-shell-gpui on $(git rev-parse --short origin/main)"
