#!/usr/bin/env bash
# muya-verify: gui
# The three everyday things a person does with a file, against the real app with real daemons:
#
#   1 a file opened from Finder ("Open With", double-click, a drop on the Dock icon) shows up in FILES
#   2 clicking an open file in the FILES list leaves the text where it stood — the page does not jump
#   3 pressing Return keeps the indentation of the line above (what every editor does)
#   4 Tab indents the lines you picked and Shift-Tab takes the step back (AppKit would replace the selection
#     with a single tab character and has no outdent at all)
#
# Each one goes through the app's own entry point: `finder-open` runs AppDelegate application(_:open:) ->
# ShortcutRouter.receive(paths:), `of-click` presses the card in the open-files list through its own mouseDown.
# Runs in a throwaway HOME with its own sockets; starts and kills only its own processes.
#
#   native/app/verify-files-flows.sh    (build first: native/app/build.sh; cargo build -p muyad -p muya-ptyd)
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
APP_BIN=$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative
[ -x "$BIN/muya-ptyd" ] && [ -x "$BIN/muyad" ] || { echo "FAIL build the daemons first: (cd native && cargo build -p muya-ptyd -p muyad)"; exit 1; }
[ -x "$APP_BIN" ] || { echo "FAIL build the app first: native/app/build.sh"; exit 1; }

WORK=$(mktemp -d /tmp/muya-files.XXXXXX)
WORK=$(cd "$WORK" && pwd -P)
export TMPDIR=$WORK
FAKE=$WORK/home
mkdir -p "$FAKE/work"
printf "PROMPT='%%~ %%# '\nunsetopt BEEP PROMPT_SP\n" > "$FAKE/.zshrc"
PTYD= MUYAD= APP=
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
# |got - want| <= tol
near() { if [ "$(( $2 > $3 ? $2 - $3 : $3 - $2 ))" -le "$4" ]; then ok "$1 ($2)"; else bad "$1: got [$2] want [$3] ±$4"; fi; }

