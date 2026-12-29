#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-agent-model-providers.md: the Configuration page of the real dev app (AC-25, 28, 29, 31, 32, 33, 35, 37, 38, 41, 43, 67, 68) against a throwaway
# stack (own HOME, own sockets), the fake model provider on loopback, the stand-in Pi and a stand-in `claude`.
# CFG_ONLY=tools runs only the tools for new agents (docs/prd-agent-reach.md 5.1); CFG_ONLY=answers only what the two tools tell an agent, CFG_ONLY=agent that, the import and the proposals. The page's real buttons
# are pressed through the app's debug socket. Screenshots in dark and light (CFG_SHOTS). Stops only the pids it started.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
NATIVE=$PWD; HERE=$NATIVE/app
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1
NODE=$(command -v node) || { echo "FAIL Node.js 22.19 or newer is needed for the stand-in Pi"; exit 1; }
WORK=$(mktemp -d /tmp/muya-acv.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
trap 'rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
# A companion build puts programs of the same names into target/debug, which cargo does not notice.
touch crates/muyad/src/main.rs crates/muya-mcp/src/main.rs
{ cargo build --locked -p muyad --features test-hooks --bin muyad --bin model-provider-fixture && cargo build --locked -p muya-ptyd; } >"$WORK/build.log" 2>&1 || { tail -20 "$WORK/build.log"; echo "FAIL building the daemons"; exit 1; }
cargo build --locked -p muya-mcp --bin muya-ssh-mcp >>"$WORK/build.log" 2>&1 || { tail -20 "$WORK/build.log"; echo "FAIL building the sidecar"; exit 1; }
[ -x "$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative" ] || bash app/build.sh >/dev/null || { echo "FAIL building the app"; exit 1; }
SHOTS=${CFG_SHOTS:-$HERE/screenshots}; mkdir -p "$SHOTS"
python3 -I "$HERE/verify-agent-configuration.py" "$NATIVE" "$WORK" "$SHOTS" "$(dirname "$NODE")"
