#!/usr/bin/env bash
# muya-verify: gui
# Does any text land ON TOP of other text, or get cut off? The accessibility audit proves every control has a
# NAME; it never looks at WHERE that name lands. This walks every page of the running app at several window
# sizes, in dark and light, and asks the app itself to measure its labels (debug hook `text-audit`, Sources/
# App/LayoutAudit.swift):
#   overlaps  two labels sharing more than a hairline of space      -> FAIL
#   clipped   a label with less room than its own text needs        -> FAIL
#   cut       a single line that ends in "…" because it may         -> reported, not a failure
# Runs on the MOCK stack, so the list, files and footer are full of fixture content instead of an empty app.
# ~2 min. Own throwaway stack; stops it however it ends.
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-text.XXXXXX); export TMPDIR=$WORK
trap './run-mock.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
./run-mock.sh start >/dev/null || exit 1
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock"; }
for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
fails=0; cuts=0

audit() { # <label> [settings]
  local out n ov cl ct
  out=$(dbg "text-audit ${2:-}")
  n=$(printf '%s\n' "$out" | head -1)
  ov=$(printf '%s\n' "$n" | tr ' ' '\n' | sed -n 's/^overlaps=//p')
  cl=$(printf '%s\n' "$n" | tr ' ' '\n' | sed -n 's/^clipped=//p')
  ct=$(printf '%s\n' "$n" | tr ' ' '\n' | sed -n 's/^cut=//p')
  cuts=$((cuts + ${ct:-0}))
  if [ "${ov:-0}" = 0 ] && [ "${cl:-0}" = 0 ]; then
    echo "PASS $1 — $n"
  else
    echo "FAIL $1 — $n"
    printf '%s\n' "$out" | sed -n '2,12p' | sed 's/^/      /'
    fails=$((fails + 1))
  fi
}

for size in "1120 700" "1440 900" "1000 640"; do
  dbg "window $size" >/dev/null; sleep 0.6
  for theme in dark light; do
    dbg "appearance $theme" >/dev/null; sleep 0.6
    for item in Control Files Sessions Queue Kanban Resources SSH Schedules; do
      dbg "rail $item" >/dev/null; sleep 0.5
      audit "$item ${size// /x} $theme"
    done
  done
done

# The window every operator opens by hand, and the one that already has a height problem.
dbg "appearance dark" >/dev/null
dbg "window 1440 900" >/dev/null; sleep 0.5
S=$(dbg settings-open); sleep 1.2
echo "(settings window: $S)"
audit "Settings 1440x900 dark" settings
dbg settings-close >/dev/null 2>&1 || true

echo
echo "single lines allowed to end in an ellipsis: $cuts"
[ "$fails" = 0 ] && echo "RESULT: PASS" || echo "RESULT: FAIL ($fails)"
exit "$fails"