kill_wait() {
  [ -n "${1:-}" ] || return 0
  kill "$1" 2>/dev/null || true
  for _ in $(seq 25); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.2; done
  kill -9 "$1" 2>/dev/null || true
}
cleanup() { kill_wait "$APP"; kill_wait "$MUYAD"; kill_wait "$PTYD"; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

dbg() { printf '%s\n' "$1" | nc -U -w 6 "$WORK/app-debug.sock"; }
field() { dbg "$1" | tr ' ' '\n' | sed -n "s/^$2=//p"; }

start_stack() {
  rm -f "$WORK/ptyd.sock" "$WORK/muyad.sock" "$WORK/app-debug.sock" "$WORK/app.pid"
  env HOME="$FAKE" "$BIN/muya-ptyd" --socket "$WORK/ptyd.sock" >>"$WORK/ptyd.log" 2>&1 &
  PTYD=$!
  for _ in $(seq 60); do [ -S "$WORK/ptyd.sock" ] && break; sleep 0.1; done
  env HOME="$FAKE" "$BIN/muyad" --socket "$WORK/muyad.sock" --ptyd "$WORK/ptyd.sock" --broker >>"$WORK/muyad.log" 2>&1 &
  MUYAD=$!
  for _ in $(seq 60); do [ -S "$WORK/muyad.sock" ] && break; sleep 0.1; done
  [ -S "$WORK/muyad.sock" ] || { bad "muyad did not come up"; tail -5 "$WORK/muyad.log"; exit 1; }
  # muyad refuses a peer with no living parent, so a subshell stays alive as the app's parent (as run-dev.sh does).
  HOME=$FAKE MUYA_SOCKET=$WORK/muyad.sock MUYA_DEBUG_SOCKET=$WORK/app-debug.sock APP_BIN=$APP_BIN D=$WORK \
    nohup bash -c '"$APP_BIN" >>"$D/app.log" 2>&1 & echo $! > "$D/app.pid"; wait' >/dev/null 2>&1 &
  for _ in $(seq 60); do [ -s "$WORK/app.pid" ] && break; sleep 0.1; done
  APP=$(cat "$WORK/app.pid" 2>/dev/null || true)
  for _ in $(seq 100); do [ -S "$WORK/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
  [ -n "$(dbg windowid 2>/dev/null)" ] || { bad "the app never answered on its debug socket"; tail -5 "$WORK/app.log"; exit 1; }
}

# Two files long enough to scroll, and one short file to type in.
A=$FAKE/work/alpha.py
B=$FAKE/work/beta.py
C=$FAKE/work/indent.py
D=$FAKE/work/block.py
python3 -I -c 'import sys
open(sys.argv[1],"w").write("".join("alpha line %d: %s\n" % (i, "x"*40) for i in range(1, 801)))
open(sys.argv[2],"w").write("".join("beta line %d: %s\n" % (i, "y"*40) for i in range(1, 801)))
open(sys.argv[3],"w").write("    alpha")
open(sys.argv[4],"w").write("def a():\n  x = 1\n  y = 2\n")' "$A" "$B" "$C" "$D"

start_stack
sleep 0.6

echo "== 1 a file opened from Finder shows up in FILES"
check "the app starts on Control, no file in view" "$(field screen-state filesMode)" "false"
dbg "finder-open $A" >/dev/null; sleep 1.5
check "the file is in view" "$(field screen-state viewer)" "shown"
check "the FILES screen is the one showing it" "$(field screen-state filesMode)" "true"
check "it is the current file" "$(field screen-state current)" "alpha.py"
check "and it is listed in the open-files list" "$(field of-state count)" "1"
check "the list marks it as current" "$(field of-state current)" "alpha.py"

echo "== 2 clicking an open file leaves the text where it stood"
dbg "finder-open $B" >/dev/null; sleep 1.5
dbg show-files >/dev/null; sleep 0.8   # the FILES screen, so the open-files list is on screen to be clicked
check "two files are open now" "$(field of-state count)" "2"
check "files are listed in their opening order" "$(field p4-state openFiles)" "alpha.py,beta.py"
check "the open-files list is on screen" "$(field of-state hidden)" "false"
dbg "editor-goto 400" >/dev/null; sleep 0.8
MID=$(field editor-scrollpos y)
[ "${MID:-0}" -gt 100 ] && ok "beta.py is scrolled down to line 400 (y=$MID)" || bad "could not scroll beta.py: y=${MID:-none}"
dbg "of-click alpha.py name" >/dev/null; sleep 1.2
check "alpha.py is the one in view after the click" "$(field screen-state current)" "alpha.py"
check "selecting alpha.py leaves both cards in the same positions" "$(field p4-state openFiles)" "alpha.py,beta.py"
dbg "of-click beta.py name" >/dev/null; sleep 1.2
check "beta.py is back in view" "$(field screen-state current)" "beta.py"
near "beta.py still stands where it was left" "$(field editor-scrollpos y)" "$MID" 4

echo "== 2b the text stays put: scrolling does not slide on its own afterwards"
for _ in 1 2 3 4 5 6; do dbg "editor-wheel -240" >/dev/null; done
sleep 0.3
Y1=$(field editor-scrollpos y); D1=$(field editor-scrollpos doc)
sleep 1.5   # the windowed highlighter and the layout estimate settle
Y2=$(field editor-scrollpos y); D2=$(field editor-scrollpos doc)
near "the text has not slid while standing still" "$Y2" "$Y1" 2
near "the document height has not changed under it" "$D2" "$D1" 2
# Every notch moves the text by the same amount: no jump, no step that swallows a screenful. The exact round
# trip is NOT asserted — a synthesized wheel event carries no gesture phase, so AppKit clamps the first one
# after a change of direction (measured: 206 px instead of 240). That is the test rig, not the editor.
dbg "editor-wheel 240" >/dev/null; sleep 0.15   # the clamped first notch of the gesture, not measured
PREV=$(field editor-scrollpos y); STEPS=""; UNEVEN=0
for _ in 1 2 3 4; do
  dbg "editor-wheel 240" >/dev/null; sleep 0.15
  NOW=$(field editor-scrollpos y); STEP=$((PREV - NOW)); PREV=$NOW
  STEPS="$STEPS $STEP"
  [ "$STEP" -eq 240 ] || UNEVEN=$((UNEVEN + 1))
done
check "each notch back up moves the text by one notch ($STEPS)" "$UNEVEN" "0"

echo "== 2c switching pages and opening from Finder keeps the previously open files"
dbg 'page sessions' >/dev/null
check "the Sessions page is active" "$(field screens rail)" "Sessions"
check "both files stay open behind Sessions" "$(field p4-state openFiles)" "alpha.py,beta.py"
dbg "finder-open $A" >/dev/null
check "Finder selects the already-open document" "$(field screen-state current)" "alpha.py"
check "Finder reopening a file keeps the same order" "$(field p4-state openFiles)" "alpha.py,beta.py"
dbg 'page sessions' >/dev/null
EXTRA=$FAKE/work/finder-extra.py
printf '%s\n' 'from_finder = True' > "$EXTRA"
dbg "finder-open $EXTRA" >/dev/null
check "opening a third file from Finder preserves both existing files" "$(field p4-state openFiles)" "alpha.py,beta.py,finder-extra.py"
check "the new Finder file is selected" "$(field screen-state current)" "finder-extra.py"
dbg "of-click finder-extra.py x" >/dev/null

echo "== 2d with many files open, clicking a card that is already on screen must not move the list"
for i in $(seq 3 12); do python3 -I -c 'import sys;open(sys.argv[1],"w").write("file %s\n" % sys.argv[2])' "$FAKE/work/f$i.py" "$i"; dbg "finder-open $FAKE/work/f$i.py" >/dev/null; done
sleep 1.5
dbg show-files >/dev/null; sleep 0.5
check "twelve files are open" "$(field of-state count)" "12"
dbg 'window 1120 640' >/dev/null
sleep 0.5
check "the open-files list can scroll in the smaller window" "$(field of-state scrolls)" "true"
dbg 'of-scroll 104' >/dev/null
VIS=$(field of-state visible); OFF0=$(field of-state offset); ORDER0=$(field p4-state openFiles)
FIRST=$(dbg of-state | sed -n 's/.*visible=\([0-9]*\)\.\..*/\1/p')
NAME=$(printf '%s\n' "$ORDER0" | awk -F, -v col="$((FIRST + 2))" '{print $col}')   # a fully visible card
dbg "of-click $NAME name" >/dev/null; sleep 1.0
near "the list did not scroll when a visible card was clicked" "$(field of-state offset)" "$OFF0" 2
check "the clicked file is the one in view" "$(field screen-state current)" "$NAME"
check "the clicked card keeps its position among all twelve files" "$(field p4-state openFiles)" "$ORDER0"
check "the window still shows the FILES screen" "$(field screen-state filesMode)" "true"
echo "    (visible=$VIS offset=$OFF0 clicked=$NAME)"

echo "== 3 Return keeps the indentation of the line above"
dbg "finder-open $C" >/dev/null; sleep 1.5
dbg "editor-caret 9" >/dev/null          # the end of "    alpha"
dbg editor-return >/dev/null; sleep 0.5  # the Return KEY, not a newline pasted in as text
TEXT=$(dbg editor-text)
case "$TEXT" in
  *'alpha\n    "'*) ok "the new line starts under the text above (4 spaces)" ;;
  *) bad "the new line lost the indentation: $TEXT" ;;
