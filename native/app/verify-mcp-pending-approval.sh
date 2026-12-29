#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-pending-approvals-everywhere.md: an MCP server an agent adds is approved or rejected from the Control page
# AND the MCP page. A throwaway stack (own HOME, own sockets, test-hooks debug muyad, the real dev app with a debug
# socket) is driven the way an agent and the operator would: an agent adds servers through the sidecar (the fake
# `claude agents --json` reports the verifier's pid as the agent session), the cards are read and pressed through the
# app's debug socket (the REAL buttons), and the result is read back from the gateway.
#   AC1 card with name, host + network, secret names, agent; no space when none   AC2 the same card on the MCP page
#   AC3 Approve on Control: server leaves pending, both cards go, its tool works  AC4 Reject on either page
#   AC5 a card appears while Control is open (no page switch)                    AC6 this Mac / internal network
#   AC7 dark and light screenshots of both pages (INV_SHOTS, default native/app/screenshots)
# Stops only the pids it started. No kill-by-name.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
NATIVE=$PWD
HERE=$NATIVE/app
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1
BUILD=$NATIVE/target/pending-approval
LOG=$BUILD.log
if ! cargo build --locked -p muyad --features test-hooks --bin muyad --target-dir "$BUILD" >"$LOG" 2>&1 ||
   ! cargo build --locked -p muya-ptyd --target-dir "$BUILD" >>"$LOG" 2>&1 ||
   ! cargo build --locked -p muya-mcp --bin muya-ssh-mcp --target-dir "$BUILD" >>"$LOG" 2>&1; then
  bad "building the debug daemons and sidecar failed"; tail -20 "$LOG"; exit 1
fi
MUYAD=$BUILD/debug/muyad; PTYD=$BUILD/debug/muya-ptyd; SIDECAR=$BUILD/debug/muya-ssh-mcp
APP="$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative"
if [ ! -x "$APP" ]; then
  (cd "$NATIVE" && bash app/build.sh) || { bad "could not build the debug app"; exit 1; }
fi

WORK=$(mktemp -d /tmp/muya-pend.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() {
  for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done
  for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

HOME_DIR=$WORK/home; mkdir -p "$HOME_DIR/.claude" "$WORK/bin"
cat > "$WORK/bin/claude" <<'CLI'
#!/bin/sh
if [ "$1" = agents ] && [ -f "$HOME/agent-pid" ]; then
  printf '[{"sessionId":"sess-pending-verify","pid":%s,"kind":"interactive","cwd":"/tmp","status":"idle"}]\n' "$(cat "$HOME/agent-pid")"
elif [ "$1" = agents ]; then
  echo "[]"
else
  exit 1
fi
CLI
printf '#!/bin/sh\necho "[]"\n' > "$WORK/bin/opencode"
printf '#!/bin/sh\necho "muya-gateway-path=/usr/bin:/bin:/usr/sbin:/sbin"\n' > "$WORK/bin/login-shell"
chmod +x "$WORK/bin/claude" "$WORK/bin/opencode" "$WORK/bin/login-shell"

env HOME="$HOME_DIR" TMPDIR="$WORK" MUYA_PTYD_EXIT_WITH_PARENT=1 "$PTYD" --socket "$WORK/p.sock" >"$WORK/ptyd.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 100); do [ -S "$WORK/p.sock" ] && break; sleep 0.1; done
env HOME="$HOME_DIR" PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin" TMPDIR="$WORK" SHELL="$WORK/bin/login-shell" \
  XDG_CONFIG_HOME="$HOME_DIR/.config" XDG_DATA_HOME="$HOME_DIR/.local/share" CODEX_HOME="$HOME_DIR/.codex" \
  MUYA_SSH_BROKER_SOCK="$WORK/b.sock" \
  "$MUYAD" --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker --state-dir "$WORK" >"$WORK/muyad.log" 2>&1 &
PIDS+=($!); DAEMON=$!
for _ in $(seq 150); do [ -S "$WORK/b.sock" ] && break; sleep 0.1; done
[ -S "$WORK/b.sock" ] || { bad "the throwaway broker never bound its socket"; sed -n 1,10p "$WORK/muyad.log"; exit 1; }

SHOTS=${INV_SHOTS:-$HERE/screenshots}
mkdir -p "$SHOTS"
env HOME="$HOME_DIR" PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin" TMPDIR="$WORK" MUYA_SOCKET="$WORK/m.sock" \
  MUYA_DEBUG_SOCKET="$WORK/app.sock" "$APP" >"$WORK/app.log" 2>&1 &
PIDS+=($!); APPPID=$!
for _ in $(seq 100); do [ -S "$WORK/app.sock" ] && break; sleep 0.1; done
[ -S "$WORK/app.sock" ] || { bad "the throwaway app never bound its debug socket"; tail -20 "$WORK/app.log"; exit 1; }

python3 -I "$HERE/verify-mcp-pending-approval.py" "$SIDECAR" "$HOME_DIR" "$WORK/b.sock" "$WORK/m.sock" "$WORK/app.sock" "$SHOTS" \
  || fails=$((fails + 1))
kill -0 "$DAEMON" 2>/dev/null || bad "the throwaway muyad died during the run"
kill -0 "$APPPID" 2>/dev/null || bad "the throwaway app died during the run"

echo "verify-mcp-pending-approval: $fails failure(s)"
[ "$fails" = 0 ]
