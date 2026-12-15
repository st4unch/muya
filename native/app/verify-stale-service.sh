#!/usr/bin/env bash
# muya-verify: gui
# Stale background services: the app (bundle B) is attached to a muyad / muya-ptyd that run from ANOTHER copy (bundle A, the old
# one, started without --broker). Same protocol, so the handshake sees nothing. Fake HOME, own sockets, a tiny "launchd" loop per
# daemon that restarts whatever `target` names (kills only what it started):
#   1 the app notices: the dialog names the other copy, lists the running sessions and says Restarting keeps them (a 1.4 muyad restarts
#     alone); Later keeps everything, the menu entry brings it back
#   2 Restart service: muyad comes back from B (path + the broker socket B serves and A did not); ptyd keeps its process and its
#     sessions and switches to B's program in place (handoff, PRD update-keeps-sessions §4.1); no dialog
#   3 a restart that does NOT change the job (launchd still points at A): the dialog says so, with the exact steps, instead of looping
#   4 a matching service: no dialog at all
#   5 automatic takeover: no dialog, muyad comes back from this copy, ptyd and the sessions keep their processes
#   7 two bundles with the app's identifier, job in spawn failed, no service running: the app fixes it by itself (no dialog, services from this copy)
#   8 the same, but the automatic fix does not hold: the dialog lists both copies; its button fixes it
#   6 automatic takeover that fails (launchd still starts the other copy): the dialog names both copies and offers "Use this copy's service"
# Screenshots dark + light in screenshots/stale-*.png. After the last scenario no process of any throwaway HOME may remain (asserted).
# Exit 1 on any FAIL.
set -uo pipefail
cd "$(dirname "$0")"
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}   # MUYA_BIN_DIR=native/target-release/release proves the shipped daemons
APP=${MUYA_APP_BIN:-$PWD/build/MuyaNative.app/Contents/MacOS/MuyaNative}
[ -x "$BIN/muyad" ] && [ -x "$APP" ] || { echo "build first: (cd native && cargo build -p muya-ptyd -p muyad) && native/app/build.sh"; exit 1; }
mkdir -p screenshots
fails=0
ORIG_HOME=$HOME   # stack() points HOME at a throwaway for the processes it starts, then gives it back, so this script's own env stays clean
ALLW=""
# The host's own opencode can hang on `session list` (muyad's upgrade.status then never answers); a stand-in answers at once.
SHIM=$(mktemp -d /tmp/muya-stl-shim.XXXXXX)
printf '#!/bin/sh\ncase "$1" in --version) echo 0.0.0-test ;; session) echo "[]" ;; esac\nexit 0\n' > "$SHIM/opencode"; chmod +x "$SHIM/opencode"
export PATH="$SHIM:$PATH"
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1: [$2] lacks [$3]" ;; esac; }

