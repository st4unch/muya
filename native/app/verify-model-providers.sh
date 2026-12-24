#!/usr/bin/env bash
# muya-verify: headless
# docs/prd-agent-model-providers.md, Phase 1: a model provider from the app's RPC to the agent's answer, on real daemons under a
# throwaway HOME with their own sockets, the stand-in Pi and the fake provider on loopback. No app is launched and nothing of the
# running Muya is touched. With MUYA_TEST_PI=<app-1.11.0> the checks with the real Pi run too.
# The same in the real app (add, review, import, an agent's proposal; AC-25 to 43, 67, 68) is verify-agent-configuration.sh.
set -uo pipefail
cd "$(dirname "$0")/.."            # native/
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash scripts/ghostty-env.sh)"
cargo build --locked -q -p muyad --features test-hooks --bin muyad --bin model-provider-fixture || { echo "FAIL build of muyad"; exit 1; }
cargo build --locked -q -p muya-mcp --bin muya-ssh-mcp || { echo "FAIL build of the sidecar"; exit 1; }
cargo build --locked -q -p muya-ptyd || { echo "FAIL build of muya-ptyd"; exit 1; }
fails=0
run() {
  local name=$1; shift
  if out=$("$@" 2>&1) && ! grep -q "running 0 tests" <<<"$out"; then
    echo "PASS $name: $(grep 'test result' <<<"$out" | tail -1)"
  else
    echo "FAIL $name"; grep -E "panicked|FAILED|test result|^error" <<<"$out" | head -20; fails=$((fails + 1))
  fi
}
for t in model_providers model_providers_memory model_providers_rpc model_providers_choose model_providers_run model_providers_import model_providers_propose; do
  run "$t" cargo test --locked -p muyad --features test-hooks --test "$t"
done
if [ -n "${MUYA_TEST_PI:-}" ]; then
  run model_providers_real cargo test --locked -p muyad --features test-hooks --test model_providers_real -- --ignored --test-threads=1
else
  echo "SKIP model_providers_real: MUYA_TEST_PI is not set"
fi
echo "verify-model-providers: $fails failure(s)"
exit $((fails > 0))
