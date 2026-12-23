#!/usr/bin/env bash
# muya-verify: gui
# The menu bar icon and what the red close button does, against the real app with real daemons:
#
#   1 the icon is in the menu bar, with classic's three items
#   2 with "Keep running when the window is closed" on (the default), the close button only hides the window:
#     Muya keeps running and its sessions stay alive
#   3 Open Muya and Settings… from that menu bring the window back
#   4 with the setting off, the close button quits — what Settings promises in each position is what happens
#   5 screenshots of the real menu bar, light and dark, to look at the icon (temporary files, never committed)
#
# Runs in a throwaway HOME with its own sockets; starts and kills only its own processes. The icon it puts in the
# menu bar is this test app's and goes away with it.
#
#   native/app/verify-menubar.sh    (build first: native/app/build.sh; cargo build -p muyad -p muya-ptyd)
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
APP_BIN=$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative
[ -x "$BIN/muya-ptyd" ] && [ -x "$BIN/muyad" ] || { echo "FAIL build the daemons first: (cd native && cargo build -p muya-ptyd -p muyad)"; exit 1; }
[ -x "$APP_BIN" ] || { echo "FAIL build the app first: native/app/build.sh"; exit 1; }

WORK=$(mktemp -d /tmp/muya-menubar.XXXXXX)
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
alive() { kill -0 "$APP" 2>/dev/null && echo yes || echo no; }

start_stack() {
  # A second start (step 5) must stop the first pair: cleanup only knows the last PIDs, so they used to outlive the script.
  kill_wait "$MUYAD"; kill_wait "$PTYD"; MUYAD= PTYD=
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

start_stack
sleep 0.8

echo "== 1 the icon is in the menu bar"
MB=$(dbg menubar)
check "the status item is on screen" "$(echo "$MB" | tr ' ' '\n' | sed -n 's/^shown=//p')" "yes"
check "it carries the panda, not a fallback title" "$(echo "$MB" | tr ' ' '\n' | sed -n 's/^icon=//p')" "panda"
check "classic's three items, in classic's order" "$(echo "$MB" | sed -n 's/.*items=//p')" "Open Muya|Settings…|-|Quit Muya"

echo "== 2 the close button hides the window and leaves Muya running"
dbg "new $FAKE/work" >/dev/null; sleep 1.2
BEFORE=$(dbg sessions | grep -c .)
check "a session is running" "$([ "$BEFORE" -ge 1 ] && echo yes || echo no)" "yes"
check "the setting is on (the daemon's default)" "$(field window-state keepRunning)" "yes"
check "the window is up" "$(field window-state visible)" "yes"
dbg window-close >/dev/null; sleep 1.0
check "the window is gone" "$(field window-state visible)" "no"
check "but Muya is still running" "$(alive)" "yes"
check "and the session is still there" "$(dbg sessions | grep -c .)" "$BEFORE"
check "the icon is still in the menu bar" "$(field menubar shown)" "yes"

echo "== 3 the menu brings it back"
check "Open Muya" "$(dbg 'menubar-click Open Muya')" "ok"
sleep 0.6
check "the window is back" "$(field window-state visible)" "yes"
check "with the session still running" "$(dbg sessions | grep -c .)" "$BEFORE"
dbg window-close >/dev/null; sleep 0.8
check "closed again" "$(field window-state visible)" "no"
check "Settings…" "$(dbg 'menubar-click Settings…')" "ok"
sleep 0.8
check "the window came back for it" "$(field window-state visible)" "yes"
check "with Settings open" "$(dbg settings-visible)" "yes"
dbg settings-close >/dev/null; sleep 0.4

echo "== 4 with the setting off, the close button quits"
check "turning it off" "$(dbg 'settings-set keepRunningInBackground off')" "ok"
sleep 0.6
check "the app knows" "$(field window-state keepRunning)" "no"
dbg window-close >/dev/null
GONE=no
for _ in $(seq 40); do kill -0 "$APP" 2>/dev/null || { GONE=yes; break; }; sleep 0.2; done
check "Muya quit" "$GONE" "yes"
APP=

echo "== 5 the icon in the real menu bar (look at it)"
start_stack
sleep 1.0
SHOT=${MUYA_SHOT_DIR:-$HERE/build}/menubar.png
screencapture -x -R0,0,1800,44 "$SHOT" 2>/dev/null
[ -s "$SHOT" ] && ok "menu bar screenshot: $SHOT" || bad "no menu bar screenshot"

echo "== 6 after an update: the copy started with --switched-from=update keeps its icon (operator, 5.0.24)"
# Copy A is still running from step 5. B is started as the updater does: hidden (.accessory) while A lives, then it takes over.
rm -f "$WORK/b.pid" "$WORK/b-debug.sock"
# The updater starts the new copy with `open -n <app> --args --switched-from=update` (muya-switchover sysplatform.rs), so
# LaunchServices is the parent, not a shell: do the same.
open -n --env HOME="$FAKE" --env MUYA_SOCKET="$WORK/muyad.sock" --env MUYA_DEBUG_SOCKET="$WORK/b-debug.sock" --env TMPDIR="$WORK" \
  "$(dirname "$APP_BIN")/../.." --args --switched-from=update
for _ in $(seq 100); do [ -S "$WORK/b-debug.sock" ] && break; sleep 0.1; done
BPID=$(lsof -t "$WORK/b-debug.sock" 2>/dev/null | head -1)
bdbg() { printf '%s\n' "$1" | nc -U -w 6 "$WORK/b-debug.sock"; }
for _ in $(seq 100); do [ -S "$WORK/b-debug.sock" ] && [ -n "$(bdbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
for _ in 1 2 3; do echo "   B while A lives: $(bdbg menubar-truth)"; sleep 1; done
kill -TERM "$APP" 2>/dev/null
for _ in $(seq 40); do kill -0 "$APP" 2>/dev/null || break; sleep 0.2; done
APP=
TOOK=no
for _ in $(seq 110); do [ "$(bdbg takeover-state 2>/dev/null)" = "regular 1" ] && { TOOK=yes; break; }; sleep 0.25; done
check "B took over after A quit" "$TOOK" "yes"
sleep 1.0
echo "   B after takeover: $(bdbg menubar-truth)"
check "keep-running is on again (step 4 turned it off)" "$(bdbg 'settings-set keepRunningInBackground on')" "ok"; sleep 0.6
bdbg window-close >/dev/null; sleep 1.0
check "B's window is hidden" "$(bdbg window-state | tr ' ' '\n' | sed -n 's/^visible=//p')" "no"
check "B is still running" "$(kill -0 "$BPID" 2>/dev/null && echo yes || echo no)" "yes"
TRUTH=$(bdbg menubar-truth)
echo "   B after close: $TRUTH"
tv() { echo "$TRUTH" | tr ' ' '\n' | sed -n "s/^$1=//p"; }
check "the icon was made again once, at the takeover" "$(tv builds)" "2"
check "B's status item has a button" "$(tv button)" "yes"
check "B's status item has a window" "$(tv window)" "yes"
check "B's status item is visible" "$(tv isVisible)" "true"
check "B's status item has the panda" "$(tv image)" "yes"
check "B's status item has a real frame on screen" "$([ "$(tv frame | awk -F, '{print $3}')" -gt 0 ] 2>/dev/null && echo yes || echo no)" "yes"
check "B's menu bar item reports shown" "$(bdbg menubar | tr ' ' '\n' | sed -n 's/^shown=//p')" "yes"
kill_wait "$BPID"

echo
[ "$fails" = 0 ] && echo "ALL PASS" || echo "$fails FAILED"
exit "$fails"