stack() { # $1 = scenario dir name, $2 = the command the app's "register this copy" runs ("switch" = point the job at B)
  W=$(mktemp -d /tmp/muya-stl.XXXXXX); W=$(cd "$W" && pwd -P); ALLW="$ALLW $W"
  mkdir -p "$W/A/Muya Old.app/Contents/MacOS" "$W/B/Muya New.app/Contents/MacOS" "$W/home/.claude" "$W/home/w1" "$W/home/w2"
  cp "$BIN/muyad" "$BIN/muya-ptyd" "$W/A/Muya Old.app/Contents/MacOS/"; cp "$BIN/muyad" "$BIN/muya-ptyd" "$W/B/Muya New.app/Contents/MacOS/"
  OLD="$W/A/Muya Old.app/Contents/MacOS"; NEW="$W/B/Muya New.app/Contents/MacOS"
  touch -t 202601010000 "$OLD/muyad" "$OLD/muya-ptyd"; touch -t 202611010000 "$NEW/muyad" "$NEW/muya-ptyd"
  echo "${3:-A}" > "$W/target"
  export HOME=$W/home
  # "launchd": runs the program of the current target (A has no --broker, B has it) and starts it again a second after it exits.
  cat > "$W/job.sh" <<EOS
#!/bin/sh
# job.sh <ptyd|muyad>
while :; do
  t=\$(cat "$W/target"); if [ "\$t" = A ]; then d="$OLD"; flags=""; else d="$NEW"; flags="--broker"; fi
  if [ "\$1" = ptyd ]; then "\$d/muya-ptyd" --socket "$W/ptyd.sock"; else "\$d/muyad" --socket "$W/muyad.sock" --ptyd "$W/ptyd.sock" \$flags; fi
  sleep 1
done
EOS
  chmod +x "$W/job.sh"
  nohup "$W/job.sh" ptyd >"$W/ptyd.log" 2>&1 & JP=$!
  for _ in $(seq 50); do [ -S "$W/ptyd.sock" ] && break; sleep 0.1; done
  nohup "$W/job.sh" muyad >"$W/muyad.log" 2>&1 & JM=$!
  for _ in $(seq 50); do [ -S "$W/muyad.sock" ] && break; sleep 0.1; done
  if [ "$2" = switch ]; then REREG="echo B > '$W/target'"; else REREG="true"; fi
  # NOEXPECT=1: a plain dev stack (only MUYA_SOCKET, nobody says what "this copy" is): the app must leave the daemon alone
  EXP=(MUYA_TEST_EXPECT_MUYAD="$NEW/muyad" MUYA_TEST_EXPECT_PTYD="$NEW/muya-ptyd"); [ -n "${NOEXPECT:-}" ] && EXP=()
  env ${EXP[@]+"${EXP[@]}"} MUYA_SOCKET=$W/muyad.sock MUYA_DEBUG_SOCKET=$W/app.sock MUYA_TEST_REREGISTER="$REREG" MUYA_TEST_AUTOTAKEOVER="${AUTO:-0}" MUYA_TEST_EXPECT_PRODUCT="${PRODUCT:-}" \
    nohup "$APP" >"$W/app.log" 2>&1 & APPID=$!
  for _ in $(seq 80); do [ -S "$W/app.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
  export HOME=$ORIG_HOME
}
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$W/app.sock"; }
# Every process of the stacks this run made: the path of a throwaway dir is in its command line or (session shells) its environment.
leftovers() { [ -n "$ALLW" ] && ps -axEww -o pid=,command= | awk -v w="$ALLW" -v me="$$" 'BEGIN { n = split(w, a, " ") } $1 != me && $2 !~ /(^|\/)(ps|awk)$/ { for (i = 1; i <= n; i++) if (index($0, a[i])) { print $1; break } }'; }
down() {
  # nothing may start anything again: no start.sh action, then the app (it re-runs start.sh), then the job loops, then what is left
  rm -f "$W/allow"
  apps=$(ps -axEww -o pid=,command= | awk -v w="$W" 'index($0, w) && $2 ~ /MuyaNative$/ {print $1}')
  for pid in $apps; do kill "$pid" 2>/dev/null; done
  for _ in $(seq 20); do alive=""; for pid in $apps; do kill -0 "$pid" 2>/dev/null && alive=1; done; [ -z "$alive" ] && break; sleep 0.1; done
  for pid in $(ps -axo pid=,command= | awk -v w="$W/job.sh" 'index($0, w) {print $1}'); do kill "$pid" 2>/dev/null; done
  for round in $(seq 40); do
    left=$(leftovers | tr '\n' ' '); [ -z "${left// }" ] && break
    for pid in $left; do if [ "$round" -lt 20 ]; then kill "$pid" 2>/dev/null; else kill -9 "$pid" 2>/dev/null; fi; done
    sleep 0.2
  done
  rm -rf "$W" 2>/dev/null; [ -e "$W" ] && { sleep 0.5; rm -rf "$W"; }
}
trap 'down; rm -rf "$SHIM"' EXIT
trap 'exit 130' INT TERM
state() { dbg ac-state | tr ' ' '\n' | sed -n "s/^$1=//p"; }
progp() { ps -o command= -p "$1" 2>/dev/null | awk '{print $1}'; }
daemon_pid() { ps -axo pid=,command= | awk -v w="$W" -v n="$1" 'index($0, w) && $2 != "" && $0 ~ n"( |$)" && $0 !~ /job.sh/ && $0 !~ /awk/ {print $1; exit}'; }
shot() { for m in dark light; do dbg "appearance $m" >/dev/null; sleep 0.5; screencapture -x -o -l "$(dbg windowid)" "screenshots/stale-$1-$m.png" 2>/dev/null; done; dbg "appearance dark" >/dev/null; }
wait_for() { for _ in $(seq "${3:-100}"); do [ "$(state "$1")" = "$2" ] && return 0; sleep 0.2; done; return 1; }

echo "== 1 the app notices a service from another copy"
stack one switch
sleep 1.5
for _ in $(seq 40); do case "$(dbg "new $W/home/w1")" in ok*) break ;; esac; sleep 0.25; done
dbg "new $W/home/w2" >/dev/null; sleep 1
oldpid=$(daemon_pid "Muya Old.app/Contents/MacOS/muyad"); oldptyd=$(daemon_pid "Muya Old.app/Contents/MacOS/muya-ptyd")
spids() { dbg ac-sessions | awk -F'\t' '{print $2}' | sort | tr '\n' ' '; }
pids_before=$(spids)
[ -n "$oldpid" ] && ok "muyad runs from the old copy (pid $oldpid)" || bad "no old muyad"
check "the old muyad has no broker socket" "$([ -S "$W/home/.claude/muya-ssh-broker.sock" ] && echo yes || echo no)" "no"
# the dialog opens when the next connect proves the service (the app connected before the sessions existed: ask again)
dbg 'ac-skew off' >/dev/null; sleep 2.5
check "problem is the stale service" "$(state problem | cut -c1-6)" "stale("
has "...and it is about the muyad program, another copy" "$(dbg ac-state)" "stale(muyad otherCopy"
check "the restart dialog is shown" "$(state restart)" "shown"
d=$(dbg ac-dialog)
has "the dialog names the old copy" "$d" "Muya Old.app"
has "the dialog says the fixes are not active" "$d" "latest fixes"
has "the dialog says restarting keeps the sessions (1.4 keep path)" "$d" "Restarting keeps your 2 running sessions"
case "$d" in *"ends the 2 running sessions"*) bad "the dialog still says restarting ends the sessions" ;; *) ok "...and no longer says it ends them" ;; esac
shot 1-dialog
dbg 'ac-click later' >/dev/null; sleep 0.8
check "Later closes the dialog" "$(state restart)" "hidden"
check "Later keeps the same daemon running" "$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")" "$oldpid"
check "Later keeps the sessions" "$(state sessions)" "2"
check "a menu entry offers the restart again" "$(state menu)" "true"
dbg ac-reopen >/dev/null; sleep 0.6
check "the menu entry brings the dialog back" "$(state restart)" "shown"

