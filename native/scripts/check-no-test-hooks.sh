#!/usr/bin/env bash
# check-no-test-hooks.sh <Muya.app | binary>...: fails on a MUYA_TEST_* switch or a test-hooks-only debug RPC (D11, AC58).
# A bundle must hold muyad, muya-ptyd and MuyaNative, so one missing a daemon cannot pass with nothing to scan.
set -euo pipefail
PATTERN='(MUYA_TEST_|debug\.history|debug\.updater_exit|folder-access-)'
die() { printf 'check-no-test-hooks: %s\n' "$*" >&2; exit 1; }
[ $# -gt 0 ] || die "usage: check-no-test-hooks.sh <Muya.app | binary>..."

BINS=()
for arg in "$@"; do
  if [ -d "$arg" ]; then
    for need in muyad muya-ptyd MuyaNative; do
      [ -f "$arg/Contents/MacOS/$need" ] || die "$arg has no Contents/MacOS/$need"
    done
    while IFS= read -r f; do BINS+=("$f"); done < <(find "$arg/Contents/MacOS" "$arg/Contents/Helpers" -type f -perm -u+x 2>/dev/null | sort)
  elif [ -f "$arg" ]; then
    BINS+=("$arg")
  else
    die "not found: $arg"
  fi
done

SCRATCH=$(mktemp -d); trap 'rm -rf "$SCRATCH"' EXIT
bad=0
for f in "${BINS[@]}"; do
  # strings writes to a file first: a failure inside a pipeline would read as "no hook found".
  strings -a "$f" > "$SCRATCH/s" || die "strings failed on $f"
  rc=0; grep -Eo "$PATTERN[A-Za-z0-9_]*" "$SCRATCH/s" | sort -u > "$SCRATCH/hits" || rc=$?
  [ "$rc" -le 1 ] || die "grep failed on $f"
  if [ -s "$SCRATCH/hits" ]; then
    printf 'check-no-test-hooks: %s carries test hooks:\n' "$f" >&2
    sed 's/^/    /' "$SCRATCH/hits" | head -10 >&2
    bad=1
  fi
done
[ "$bad" = 0 ] || die "test hooks found; this is a test build, not a release build"
printf 'check-no-test-hooks: %d binaries clean\n' "${#BINS[@]}"
