#!/usr/bin/env bash
# Parallel pre-release gate for Muya 5: cargo tests, Swift tests and every native/app/verify-*.sh, with exit 1 on any real failure.
#
#   bash native/scripts/gate.sh                      results in a fresh /tmp/muya-gate.* dir (printed at the start)
#   GATE_LOG=<dir> bash native/scripts/gate.sh       results in <dir>: summary.txt, <name>.log, <name>.rc, bin-plain/, bin-hooks/
#   GATE_POOL=<n>                                    headless pool size (default: cores/4, 2..6)
#   GATE_ONLY="verify-p0 verify-files"               run only these verify scripts (cargo and Swift tests are skipped)
#   MUYA_GATE_BASE=<dir>                            prepared base for companion verify scripts
#   GATE_SKIP_TESTS=1                                skip cargo and Swift tests (verify scripts only)
#   GATE_CARGO_JOBS=<n>                              cargo jobs for the gate and every cargo it starts (default 4)
#   GATE_SCRIPT_TIMEOUT=<s>                          one verify script gets this long (default 2400)
#
# How it is fast without being flakier:
#   1. Everything is built ONCE up front: the daemons (plain and with --features test-hooks, each copied to its own bin dir so
#      nothing the cargo test lane rebuilds can change a binary under a running script), then the app. Scripts get
#      MUYA_GATE_PREBUILT=1 (they skip their own build), MUYA_BIN_DIR and a private TMPDIR.
#   2. A verify script says what it needs in its second line: `# muya-verify: gui` (drives the app window: real or synthesized
#      keys and mouse, screenshots, frontmost/visibility) or `# muya-verify: headless` (sockets, CLI, daemons; no screen).
#      GUI scripts run strictly one after another; headless ones run N at a time beside them. No marker means gui.
#      A headless script that starts the app gets MUYA_TEST_NO_ACTIVATE=1 and MUYA_TEST_IGNORE_OCCLUSION=1, so its copy neither
#      takes the focus nor counts as hidden behind other windows.
#   3. Swift and cargo tests run in a side lane beside the GUI queue; the headless pool starts after them (they are timing-sensitive
#      and the pool compiles a lot).
#   4. verify-caller-binding proves the process-ancestry binding to a Claude session: start the gate from a Claude session
#      (a terminal run without a `claude` ancestor cannot pass that one script).
#   5. A script that failed is run again once, alone, after everything else has finished. Only that second result counts;
#      the first failure is still listed as "recovered on rerun" so flakiness stays visible.
set -uo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
NATIVE=$(cd "$HERE/.." && pwd)
ROOT=$(cd "$NATIVE/.." && pwd)
APP=$NATIVE/app
PARTS=$NATIVE/labs/scripts/gate-parts.sh
WITH_PARTS=
[ ! -f "$NATIVE/labs/Cargo.toml" ] || WITH_PARTS=1
NCPU=$(sysctl -n hw.ncpu 2>/dev/null || echo 4)
# Pool size: the GUI queue is the critical path (~45 min); the headless total (~30 min of work, longest script 12 min) fits in
# three workers. More workers only take CPU from the GUI scripts (AX audit, timing budgets), so: cores/4, at least 2, at most 6.
POOL=${GATE_POOL:-$((NCPU / 4))}; [ "$POOL" -lt 2 ] && POOL=2; [ "$POOL" -gt 6 ] && POOL=6
export GATE_TIMEOUT=${GATE_SCRIPT_TIMEOUT:-2400}
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH OPENCODE_DISABLE_AUTOUPDATE=1
# Tests and verify scripts point HOME at a throwaway dir and still run cargo (the hooked-ptyd build is `cargo build`):
# without these two the child cargo looks for its registry under the fake HOME and fails with "no matching package".
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
# Every cargo the gate starts (the test lane and the builds inside mcp-gateway / durable-restore) is capped, so compiling does
# not starve the GUI scripts: a GUI script measured 30% slower beside uncapped compiles.
export CARGO_BUILD_JOBS=${GATE_CARGO_JOBS:-4}
[ -d "$HOME/.rustup" ] && export RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}