echo "== 2 Restart service starts this copy's daemons"
dbg 'ac-click restart' >/dev/null
wait_for restart hidden 5 >/dev/null; sleep 4
for _ in $(seq 60); do case "$(state phase)" in Done*|Restarted*|*opened*|*Opened*|*resumed*) break ;; esac; sleep 0.5; done
st=$(dbg ac-state); echo "   $st"
newpid=$(daemon_pid "Muya New.app/Contents/MacOS/muyad")
[ -n "$newpid" ] && ok "muyad now runs from the new copy (pid $newpid)" || bad "no muyad from the new copy"
[ "$newpid" != "$oldpid" ] && ok "it is a different process" || bad "same pid"
check "the old copy's muyad is gone" "$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")" ""
# §4.1 flip: with live sessions ptyd is never restarted; the new muyad hands it off in place (same pid, B's program).
for _ in $(seq 40); do [ "$(daemon_pid "Muya New.app/Contents/MacOS/muya-ptyd")" = "$oldptyd" ] && break; sleep 0.5; done
check "ptyd kept its process" "$(kill -0 "$oldptyd" 2>/dev/null && echo "$oldptyd")" "$oldptyd"
check "ptyd now runs this copy's program in that same process (handoff)" "$(daemon_pid "Muya New.app/Contents/MacOS/muya-ptyd")" "$oldptyd"
check "the new muyad serves the MCP broker the old one did not" "$([ -S "$W/home/.claude/muya-ssh-broker.sock" ] && echo yes || echo no)" "yes"
check "the sessions are the same processes" "$(spids)" "$pids_before"
check "the folders are the same" "$(dbg sessions | awk '{print $3}' | sort | tr '\n' ' ')" "~/w1 ~/w2 "
shot 2-restarted
dbg 'ac-click restart' >/dev/null; sleep 0.8   # "Done"
sleep 2
check "no stale problem now" "$(state problem)" "none"
check "no dialog" "$(state restart)" "hidden"
down

echo "== 3 a restart that does not change what launchd starts"
stack two keep
sleep 1.5
for _ in $(seq 40); do case "$(dbg "new $W/home/w1")" in ok*) break ;; esac; sleep 0.25; done
sleep 0.5; dbg 'ac-skew off' >/dev/null; sleep 2.5
check "stale detected" "$(state restart)" "shown"
dbg 'ac-click restart' >/dev/null
for _ in $(seq 60); do d=$(dbg ac-dialog); case "$d" in *"came back from the same other copy"*) break ;; esac; sleep 0.5; done
has "the dialog says the old program came back, with the steps" "$d" "came back from the same other copy"
has "...and names the launchctl bootout command" "$d" "launchctl bootout"
check "the old copy's muyad is what runs" "$([ -n "$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")" ] && echo yes)" "yes"
shot 3-still-old
down

