#!/usr/bin/env bash
# muya-verify: gui
# End to end: Connect on the SSH page must land on the Control page with the new terminal selected (classic did; native
# used to stay on the SSH page, so the operator thought nothing opened and connected again). Throwaway HOME dev stack;
# the server is a "prompt" login to 127.0.0.1:1, so no password is involved and ssh just fails inside the new tab.
set -uo pipefail
cd "$(dirname "$0")"
export TMPDIR=$(mktemp -d /tmp/muya-sshfocus.XXXXXX)
STATE=$TMPDIR/muya-native-dev.state
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$TMPDIR"' EXIT
trap 'exit 130' INT TERM
./run-dev.sh start >/dev/null
. "$STATE"
dbg() { printf '%s\n' "$1" | nc -U -w 6 "$DEV/app-debug.sock"; }
FAILS=0
expect() { if [[ "$2" == *"$3"* ]]; then echo "PASS $1"; else echo "FAIL $1: got '$2', wanted '$3'"; FAILS=$((FAILS + 1)); fi; }

mkdir -p "$DEV/home/.claude"
cat > "$DEV/home/.claude/muya-ssh-config.json" <<'EOF'
{"version":1,"servers":[{"id":"s1","label":"focus-test","host":"127.0.0.1","port":1,"username":"nobody",
 "connectionType":"direct","credentialSource":{"kind":"prompt"},"agentAccess":false,"sshOptions":null,
 "lastConnectedAt":null,"tags":[],"agentAdded":false}],"psmpProfiles":[]}
EOF

sleep 2.5; for _ in 1 2 3 4 5; do [[ "$(dbg "rail SSH")" == ok* ]] && break; sleep 1; done; sleep 0.8
dbg "ssh-section servers" >/dev/null; dbg "ssh-reload" >/dev/null; sleep 1.0
expect "the SSH page is showing" "$(dbg page)" "SSH"
before=$(dbg rail-state)
expect "connect pressed" "$(dbg "ssh-connect focus-test")" "ok"
for _ in $(seq 20); do [[ "$(dbg page)" == "none" ]] && break; sleep 0.25; done
expect "Connect switched to the Control page" "$(dbg page)" "none"
sel=""; for _ in $(seq 20); do s=$(dbg rail-state); sel=$(sed -n 's/.*selected=\([^ ]*\).*/\1/p' <<<"$s"); [[ "$sel" != "-" && "$s" != "$before" ]] && break; sleep 0.25; done
sessions=$(dbg rail-state | sed -n 's/.*order=\([^ ]*\).*/\1/p')
expect "the new ssh tab is selected" ",$sessions," ",$sel,"
[[ "$sel" != "-" && -n "$sel" ]] && echo "PASS a session is selected ($sel)" || { echo "FAIL nothing selected"; FAILS=$((FAILS + 1)); }
echo "FAILS=$FAILS"
exit $FAILS