# ---- one verify script (also the xargs entry point: gate.sh __one <name> [rerun]) --------------------------------------------
verify_path() {
  if [ -f "$APP/$1.sh" ]; then printf '%s\n' "$APP/$1.sh"
  elif [ -n "$WITH_PARTS" ]; then bash "$PARTS" path "$1"
  fi
}
marker() { local path; path=$(verify_path "$1"); [ -n "$path" ] && sed -n 's/^# muya-verify: *\([a-z]*\).*/\1/p' "$path" | head -1; }
# Leaks: a daemon or app copy the gate built (so its path lies under $GATE_LOG or $APP/build) that outlives the script that
# started it. Only those paths are ever matched, so the operator's Muya and anything else on the machine are never touched.
# gate_procs [needle]: "pid<TAB>command" of the gate's own binaries still running; with a needle, only those whose command
# line contains it (a script's sockets and state dirs live under its private TMPDIR).
gate_procs() {
  ps -axww -o pid=,command= | awk -v a="$GATE_LOG/bin-" -v b="$APP/build/" -v n="${1:-}" '
    { pid = $1; sub(/^ *[0-9]+ /, ""); exe = $1 }
    (index(exe, a) == 1 || index(exe, b) == 1) && (n == "" || index($0, n) > 0) { print pid "\t" $0 }'
}
# reap_leaks <label> [needle]: stop what is left, record it in leaks.txt (TERM, then KILL after 3 s).
reap_leaks() {
  local label=$1 left pids
  left=$(gate_procs "${2:-}"); [ -n "$left" ] || return 0
  pids=$(printf '%s\n' "$left" | cut -f1)
  printf '%s\n' "$left" | sed "s|^|$label\t|" >> "$GATE_LOG/leaks.txt"
  kill $pids 2>/dev/null; sleep 3; kill -9 $pids 2>/dev/null
  return 0
}
run_one() {
  local n=$1 tag=${2:-} log rc T bin path args=() runner=()
  log=$GATE_LOG/$n${tag:+.$tag}.log
  T=$(mktemp -d /tmp/mg.XXXXXX)                      # short: unix socket paths are limited to 104 bytes
  bin=$GATE_LOG/bin-plain
  path=$(verify_path "$n")
  if [ -z "$path" ]; then echo "unknown verify script: $n" >"$log"; echo 2 > "$GATE_LOG/$n${tag:+.$tag}.rc"; rm -rf "$T"; return; fi
  if [ "$path" = "$APP/$n.sh" ]; then
    grep -q 'lib-hooks-daemons\|verify-update-keeps-sessions.sh' "$path" && bin=$GATE_LOG/bin-hooks
    runner=(bash "$path")
  else
    bash "$PARTS" needs-hooks "$n" && bin=$GATE_LOG/bin-hooks
    runner=(bash "$PARTS" run "$n")
  fi
  [ "$n" = verify-caller-binding ] && args=("$bin/muyad")
  # A headless script may still start a copy of the app (to read its replica over the debug socket). That copy must not take
  # the focus from the GUI script that holds it, and must not count as hidden because other windows lie over it.
  local bg=(); [ "$(marker "$n")" = headless ] && bg=(MUYA_TEST_NO_ACTIVATE=1 MUYA_TEST_IGNORE_OCCLUSION=1)
  ( cd "$APP" && env ${bg[@]+"${bg[@]}"} TMPDIR=$T MUYA_BIN_DIR=$bin MUYA_GATE_PREBUILT=1 perl -e '
      my $t = shift; my $p = fork(); if (!$p) { exec @ARGV or exit 127 }
      $SIG{ALRM} = sub { kill "TERM", $p; sleep 8; kill "KILL", $p; };
      alarm $t; waitpid($p, 0); exit(($? >> 8) || ($? & 127 ? 124 : 0));' "$GATE_TIMEOUT" "${runner[@]}" ${args[@]+"${args[@]}"} ) </dev/null >"$log" 2>&1
  rc=$?
  reap_leaks "$n${tag:+.$tag}" "$T"
  rm -rf "$T"
  echo "$rc" > "$GATE_LOG/$n${tag:+.$tag}.rc"
  echo "$n${tag:+.$tag} rc=$rc" >> "$GATE_LOG/progress.txt"
  # Screenshots and measurements.json are written next to the sources; keep the tree clean after each GUI script (one at a time).
  [ "$(marker "$n")" = headless ] || { git -C "$ROOT" checkout -- native/app/screenshots native/app/measurements.json 2>/dev/null; git -C "$ROOT" clean -fdq native/app/screenshots 2>/dev/null; }
  return 0
}
if [ "${1:-}" = __one ]; then run_one "$2" "${3:-}"; exit 0; fi

eval "$(bash "$NATIVE/scripts/ghostty-env.sh")"   # the one-script entry point above inherits this environment
# ---- set-up -----------------------------------------------------------------------------------------------------------------
export GATE_LOG=${GATE_LOG:-$(mktemp -d /tmp/muya-gate.XXXXXX)}
mkdir -p "$GATE_LOG"; GATE_LOG=$(cd "$GATE_LOG" && pwd -P); export GATE_LOG
S=$GATE_LOG/summary.txt; : > "$S"; : > "$GATE_LOG/progress.txt"
say() { echo "$*" | tee -a "$S"; }
T0=$(date +%s)
stamp() { echo "$(( $(date +%s) - T0 ))s"; }
say "gate: results in $GATE_LOG (pool $POOL, $NCPU cores)"

snapshot_bins() { # <dest>: every executable the debug build produced, copied so a later rebuild cannot change it
  mkdir -p "$1"; local f
  for f in "$NATIVE"/target/debug/*; do [ -f "$f" ] && [ -x "$f" ] && cp "$f" "$1/"; done
}
{
  say "build: cargo build --workspace ($(stamp))"
  {
    (cd "$NATIVE" && cargo build --locked --workspace --exclude muyad --exclude muya-mcp) &&
      bash "$HERE/build-product.sh" daemon --target-dir "$NATIVE/target" &&
      bash "$HERE/build-product.sh" sidecar --target-dir "$NATIVE/target"
  } >"$GATE_LOG/build-cargo.log" 2>&1 || { say "FAIL build: cargo (see $GATE_LOG/build-cargo.log)"; exit 2; }
  if [ -n "$WITH_PARTS" ]; then
    bash "$PARTS" build "$NATIVE/target" "$GATE_LOG" >"$GATE_LOG/build-parts.log" 2>&1 || { say "FAIL build: companion programs (see $GATE_LOG/build-parts.log)"; exit 2; }
  fi
  TRIPLE=$(rustc -Vv | sed -n 's/^host: //p')
  mkdir -p "$ROOT/src-tauri/binaries" && cp "$NATIVE/target/debug/muya-ssh-mcp" "$ROOT/src-tauri/binaries/muya-ssh-mcp-$TRIPLE" || { say "FAIL staging sidecar for Tauri"; exit 2; }
  # Two scripts (vault-unlock, secrets-parity) drive classic Muya's original password-store code, a gitignored helper binary.
  CLASSIC=$NATIVE/tools/classic-vault/target/debug/classic-vault
  if [ ! -x "$CLASSIC" ]; then
    say "set-up: building the classic-vault helper (not in this checkout)"
    bash "$NATIVE/scripts/build-classic-vault.sh" >"$GATE_LOG/classic-vault-build.log" 2>&1 || { say "FAIL set-up: classic-vault helper did not build ($GATE_LOG/classic-vault-build.log)"; exit 2; }
  fi
  snapshot_bins "$GATE_LOG/bin-plain"
  say "build: daemons with --features test-hooks ($(stamp))"
  {
    (cd "$NATIVE" && cargo build --locked -p muyad -p muya-ptyd --features test-hooks) &&
      bash "$HERE/build-product.sh" daemon --features test-hooks --target-dir "$NATIVE/target"
  } >"$GATE_LOG/build-hooks.log" 2>&1 || { say "FAIL build: test-hooks daemons (see $GATE_LOG/build-hooks.log)"; exit 2; }
  snapshot_bins "$GATE_LOG/bin-hooks"
  say "build: app ($(stamp))"
  bash "$APP/build.sh" >"$GATE_LOG/build-app.log" 2>&1 || { say "FAIL build: app/build.sh (see $GATE_LOG/build-app.log)"; exit 2; }
}

# ---- the lists --------------------------------------------------------------------------------------------------------------
ALL=(); for f in "$APP"/verify-*.sh; do ALL+=("$(basename "$f" .sh)"); done
if [ -n "$WITH_PARTS" ]; then
  while IFS= read -r n; do
    [ -f "$APP/$n.sh" ] || ALL+=("$n")
  done < <(bash "$PARTS" list)
fi
if [ -n "${GATE_ONLY:-}" ]; then ALL=(); for n in $GATE_ONLY; do ALL+=("$n"); done; fi
LONG_FIRST=" verify-durable-restore verify-mcp-gateway verify-update-takeover verify-permission-mode verify-prompt-answer verify-workspace-scope verify-session-identity "
# Scripts whose result depends on a quiet machine (Accessibility audits, timing budgets, CPU samples) go to the END of the
# GUI queue, when the cargo/Swift lane and the pool have finished their compile-heavy start.
QUIET_LAST=" verify-4e verify-pages verify-switch-guard verify-ac9 verify-ac21 "
GUI=(); GUI_LATE=(); HEAD_LONG=(); HEAD_REST=()
for n in "${ALL[@]}"; do
  if [ "$(marker "$n")" = headless ]; then
    case "$LONG_FIRST" in *" $n "*) HEAD_LONG+=("$n") ;; *) HEAD_REST+=("$n") ;; esac
  else
    case "$QUIET_LAST" in *" $n "*) GUI_LATE+=("$n") ;; *) GUI+=("$n") ;; esac
  fi
done
GUI+=(${GUI_LATE[@]+"${GUI_LATE[@]}"})
HEADLESS=(${HEAD_LONG[@]+"${HEAD_LONG[@]}"} ${HEAD_REST[@]+"${HEAD_REST[@]}"})
say "verify scripts: ${#ALL[@]} (gui ${#GUI[@]}, headless ${#HEADLESS[@]})"

# ---- lanes ------------------------------------------------------------------------------------------------------------------
PIDS=()
# One side lane: Swift and cargo tests first (about 5 minutes, and timing-sensitive: a handoff test waits 2 s for a probe), THEN the
# headless pool. The GUI queue is the critical path (~45 min) and the pool fits well inside it, so the pool starts late and the
# tests never compete with its compiles (mcp-gateway builds a release daemon, durable-restore runs cargo test).
(
  if [ -z "${GATE_ONLY:-}" ] && [ -z "${GATE_SKIP_TESTS:-}" ]; then
    bash "$APP/build.sh" test >"$GATE_LOG/swift-tests.log" 2>&1; echo $? > "$GATE_LOG/swift-tests.rc"
    (cd "$NATIVE" && cargo test --locked --workspace --no-fail-fast -j "$CARGO_BUILD_JOBS") >"$GATE_LOG/cargo-workspace.log" 2>&1; echo $? > "$GATE_LOG/cargo-workspace.rc"
    if [ -n "$WITH_PARTS" ]; then
      bash "$PARTS" test "$NATIVE/target" >"$GATE_LOG/cargo-parts.log" 2>&1; echo $? > "$GATE_LOG/cargo-parts.rc"
    fi
  fi
  if [ "${#HEADLESS[@]}" -gt 0 ]; then
    printf '%s\n' "${HEADLESS[@]}" | xargs -P "$POOL" -I{} bash "$HERE/gate.sh" __one {}
  fi
) &
PIDS+=($!)
say "lanes started ($(stamp))"
for n in ${GUI[@]+"${GUI[@]}"}; do run_one "$n"; done
wait ${PIDS[@]+"${PIDS[@]}"} 2>/dev/null
say "first pass done ($(stamp))"

# ---- reruns: a failed script runs once more, alone ---------------------------------------------------------------------------
FIRST_FAIL=(); FINAL_FAIL=(); RECOVERED=()
for n in "${ALL[@]}"; do
  [ "$(cat "$GATE_LOG/$n.rc" 2>/dev/null || echo 99)" = 0 ] && continue
  FIRST_FAIL+=("$n"); say "rerun alone: $n (first run rc=$(cat "$GATE_LOG/$n.rc" 2>/dev/null))"
  run_one "$n" rerun
  if [ "$(cat "$GATE_LOG/$n.rerun.rc" 2>/dev/null || echo 99)" = 0 ]; then RECOVERED+=("$n"); else FINAL_FAIL+=("$n"); fi
done

SWIFT_LINE=; SWIFT_FAIL=0
CARGO_LINE=; CARGO_FAIL=0
if [ -f "$GATE_LOG/swift-tests.rc" ]; then
  if [ "$(cat "$GATE_LOG/swift-tests.rc")" != 0 ]; then
    say "rerun alone: swift tests"; bash "$APP/build.sh" test >"$GATE_LOG/swift-tests.rerun.log" 2>&1; echo $? > "$GATE_LOG/swift-tests.rerun.rc"
    cp "$GATE_LOG/swift-tests.rerun.log" "$GATE_LOG/swift-tests.final.log"; [ "$(cat "$GATE_LOG/swift-tests.rerun.rc")" = 0 ] || SWIFT_FAIL=1
  else cp "$GATE_LOG/swift-tests.log" "$GATE_LOG/swift-tests.final.log"; fi
  SWIFT_LINE=$(tail -1 "$GATE_LOG/swift-tests.final.log")
fi
cargo_totals() { grep -E '^test result' "$1" | awk '{p+=$4; f+=$6; i+=$8} END {printf "passed=%d failed=%d ignored=%d", p, f, i}'; }
if [ -f "$GATE_LOG/cargo-workspace.rc" ]; then
  CARGO_LINE=$(cargo_totals "$GATE_LOG/cargo-workspace.log")
  if [ "$(cat "$GATE_LOG/cargo-workspace.rc")" != 0 ]; then
    FAILED_TESTS=$(sed -n 's/^test \(.*\) \.\.\. FAILED$/\1/p' "$GATE_LOG/cargo-workspace.log" | sort -u)
    say "cargo: first run failed: $(echo $FAILED_TESTS)"
    if [ -n "$FAILED_TESTS" ]; then
      ARGS=(); for t in $FAILED_TESTS; do ARGS+=("$t"); done
      (cd "$NATIVE" && cargo test --locked --workspace --no-fail-fast -- --exact "${ARGS[@]}") >"$GATE_LOG/cargo-rerun.log" 2>&1; echo $? > "$GATE_LOG/cargo-rerun.rc"
      CARGO_RERUN="rerun alone of those tests: $(cargo_totals "$GATE_LOG/cargo-rerun.log") rc=$(cat "$GATE_LOG/cargo-rerun.rc")"
      [ "$(cat "$GATE_LOG/cargo-rerun.rc")" = 0 ] && grep -qE '^test result: ok\. [1-9]' "$GATE_LOG/cargo-rerun.log" || CARGO_FAIL=1
    else CARGO_RERUN="no failed test name found (build error?)"; CARGO_FAIL=1; fi
  fi
fi

# ---- leaks: anything of ours still running now was left by a script whose sockets are outside its TMPDIR -----------------
reap_leaks unattributed
LEAKS=$( [ -s "$GATE_LOG/leaks.txt" ] && cut -f1 "$GATE_LOG/leaks.txt" | sort | uniq -c | awk '{printf "%s%s(%d)", s, $2, $1; s=" "}' )

# ---- totals -----------------------------------------------------------------------------------------------------------------
NPASS=$(( ${#ALL[@]} - ${#FINAL_FAIL[@]} ))
say ""
say "==== gate totals ($(stamp)) ===="
[ -n "$CARGO_LINE" ] && { say "cargo:  $CARGO_LINE (first run)${CARGO_RERUN:+; $CARGO_RERUN}"; }
[ -n "$SWIFT_LINE" ] && say "swift:  $SWIFT_LINE"
say "verify: $NPASS/${#ALL[@]} pass; fail: ${FINAL_FAIL[*]:-none}"
say "recovered on rerun (flaky first run): ${RECOVERED[*]:-none}"
# A leak is stopped here and reported, not counted as a failure: the check itself passed, only its clean-up did not. Fix the
# script named here (its processes and command lines are in leaks.txt).
say "leaked processes (stopped by the gate): ${LEAKS:-none}${LEAKS:+ - see $GATE_LOG/leaks.txt}"
PARTS_FAIL=0
if [ -f "$GATE_LOG/cargo-parts.rc" ]; then
  [ "$(cat "$GATE_LOG/cargo-parts.rc")" = 0 ] || PARTS_FAIL=1
  say "companion cargo: $(cargo_totals "$GATE_LOG/cargo-parts.log")"
fi
BAD=$(( CARGO_FAIL + PARTS_FAIL + SWIFT_FAIL + ${#FINAL_FAIL[@]} ))
if [ "$BAD" = 0 ]; then say "GATE PASS"; exit 0; else say "GATE FAIL"; exit 1; fi