echo "== 4 matching services: no dialog"
stack three switch B
sleep 1.5
dbg 'ac-skew off' >/dev/null; sleep 3
check "services from the same copy: no problem" "$(state problem)" "none"
check "...and no dialog" "$(state restart)" "hidden"
down
echo "== 5 automatic takeover"
AUTO=1 stack five switch
sleep 1.5
for _ in $(seq 40); do case "$(dbg "new $W/home/w1")" in ok*) break ;; esac; sleep 0.25; done
dbg "new $W/home/w2" >/dev/null; sleep 1
oldpid=$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")
# the ptyd that holds the sessions (here the takeover may already have run while nothing was open: ptyd then was idle and replaced)
oldptyd=$(ps -o ppid= -p "$(spids | awk '{print $1}')" | tr -d ' ')
pids_before=$(spids)
dbg 'ac-skew off' >/dev/null
for _ in $(seq 60); do [ -n "$(daemon_pid "Muya New.app/Contents/MacOS/muyad")" ] && break; sleep 0.5; done
sleep 4
check "muyad now runs from this copy without any click" "$([ -n "$(daemon_pid "Muya New.app/Contents/MacOS/muyad")" ] && [ -z "$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")" ] && echo yes)" "yes"
for _ in $(seq 40); do [ "$(daemon_pid "Muya New.app/Contents/MacOS/muya-ptyd")" = "$oldptyd" ] && break; sleep 0.5; done
check "ptyd runs this copy's program; the one holding the sessions kept its process" "$(daemon_pid "Muya New.app/Contents/MacOS/muya-ptyd")" "$oldptyd"
echo "   $(dbg ac-takeover)"
check "no dialog" "$(state restart)" "hidden"
check "no stale problem" "$(state problem)" "none"
check "the sessions are the same processes" "$(spids)" "$pids_before"
down

echo "== 6 automatic takeover that fails: the dialog with the one-click fix"
AUTO=1 stack six keep
sleep 1.5
for _ in $(seq 40); do case "$(dbg "new $W/home/w1")" in ok*) break ;; esac; sleep 0.25; done
sleep 0.5; dbg 'ac-skew off' >/dev/null
wait_for restart shown 80 >/dev/null; sleep 1
check "the dialog is shown after the failed takeover" "$(state restart)" "shown"
d=$(dbg ac-dialog)
has "it names the other copy" "$d" "Muya Old.app"
has "it names this copy" "$d" "Muya New.app"
has "it says the automatic switch failed" "$d" "tried to switch"
has "the button is the one-click fix" "$d" "Use this copy's service"
shot 6-takeover-failed
down

