#!/usr/bin/env bash
# muya-verify: headless
# PRD docs/prd-mcp-gateway.md AC-41 / section 16.7: the MCP gateway, live. A throwaway stack (own HOME, own sockets, own daemons)
# serves the broker; the sidecar named by MUYA_GW_SIDECAR (default: the native sidecar, built here) is driven over stdio.
#   MUYA_GW_SIDECAR=<file>     the sidecar under test; set and not an executable file = FAIL, never a fallback
#   MUYA_GW_RELEASE_CHECK=1    evidence step of docs/native/release.md: steps 0-11, SKIP for 12 and 13; builds no daemon and
#                              starts the muyad + muya-ptyd that lie beside the sidecar; never reads native/target/base-bin
#   MUYA_GW_HEADLESS=1         debug daemons and all broker flows, with no app launch or resource sampling
# Local fixtures in native/target/base-bin, all plain debug builds of the LAST RELEASE (at its tag, without test-hooks):
#   muyad and muya-ptyd (cargo build -p muyad -p muya-ptyd): step 13 finds memory this release adds. Measured against a much older release
#                 the difference is mostly the code of the features since then, and a leak would not stand out.
#   muya-ssh-mcp (cargo build -p muya-mcp --bin muya-ssh-mcp): the keyword reply comparison.
# Stops only the pids it started. No kill-by-name.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
NATIVE=$PWD
HERE=$NATIVE/app
RC=${MUYA_GW_RELEASE_CHECK:-0}
HEADLESS=${MUYA_GW_HEADLESS:-0}
export MUYA_GW_HEADLESS="$HEADLESS"
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

BASE_DIR=${MUYA_GW_BASE_DIR:-$NATIVE/target/base-bin}
require_debug_fixture() {
  local bin=$1 signature
  [ -x "$bin" ] || { bad "missing $bin (a debug build of the last release)"; return 1; }
  if signature=$(codesign -dv --verbose=2 "$bin" 2>&1); then
    [[ "$signature" == *"Signature=adhoc"* ]] || {
      bad "$(basename "$bin") baseline is distribution-signed; use a debug build of the last release"
      return 1
    }
  elif [[ "$signature" != *"code object is not signed at all"* ]]; then
    bad "could not inspect the signature of $bin"
    return 1
  fi
}

if [ "$RC" != 1 ]; then
  if [ "$HEADLESS" != 1 ]; then
    require_debug_fixture "$BASE_DIR/muyad" && require_debug_fixture "$BASE_DIR/muya-ptyd" || exit 1
  fi
  BASE_SIDECAR="$BASE_DIR/muya-ssh-mcp"
  [ -x "$BASE_SIDECAR" ] || { bad "missing sidecar at $BASE_SIDECAR (debug build of the last release)"; exit 1; }
fi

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
elif [ "$HEADLESS" = 1 ]; then
  export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
  eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1
  HOOKS=$NATIVE/target/debug
  LOG=$NATIVE/target/gateway-headless-build.log
  if ! cargo build --locked -p muyad --features test-hooks --bin muyad --bin mcp-gateway-fixture >"$LOG" 2>&1 ||
     ! cargo build --locked -p muya-ptyd >>"$LOG" 2>&1; then
    bad "building headless daemons failed"
    tail -20 "$LOG"
    exit 1
  fi
  MUYAD=$HOOKS/muyad; PTYD=$HOOKS/muya-ptyd
else
  # The ad-hoc dev app needs test-hooks for operator-only RPCs on an optimized daemon.
  # Keep these binaries separate from the release artifacts and the unhooked RSS fixtures.
  GUI_BUILD="$NATIVE/target/gateway-hooks"
  GUI_LOG="$NATIVE/target/gateway-gui-build.log"
  if ! (cd "$NATIVE" && cargo build --locked --release -p muyad --features test-hooks --bin muyad --target-dir "$GUI_BUILD") >"$GUI_LOG" 2>&1 ||
     ! (cd "$NATIVE" && cargo build --locked --release -p muya-ptyd --bin muya-ptyd --target-dir "$GUI_BUILD") >>"$GUI_LOG" 2>&1; then
    bad "building the optimized GUI test daemons failed"
    tail -20 "$GUI_LOG"
    exit 1
  fi
  MUYAD=$GUI_BUILD/release/muyad; PTYD=$GUI_BUILD/release/muya-ptyd
  RSS_BUILD="$NATIVE/target/gateway-measure"
  # The workspace tests run test-hooks binaries from target/debug.
  (cd "$NATIVE" && cargo build --locked -p muyad -p muya-ptyd --target-dir "$RSS_BUILD" >/dev/null 2>&1) || {
    bad "building the debug daemons for the RSS comparison failed"
    exit 1
  }
  RSS_MUYAD=$RSS_BUILD/debug/muyad; RSS_PTYD=$RSS_BUILD/debug/muya-ptyd