esac
# A block that opens goes one step deeper, and typing on the new line lands at that indentation.
dbg "editor-type if x:" >/dev/null
dbg editor-return >/dev/null; sleep 0.4
dbg "editor-type pass" >/dev/null; sleep 0.3
TEXT2=$(dbg editor-text)
case "$TEXT2" in
  *'if x:\n        pass'*) ok "after a line that opens a block, the next line is one step deeper" ;;
  *) bad "no deeper indentation after a block opens: $TEXT2" ;;
esac

echo "== 4 Tab indents the lines you picked, Shift-Tab takes the step back"
dbg "finder-open $D" >/dev/null; sleep 1.5
text() { dbg editor-text; }
BEFORE=$(text)
dbg "editor-select 9 16" >/dev/null; dbg editor-tab >/dev/null; sleep 0.5
check "two picked lines moved one step in (the file's own 2 spaces)" "$(text)" '"def a():\n    x = 1\n    y = 2\n"'
dbg "editor-tab shift" >/dev/null; sleep 0.5
check "Shift-Tab puts them back where they were" "$(text)" "$BEFORE"
dbg "editor-caret 11" >/dev/null; dbg editor-tab >/dev/null; sleep 0.5
check "a bare caret gets one step, not a tab character" "$(text)" '"def a():\n    x = 1\n  y = 2\n"'

echo "
RESULT: $([ $fails = 0 ] && echo PASS || echo "FAIL ($fails)")"
exit $fails
