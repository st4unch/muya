#!/usr/bin/env bash
# muya-verify: gui
# The Aa popover's COLORS / FONTS sections and the terminal font family (ui5016 AC16-AC23), on a REAL daemon + app in a throwaway
# HOME (run-dev.sh): section state and its persistence, the card staying inside small windows, the FONTS list, the font switch in
# every tile, the restart, the fallback for an unknown family and the way back to the default.
#   TMPDIR=<private dir> MUYA_BIN_DIR=<dir with muya-ptyd + muyad> native/app/verify-appearance.sh
set -euo pipefail
cd "$(dirname "$0")"
export TMPDIR=$(mktemp -d /tmp/muya-ap.XXXXXX)
STATE=$TMPDIR/muya-native-dev.state
./run-dev.sh start >/dev/null
trap './run-dev.sh stop >/dev/null' EXIT
trap 'exit 130' INT TERM
. "$STATE"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock" || true; }
ready() { for _ in $(seq 40); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid)" ] && break; sleep 0.5; done; sleep 1; }
restart() { sleep 1; kill "$APP_PID"; sleep 1; ./run-dev.sh app >/dev/null; . "$STATE"; ready; }
fail=0
expect() { if [[ "$2" == *"$3"* ]]; then echo "ok   $1"; else echo "FAIL $1: wanted '$3' in '$2'"; fail=$((fail + 1)); fi; }
ready
PREFS=$DEV/home/Library/Application\ Support/MuyaNative/prefs.json
dbg "window 1120 732" >/dev/null; dbg "grid off" >/dev/null
dbg "new" >/dev/null; sleep 2

# AC19: the default font, the 5.0.15 metrics, no preference key
f=$(dbg terminal-font); C0=$(sed -n 's/.* cell=\([0-9x]*\).*/\1/p' <<<"$f")
expect "AC19 default font" "$f" "family= resolved=JetBrainsMono-Regular bold=JetBrainsMono-Bold"
expect "AC19 not a fallback" "$f" "fallback=no"
[[ "$f" == *"scale=2"* ]] && expect "AC19 cell at scale 2" "$f" "cell=15x54"
grep -q terminalFontFamily "$PREFS" 2>/dev/null && { echo "FAIL AC19 prefs.json holds terminalFontFamily"; fail=$((fail + 1)); } || echo "ok   AC19 no terminalFontFamily key"

# AC16: sections, grid off
dbg appearance-popover >/dev/null
expect "AC16 fresh: colors open, fonts closed" "$(dbg appearance-sections)" "colors=open fonts=closed"
expect "AC16 toggle colors" "$(dbg 'appearance-toggle colors')" "colors=closed fonts=closed"
expect "AC16 toggle fonts" "$(dbg 'appearance-toggle fonts')" "colors=closed fonts=open"
dbg "appearance-popover close" >/dev/null; dbg appearance-popover >/dev/null
expect "AC16 kept over close and reopen" "$(dbg appearance-sections)" "colors=closed fonts=open"
dbg "appearance-popover close" >/dev/null
restart
dbg "new" >/dev/null; sleep 1; dbg appearance-popover >/dev/null
expect "AC16 kept over an app restart" "$(dbg appearance-sections)" "colors=closed fonts=open"
dbg "appearance-toggle colors" >/dev/null   # both open now

# AC18: the list
r=$(dbg appearance-sections); rows=$(sed -n 's/.*fontRows=\([0-9]*\).*/\1/p' <<<"$r"); lh=$(sed -n 's/.*listH=\([0-9]*\).*/\1/p' <<<"$r")
[ "${rows:-0}" -ge 2 ] && echo "ok   AC18 fontRows=$rows" || { echo "FAIL AC18 fontRows: $r"; fail=$((fail + 1)); }
[ "${lh:-999}" -le 240 ] && echo "ok   AC18 listH=$lh <= 240" || { echo "FAIL AC18 listH: $r"; fail=$((fail + 1)); }
expect "AC20b list has the default first" "$(dbg terminal-font-list | head -1)" "family=Default (JetBrains Mono) ok=yes"
bad=$(dbg terminal-font-list | grep -vc "ok=yes" || true)
[ "$bad" = 0 ] && echo "ok   AC20b every row ok=yes" || { echo "FAIL AC20b $bad rows not ok"; fail=$((fail + 1)); }

