#!/usr/bin/env bash
# muya-verify: headless
# Every page, sheet and dialog at the sizes of a 14-inch display (1512x900, and 1352x800 and 1147x700 for its scaled modes):
# no text over other text, none cut in height, nothing outside its window, no sheet higher than the window it hangs on. And a
# window from a larger display is brought fully onto the smaller one. Asks the app itself (text-audit, Sources/App/LayoutAudit.swift).
# Reported on 2026-12-25: "developed on a big screen, on a 14-inch screen things shift".
#   verify-laptop-layout.sh [<folder for screenshots>]     exit 1 on any FAIL
set -uo pipefail
cd "$(dirname "$0")"
SHOTS=${1:-}; [ -z "$SHOTS" ] || mkdir -p "$SHOTS"
WORK=$(mktemp -d /tmp/muya-lap.XXXXXX)
export TMPDIR=$WORK MUYA_TEST_NO_ACTIVATE=1 MUYA_TEST_IGNORE_OCCLUSION=1
trap './run-mock.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
./run-mock.sh start >/dev/null || exit 1
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock"; }
for _ in $(seq 150); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
fails=0 seen=0

audit() { # <name> <main|settings|top>
  local out bad
  out=$(dbg "text-audit $2")
  seen=$((seen + 1))
  bad=$(printf '%s\n' "$out" | head -1 | tr ' ' '\n' | grep -E '^(overlaps|clipped|outside)=[1-9]' | tr '\n' ' ')
  case "$out" in window=*) ;; *) bad=$out ;; esac
  if [ -z "$bad" ]; then echo "PASS $1 $size"; else
    echo "FAIL $1 $size: $bad"; printf '%s\n' "$out" | grep -E '^(OVERLAP|CLIPPED|OUTSIDE)' | head -8 | cut -c1-260 | sed 's/^/      /'; fails=$((fails + 1))
  fi
  [ -z "$SHOTS" ] || dbg "snap $SHOTS/${1// /-}-${size// /x}.png" >/dev/null
}
page() { dbg "$2" >/dev/null; sleep 0.6; audit "$1" main; } # <name> <command>
sheet() { # <name> <command that opens it> <command that closes it>
  local r; r=$(dbg "$2"); sleep 0.9
  case "$r" in error*) echo "FAIL $1 $size: not opened ($r)"; fails=$((fails + 1)); return ;; esac
  audit "$1" top; dbg "$3" >/dev/null; sleep 0.5
}

for size in "1512 900" "1352 800" "1147 700"; do
  dbg "window $size" >/dev/null; sleep 0.8
  for item in Control Files Sessions Queue Kanban Resources MCP SSH Schedules Agents; do page "$item" "rail $item"; done
  page "Agents configuration" "cfg-view config"; dbg "cfg-view agents" >/dev/null
  dbg "rail Resources" >/dev/null; sleep 0.3
  for tab in skills agents hooks marketplace; do page "Resources $tab" "resources-tab $tab"; done
  for tab in servers activity gateway; do dbg mcp-open >/dev/null; page "MCP $tab" "mcp-tab $tab"; done
  dbg "rail SSH" >/dev/null
  for s in servers psmp cyberark vault; do page "SSH $s" "ssh-section $s"; done
  dbg "rail Control" >/dev/null; sleep 0.3
  page "Grid" "p4-grid"; dbg p4-grid >/dev/null
  sheet "New agent" newagent-open newagent-close
  sheet "Broadcast" "dialog broadcast" "dialog close"
  sheet "Command" "dialog command" "dialog close"
  sheet "Rename" "dialog rename x" "dialog close"
  sheet "Confirm" "dialog confirm" "dialog close"
  sheet "Review" "review-open working" review-close
  sheet "Scheduled prompt" sprompt-open sprompt-close
  dbg "rail Schedules" >/dev/null; sleep 0.4
  sheet "New schedule" sched-new sched-cancel
  dbg "rail Sessions" >/dev/null; sleep 0.4
  sheet "Clean up" cleanup-open cleanup-close
  dbg "rail Control" >/dev/null; sleep 0.3
  dbg settings-open >/dev/null; sleep 1; audit "Settings" settings
  sheet "Notes vault" vault-open vault-close
  sheet "Notes sync" notes-sync-open notes-sync-close
  sheet "Licences" licences-open licences-close
  dbg settings-close >/dev/null; sleep 0.4
done

# In a low window the pages of the rail stay clear of the settings button, with and without the row that flips the rail.
size="low window"
for side in open closed; do
  dbg "sidebar-set $side" >/dev/null; dbg "rail-flip menu" >/dev/null
  for h in 420 520 600 640 700; do
    dbg "window 1147 $h" >/dev/null; sleep 0.5; m=$(dbg rail-menu); b=${m#bottom=}; b=${b%% *}; s=${m#*settings=}; s=${s%% *}
    if [ "${b:-9999}" -le "${s:-0}" ] 2>/dev/null; then echo "PASS rail at height $h, sidebar $side ($m)"; else echo "FAIL rail at height $h, sidebar $side: $m"; fails=$((fails + 1)); fi
    [ -z "$SHOTS" ] || dbg "snap $SHOTS/rail-$side-$h.png" >/dev/null
  done
done
dbg "sidebar-set open" >/dev/null

# A window of a large display, seen on a smaller one: x y w h of the free part of that screen.
size="large to small"
for room in "0 70 1512 875" "0 64 1352 780" "0 60 1147 650"; do
  dbg "window 2300 1300" >/dev/null; sleep 0.4
  read -r x y w h <<<"$(dbg "window-fit $room")"; read -r rx ry rw rh <<<"$room"
  if [ "$x" -ge "$rx" ] && [ "$y" -ge "$ry" ] && [ $((x + w)) -le $((rx + rw)) ] && [ $((y + h)) -le $((ry + rh)) ]; then echo "PASS window brought onto $rw x $rh"
  else echo "FAIL window on $rw x $rh: $x $y $w $h"; fails=$((fails + 1)); fi
done

[ "$fails" = 0 ] && echo "verify-laptop-layout: all $seen views passed" || echo "verify-laptop-layout: $fails FAILED of $seen views"
[ "$fails" = 0 ]
