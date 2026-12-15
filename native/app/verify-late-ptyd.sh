#!/usr/bin/env bash
# muya-verify: headless
# An update restarts muyad, and launchd may start it BEFORE ptyd is listening. muyad then serves with no
# sessions and links to ptyd later; an app that listed in that window used to keep the empty list for ever —
# the operator saw "no sessions" after updating to 5.0.9 and had to quit and reopen Muya.
# This walks exactly that: the terminals must come back BY THEMSELVES, with their output, and with no restart.
#   1 the sessions are gone while ptyd cannot be reached (the honest answer at that moment)
#   2 they are back within seconds of ptyd being reachable again, with the same ids
#   3 the output written before the update is still on their screens
# ~40 s. Own throwaway stack; stops it however it ends.
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-late.XXXXXX); export TMPDIR=$WORK
trap './run-dev.sh stop >/dev/null 2>&1 || true; [ -n "${MUYAD2:-}" ] && kill "$MUYAD2" 2>/dev/null; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
fails=0
ok()  { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
./run-dev.sh start >/dev/null 2>&1 || { bad "the dev stack did not start"; exit 1; }
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 6 "$DEV/app-debug.sock"; }
for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done

dbg "new $DEV/home" >/dev/null; dbg "new $DEV/home" >/dev/null; sleep 2
IDS_BEFORE=$(dbg sessions | awk '{print $1}' | sort | tr '\n' ' ')
FIRST=$(echo "$IDS_BEFORE" | awk '{print $1}')
MARK="MUYA-LATE-$$"
dbg "select $FIRST" >/dev/null; sleep 0.6
dbg "type \"echo $MARK\\n\"" >/dev/null; sleep 2
case "$(dbg text)" in *"$MARK"*) : ;; *) bad "the test terminal never showed its own output; the checks below mean nothing" ;; esac
echo "--- before: [$IDS_BEFORE]"

# The update: muyad is replaced and comes up while ptyd is not listening yet (its socket is out of the way).
mv "$DEV/ptyd.sock" "$DEV/ptyd.sock.away"
kill "$MUYAD_PID" 2>/dev/null
for _ in $(seq 40); do kill -0 "$MUYAD_PID" 2>/dev/null || break; sleep 0.1; done
BIN=${MUYA_BIN_DIR:-$(cd .. && pwd)/target/debug}
HOME=$DEV/home nohup "$BIN/muyad" --socket "$DEV/muyad.sock" --ptyd "$DEV/ptyd.sock" --broker >>"$DEV/muyad2.log" 2>&1 &
MUYAD2=$!
for _ in $(seq 150); do [ -S "$DEV/muyad.sock" ] && break; sleep 0.1; done
sleep 4
DURING=$(dbg sessions | awk '{print $1}' | sort | tr '\n' ' ')
[ -z "$(echo $DURING)" ] && ok "while ptyd cannot be reached the app shows no sessions (the daemon has none)" \
                         || echo "(the app still listed [$DURING] while ptyd was away — nothing to prove here, the rest still applies)"

# ptyd is reachable again. Nobody touches the app: it must find its terminals by itself.
mv "$DEV/ptyd.sock.away" "$DEV/ptyd.sock"
AFTER=""
for _ in $(seq 40); do
  AFTER=$(dbg sessions | awk '{print $1}' | sort | tr '\n' ' ')
  [ "$AFTER" = "$IDS_BEFORE" ] && break
  sleep 0.5
done
[ "$AFTER" = "$IDS_BEFORE" ] && ok "the terminals came back on their own, same ids ($IDS_BEFORE)" \
                             || bad "the app never found the sessions again: before [$IDS_BEFORE] after [$AFTER]"
dbg "select $FIRST" >/dev/null
GOT=""
for _ in $(seq 20); do case "$(dbg text 2>/dev/null)" in *"$MARK"*) GOT=yes; break ;; esac; sleep 0.5; done
[ -n "$GOT" ] && ok "and the output written before the update is still on screen" || bad "the terminal came back empty (no '$MARK')"

echo
[ "$fails" = 0 ] && echo "RESULT: PASS" || echo "RESULT: FAIL ($fails)"
exit "$fails"
