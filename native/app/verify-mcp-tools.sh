#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-mcp-layout.md, "Approved extension · per-server tools": the Tools sub-tab, the tool editor, Test Tool and the pending call
# approvals, driven on the REAL dev app through its debug socket. A throwaway stack (own HOME under mktemp, own sockets, test-hooks
# debug muyad) runs the local MCP fixture server as a managed server; an agent (this script, through the broker socket) calls it.
#   T1 Tools list, search, wide inspector       T2 alias + description + defaults reach agents (describe, search, run)
#   T3 Ask every time: Deny leaves the fixture's call count unchanged, Approve adds exactly one, a wrong hash is refused
#   T4 Disabled: refused by alias and by original id, count unchanged      T5 Test Tool from the UI (result, duration, audit via test)
#   T6 Reset to Original lists what changes, then removes the policy       T7 direct client / built-in rows are read-only
#   T8 states: undiscovered, disabled server        T9 dark and light screenshots native/app/screenshots/mcp-tools-*.png
#   T10 search inside a gateway: the switch, and add, change and remove of an inner rule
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
   ! cargo build --locked -p muyad --features test-hooks --bin mcp-gateway-fixture --target-dir "$BUILD" >>"$LOG" 2>&1 ||
   ! cargo build --locked -p muya-mcp --bin muya-ssh-mcp --target-dir "$BUILD" >>"$LOG" 2>&1; then
  bad "building the debug daemons and sidecar failed"; tail -20 "$LOG"; exit 1
fi
MUYAD=$BUILD/debug/muyad; PTYD=$BUILD/debug/muya-ptyd; SIDECAR=$BUILD/debug/muya-ssh-mcp; FIXTURE=$BUILD/debug/mcp-gateway-fixture
APP="$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative"
if [ ! -x "$APP" ]; then
  (cd "$NATIVE" && bash app/build.sh) || { bad "could not build the debug app"; exit 1; }
fi

WORK=$(mktemp -d /tmp/muya-mcpt.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() {
  for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done
  for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

HOME_DIR=$WORK/home; mkdir -p "$HOME_DIR/.claude" "$HOME_DIR/work/alpha" "$HOME_DIR/work/beta" "$WORK/bin"
# A fake `claude`: the agent session list, and `mcp list` health that depends on the project it is run in.
cat > "$WORK/bin/claude" <<'CLI'
#!/bin/sh
if [ "$1" = agents ] && [ -f "$HOME/agent-pid" ]; then
  printf '[{"sessionId":"sess-tools-verify","pid":%s,"kind":"interactive","cwd":"/tmp","status":"idle"}]\n' "$(cat "$HOME/agent-pid")"
elif [ "$1" = agents ]; then
  echo "[]"
elif [ "$1" = mcp ] && [ "$2" = list ]; then
  printf '%s\n' 'tavily: https://example.invalid/mcp - Connected' 'pencil: /bin/echo - Connected' 'whatsapp: /bin/echo - Needs authentication'
  case "$PWD" in
    */work/alpha) printf '%s\n' 'workspace: /bin/echo - Connected' ;;
    */work/beta) printf '%s\n' 'workspace: /bin/echo - Failed to connect' ;;
  esac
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
  MUYA_SSH_BROKER_SOCK="$WORK/b.sock" MUYA_TEST_GATEWAY_APPROVAL_MS=60000 \
  "$MUYAD" --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker --state-dir "$WORK" >"$WORK/muyad.log" 2>&1 &
PIDS+=($!); DAEMON=$!
for _ in $(seq 150); do [ -S "$WORK/b.sock" ] && break; sleep 0.1; done
[ -S "$WORK/b.sock" ] || { bad "the throwaway broker never bound its socket"; sed -n 1,10p "$WORK/muyad.log"; exit 1; }

# The other clients' configuration, written before the app starts: Claude (user and two project roots that share a name),
# Codex and OpenCode.
python3 -I - "$HOME_DIR" <<'PY'
import json, sys
from pathlib import Path
home = Path(sys.argv[1])
user = {n: {"command": "/bin/echo", "args": []} for n in ("pencil", "whatsapp", "rive", "capcut-api", "blender-mcp", "muya-mcp-old", "figma")}
user["tavily"] = {"type": "http", "url": "https://example.invalid/mcp"}
projects = {str(home / "work" / "alpha"): {"hasTrustDialogAccepted": True, "mcpServers": {"workspace": {"command": "/bin/echo"}}},
            str(home / "work" / "beta-with-a-rather-long-project-folder-name-for-truncation-checks"): {"hasTrustDialogAccepted": True, "mcpServers": {"workspace": {"command": "/bin/echo"}}}}
(home / ".claude.json").write_text(json.dumps({"mcpServers": user, "projects": projects}))
codex = home / ".codex" / "config.toml"; codex.parent.mkdir(exist_ok=True)
codex.write_text("[mcp_servers.docs]\nurl = \"https://example.invalid/docs\"\nenabled = false\n\n[mcp_servers.codex-local]\ncommand = \"/bin/echo\"\nenabled = true\n")
oc = home / ".config" / "opencode" / "opencode.json"; oc.parent.mkdir(parents=True, exist_ok=True)
oc.write_text(json.dumps({"mcp": {"opencode-local": {"type": "local", "command": ["/bin/echo"], "enabled": True}}}))
PY
mkdir -p "$HOME_DIR/work/beta-with-a-rather-long-project-folder-name-for-truncation-checks"

SHOTS=${INV_SHOTS:-$HERE/screenshots}
mkdir -p "$SHOTS"
env HOME="$HOME_DIR" PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin" TMPDIR="$WORK" MUYA_SOCKET="$WORK/m.sock" \
  MUYA_DEBUG_SOCKET="$WORK/app.sock" "$APP" >"$WORK/app.log" 2>&1 &
PIDS+=($!); APPPID=$!
for _ in $(seq 100); do [ -S "$WORK/app.sock" ] && break; sleep 0.1; done
[ -S "$WORK/app.sock" ] || { bad "the throwaway app never bound its debug socket"; exit 1; }

python3 -I "$HERE/verify-mcp-tools.py" "$FIXTURE" "$HOME_DIR" "$WORK/b.sock" "$WORK/m.sock" "$WORK/app.sock" "$SHOTS" "$SIDECAR" \
  || fails=$((fails + 1))
kill -0 "$DAEMON" 2>/dev/null || bad "the throwaway muyad died during the run"
kill -0 "$APPPID" 2>/dev/null || bad "the throwaway app died during the run"

echo "verify-mcp-tools: $fails failure(s)"
[ "$fails" = 0 ]
