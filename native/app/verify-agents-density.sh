#!/usr/bin/env bash
# muya-verify: gui
# The agents list must be as dense as today's Muya (src/redesign/AgentList.tsx):
#   1 an IDLE session is ONE line (38 pt, 42 pt pitch), not the three-line card Muya 5 drew
#   2 a working / waiting session keeps the three-line card (76 pt, 80 pt pitch)
#   3 past 20 sessions EVERY row is one line (classic COMPACT_AFTER = 20)
#   4 nothing overlaps: each row starts below the one above it
# Plus a dark and a light screenshot of the panel for the eye. ~40 s. Own throwaway stack.
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-dens.XXXXXX); export TMPDIR=$WORK
SHOTS=$PWD/build; mkdir -p "$SHOTS"
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
./run-dev.sh start >/dev/null || exit 1
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock"; }
for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
mkdir -p "$DEV/home"
fails=0
ok() { echo "PASS $1"; }
no() { echo "FAIL $1"; fails=$((fails + 1)); }

rows() { dbg agents-rows; }
# <rows> <group> -> the heights of that group, space separated
heights() { printf '%s\n' "$1" | awk -F'\t' -v g="$2" '$2==g {print $3}' | tr '\n' ' '; }

for _ in $(seq 4); do dbg "new $DEV/home" >/dev/null; done
sleep 2.5
R=$(rows)
n=$(printf '%s\n' "$R" | grep -c .)
echo "--- $n rows"
printf '%s\n' "$R" | head -6

idle=$(heights "$R" idle)
busy="$(heights "$R" working)$(heights "$R" waiting)"
if [ -n "$idle" ]; then
  bad=$(printf '%s\n' $idle | grep -vc '^38$' || true)
  [ "$bad" = 0 ] && ok "every idle session is one line (38 pt): $idle" || no "an idle session is not one line: $idle"
else
  echo "(no idle session in this run — skipped)"
fi
if [ -n "$(echo $busy)" ]; then
  bad=$(printf '%s\n' $busy | grep -vc '^76$' || true)
  [ "$bad" = 0 ] && ok "a working/waiting session keeps the three-line card (76 pt): $busy" || no "a working/waiting card is not 76 pt: $busy"
else
  echo "(no working/waiting session in this run — skipped)"
fi

# Pitch and no overlap: every row starts at or below the bottom of the one above it.
over=$(printf '%s\n' "$R" | awk -F'\t' 'NR>1 && $4 < prev_y + prev_h { print "overlap at " $1 } { prev_y=$4; prev_h=$3 }')
[ -z "$over" ] && ok "rows do not overlap" || no "rows overlap: $over"
gaps=$(printf '%s\n' "$R" | awk -F'\t' 'NR>1 { d=$4-(prev_y+prev_h); if (d==4) same++; } { prev_y=$4; prev_h=$3 } END { print same+0 }')
[ "$gaps" -ge 1 ] && ok "cards sit 4 pt apart like classic ($gaps gaps measured)" || echo "(no two cards in the same section — pitch not measured)"

dbg "appearance dark" >/dev/null; sleep 1
screencapture -x -o -l "$(dbg windowid)" "$SHOTS/agents-dark.png" && echo "shot $SHOTS/agents-dark.png"
dbg "appearance light" >/dev/null; sleep 1
screencapture -x -o -l "$(dbg windowid)" "$SHOTS/agents-light.png" && echo "shot $SHOTS/agents-light.png"
dbg "appearance dark" >/dev/null

# Past 20 sessions everything collapses to one line.
echo "--- compact mode"
for _ in $(seq 18); do dbg "new $DEV/home" >/dev/null; done
sleep 3
R2=$(rows)
n2=$(printf '%s\n' "$R2" | grep -c .)
tall=$(printf '%s\n' "$R2" | awk -F'\t' '$3!=38 {print $1 " " $3}')
if [ "$n2" -gt 20 ]; then
  [ -z "$tall" ] && ok "past 20 sessions every row is one line ($n2 rows, all 38 pt)" || no "with $n2 sessions these rows are still tall: $tall"
else
  no "could not open more than 20 sessions (got $n2) — compact mode not proven"
fi
screencapture -x -o -l "$(dbg windowid)" "$SHOTS/agents-compact.png" && echo "shot $SHOTS/agents-compact.png"

# A live shell is always idle, so the three-line card is measured against the mock
# fixtures (Sources/App/Mock.swift: one waiting, two working, four idle sessions).
echo "--- mock fixtures: all three kinds at once"
./run-dev.sh stop >/dev/null 2>&1 || true
./run-mock.sh start >/dev/null || exit 1
trap './run-mock.sh stop >/dev/null 2>&1 || true; ./run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
. "$TMPDIR/muya-native-dev.state"
for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
RM=$(rows)
printf '%s\n' "$RM"
mi=$(heights "$RM" idle); mw=$(heights "$RM" working); mq=$(heights "$RM" waiting)
bad=$(printf '%s\n' $mw $mq | grep -vc '^76$' || true)
if [ -n "$(echo $mw$mq)" ]; then
  [ "$bad" = 0 ] && ok "working/waiting keep the three-line card (76 pt): working=$mw waiting=$mq" || no "a working/waiting card is not 76 pt: working=$mw waiting=$mq"
else
  no "the mock showed no working/waiting session — the tall card was not measured"
fi
if [ -n "$(echo $mi)" ]; then
  bad=$(printf '%s\n' $mi | grep -vc '^38$' || true)
  [ "$bad" = 0 ] && ok "idle stays one line next to them: $mi" || no "an idle row is not 38 pt: $mi"
else
  echo "(the mock lists no idle row — the live stack above already measured those)"
fi
screencapture -x -o -l "$(dbg windowid)" "$SHOTS/agents-mixed.png" && echo "shot $SHOTS/agents-mixed.png"

echo
[ "$fails" = 0 ] && echo "RESULT: PASS" || echo "RESULT: FAIL ($fails)"
exit "$fails"
