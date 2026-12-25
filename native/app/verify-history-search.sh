#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-history-search.md: the search of the Sessions page in the real dev app and the two history tools over the real MCP program, on a throwaway
# stack (own HOME, own sockets) with invented Claude, Codex and OpenCode histories. Dark and light. Stops only the pids it started.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
HERE=$PWD/app; fails=0
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash scripts/ghostty-env.sh)" >/dev/null 2>&1
WORK=$(mktemp -d /tmp/muya-hsv.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() { for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done; for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM
cargo build --locked -p muyad -p muya-ptyd -p muya-mcp --features muyad/test-hooks >"$WORK/build" 2>&1 || { tail -20 "$WORK/build"; echo "FAIL building the daemons"; exit 1; }
APP="$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative"
[ -x "$APP" ] || bash app/build.sh >/dev/null || { echo "FAIL building the app"; exit 1; }
H=$WORK/home; mkdir -p "$H"
python3 -I "$HERE/verify-history-search.py" data "$H" || exit 1
env -i HOME="$H" TMPDIR="$WORK" PATH=/usr/bin:/bin MUYA_PTYD_EXIT_WITH_PARENT=1 target/debug/muya-ptyd --socket "$WORK/p.sock" >"$WORK/ptyd.log" 2>&1 & PIDS+=($!)
for _ in $(seq 100); do [ -S "$WORK/p.sock" ] && break; sleep 0.1; done
env -i HOME="$H" TMPDIR="$WORK" PATH="$H/bin:/usr/bin:/bin" SHELL=/bin/sh MUYA_SSH_BROKER_SOCK="$WORK/b.sock" \
  target/debug/muyad --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker --state-dir "$WORK" >"$WORK/muyad.log" 2>&1 & PIDS+=($!); DAEMON=$!
for _ in $(seq 150); do [ -S "$WORK/m.sock" ] && break; sleep 0.1; done
env HOME="$H" TMPDIR="$WORK" PATH="$H/bin:/usr/bin:/bin" MUYA_SOCKET="$WORK/m.sock" MUYA_DEBUG_SOCKET="$WORK/app.sock" "$APP" >"$WORK/app.log" 2>&1 & PIDS+=($!); APPPID=$!
for _ in $(seq 100); do [ -S "$WORK/app.sock" ] && break; sleep 0.1; done
[ -S "$WORK/app.sock" ] || { echo "FAIL the app never bound its debug socket"; tail -5 "$WORK/muyad.log" "$WORK/app.log"; exit 1; }
SHOTS=${HS_SHOTS:-$HERE/screenshots}; mkdir -p "$SHOTS"
python3 -I "$HERE/verify-history-search.py" check "$H" "$WORK/app.sock" "$WORK/b.sock" target/debug/muya-ssh-mcp "$SHOTS" || fails=$((fails + 1))
kill -0 "$DAEMON" 2>/dev/null || bad "muyad died during the run"
kill -0 "$APPPID" 2>/dev/null || bad "the app died during the run"
[ "$fails" = 0 ] || tail -5 "$WORK/muyad.log" "$WORK/app.log"
echo "verify-history-search: $fails failure(s)"
[ "$fails" = 0 ]