fi

WORK=$(mktemp -d /tmp/muya-gw.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
PY_ARGS=()
stop_stack() {
  for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done
  for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done
  PIDS=()
}
cleanup() {
  stop_stack
  chmod -R u+rwx "$WORK" 2>/dev/null; rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Step 8 needs the broker to find this Claude session: it runs `claude agents --json` and matches the session's pid to the
# caller's ancestors. The broker runs under a FAKE HOME, where ~/.local/bin (the usual home of the current claude) does not
# exist, and a stale claude earlier on PATH (an old Homebrew one) rejects `--json`: the broker then finds no session and the
# audit lines carry an empty id. So pick, from THIS environment, the first claude that really answers `agents --json`
# (capability, not presence) and put its folder first on the broker's PATH.
CLAUDE_DIR=""
if [ -n "${CLAUDE_CODE_SESSION_ID:-}" ]; then
  for c in $(type -aP claude 2>/dev/null) "$HOME/.local/bin/claude" "$HOME/.local/share/claude/bin/claude" /opt/homebrew/bin/claude /usr/local/bin/claude; do
    [ -x "$c" ] || continue
    if "$c" agents --json </dev/null 2>/dev/null | python3 -I -c 'import json,sys; json.load(sys.stdin)' 2>/dev/null; then CLAUDE_DIR=$(dirname "$c"); break; fi
  done
  if [ -z "$CLAUDE_DIR" ]; then bad "step 8 needs a claude that answers 'agents --json' (none found: the broker could not verify this session)"; exit 1; fi
fi

# start_stack NAME MUYAD PTYD → sets STACK_HOME, STACK_SOCK, appends the pids it started to PIDS.
start_stack() {
  local name=$1 muyad=$2 ptyd=$3 dir=$WORK/$1
  mkdir -p "$dir/home/.claude" "$dir/cwd"
  STACK_HOME=$dir/home; STACK_SOCK=$dir/b.sock
  local extra=()
  local stack_path="${CLAUDE_DIR:+$CLAUDE_DIR:}$PATH"
  if [ "$name" = downstream ]; then
    mkdir -p "$dir/bin" "$dir/stale" "$STACK_HOME/.claude"
    printf '#!/bin/sh\nexit 1\n' > "$dir/stale/claude"
    chmod +x "$dir/stale/claude"
    printf '#!/bin/sh\necho "muya-gateway-path=$HOME/bin:/usr/bin:/bin:/usr/sbin:/sbin"\n' > "$dir/bin/login-shell"
    printf '#!/bin/sh\necho "[]"\n' > "$dir/bin/opencode"
    cat > "$dir/bin/claude" <<'CLI'
#!/bin/sh
if [ "$1" = agents ]; then
  # The verifier writes its own pid here while it plays an agent session (docs/prd-agent-add-mcp.md).
  if [ -f "$HOME/agent-pid" ]; then
    printf '[{"sessionId":"sess-agent-verify","pid":%s,"kind":"interactive","cwd":"/tmp","status":"idle"}]\n' "$(cat "$HOME/agent-pid")"
  else
    echo "[]"
  fi
elif [ "$1" = mcp ] && [ "$2" = list ]; then
  printf '%s\n' 'hook_fixture: fixture - Connected'
  if [ "$PWD" = "$HOME/project" ]; then
    printf '%s\n' 'project_fixture: fixture - Needs authentication'
  fi
else
  exit 1
fi
CLI
    chmod +x "$dir/bin/login-shell" "$dir/bin/opencode" "$dir/bin/claude"
    mkdir -p "$STACK_HOME/bin"
    stack_path="$dir/stale:$dir/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    extra=(MUYA_TEST_GATEWAY_IDLE_MS=2200 MUYA_TEST_GATEWAY_RELAY="$SIDECAR" SHELL="$dir/bin/login-shell")
  fi
  if [ "$RC" != 1 ] && [ "$name" = main ]; then
    mkdir -p "$dir/stale" "$dir/bin" "$STACK_HOME/.codex" "$STACK_HOME/.local/share/opencode"
    printf '#!/bin/sh\n[ "$1" = --version ] && { echo 2.1.78; exit 0; }; exit 1\n' > "$dir/stale/claude"
    chmod +x "$dir/stale/claude"
    cp "$HERE/mcp-gateway-model-fixture.py" "$dir/bin/fixture.py"
    cat > "$dir/bin/claude" <<'CLI'
#!/bin/sh
if [ "$1" = -p ] && [ "$4" != --help ]; then
  /usr/bin/env > "$HOME/model-child-env"
fi
exec /usr/bin/python3 "${0%/*}/fixture.py" "$@"
CLI
    printf '#!/bin/sh\necho "[]"\n' > "$dir/bin/opencode"
    mkdir -p "$STACK_HOME/.opencode/bin"
    cp "$dir/bin/opencode" "$STACK_HOME/.opencode/bin/opencode"
    chmod +x "$dir/bin/claude" "$dir/bin/opencode" "$STACK_HOME/.opencode/bin/opencode"
    printf '%s\n' '{"value":"CLAUDE-CREDENTIAL-SENTINEL"}' > "$STACK_HOME/.claude/.credentials.json"
    printf '%s\n' '{"value":"CODEX-CREDENTIAL-SENTINEL"}' > "$STACK_HOME/.codex/auth.json"
    printf '%s\n' '{"value":"OPENCODE-CREDENTIAL-SENTINEL"}' > "$STACK_HOME/.local/share/opencode/auth.json"
    stack_path="$dir/stale:$dir/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    printf '#!/bin/sh\nprintf "muya-login-path=%%s\\n" "$PATH"\n' > "$dir/bin/login-shell"
    chmod +x "$dir/bin/login-shell"
    extra=(MUYA_FIXTURE_VAULT=VAULT-SENTINEL-3821 SHELL="$dir/bin/login-shell")
  fi
  if [[ "$name" = mnew* ]]; then
    printf '%s\n' '{"mcpSearchModel":{"cli":"claude","model":"haiku"}}' > "$STACK_HOME/.claude/muya-app.json"
  fi
  # Run from inside a Claude session, the broker needs the real session registry to verify the caller.
  [ -n "${CLAUDE_CODE_SESSION_ID:-}" ] && extra+=(CLAUDE_CONFIG_DIR="$HOME/.claude" MUYA_FIXTURE_REAL_CLAUDE="$CLAUDE_DIR/claude")
  env HOME="$dir/home" TMPDIR="$dir" MUYA_PTYD_EXIT_WITH_PARENT=1 "$ptyd" --socket "$dir/p.sock" >"$dir/ptyd.log" 2>&1 &
  PIDS+=($!); STACK_PTYD=$!
  for _ in $(seq 100); do [ -S "$dir/p.sock" ] && break; sleep 0.1; done
  env HOME="$STACK_HOME" PATH="$stack_path" TMPDIR="$dir" CODEX_HOME="$STACK_HOME/.codex" \
    XDG_CONFIG_HOME="$STACK_HOME/.config" XDG_DATA_HOME="$STACK_HOME/.local/share" \
    MUYA_SSH_BROKER_SOCK="$STACK_SOCK" ${extra[@]+"${extra[@]}"} \
    "$muyad" --socket "$dir/m.sock" --ptyd "$dir/p.sock" --broker --state-dir "$dir" >"$dir/muyad.log" 2>&1 &
  PIDS+=($!); STACK_MUYAD=$!
  for _ in $(seq 150); do [ -S "$STACK_SOCK" ] && break; sleep 0.1; done
  [ -S "$STACK_SOCK" ]
}

if ! start_stack main "$MUYAD" "$PTYD"; then bad "the throwaway broker never bound its socket"; sed -n 1,10p "$WORK/main/muyad.log"; exit 1; fi
if [ "$RC" != 1 ] && [ "$HEADLESS" != 1 ]; then
  APP="$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative"
  if [ ! -x "$APP" ]; then
    (cd "$NATIVE" && bash app/build.sh) || { bad "could not build the debug app"; exit 1; }
  fi
  SHOTS=${INV_SHOTS:-$HERE/screenshots}
  mkdir -p "$SHOTS"
  APP_SOCK="$WORK/main/app.sock"
  env HOME="$STACK_HOME" TMPDIR="$WORK/main" MUYA_SOCKET="$WORK/main/m.sock" \
    MUYA_DEBUG_SOCKET="$APP_SOCK" "$APP" >"$WORK/main/app.log" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 100); do [ -S "$APP_SOCK" ] && break; sleep 0.1; done
  [ -S "$APP_SOCK" ] || { bad "the throwaway app never bound its debug socket"; exit 1; }
  PY_ARGS=("$BASE_SIDECAR" "$APP_SOCK" "$SHOTS" "$STACK_MUYAD")
elif [ "$RC" != 1 ]; then
  PY_ARGS=("$BASE_SIDECAR" "" "" "$STACK_MUYAD")
fi
GOLDEN=$NATIVE/crates/muya-tool-catalog/tests/golden/tools-list-45.json
python3 -I "$HERE/verify-mcp-gateway.py" "$SIDECAR" "$STACK_HOME" "$STACK_SOCK" "$GOLDEN" "$RC" ${PY_ARGS[@]+"${PY_ARGS[@]}"} || fails=$((fails + 1))
stop_stack

if [ "$RC" != 1 ] && [ "$HEADLESS" = 1 ]; then
  if start_stack downstream "$HOOKS/muyad" "$PTYD"; then
    python3 -I "$HERE/verify-mcp-downstream.py" "$SIDECAR" "$STACK_HOME" "$STACK_SOCK" \
      "$WORK/downstream/m.sock" "$STACK_MUYAD" "$HOOKS/mcp-gateway-fixture" || fails=$((fails + 1))
  else
    bad "could not start the downstream fixture stack"
  fi
  stop_stack
elif [ "$RC" != 1 ]; then
  HOOKS=$NATIVE/target/gateway-hooks/debug
  if cargo build --locked -p muyad --features test-hooks --bin muyad --bin mcp-gateway-fixture --target-dir target/gateway-hooks >/dev/null 2>&1 &&
      start_stack downstream "$HOOKS/muyad" "$RSS_PTYD"; then
    DOWNSTREAM_APP="$WORK/downstream/app.sock"
    env HOME="$STACK_HOME" TMPDIR="$WORK/downstream" MUYA_SOCKET="$WORK/downstream/m.sock" \
      MUYA_DEBUG_SOCKET="$DOWNSTREAM_APP" "$APP" >"$WORK/downstream/app.log" 2>&1 &
    PIDS+=($!)
    for _ in $(seq 100); do [ -S "$DOWNSTREAM_APP" ] && break; sleep 0.1; done
    if [ -S "$DOWNSTREAM_APP" ]; then
      python3 -I "$HERE/verify-mcp-downstream.py" "$SIDECAR" "$STACK_HOME" "$STACK_SOCK" \
        "$WORK/downstream/m.sock" "$STACK_MUYAD" "$HOOKS/mcp-gateway-fixture" "$DOWNSTREAM_APP" "$SHOTS" || fails=$((fails + 1))
    else
      bad "the downstream fixture app never bound its debug socket"
    fi
  else
    bad "could not start the downstream fixture stack"
  fi
  stop_stack
fi

# Step 13: six isolated debug stacks, sampled individually 60 s after their
# sockets bind. They idle in parallel so the measurement costs one minute.
sample_rss() (
  PIDS=()
  trap stop_stack EXIT
  trap 'exit 130' INT TERM
  local kind=$1 i=$2 m=$3 p=$4 sample=
  start_stack "m$kind$i" "$m" "$p" || exit 1
  if [ "$i" = 1 ]; then
    top -l 2 -s 60 -pid "$STACK_MUYAD" -stats pid,cpu,time,idlew > "$WORK/top-$kind" 2>/dev/null &
    sample=$!
  fi
  sleep 60
  local rss
  rss=$(ps -o rss= -p "$STACK_MUYAD" | tr -d ' ')
  [ -n "$rss" ] || exit 1
  printf '%s\n' "$rss" > "$WORK/rss-$kind-$i"
  if [ -n "$sample" ]; then
    wait "$sample" || exit 1
    awk -v pid="$STACK_MUYAD" -v kind="$kind" '$1 == pid { line=$0 } END { print "MEASURE idle_sample_" kind "=" line }' "$WORK/top-$kind"
  fi
)

if [ "$RC" = 1 ]; then
  echo "SKIP step 13 muyad memory (release-check mode: compares with the BASE daemons)"
elif [ "$HEADLESS" = 1 ]; then
  echo "SKIP step 13 muyad memory (headless MCP checks)"
else
  for i in 1 2 3; do
    sample_rss new "$i" "$RSS_MUYAD" "$RSS_PTYD" &
    PIDS+=($!)
    sample_rss base "$i" "$BASE_DIR/muyad" "$BASE_DIR/muya-ptyd" &
    PIDS+=($!)
  done
  sampled=1
  for p in "${PIDS[@]}"; do
    wait "$p" || sampled=0
  done
  PIDS=()
  if [ "$sampled" = 0 ]; then
    bad "step 13 one or more daemon samples failed"
  else
    new=(); base=()
    for i in 1 2 3; do
      new+=("$(cat "$WORK/rss-new-$i")")
      base+=("$(cat "$WORK/rss-base-$i")")
    done
    med() { printf '%s\n' "$@" | sort -n | sed -n 2p; }
    MN=$(med "${new[@]}"); MB=$(med "${base[@]}")
    echo "MEASURE muyad_rss_kb new=${new[*]} median=$MN base=${base[*]} median=$MB diff=$((MN - MB))"
    if [ $((MN - MB)) -le 5120 ]; then ok "step 13 muyad RSS median $MN KB vs BASE $MB KB (difference $((MN - MB)) KB, limit 5120)"; else bad "step 13 muyad RSS median $MN KB vs BASE $MB KB: difference $((MN - MB)) KB exceeds 5120"; fi
  fi
fi

[ "$fails" -eq 0 ] && echo "ALL PASS" || echo "$fails FAIL"
[ "$fails" -eq 0 ]
