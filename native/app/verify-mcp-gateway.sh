#!/usr/bin/env bash
# PRD docs/prd-mcp-gateway.md AC-41 / section 16.7: the MCP gateway, live. A throwaway stack (own HOME, own sockets, own daemons)
# serves the broker; the sidecar named by MUYA_GW_SIDECAR (default: the native sidecar, built here) is driven over stdio.
#   MUYA_GW_SIDECAR=<file>     the sidecar under test; set and not an executable file = FAIL, never a fallback
#   MUYA_GW_RELEASE_CHECK=1    evidence step of docs/native/release.md: steps 0-11, SKIP for 12 and 13; builds no daemon and
#                              starts the muyad + muya-ptyd that lie beside the sidecar; never reads native/target/base-bin
# Stops only the pids it started. No kill-by-name.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
NATIVE=$PWD
HERE=$NATIVE/app
RC=${MUYA_GW_RELEASE_CHECK:-0}
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

if [ "${MUYA_GW_SIDECAR+set}" = set ]; then
  SIDECAR=$MUYA_GW_SIDECAR
  if [ ! -f "$SIDECAR" ] || [ ! -x "$SIDECAR" ]; then bad "MUYA_GW_SIDECAR='$SIDECAR' is not an executable file"; exit 1; fi
else
  if [ "$RC" = 1 ]; then bad "MUYA_GW_RELEASE_CHECK=1 needs MUYA_GW_SIDECAR (the signed sidecar of the bundle)"; exit 1; fi
  SIDECAR=$NATIVE/target/gateway-verify/debug/muya-ssh-mcp
  export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
  eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1
  (cd "$NATIVE" && cargo build --locked -p muya-mcp --bin muya-ssh-mcp --target-dir target/gateway-verify >/dev/null 2>&1) || { bad "building the native sidecar failed"; exit 1; }
fi
SIDECAR=$(cd "$(dirname "$SIDECAR")" && pwd -P)/$(basename "$SIDECAR")

# Step 0: which binary this run proves.
SHA=$(shasum -a 256 "$SIDECAR" | cut -d' ' -f1)
VERSION=$("$SIDECAR" --version 2>&1 | head -1)
ok "step 0 binary under test: sha256=$SHA --version='$VERSION'"

# Daemons.
if [ "$RC" = 1 ]; then
  DDIR=$(dirname "$SIDECAR")
  for d in muyad muya-ptyd; do [ -x "$DDIR/$d" ] || { bad "release-check needs $DDIR/$d beside the sidecar"; exit 1; }; done
  MUYAD=$DDIR/muyad; PTYD=$DDIR/muya-ptyd
else
  (cd "$NATIVE" && cargo build --release -p muyad -p muya-ptyd >/dev/null 2>&1) || { bad "cargo build --release -p muyad -p muya-ptyd failed"; exit 1; }
  MUYAD=$NATIVE/target/release/muyad; PTYD=$NATIVE/target/release/muya-ptyd
fi

WORK=$(mktemp -d /tmp/muya-gw.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() {
  for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done
  for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done
  chmod -R u+rwx "$WORK" 2>/dev/null; rm -rf "$WORK"
  [ -n "${BASE_HIDDEN:-}" ] && [ -d "$BASE_HIDDEN" ] && mv "$BASE_HIDDEN" "$NATIVE/target/base-bin" 2>/dev/null
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# start_stack NAME MUYAD PTYD → sets STACK_HOME, STACK_SOCK, appends the pids it started to PIDS.
start_stack() {
  local name=$1 muyad=$2 ptyd=$3 dir=$WORK/$1
  mkdir -p "$dir/home/.claude" "$dir/cwd"
  STACK_HOME=$dir/home; STACK_SOCK=$dir/b.sock
  local extra=()
  # Run from inside a Claude session, the broker needs the real session registry to verify the caller.
  [ -n "${CLAUDE_CODE_SESSION_ID:-}" ] && extra=(CLAUDE_CONFIG_DIR="$HOME/.claude")
  MUYA_PTYD_EXIT_WITH_PARENT=1 "$ptyd" --socket "$dir/p.sock" >"$dir/ptyd.log" 2>&1 &
  PIDS+=($!); STACK_PTYD=$!
  for _ in $(seq 100); do [ -S "$dir/p.sock" ] && break; sleep 0.1; done
  env HOME="$dir/home" PATH="$PATH" TMPDIR="$dir" MUYA_SSH_BROKER_SOCK="$STACK_SOCK" ${extra[@]+"${extra[@]}"} \
    "$muyad" --socket "$dir/m.sock" --ptyd "$dir/p.sock" --broker --state-dir "$dir" >"$dir/muyad.log" 2>&1 &
  PIDS+=($!); STACK_MUYAD=$!
  for _ in $(seq 150); do [ -S "$STACK_SOCK" ] && break; sleep 0.1; done
  [ -S "$STACK_SOCK" ]
}

if ! start_stack main "$MUYAD" "$PTYD"; then bad "the throwaway broker never bound its socket"; sed -n 1,10p "$WORK/main/muyad.log"; exit 1; fi
GOLDEN=$NATIVE/crates/muya-tool-catalog/tests/golden/tools-list-45.json
python3 -I "$HERE/verify-mcp-gateway.py" "$SIDECAR" "$STACK_HOME" "$STACK_SOCK" "$GOLDEN" "$RC" || fails=$((fails + 1))
kill "$STACK_MUYAD" "$STACK_PTYD" 2>/dev/null

# Step 13: resident memory of muyad against the BASE release daemon, 60 s after each start, median of three.
if [ "$RC" = 1 ]; then
  echo "SKIP step 13 muyad memory (release-check mode: compares with the BASE daemons)"
else
  BASE_DIR=$NATIVE/target/base-bin
  if [ ! -x "$BASE_DIR/muyad" ]; then bad "step 13 the BASE release muyad is missing at native/target/base-bin"; else
    new=(); base=()
    for i in 1 2 3; do
      for kind in new base; do
        if [ $kind = new ]; then m=$MUYAD; p=$PTYD; else m=$BASE_DIR/muyad; p=$BASE_DIR/muya-ptyd; fi
        if start_stack "m$kind$i" "$m" "$p"; then
          sleep 60
          rss=$(ps -o rss= -p "$STACK_MUYAD" | tr -d ' ')
          [ -n "$rss" ] || { bad "step 13 $kind muyad (run $i) was not running after 60 s"; rss=0; }
        else bad "step 13 the $kind stack never bound its socket"; rss=0; fi
        kill "$STACK_MUYAD" "$STACK_PTYD" 2>/dev/null; wait "$STACK_MUYAD" "$STACK_PTYD" 2>/dev/null
        if [ $kind = new ]; then new+=("$rss"); else base+=("$rss"); fi
      done
    done
    med() { printf '%s\n' "$@" | sort -n | sed -n 2p; }
    MN=$(med "${new[@]}"); MB=$(med "${base[@]}")
    echo "MEASURE muyad_rss_kb new=${new[*]} median=$MN base=${base[*]} median=$MB diff=$((MN - MB))"
    if [ $((MN - MB)) -le 5120 ]; then ok "step 13 muyad RSS median $MN KB vs BASE $MB KB (difference $((MN - MB)) KB, limit 5120)"; else bad "step 13 muyad RSS median $MN KB vs BASE $MB KB: difference $((MN - MB)) KB exceeds 5120"; fi
  fi
fi

[ "$fails" -eq 0 ] && echo "ALL PASS" || echo "$fails FAIL"
[ "$fails" -eq 0 ]