bstack() { # $1 = "fixfail" (the automatic fix does nothing until the button) or "ok"; services are DOWN, "register this copy" starts them from B
  W=$(mktemp -d /tmp/muya-stl.XXXXXX); W=$(cd "$W" && pwd -P); ALLW="$ALLW $W"
  mkdir -p "$W/A/Muya Old.app/Contents/MacOS" "$W/B/Muya New.app/Contents/MacOS" "$W/home/.claude"
  cp "$BIN/muyad" "$BIN/muya-ptyd" "$W/B/Muya New.app/Contents/MacOS/"; NEW="$W/B/Muya New.app/Contents/MacOS"
  export HOME=$W/home
  cat > "$W/job.sh" <<EOS
#!/bin/sh
while :; do
  if [ "\$1" = ptyd ]; then "$NEW/muya-ptyd" --socket "$W/ptyd.sock"; else "$NEW/muyad" --socket "$W/muyad.sock" --ptyd "$W/ptyd.sock" --broker; fi
  sleep 1
done
EOS
  cat > "$W/start.sh" <<EOS
#!/bin/sh
[ -f "$W/allow" ] || exit 0
pgrep -f "$W/job.sh ptyd" >/dev/null || { nohup "$W/job.sh" ptyd >"$W/ptyd.log" 2>&1 & }
pgrep -f "$W/job.sh muyad" >/dev/null || { nohup "$W/job.sh" muyad >"$W/muyad.log" 2>&1 & }
exit 0
EOS
  chmod +x "$W/job.sh" "$W/start.sh"
  touch "$W/spawnfailed"; if [ "$1" = fixfail ]; then touch "$W/nofix"; else touch "$W/allow"; fi
  MUYA_SOCKET=$W/muyad.sock MUYA_DEBUG_SOCKET=$W/app.sock MUYA_TEST_EXPECT_MUYAD="$NEW/muyad" MUYA_TEST_EXPECT_PTYD="$NEW/muya-ptyd" MUYA_TEST_REREGISTER="$W/start.sh" MUYA_TEST_AUTOTAKEOVER=1 MUYA_TEST_EXPECT_PRODUCT="" \
    MUYA_TEST_BUNDLE_COPIES="$W/B/Muya New.app:$W/A/Muya Old.app" MUYA_TEST_BUNDLE_FLAG="$W/spawnfailed" MUYA_TEST_BUNDLE_FIXFAIL="$W/nofix" \
    nohup "$APP" >"$W/app.log" 2>&1 & APPID=$!
  JM=$APPID; JP=$APPID
  for _ in $(seq 80); do [ -S "$W/app.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
  export HOME=$ORIG_HOME
}
bdown() { down; }

echo "== 7 two bundles with the app's identifier, job cannot spawn: fixed by itself"
bstack ok
for _ in $(seq 120); do [ -n "$(daemon_pid "Muya New.app/Contents/MacOS/muyad")" ] && [ "$(state connected)" = true ] && break; sleep 0.5; done
check "the service came up from this copy" "$([ -n "$(daemon_pid "Muya New.app/Contents/MacOS/muyad")" ] && echo yes)" "yes"
check "the app connected" "$(state connected)" "true"
check "no dialog" "$(state restart)" "hidden"
wait_for problem none 40 >/dev/null
check "no problem left" "$(state problem)" "none"
check "the spawn-failed state was cleared by the fix" "$([ -e "$W/spawnfailed" ] && echo still || echo cleared)" "cleared"
bdown

echo "== 8 the automatic fix does not hold: the dialog lists both copies, the button fixes it"
bstack fixfail
wait_for restart shown 200 >/dev/null; sleep 1
check "the dialog is shown" "$(state restart)" "shown"
has "the problem is the duplicate bundles" "$(dbg ac-state)" "bundles(2 copies spawnFailed=true)"
d=$(dbg ac-dialog)
has "it lists this copy" "$d" "Muya New.app"
has "it lists the other copy" "$d" "Muya Old.app"
has "it names the copy in use" "$d" "this copy"
has "the button is the one-click fix" "$d" "Use this copy's service"
check "nothing runs yet" "$([ -z "$(daemon_pid "Muya New.app/Contents/MacOS/muyad")" ] && echo yes)" "yes"
shot 8-duplicate-bundles
rm -f "$W/nofix"; touch "$W/allow"
dbg 'ac-click restart' >/dev/null
for _ in $(seq 120); do [ "$(state connected)" = true ] && break; sleep 0.5; done
check "after the button the service runs from this copy" "$([ -n "$(daemon_pid "Muya New.app/Contents/MacOS/muyad")" ] && echo yes)" "yes"
check "the app connected" "$(state connected)" "true"
bdown

echo "== 9 a dev stack (not a managed install): no takeover, no dialog, no sweep; the daemon keeps running"
NOEXPECT=1 AUTO=1 PRODUCT=9.9.9 stack nine switch
sleep 1.5
for _ in $(seq 40); do case "$(dbg "new $W/home/w1")" in ok*) break ;; esac; sleep 0.25; done
oldpid=$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")
dbg 'ac-skew off' >/dev/null; sleep 6
check "the daemon was not ended" "$(daemon_pid "Muya Old.app/Contents/MacOS/muyad")" "$oldpid"
check "no dialog" "$(state restart)" "hidden"
check "no problem" "$(state problem)" "none"
check "the socket is still there and the app is connected" "$([ -S "$W/muyad.sock" ] && [ "$(state connected)" = true ] && echo yes)" "yes"
down

echo "== 8b the duplicate-bundle dialog has a way out: Later closes it and it does not come back"
bstack fixfail
wait_for restart shown 200 >/dev/null; sleep 1
has "the dialog has both buttons" "$(dbg ac-dialog)" "buttons=Later/Use this copy's service"
shot 8b-duplicate-bundles-later
dbg 'ac-click later' >/dev/null; sleep 1
check "Later closes the dialog" "$(state restart)" "hidden"
sleep 12
check "it does not come back in a loop" "$(state restart)" "hidden"
bdown

echo "== end: nothing of the throwaway HOMEs may be left running"
down
sleep 1.2   # a job loop's last `sleep 1`
check "no process of any throwaway HOME remains" "$(leftovers | tr '\n' ' ')" ""
check "every throwaway dir is removed" "$(for w in $ALLW; do [ -e "$w" ] && echo "$w"; done | tr '\n' ' ')" ""
echo "failures=$fails"
[ "$fails" = 0 ]
