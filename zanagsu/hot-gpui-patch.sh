#!/bin/sh
# zanagsu: builds the patched gpui-pre that crates/hot uses (hot mode).
# Copies gpui-pre 0.3.11 from the cargo registry to crates/hot/target/gpui-pre
# (ignored by git) and applies zanagsu/hot-gpui.patch. crates/hot/Cargo.toml has
# `[patch.crates-io] gpui-pre = { path = "target/gpui-pre" }`; the root
# workspace (the daily build of the app) never sees it.
#
#   sh zanagsu/hot-gpui-patch.sh   (idempotent: redoes the copy when the patch changes)
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
patch=$here/zanagsu/hot-gpui.patch
dst=$here/crates/hot/target/gpui-pre
stamp=$dst/.zanagsu-hot-patch
sum=$(sha256sum "$patch" | cut -d' ' -f1)
if [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$sum" ]; then
    exit 0
fi
src=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/gpui-pre-0.3.11 2>/dev/null | head -n1)
if [ -z "$src" ]; then
    # Not downloaded yet: let cargo fetch it through the root workspace.
    (cd "$here" && cargo fetch -q)
    src=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/gpui-pre-0.3.11 | head -n1)
fi
rm -rf "$dst"
mkdir -p "$(dirname "$dst")"
cp -r "$src" "$dst"
(cd "$dst" && patch -s -p1 <"$patch")
echo "$sum" >"$stamp"
echo "hot-gpui-patch: $dst = gpui-pre 0.3.11 + $(basename "$patch")"
