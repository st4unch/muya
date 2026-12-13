#!/usr/bin/env bash
# Builds the release muyad + muya-ptyd of an older commit or tag into a directory, for the checks that compare against or
# start from an older release (no signing, nothing is installed):
#   verify-mcp-gateway.sh step 13       the BASE release daemons       -> native/target/base-bin        (ref ce8c3b9)
#   verify-update-keeps-sessions.sh     the v5.0.12 daemons (protocol 1.3) -> native/target/old-bin-v5.0.12
#   build-daemons-at.sh <git-ref> <out-dir>
# The ref is checked out in a throwaway `git worktree` (the working tree is never touched) and built with its own target
# directory under native/target/daemons-at/<sha>, so a second call for the same ref only copies. The worktree is removed at the end.
set -euo pipefail
REF=${1:?usage: build-daemons-at.sh <git-ref> <out-dir>}
OUT=${2:?usage: build-daemons-at.sh <git-ref> <out-dir>}
NATIVE=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
ROOT=$(git -C "$NATIVE" rev-parse --show-toplevel)
SHA=$(git -C "$ROOT" rev-parse --verify "$REF^{commit}") || { echo "build-daemons-at: unknown git ref '$REF'" >&2; exit 1; }
TARGET=$NATIVE/target/daemons-at/${SHA:0:12}
mkdir -p "$OUT" "$NATIVE/target/daemons-at"
if [ -x "$TARGET/release/muyad" ] && [ -x "$TARGET/release/muya-ptyd" ]; then
  cp "$TARGET/release/muyad" "$TARGET/release/muya-ptyd" "$OUT/"; echo "build-daemons-at: $REF (${SHA:0:12}) reused from $TARGET"; exit 0
fi
WT=$(mktemp -d /tmp/muya-daemons-at.XXXXXX)
cleanup() { git -C "$ROOT" worktree remove --force "$WT/src" >/dev/null 2>&1 || true; rm -rf "$WT"; }
trap cleanup EXIT
git -C "$ROOT" worktree add --detach "$WT/src" "$SHA" >/dev/null
# The prebuilt sidecar is gitignored and the workspace build needs it (CLAUDE.md): take it from this checkout.
SIDE=src-tauri/binaries/muya-ssh-mcp-aarch64-apple-darwin
for src in "$ROOT/$SIDE" "$(git -C "$ROOT" worktree list --porcelain | sed -n 's/^worktree //p' | head -1)/$SIDE"; do
  if [ -f "$src" ]; then mkdir -p "$WT/src/src-tauri/binaries"; cp "$src" "$WT/src/$SIDE"; break; fi
done
[ -f "$WT/src/$SIDE" ] || { echo "build-daemons-at: $SIDE is missing in this checkout and in the main one; build it first (cargo build --bin muya-ssh-mcp in src-tauri)" >&2; exit 1; }
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1 || true
echo "build-daemons-at: building $REF (${SHA:0:12}) release muyad + muya-ptyd ..."
(cd "$WT/src/native" && CARGO_TARGET_DIR="$TARGET" cargo build --release -p muyad -p muya-ptyd >"$WT/build.log" 2>&1) || { tail -20 "$WT/build.log" >&2; echo "build-daemons-at: the build of $REF failed" >&2; exit 1; }
cp "$TARGET/release/muyad" "$TARGET/release/muya-ptyd" "$OUT/"
echo "build-daemons-at: $REF (${SHA:0:12}) -> $OUT"
