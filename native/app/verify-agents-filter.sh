#!/usr/bin/env bash
# muya-verify: gui
# The agents filter tabs (All / Waiting N / Working N / Recent N) stay inside their track at any column width and
# do not move when the selection changes; truncated labels get a tooltip. Plus a narrow screenshot. Own throwaway stack.
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-filt.XXXXXX); export TMPDIR=$WORK
SHOTS=$PWD/build; mkdir -p "$SHOTS"
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
./run-dev.sh start >/dev/null || exit 1
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock"; }
for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
fails=0
ok() { echo "PASS $1"; }
no() { echo "FAIL $1"; fails=$((fails + 1)); }
field() { printf '%s\n' "$1" | tr ' ' '\n' | sed -n "s/^$2=//p"; }

for w in 420 300 240 200; do
  dbg "p4-agents-width $w" >/dev/null; sleep 0.6
  S=$(dbg "agents-filter 3")
  width=$(field "$S" width); right=$(field "$S" right)
  echo "--- column $w: $S"
  [ -n "$width" ] && [ "$right" -le "$((width - 3))" ] && ok "tabs stay inside the track at $w pt" || no "tabs run past the track at $w pt ($S)"
  [ "$(field "$S" stable)" = true ] && ok "selection change keeps the layout at $w pt" || no "layout moves with the selection at $w pt"
  [ "$w" = 200 ] && { [ "$(field "$S" tip)" = set ] && ok "truncated labels have a tooltip at 200 pt" || no "no tooltip when truncated"; }
  [ "$w" = 420 ] && { [ "$(field "$S" tip)" = none ] && ok "no tooltip when everything fits" || no "tooltip set although nothing is cut"; }
done
dbg "p4-agents-width 200" >/dev/null; sleep 0.6
screencapture -x -o -l "$(dbg windowid)" "$SHOTS/agents-filter-narrow.png" && echo "shot $SHOTS/agents-filter-narrow.png"
echo "$fails failure(s)"
exit $((fails > 0))