# AC17: both sections open, small and normal windows, after each toggle
for size in "1120 732" "760 420"; do
  dbg "window $size" >/dev/null; sleep 1
  H=${size#* }; for step in none "appearance-toggle colors" "appearance-toggle fonts" "appearance-toggle fonts" "appearance-toggle colors"; do
    [ "$step" = none ] || dbg "$step" >/dev/null
    r=$(dbg appearance-sections); ch=$(sed -n 's/.*cardH=\([0-9]*\).*/\1/p' <<<"$r")
    [[ "$r" == *"cardInWindow=yes"* && "${ch:-9999}" -le $((H - 16)) ]] && echo "ok   AC17 $size after '$step': $r" || { echo "FAIL AC17 $size after '$step': $r"; fail=$((fail + 1)); }
  done
  dbg "appearance-toggle colors" >/dev/null; dbg "appearance-toggle fonts" >/dev/null   # colors open, fonts open again
  r=$(dbg appearance-sections); [[ "$r" == *"colors=open fonts=open"* ]] || { dbg "appearance-toggle colors" >/dev/null; dbg "appearance-toggle fonts" >/dev/null; }
  expect "AC17 $size last FONTS row reachable" "$(dbg 'appearance-sections end')" "lastRowVisible=yes"
  mkdir -p screenshots; screencapture -x -o -l "$(dbg windowid)" "screenshots/appearance-fonts-end-${size// /x}.png" 2>/dev/null   # scrolled to the bottom by the line above: look at it
done
dbg "window 1120 732" >/dev/null; sleep 1
dbg "appearance-popover close" >/dev/null

# AC20: Menlo, two tiles in the grid, a size step keeps the family
dbg "grid on" >/dev/null; sleep 1   # two terminals: the first one and the one made after the restart
r=$(dbg "terminal-font Menlo"); sleep 1; r=$(dbg terminal-font)
expect "AC20 Menlo" "$r" "family=Menlo"; expect "AC20 not a fallback" "$r" "fallback=no"; expect "AC20 resolved Menlo" "$r" "resolved=Menlo"
cell=$(sed -n 's/.* cell=\([0-9x]*\).*/\1/p' <<<"$r"); tc=$(sed -n 's/.*tileCells=\([^ ]*\).*/\1/p' <<<"$r")
expect "AC20 two tiles" "$r" "tiles=2"; [ "$tc" = "$cell" ] && echo "ok   AC20 every tile draws from the new atlas ($tc)" || { echo "FAIL AC20 tileCells=$tc cell=$cell"; fail=$((fail + 1)); }
dbg "p3-focus-terminal" >/dev/null; dbg "p3-key cmd+=" >/dev/null; sleep 1
r2=$(dbg terminal-font); cell2=$(sed -n 's/.* cell=\([0-9x]*\).*/\1/p' <<<"$r2")
[ "$cell2" != "$cell" ] && echo "ok   AC20 size step changes the cell ($cell -> $cell2)" || { echo "FAIL AC20 cell unchanged: $r2"; fail=$((fail + 1)); }
expect "AC20 family kept after the step" "$r2" "resolved=Menlo"
dbg "p3-key cmd+0" >/dev/null; sleep 1
r=$(dbg terminal-font); cell=$(sed -n 's/.* cell=\([0-9x]*\).*/\1/p' <<<"$r"); resolved=$(sed -n 's/.*resolved=\([^ ]*\).*/\1/p' <<<"$r")
dbg "grid off" >/dev/null

# AC21: restart, then a new terminal
restart
r=$(dbg terminal-font)
expect "AC21 family after restart" "$r" "family=Menlo"; expect "AC21 resolved after restart" "$r" "resolved=$resolved"; expect "AC21 cell after restart" "$r" "cell=$cell"
dbg "new" >/dev/null; sleep 2
r=$(dbg terminal-font); expect "AC21 cell after new" "$r" "cell=$cell"
dbg "grid on" >/dev/null; sleep 1; r=$(dbg terminal-font); expect "AC21 tileCells after new" "$r" "tileCells=$cell"; dbg "grid off" >/dev/null

# AC23: back to the default, kept over a restart
expect "AC23 default" "$(dbg 'terminal-font default')" "family= "; r=$(dbg terminal-font); expect "AC23 cell is C0" "$r" "cell=$C0"; expect "AC23 no fallback" "$r" "fallback=no"
restart
r=$(dbg terminal-font); expect "AC23 default after restart" "$r" "family= resolved=JetBrainsMono-Regular"; expect "AC23 cell after restart" "$r" "cell=$C0"

# AC22: an unknown family in the prefs
sleep 1; kill "$APP_PID"; sleep 1
python3 - "$PREFS" <<'PY'
import json, sys
p = sys.argv[1]; d = json.load(open(p)); d["terminalFontFamily"] = "No Such Font 5016"; json.dump(d, open(p, "w"))
PY
./run-dev.sh app >/dev/null; . "$STATE"; ready
dbg "new" >/dev/null; sleep 2
r=$(dbg terminal-font)
expect "AC22 fallback resolved" "$r" "resolved=JetBrainsMono-Regular bold=JetBrainsMono-Bold fallback=yes"; expect "AC22 cell is C0" "$r" "cell=$C0"
dbg 'type "echo prompt-ok-5016\n"' >/dev/null; sleep 1.5
expect "AC22 the terminal shows text" "$(dbg text)" "prompt-ok-5016"
[ "$fail" = 0 ] && echo "verify-appearance: all passed" || { echo "verify-appearance: $fail failures"; exit 1; }
