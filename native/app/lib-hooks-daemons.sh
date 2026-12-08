# Shared by the PRD verify scripts: make sure BIN holds muyad + muya-ptyd built with --features test-hooks.
# Other verify scripts rebuild them without the feature, which shows up later as "unknown method debug.history".
hooks_built() { LC_ALL=C grep -aq "debug.history" "$1/muyad" 2>/dev/null && LC_ALL=C grep -aq "MUYA_TEST_HANDOFF_PAUSE_MS" "$1/muya-ptyd" 2>/dev/null; }
ensure_hooks_daemons() {
  local bin=$1 native=$2
  hooks_built "$bin" && return 0
  if [ -z "${MUYA_BIN_DIR:-}" ]; then
    echo "daemons in $bin lack test-hooks; rebuilding with --features test-hooks" >&2
    (cd "$native" && cargo build -q -p muyad -p muya-ptyd --features test-hooks) || { echo "FAIL cargo build --features test-hooks"; return 1; }
    hooks_built "$bin" && return 0
  fi
  echo "FAIL $bin/muyad or muya-ptyd was built without test-hooks: (cd native && cargo build -p muyad -p muya-ptyd --features test-hooks)"; return 1
}
