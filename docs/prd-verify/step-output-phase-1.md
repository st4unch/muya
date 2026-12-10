# Step Output — Phase: phase-1

> This file is append-only. Each implementation/fix round adds a new `## Retry N` block. Never delete earlier retries.

---

## Retry 0

**Time:** 2026-12-10
**Subagent:** prd-run-impl (MCP server domain)
**Model (probe):** claude-sonnet-5-5

### Target ACs
- [x] AC-1 .. AC-9, AC-11, AC-12, AC-44, AC-52 (self-assessed, evidence below)
- [ ] AC-10 (e2e agent path): implemented (default `SIDECAR` is the native sidecar, built by `run.sh`), not run: left to verification
- [ ] AC-47 (verify scripts): precondition met (`native/target/debug/muya-ssh-mcp` exists after `cargo build --workspace`), scripts not run: left to verification

### Changed Files
- new `native/crates/muya-mcp/` (`Cargo.toml`, `build.rs`, `src/main.rs`, `tests/connect.rs`, `tests/direct_parity.rs`, `tests/parity_table.json`); `native/Cargo.lock` (+`muya-mcp` only)
- `native/scripts/bundle.sh` (sidecar block + self-check), `native/scripts/e2e-ssh/run.sh`, `native/tests/ac4-tools-list.sh`
- `native/crates/muyad/tests/broker.rs`, `ac22.rs`, `launch_agent.rs` (native sidecar, skip branches removed)
- `docs/SYSTEM.md` (§15.8)

### Concrete Check Results (summary)
- AC-1: build with and without `--features e2e-sidecar` exit 0; deps exactly `serde_json` (preserve_order), `libc`.
- AC-2: `diff` vs `git show BASE:` source = one line (`APP_VERSION`, `env!("MUYA_APP_VERSION")`); `build.rs` reads `package.json`, `rerun-if-changed`, panics naming the file.
- AC-3/4/6: `native/crates/muya-mcp/tests/connect.rs` 3 tests pass (snapshot byte-equal, `--version` literal `865da32e`, silent stub: 0 connections, < 1 s); snapshot diff vs BASE empty.
- AC-5: 5 classic unit tests run and pass in `cargo test -p muya-mcp`.
- AC-7: `git grep src-tauri` over the five files empty; `target/(debug|release)/muya-ssh-mcp` pattern empty; `cargo test -p muyad --test broker --test ac22`: `test result: ok` x2, `could not compile` 0, `SKIPPED` 0; `ac4-tools-list.sh` prints `byte-identical`; `cargo test --workspace --no-run` exit 0.
- AC-8: `cd "$REPO/src-tauri"` count 0; e2e bundle exit 0, executable sidecar with `test build refuses`, the no-feature build has none; stand-ins (stale version; empty tools list) exit 1 with `stale sidecar`.
- AC-9: `sign.sh` unchanged; ad-hoc signed e2e bundle sidecar identifier `com.staunch.muya.e2e.mcp` (the e2e namespace; release flavour gives `com.staunch.muya.mcp` by the same script line).
- AC-11: all nine `grep -c` terms >= 1.
- AC-12: `git diff --stat BASE -- src src-tauri` empty; `native/Cargo.lock` adds only `muya-mcp`.
- AC-44: `45 compared, 44 reached the broker`; oracle differs from itself on no field (masks: none); negative control: a sidecar wrapper that mutates the output makes the test fail; `MUYA_PARITY_SIDECAR=/nonexistent` panics.
- AC-52: (a) exit 0. (b) 1006 BASE keys: all BASE ok keys `ok`; only FAILED key is `handoff_link_verifies_ptyd_peer_g_ledger` (ruling 1, same assertion as BASE); no `could not compile`, no abort line; 9 new keys. (d) `--include-ignored` run exit 0. (f) 2/0/0. (g) `byte-identical`. Records (untracked) `native/target/gateway-records/phase1-native-run1.log` sha256 `c2da3404c575950563c085cab542faf0c1147397c52070908b90f53a7c021cd6`, `phase1-ac52d.log`, `phase1-ac7.log`, `phase1-bundle-*.log`.

### LLM Verification Results
- AC-1..9, 11, 12, 44, 52: self-assessed PASS (see above). AC-10, AC-47: not evaluated by this round.

### Deviations from PRD
NONE. Notes: AC-9 was checked on the e2e flavour (the bundle AC-8 produces), identifier `com.staunch.muya.e2e.mcp`, which `sign.sh` derives from the bundle id; AC-52 was run once (no failing key, so no second run).

### Decisions Made This Round
- `native/scripts/e2e-ssh/run.sh` builds the native sidecar itself when the caller did not set `SIDECAR` (a fresh checkout has no artifact); a caller-given `SIDECAR` (the oracle for the base record) is never rebuilt.
- Test helpers build the sidecar into `native/target/sidecar-test` with `--locked -p muya-mcp`.
- `build.rs` reads the top-level `"version"` line of `package.json` without a JSON dependency (AC-1 allows exactly two dependencies).

### Commits
See `git log BASE..HEAD` on `feat/mcp-gateway`: one commit per AC group (AC-1/2/5, AC-3/4/6/44, AC-7, AC-11, AC-8/9, this file).
