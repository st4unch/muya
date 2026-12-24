#!/usr/bin/env bash
# Builds tools/classic-vault from classic Muya's own credstore, as it was before the code moved into muya-core.
#   native/scripts/build-classic-vault.sh
# Every way to end up without that source stops here: a helper built from nothing would prove nothing.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
TOOL=$HERE/../tools/classic-vault
SOURCE=1108e21   # published, so every checkout has it
die() { echo "classic-vault: $*" >&2; exit 1; }

git -C "$ROOT" merge-base --is-ancestor "$SOURCE" origin/main || die "commit $SOURCE is not part of origin/main here (git fetch origin)"
SRC=$(git -C "$ROOT" show "$SOURCE:src-tauri/src/credstore.rs") || die "no classic credstore in commit $SOURCE"
grep -q 'fn credstore_unlock' <<<"$SRC" || die "the classic credstore of commit $SOURCE is empty or another file"
grep -v '^#\[tauri::command\]' <<<"$SRC" | sed -e 's/use tauri::/use crate::tauri::/' -e 's/app: tauri::AppHandle/app: crate::tauri::AppHandle/' > "$TOOL/src/old_credstore.rs"
(cd "$TOOL" && cargo build --quiet) || die "could not build the helper"
