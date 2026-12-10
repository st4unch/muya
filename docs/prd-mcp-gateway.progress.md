---
status: active
prd: docs/prd-mcp-gateway.md
started: 2026-12-10
max_retries_per_phase: 4  # operator: max 4 fix rounds per phase
tier_acknowledged: config
phases:
  phase-1:
    status: done
    checkpoint: "41a4503f174eb32cd5e78c8f14469075b90d650a"
    wall_clock_started_at: "2026-12-10T01:39:51Z"
    retries: 0
    previous_strategy_hashes: []
  phase-2:
    status: done
    checkpoint: "2033b61d0d800822b54cf3b9ecb0d9fa0283600d"
    wall_clock_started_at: "2026-12-10T03:27:28Z"
    retries: 0
    previous_strategy_hashes: []
  phase-3:
    status: in_progress
    checkpoint: "320550ad7ef1ca33c0ad52996804fcf6640a7368"
    wall_clock_started_at: "2026-12-10T04:02:36Z"
    retries: 0
    previous_strategy_hashes: []
---

## Phase Outputs
PRD drafted 2026-12-10 (spec-first-feature Phase 2a research → 2b draft → 2c checklist). Three PRD phases:
Phase 1 native sidecar ships (AC-1 to AC-12), Phase 2 catalog + meta-tools without the broker (AC-12 to AC-30),
Phase 3 broker audit + live verify + release prep 5.0.15 (AC-12, AC-31 to AC-43). `prd-run` fix loops are capped
at 4 rounds per phase. Next: `software-architect` acceptance gate, then `prd-review`, then `prd-run` on
`feat/mcp-gateway` cut from `origin/main` `ce8c3b9` (5.0.14).

Mechanical pre-gate, 2026-12-10: `jev-prd-check.py cites` 63 cites, 0 broken (working tree) and 0 out of range
against `origin/main`; `prd-lint.py` full, 0 P0, 0 P1. `jev-prd-check.py ac` not run.

To record before Phase 1 changes anything (PRD §10): the base commit id, the `cargo test --workspace
--no-fail-fast` failure list at base, the `e2e-ssh/run.sh agent` result at base, the classic binary's
`--version` hash (AC-4), and `muyad`'s resident memory at base (AC-39).

## Changes
| Date | File | What changed | AC |
|---|---|---|---|
| 2026-12-10 | docs/prd-mcp-gateway.md | PRD written | all |

## Decisions
- Intent Lock closed 2026-12-10 (PRD §1.5). No technical question goes back to the operator.
- The review `docs/plans/mcp-gateway-p0-p1-review.md` overrides the input plan where they differ (PRD §0, §15.5):
  search and describe run in the sidecar (D1), only `gw.record` is added to the broker, the direct path keeps
  `reject_unknown_args` (D7), the tool mode is read from `~/.claude/muya-app.json` (D8), the protection gate
  covers `src/` and `src-tauri/src/` (AC-12).
- Drafter decisions beyond the review: compact mode lists 7 tools including `bridge_send` (D9, AS4); destructive
  hints extended by `update_secret`, `compact_session`, `ssh_scp` and left unknown for the seven
  arbitrary-command tools (D12); the audit records meta-tool calls only (D15); UTC day files (D17).
- Release: Phase 3 ends at release prep. Publishing 5.0.15 is the operator's step, on the other Mac.

## Open items
- A second marker `docs/prd-mcp-gateway-p0-p1-5-0-15.progress.md` (`status: active`, three-line stub PRD) exists
  untracked; left untouched (PRD AS13).
- PRD §17 open questions 1 to 4, each owned by an agent with a default already in an AC.

## Baseline (BASE ce8c3b9)

Owner: qa-eval-developer. Raw records are untracked under `native/target/gateway-records/` (file names and sha256 below). Taken in a throwaway `git worktree` of `ce8c3b9` (HEAD `b5a75f1` adds docs only), removed afterwards; copied binaries kept.

- **BASE commit:** `ce8c3b93d7e39e5e1e5faa0f46e2586feb8c8217` (`ce8c3b9`, Release Muya 5.0.14).
- **Environment of every run below:** `CLAUDE_CODE_SESSION_ID` unset. `HOME`: a throwaway directory for all cargo runs (test, clippy); `CARGO_HOME`/`RUSTUP_HOME` exported to the account's own. The verify/e2e scripts create their own throwaway HOMEs and sockets; the shell `HOME` for them was the account's own. Toolchain `1.93.0-aarch64-apple-darwin` (no `clippy` component in it), zig 0.15. Later AC-52 and AC-48 runs use this same environment.

### Classic oracle — ACCEPTED
- Build: `cd src-tauri && cargo build --bin muya-ssh-mcp --target-dir <fresh dir>` exit 0 (`oracle-build.log` sha256 `923c6545c71a80bb23ed32919cc0e567b8f6f304f2e07853548e1ee89af103b4`), copied to `native/target/oracle/muya-ssh-mcp-base`.
- sha256 `e263b8ce963933cd47edf101accd1b885f4df9ef491adff5c00eb3527821a324`
- `--version`: `muya-mcp 5.0.14+tools-865da32e` (`V` = `version` of `git show ce8c3b9:package.json` = `5.0.14`; `H` = `865da32e`, the AC-4 expected literal).
- `tools/list` line (stub socket path that does not exist; `oracle-toolslist.line` sha256 `7e913947d6c748e1b9ba57b49d258acdf1350ecde163f2bb7d2ebf9b7b57c1f5`) is byte-equal (`cmp` exit 0) to `native/crates/muya-core/tests/snapshots/tools-list.json` (48231 bytes incl. trailing newline).

### BASE test record — native (`cargo test --workspace`, run in `native/`)
- `--no-run`: exit 0 (`base-native-norun.log` `1b81d446a783803de50bbd23feaf4066bba346771a7458019265518c988956f9`).
- Run 1 `base-native-run1.log` `7b67cc937c9568d03888a813b096d3543f4048a772b347c1f13d119ae5b839c3` (exit 101); run 2 `base-native-run2.log` `0e7f85a776e1a7b93a0f149803bfd67e4d472b528e2068676a430d12cb0400b1` (exit 101).
- Key rule applied (Running line minus `-<16 hex>` hash + test name): no two `Running` lines equal after hash removal (no longer-key ruling needed); no `could not compile`; no abort line (`process didn't exit successfully` + `(signal:`) in either run.
- **ok set: 986 keys** (`base-native-ok-set.txt` sha256 `dd466187285f5a6d458ff06f387f0797ad8a7e163495c0c7ce9a23d90af24d50`); **failure list: 1 key** (`base-native-failure-list.txt` `e3e93c51758514268fce935908c8806df96cb7cad63b6e7018e82e7503994fff`); **unstable keys: 0** (both runs give the identical key/status set, 1010 keys incl. 23 `ignored`).
- Failure-list key (FAILED in both runs): `tests/handoff_link.rs (target/debug/deps/handoff_link) :: handoff_link_verifies_ptyd_peer_g_ledger` (crate `muyad`).

### BASE test record — src-tauri (`cargo test`, run in `src-tauri/`) — NOT ACCEPTABLE AS TAKEN
- `cargo test --no-run`: **exit 101** (`base-tauri-norun.log` `b5ac89d2ef9799040b50673eeb854bbba56b4b2bb46271839c8931cd0cf595fc`) — the `muya` lib test target does not compile at BASE:
  - `error[E0061]: this function takes 5 arguments but 3 arguments were supplied` (5 times, `src/schedules.rs:323, 327, 333, 617, 682`, calls of `claude_args(...)`)
  - `error: could not compile `muya` (lib test) due to 5 previous errors; 9 warnings emitted`
- `cargo test --no-fail-fast` run 1 `base-tauri-run1.log` `29d3b314463fead8a0ade19a348484bf347946779dfa0c9661484fbb3c40210f`, run 2 `base-tauri-run2.log` `dbe2051b0cba44f0cc982d21f159a30823c723b3a4b2415fe60442acbaae8d29`: both exit 101, same compile error, **no test ran** (ok set 0, failure list 0, unstable 0; the record is "nothing ran").
- `cargo clippy --all-targets -- -D warnings`: **exit 101**, `error: no such command: `clippy`` with toolchain 1.93.0 (`base-tauri-clippy.log` `98ddfbfc7bbee67771bf15e89414a6db0810dd9fd1d2c204b62983f4d4550274`). Informational re-run with the `stable` toolchain (rustc 1.97.1, has clippy): exit 101, the same 5 `E0061` errors plus unused-import errors (`base-tauri-clippy-stable.log` `db1268ed80a3575fb6161b6844b6c080e968f12c90a90cbf9dd6f7273296434d`). The src-tauri clauses of AC-52/AC-48 cannot hold as written (`--no-run` exit 0, clippy exit 0) at BASE.

### Prerequisites
| Prerequisite | Status |
|---|---|
| Docker daemon | present, `docker version --format '{{.Server.Version}}'` = 29.10.1 (exit 0) |
| Image + apt packages | the e2e run stopped before `docker compose` result mattered; no `docker compose failed` line in the records |
| GUI session | present (verify scripts drove the app, PASS lines produced) |
| `classic-vault` helper | **MISSING — cannot be provided.** `bash native/scripts/test-classic-vault.sh` fails: `fatal: invalid object name 'b703a25^'.` (the script's `PRE_MOVE=b703a25` commit is not in this repository: `git cat-file -t b703a25` -> `fatal: Not a valid object name b703a25`; repo is not shallow; also absent from the main checkout; `native/tools/classic-vault/src/old_credstore.rs` stays empty). Log `classic-vault-build.log`. Consequence: the e2e record holds `classic-vault helper missing` |
| Hooks app | present, `bash native/app/build.sh` exit 0; neither verify script printed `build first` |
| Test-hooks daemons | present, `cargo build -p muyad -p muya-ptyd --features test-hooks` exit 0; no `built without test-hooks` line |
| `MUYA_OLD_BIN_DIR` | present: `muyad` + `muya-ptyd` built `--release` from tag `v5.0.12` in a separate worktree, copied to `native/target/old-bin-5.0.12/` (muyad `5bb90179ec02c8961cf575df667ffd8393b7c1df2d803faaa5a348f69298178e`, muya-ptyd `3ca11f5c9613c33ce685c2de319b68dd9d0f0ab7598932a33413c0ece1e6962c`); no `MUYA_OLD_BIN_DIR is not set` line |
| Classic oracle | present, accepted (above) |

### Base release daemons (AC-39)
`cargo build --release -p muyad -p muya-ptyd` in a worktree of `ce8c3b9` exit 0, copied to `native/target/base-bin/`: `muyad` sha256 `0108a29d64e3458761f0859b309f9d510742564750a9e6c94ccb332a1789820f`, `muya-ptyd` sha256 `42d01dbc069c38e568f2d7fc197dda2ba6a77277e0b75c0bb8831c6ba9856c8b`.

### Base e2e / verify records (each twice; label rule applied via script)
| Script | Run files (sha256) | Result | Labels |
|---|---|---|---|
| `SIDECAR="$MUYA_CLASSIC_ORACLE" bash native/scripts/e2e-ssh/run.sh agent` | `base-e2e-agent-run1.log`, `base-e2e-agent-run2.log` (both `7a102c249331e3599b64ee9ca0cd1f2b8915b20fbbdb900376194100467bc69a`) | **NOTHING RAN**, exit 1, whole output: `classic-vault helper missing` (both runs). No `--- Agent path` line, 0 `PASS` | none; runs 3 and 4 not taken (no label can be unstable; the cause is the missing prerequisite, not a flake). Not an accepted record |
| `bash native/app/verify-durable-restore.sh` | run1 `e26b5db98f19a946eb8ebae1db70bc779423d51326b1e203c06a6a9101fdd804`, run2 `0be948e2be7493e284109de36cdc1f8276ecbb1c925a0554f803006d4f469a5c` | both `SUMMARY: 74 PASS, 0 FAIL, 1 SKIP`, `RESULT: PASS` | 73 distinct stable PASS labels, 0 FAIL, 0 unstable. The SKIP: `SKIP AC43 keychain half (read-only security find-generic-password against the real login Keychain ...): not run, the Keychain is off limits here` |
| `bash native/app/verify-update-keeps-sessions.sh` (with `MUYA_OLD_BIN_DIR`) | run1 `60fd04d55aaa70a2c11ec6b6f24905acfb02fbd1231ad62f3d4637a3e5e5c5be`, run2 `28fbf81195e7d301594fb68bdc232bba629cfda9dfd5771662e2db1fbdf0089c` | both `RESULT: PASS` | 82 distinct stable PASS labels, 0 FAIL, 0 SKIP, 0 unstable |

### Needs architect sign-off
1. **Failure-list entry in a crate this work edits (`muyad`)** — required before Phase 1. Key `tests/handoff_link.rs (target/debug/deps/handoff_link) :: handoff_link_verifies_ptyd_peer_g_ledger`, `FAILED` in both runs. Quoted lines:
   - `test handoff_link_verifies_ptyd_peer_g_ledger ... FAILED`
   - `assertion `left == right` failed: the ledger must have exactly one entry per published release`
   - `left: ["5.0.0", ... "5.0.13", "5.0.2", ... "5.0.9"]` (14 entries) / `right: ["5.0.0", ... "5.0.13", "5.0.14", "5.0.2", ... "5.0.9"]` (15 entries) — the ledger lacks 5.0.14 at BASE (`crates/muyad/tests/handoff_link.rs:191`).
2. **src-tauri BASE record cannot be taken as AC-52/AC-48 words it**: `cargo test --no-run` exit 101 (lib test does not compile: 5x `E0061` in `src/schedules.rs`), clippy exit 101 (not installed in toolchain 1.93.0; fails on stable too). Needs a ruling on what the src-tauri clauses compare against (e.g. "same compile errors, nothing ran" as BASE).
3. **`classic-vault` prerequisite not providable** (commit `b703a25` absent from the repository): escape route (D37) applies to AC-10 and its base record; the e2e agent-path base record has not been taken (see table). Architect ruling needed: carry AC-10 to Phase 3, with the base record taken once a classic-vault source exists.
4. Unstable labels: none (durable-restore, update-keeps-sessions). No abort lines. No unstable native keys.

### Architect rulings (baseline)

Binding (software-architect, 2026-12-10). The PRD text is unchanged; where a ruling narrows or replaces the wording of a criterion, the ruling is what implementer and verifier apply. Evidence was read at `BASE` and in the records above.

1. **`handoff_link_verifies_ptyd_peer_g_ledger` — signed off as a `BASE` failure.**
   - Cause (verified): `native/crates/muyad/handoff-ledger.txt` holds one line per published release, taken from the *signed release artifact* (`codesign -dvvv <app>/Contents/MacOS/muya-ptyd`, line `CDHash=`), so a release cannot list itself. Every release commit adds the line of the release before it (`ce8c3b9` = 5.0.14 added `5.0.13`). The test compares the ledger with `git tag -l 'v5.*'`, so it fails on every commit between "tag vN exists" and "the next release commit adds N". Not a defect, and unrelated to the gateway.
   - AC-52(b): the key stays on the `BASE` failure list in all three phases and may be `FAILED` or `ok`. **Masking guard:** while it is `FAILED`, its panic must be the assertion `the ledger must have exactly one entry per published release` with `left` a subset of `right` and `right` minus `left` exactly `{5.0.14}` (after the tag `v5.0.15` exists: `{5.0.14, 5.0.15}` or `{5.0.15}`). Any other panic in that test (fixture mismatch, `a version listed twice`, `two releases with one cdhash`, `git tag -l failed`, `no v5.* tags`) is a regression and fails the clause. No other test of `muyad` is signed off.
   - Phase 3 (release preparation, `devops-engineer`): add exactly one line `5.0.14 <cdhash>`, the hash read from the **published, signed 5.0.14 artifact** — never from `native/target/base-bin/` or any local build (different cdhash; a wrong line would admit an unknown ptyd). Do **not** add a `5.0.15` line: it belongs to the 5.0.16 release commit. No line is removed or reordered. After that edit the test is `ok` until the tag `v5.0.15` exists.
   - If the published artifact cannot be obtained, the line is not invented: the key stays `FAILED` under the guard above, the release document names the missing line as a follow-up, and this alone does not block the release.

2. **`src-tauri` — what AC-48 compares against (AC-52 is `native/` only and has no `src-tauri` clause; AC-48 belongs to Phases 2 and 3, so this does not gate Phase 1).**
   - The `BASE` record of `src-tauri` is accepted as: **"lib test does not compile, nothing ran"** — error set E = exactly 5 × `error[E0061]` at `src/schedules.rs:323, 327, 333, 617, 682`, plus the one line `could not compile \`muya\` (lib test)`; ok set empty, failure list empty.
   - AC-48 is applied in this form, in the recorded environment:
     - (a) `cargo test --no-run` in `src-tauri`: the lines matching `^error` (with or without a code — syntax and macro errors carry none), each with its `-->` file:line, equal `BASE`'s six: the 5 of E and `could not compile \`muya\` (lib test) due to 5 previous errors` (the `; N warnings emitted` suffix is ignored). No added error in any file. Replaces "exits 0".
     - (b) `git diff --name-only BASE -- src-tauri/src/schedules.rs` prints nothing (keeps E's line numbers comparable and the breakage untouched).
     - (c) Classic still builds against the modified `muya-core`: `cargo build --bin muya-ssh-mcp --target-dir <fresh dir>` exits 0 (as at `BASE`, `oracle-build.log`). If this work has removed that bin target from `src-tauri`, `cargo build --lib --target-dir <fresh dir>` exits 0 instead.
     - (d) The three clauses of AC-52(b) are vacuous against an empty record and are not evaluated; (a) stands in for the `could not compile` clause.
     - (e) Clippy: run `cargo clippy --all-targets -- -D warnings` with the toolchain of `base-tauri-clippy-stable.log`, rustc 1.97.1 / clippy 0.1.97 — on the build machine the installed `stable` toolchain; put its `bin` directory (`dirname "$(rustup which --toolchain stable cargo)"`) first on `PATH`, since no cargo proxy is on `PATH` there. Record `rustc --version` with the log: anything but 1.97.1 is not a record (install `1.97.1` by number if `stable` has moved; 1.93.0 has no clippy and would pass vacuously). Non-vacuity guard: the branch log must still contain the 5 `E0061` diagnostics at `src/schedules.rs`; a log without them did not lint the lib test target and is not a record. `BASE` exit is 101, so the fallback of AC-48 applies, read as a multiset comparison: reduce every diagnostic of both logs to (level, first message line, file path made repo-relative, **without** line and column); the branch log must hold no tuple more often than `base-tauri-clippy-stable.log` does. `BASE` already has diagnostics in files this work edits (for example the `log_preview` dead-code warning in `native/crates/muya-core/src/broker.rs`); those are not findings.
   - **Scope:** this PRD does **not** fix the `claude_args` call sites in `src-tauri/src/schedules.rs`, nor the classic clippy findings. They predate `BASE`, are outside the gateway's files, and a fix here would change the record the comparison rests on. Open item for a separate fix on `main` (classic CI, `.github/workflows/ci.yml`, is red at `BASE`). If (a) ever shows E changed without a new error (for example the arity message differs because `claude_args` moved), stop and return to `software-architect`; do not patch `schedules.rs`.

3. **`classic-vault` — ruled PROVIDABLE; the escape route (D37) is not taken now. AC-10 stays in Phase 1.**
   - The helper is needed by every path of `run.sh` (`run.sh:49-51` seed the fake HOME's vault and read the credential ids the server config names); there is no vault-only sub-test to skip, and no env switch is allowed.
   - Only the script's pin is stale: history was squashed at `89b1058` (5.0.0), so `b703a25` no longer exists. The last self-contained classic `src-tauri/src/credstore.rs` is still in the repository: blob `36e32fde280e082f91554cff8dbe3abefeb09d48`, identical at `1108e21629a7509b0620af6adea7f68bc33b9ce4` and at `89b1058^`, both ancestors of `BASE`.
   - Recipe (`qa-eval-developer`; proven by the architect in a scratch copy: builds with 1.93.0, `init` / `add` / `ids` / `list` work in a throwaway HOME). In `native/tools/classic-vault`:
     `git show 1108e21:src-tauri/src/credstore.rs | grep -v '^#\[tauri::command\]' | sed -e 's/use tauri::/use crate::tauri::/' -e 's/app: tauri::AppHandle/app: crate::tauri::AppHandle/' > src/old_credstore.rs && cargo build`
     (the script's own filter, only the commit differs; generated source sha256 `f72600c5fcb3b05ad2ad8cdf9f4e66b660c409b26ebdf2b6404af323bc36c6b7`). Both outputs are gitignored: no tracked file changes, `run.sh` and `test-classic-vault.sh` are not edited for this.
   - Why it survives `run.sh:39`: that line re-runs the stale script, which empties `src/old_credstore.rs` and exits before `cargo build`; `target/debug/classic-vault` is left in place and `run.sh:41` passes. An empty `old_credstore.rs` after a run is expected, not a broken helper.
   - Same helper on both sides: build once, record the binary's sha256 here, and copy that same file to `native/tools/classic-vault/target/debug/classic-vault` in the `BASE` worktree and in the branch worktree before each run.
   - Then take the e2e base record at `BASE` twice (third and fourth run as §10 says) with `SIDECAR="$MUYA_CLASSIC_ORACLE"`, apply the label rule, and write it into the table above. AC-10 is judged as written.
   - Assumption: this blob is what `b703a25^` held (not verifiable; the hash is gone). It does not weaken the comparison — the helper only seeds credentials, identically for both runs. Falsifier: the password and PSMP cases fail to authenticate in the base run.
   - Fallback, already ruled: only if the retaken base record still has no stable `PASS` after `--- Agent path` for a reason that is a missing prerequisite, AC-10 is carried under its ID to Phase 3 (D37) and Phase 1 is judged on its other criteria. A sidecar or product failure is not a prerequisite failure and is not carried.

4. **Unstable labels and keys.** Confirmed: none needs a ruling — native keys 0 unstable, no abort line; `verify-durable-restore` 73 and `verify-update-keeps-sessions` 82 stable `PASS` labels, 0 unstable. The e2e agent-path labels do not exist yet; any unstable label in the retake of ruling 3 is listed here and comes back for sign-off by name.

```
GO/NO-GO: CONDITIONAL-GO (Phase 1: AC-1..AC-12, AC-44, AC-47, AC-52)
Rationale: the native BASE record, both verify records and the oracle are accepted; the one failure-list key is signed off (1); src-tauri does not gate Phase 1 (2).
Condition: the e2e base record of ruling 3 is taken and recorded (two agreeing runs, at least one stable PASS after `--- Agent path`). Phase 1 implementation may start now, in parallel; AC-10 cannot be judged before the record exists.
```

### Base e2e agent-path retake (ruling 3)

Owner: qa-eval-developer. **Accepted: NO.** No complete run exists: the sidecar blocks at the first `ssh_scp` and never returns. Raw files are in `native/target/gateway-records/`.

- **Helper (built per ruling 3):** generated `src/old_credstore.rs` from `git show 1108e21:src-tauri/src/credstore.rs` with the script's own filter, sha256 `f72600c5fcb3b05ad2ad8cdf9f4e66b660c409b26ebdf2b6404af323bc36c6b7` (matches ruling 3); `cargo build` (1.93.0) exit 0, `classic-vault-retake-build.log` sha256 `7573fa731b5d63e7efa31445cd7499d90d119cb80c9d24bc7d35cce452b6fe4b`. Binary kept at `native/target/classic-vault/classic-vault`, sha256 `7463e383c42d6a20463d6e2b6595d162de9a5280d45ed7a4da282c757c367525`. `run.sh` finds it only at `native/tools/classic-vault/target/debug/classic-vault` (`run.sh:40-41`): copy the binary there before each run (branch runs too). `run.sh:39` survived as ruled: after each run `src/old_credstore.rs` is 0 bytes, the binary sha256 is unchanged.
- **Other builds needed in the scratch worktree:** `cargo build -p muya-ptyd -p muyad` exit 0 (`base-e2e-retake-daemons-build.log` `ea801066903f08daa6b4c4a413f83cd19fc5cbcebbb38f67fdff41d4c623817f`) and `bash app/build.sh` exit 0 (`base-e2e-retake-app-build.log` `3cefdeca16ddb107056aa1545e81aee2a45648918f1dbc8bc8e73f745684fab3`).
- **Result, two attempts, same place:** the helper is no longer missing. Each run printed `PASS  vault unlocked in the app`, `--- Agent path (...)`, `known_hosts lines: 27 (...)`, `PASS  scp fixture is a tracked workspace`, then nothing for 20 minutes (the output of `agent_e2e.py` is buffered until it ends). A process listing showed `agent_e2e.py` waiting on `muya-ssh-mcp-base`, an `ssh ... -s sftp` child with `-o PubkeyAuthentication=no`, and `/bin/sh .../muya-askpass-*/askpass "Please type 'yes', 'no' or the fingerprint:"` alive for the whole time. `ssh -G -p 2201 dba@127.0.0.1` gives `stricthostkeychecking ask` and the account's real `~/.ssh/known_hosts` has no entry for it, so ssh asks the host-key question through the askpass helper, which never answers it. I did not touch `~/.ssh`, add options or edit the harness. Cause is not proven beyond that; it is not a missing helper and not yet shown to be a missing prerequisite.
- **Void files (I killed the python process by hand; the log then ends `FAILS=0` with `PASS` lines but holds no `agent[` line, so it must not be cited as a record):** `base-e2e-agent-retake-aborted-run1.log` sha256 `2ba71c65431c6642750eb7e38ae62f7423474cc3e2e72dff98e793408cfe66a6`, `base-e2e-agent-retake-hung-attempt2.log` sha256 `f380a4ea6e5fbadd724c471589044976aeae96aaf98a85ed4b7db6eb14ea787b`.
- **Labels:** PASS 0 and FAIL 0 after `--- Agent path` that count; stable labels list file: none (not written). Falsifier of ruling 3 (Direct and PSMP `ssh_session_open` authenticate) is not decided: no `agent[` line was produced.
- **For the architect:** needs a ruling on the hang. Options: (a) a throwaway known_hosts is not possible for `scp` without touching the account's real home (harness comment says `ssh` reads it by `getpwuid`); (b) treat it as a missing prerequisite (carry AC-10 to Phase 3, D37); (c) a BASE product finding (the classic sidecar blocks forever on a host-key prompt). Not carried under D37 by me.
- Scratch worktree removed, containers `e2e-ssh-*` removed, temp dirs `/tmp/e.*` and `/tmp/cm-*` removed.

### Architect ruling 5 (e2e host-key hang)

Binding (software-architect, 2026-12-10). Read at `BASE` and on the branch: `native/scripts/e2e-ssh/run.sh`, `agent_e2e.py`, `native/crates/muya-core/src/askpass.rs`, `ssh.rs:1001-1085` (`build_scp_command`), `broker.rs:4268-4380` (`handle_scp`). Nothing was run.

**Ruling: (a) a harness prerequisite gap, fixed in the harness, identically on both sides — plus (c) one `BASE` product finding recorded and left out of this PRD. (b) is not taken: AC-10 stays in Phase 1.** D37 would only move the same hang to Phase 3 on the same machine.

1. **What hangs, and where.** The process that runs `scp` is `muyad` (the broker, `handle_scp`), not the oracle; the oracle only forwards the call. That code is the same at `BASE` and on the branch (`git diff ce8c3b9 HEAD` is empty for `muya-core/src/{askpass,ssh,broker}.rs` and `muyad/src`). So this is not an oracle fault and not a difference between the two sidecars.
2. **Why it is a harness gap.** `agent_e2e.py:51-57` asserts that the direct `ssh_scp` ends with `Host key verification failed`. That holds only when the ssh client refuses an unknown host without asking. The harness never arranges that: the direct servers get no `-o` for scp (`build_scp_command` passes none, the agent may not), and the client setting comes from the account (`ask` here, no entry for `[127.0.0.1]:2201`). The `known_hosts` that `run.sh:118` seeds in the fake HOME is read only by the PSMP case (its profile names the file). The outcome of the case therefore depends on the account's ssh settings: an undeclared prerequisite.
3. **Harness change (one tracked commit on `feat/mcp-gateway`, only `native/scripts/e2e-ssh/run.sh`; `qa-eval-developer`).** Insert directly above the line `# ---- dev stack in a fake HOME` (so before `run-dev.sh start`: `muyad` inherits `PATH` there and starts `scp` by name; the `export HOME` of the agent block is too late):
   ```bash
   # ---- scp host-key policy for the dev stack
   # The agent-path scp case asserts that scp stops at host-key verification. Whether ssh refuses an unknown host or asks about it
   # is a client setting read from the account's real home, which this harness never touches. So it is pinned here: muyad starts
   # `scp` by name, and this wrapper is the first `scp` on its PATH. Only StrictHostKeyChecking: the first -o wins, and a
   # UserKnownHostsFile here would replace the one the PSMP profile passes.
   for p in 2201 2202; do [ -z "$(ssh-keygen -F "[127.0.0.1]:$p" 2>/dev/null)" ] || { echo "host-key precondition failed: the account's known_hosts has an entry for [127.0.0.1]:$p"; exit 1; }; done
   SHIM=$TMPDIR/bin; mkdir -p "$SHIM"
   printf '#!/bin/sh\nexec /usr/bin/scp -o StrictHostKeyChecking=yes "$@"\n' > "$SHIM/scp"; chmod 755 "$SHIM/scp"
   export PATH=$SHIM:$PATH
   ```
   - Wrap `scp` only, by its absolute path. An `ssh` wrapper would never be used: scp starts its own compiled-in ssh.
   - Nothing under the account's `~/.ssh` is written (`ssh-keygen -F` and strict checking only read). No product file changes. The argv the product builds is unchanged; the wrapper sets the client default the assertion already presumes.
   - No other edit: `agent_e2e.py`, the compose files and the server config in `run.sh` stay as they are. Commit message says `architect ruling 5`; the commit carries the security-review trailer of the organization rule.
   - A `host-key precondition failed` line is a missing prerequisite and comes back to `software-architect`; nobody edits the account's `known_hosts` to clear it.
4. **Cheap proof before any full run (once).** With the three containers up (`docker compose up -d --build` in `native/scripts/e2e-ssh`, `E2E_PUBKEY` set to any public key), run the wrapper by hand against port 2201 with `SSH_ASKPASS=/usr/bin/false SSH_ASKPASS_REQUIRE=force DISPLAY=:0` and stdin from `/dev/null`: it must exit within 10 seconds and its stderr must contain `Host key verification failed`. Record the line, then `docker compose down -v`. If it does not, stop and return here; no full run is made.
5. **Base record.** Taken in a scratch worktree of `ce8c3b9` with exactly this hunk applied and not committed: `git diff <commit>^ <commit> -- native/scripts/e2e-ssh/run.sh | git -C <scratch> apply`; record the sha256 of that diff, and `git -C <scratch> diff --stat` must name `run.sh` only. Helper binary, daemons and app as in the retake above; `SIDECAR="$MUYA_CLASSIC_ORACLE"`. Two runs, label rule, table above. The branch runs use the committed `run.sh`. This narrows AC-10's "produced at `BASE` by `run.sh agent`" to "`BASE` plus the hunk of ruling 5"; the PRD has no no-diff clause for `e2e-ssh/` (AC-47's covers the two verify scripts only), and the comparison stays like with like.
6. **Spend guard.** `agent_e2e.py` prints only when it ends. A run that has printed `scp fixture is a tracked workspace` and no `agent[` line 10 minutes later is killed, is void, and returns here with the process listing; no third attempt is made. Expected after the fix: `agent[E2E Direct] ssh_scp enforces host-key checking` and the `E2E Key` one are `PASS` on both sides. The falsifier of ruling 3 (Direct and PSMP `ssh_session_open` authenticate) is decided by the same two runs. Its fallback still stands for any other missing prerequisite.
7. **`BASE` product finding (recorded, not fixed here, not signed off as acceptable).** `ssh_scp` to a password server whose host key is unknown, on an account whose ssh setting is `ask` (the OpenSSH default), does not return.
   - Verified by reading: the askpass helper (`askpass.rs:41-51`) answers every prompt that is not a PSMP challenge with the stored secret, so it answers `Please type 'yes', 'no' or the fingerprint:` with the password; ssh rejects that and asks again, for as long as the FIFO writer runs. The secret goes to the local ssh process only; nothing shows it leaving the machine.
   - Observed: the call outlived `RUN_TIMEOUT` (60 s, `broker.rs:706`, `:4377`) by 20 minutes, with the ssh child and one askpass helper alive.
   - Likely cause of the missing timeout, **not proven**: `child.kill()` (`askpass.rs`, deadline loop) reaches `scp` but not its ssh child; the FIFO writer is then stopped, the helper blocks on the FIFO, ssh waits for the helper and keeps the stderr pipe open, and the drain thread's `join` never returns. One broker task and two processes are leaked per call.
   - Scope: `muya-core`, shipped in 5.0.14, reachable by any user on the default setting; unrelated to the gateway and identical on both sides of every comparison. Open item for a separate fix on `main`. It touches credential handling, so it goes through `hot-fix` (answer only password prompts and refuse the host-key question; kill the whole process group at the deadline; a test with an unknown host under `ask`). This PRD does not edit `askpass.rs` or `handle_scp`.
   - Residual risk: with the wrapper in place the e2e no longer reaches the `ask` path, so it cannot show this defect or its fix. The fix brings its own test.

```
GO/NO-GO: CONDITIONAL-GO (AC-10 stays in Phase 1; D37 not taken)
Rationale: the hang is an undeclared ssh-client prerequisite of the harness, met by a PATH wrapper that pins strict host-key checking for both sides; the product code that hangs is unchanged by the branch and is recorded as a separate finding.
Condition: the proof of point 4 passes, the harness commit exists, and two agreeing base runs (ce8c3b9 + the hunk) with at least one stable PASS after `--- Agent path` are recorded here.
```

### Phase 1 e2e + verify records

Owner: qa-eval-developer. Raw logs in `native/target/gateway-records/`. Environment as recorded above (toolchain 1.93.0, zig 0.15, `CLAUDE_CODE_SESSION_ID` unset).

- **Harness commit (ruling 5):** `32a4cd0` `test(e2e): run scp with StrictHostKeyChecking=yes via wrapper (ruling 5)`, only `native/scripts/e2e-ssh/run.sh`, +10 lines, `git diff 32a4cd0^ 32a4cd0 -- native/scripts/e2e-ssh/run.sh` sha256 `eefb659fb3356102bf44c5c702561390d63bb9754ef9997e4c0cdbda78bb9326`. Security review: 0 findings (no secret, no network, writes only under the run's `$TMPDIR`; reads `ssh-keygen -F`).
- **Step 2 (10-second proof) replaced, by orchestrator decision.** The standalone wrapped `scp` was blocked by the organisation PII egress hook (it read the call as an upload to an unresolved, i.e. external, target; the target was loopback `127.0.0.1:2201` and the payload the text "hi", so a false positive). The one allowed `GF_PII_FP` override was spent on a first attempt that failed on my own error (no `timeout` on macOS), and the retry was blocked; the hook decision stands. Its purpose is covered inside the run: the direct `ssh_scp` case asserts `Host key verification failed`, and it printed that in all four runs (below). Spend guard: ruling 5's void rule with a watchdog; it never fired (every run ended in about 90 s). Note: the watchdog matched `^agent\[`, but the lines start with `PASS  agent[`, so it would not have seen them; the runs ended by themselves far inside 10 minutes, so no result depends on it.
- **BASE record (`ce8c3b9` + hunk, uncommitted, scratch worktree, `git apply` of the hunk above; `git diff --stat` named `run.sh` only, +10).** The worktree's own `git diff` sha256 is `cdf20af6...b56809` (index lines differ, the patch body is the same). `SIDECAR=$PWD/native/target/oracle/muya-ssh-mcp-base bash native/scripts/e2e-ssh/run.sh agent`, classic-vault binary sha256 `7463e383c42d6a20463d6e2b6595d162de9a5280d45ed7a4da282c757c367525` copied in before each run; builds `cargo build -p muya-ptyd -p muyad` exit 0, `app/build.sh` exit 0.
  - run1 `base-e2e-agent-r5-run1.log` `81675a6f07b4f98d8d8442cbea4563ffd82a0baaa790a90bb41a3aa79098673c`; run2 `base-e2e-agent-r5-run2.log` `02dba2fe3c6fa9027d8f4d809daf8d5d247f3f882dcb902b56ab2e1c6398c246`. Both exit 0, `AGENT_FAILS=0`, `FAILS=0`, no `sidecar missing`.
  - Labels (rule of §10): 22 distinct stable `PASS` labels (19 `agent[...]`), 0 `FAIL`, 0 unstable, identical sets in both runs; `sed -n '/^--- Agent path/,$p' | grep -c '^PASS'` = 23 in each. Direct and Key `ssh_scp enforces host-key checking` PASS (`Host key verification failed`, exit 255); Direct/Key/PSMP `ssh_session_open` PASS, so the falsifier of ruling 3 did not fire. **This is the accepted e2e base record (BASE + ruling-5 hunk).**
- **AC-10 branch record** (HEAD with `32a4cd0`, default `SIDECAR` = the native sidecar built by the script): `branch-e2e-agent-run1.log` `74a4e1f16eecd88d0cc0673a6de01f49cadb7ec4e6465d6a60486f4fcc61bcdd`, `branch-e2e-agent-run2.log` `eaee7a07ccdabe249b7da71632a84333e87042902b0d81072e4a4bbf68800a86`. Both exit 0, `AGENT_FAILS=0`, `FAILS=0`, no `sidecar missing`, 22 `PASS` labels each (23 `PASS` lines after `--- Agent path`), 0 `FAIL`; every base stable `PASS` label is a `PASS` label of both runs, no label outside the base set. **AC-10: PASS.**
- **AC-47 branch record** (after `cargo build --workspace`, then `cargo build -p muyad -p muya-ptyd --features test-hooks`; `test -x native/target/debug/muya-ssh-mcp` exit 0; `MUYA_OLD_BIN_DIR=native/target/old-bin-5.0.12`; one run each, both agreed first time):
  - `verify-durable-restore.sh`: `branch-verify-durable-restore-run1.log` `b40ea4f0e7404d662ed35e3359c48ea3dbe082ca28fb5f0ee32f9915596f789b`, `SUMMARY: 74 PASS, 0 FAIL, 1 SKIP`, `RESULT: PASS` (exit 0), 73 labels = the 73 stable base labels, nothing missing, no extra FAIL; the one SKIP is the same Keychain SKIP as BASE.
  - `verify-update-keeps-sessions.sh`: `branch-verify-update-keeps-sessions-run1.log` `a9788d48a5e9579606f0f2fbd12a72853c08b62b5e599b44203e41502ce4e11d`, `RESULT: PASS`, 82 labels = the 82 stable base labels, 0 FAIL, 0 SKIP.
  - `git diff ce8c3b9 --stat -- native/app/verify-durable-restore.sh native/app/verify-update-keeps-sessions.sh` prints nothing. Each base record has stable `PASS` labels (73, 82). **AC-47: PASS.**
- Label extraction was done by a script implementing steps 1-4 of the label rule (no `FAIL` line occurred, so steps 2 and 5 were not exercised). Cleaned up: scratch worktree, `e2e-ssh` compose project (run cleanup left it up after runs; removed by `docker compose down -v`), `/tmp/e.*` and `/tmp/cm-*`.


### phase-1 ✅ — 2026-12-10T03:27:28Z
**Verification:** prd-run-verify (sonnet), retry 0: 15/15 PASS (AC-1..AC-12, AC-44, AC-47, AC-52), 0 fix rounds.
**Commits:** 6be0ca2 (AC-1/2/5 muya-mcp crate), b7a121f (AC-3/4/6/44 connect tests + direct_parity_45), 07c1fba (AC-7 repointed test entry points), 7640a2a (AC-11 SYSTEM.md 15.8), ccfd1a3 (AC-8/9 bundle.sh), 32a4cd0 (ruling-5 e2e harness scp wrapper).
**Concrete checks:** independent runs of every cheap AC command (builds with/without e2e-sidecar, --version, tools/list cmp vs snapshot, AC-44 parity 45 compared / 44 reached broker, AC-7 greps, AC-8 negative controls, workspace --no-run); AC-10/47/52 raw logs re-derived and sha256-matched.
**Notes:** the e2e harness leaves its compose containers up (agents ran `docker compose down -v`); the agent watchdog regex `^agent\[` would not match `PASS  agent[` lines — fix before relying on it in Phase 3.

| Date | File | What Changed | AC |
|---|---|---|---|
| 2026-12-10 | native/crates/muya-mcp/ | new crate: verbatim classic sidecar, build.rs version from package.json | AC-1, AC-2, AC-5 |
| 2026-12-10 | native/crates/muya-mcp/tests/ | connect-path tests + direct_parity_45 vs classic oracle | AC-3, AC-4, AC-6, AC-44 |
| 2026-12-10 | native/crates/muyad/tests/, native/tests/ac4-tools-list.sh, native/scripts/e2e-ssh/run.sh | repointed to native sidecar, skip branches removed; scp host-key wrapper | AC-7, AC-10 |
| 2026-12-10 | native/scripts/bundle.sh | builds native sidecar, stale-sidecar self-check | AC-8, AC-9 |
| 2026-12-10 | docs/SYSTEM.md | §15.8 MCP sidecar and broker | AC-11 |

### phase-2 ✅ — 2026-12-10T04:02:36Z
**Verification:** prd-run-verify (sonnet), retry 0: 23/23 PASS (AC-12..AC-30, AC-44, AC-48, AC-50, AC-52), 0 fix rounds. Workspace run log sha256 `40c69f0361fd65e78021dd7a31d276ea536b7fe831aa8765b3cafd50848e5c13`.
**Tool-list hash:** `9b1dc852` (Phase 1 `865da32e`). Search p95 at 500 tools: 76 µs (release test).
**AC-19 measured held-out share: 16/16 = 100 %** (`search_holdout`, top 5). The held-out table in `be4d486` was written blind by `qa-eval-developer` (tool names + descriptions only, no access to the catalog crate) after the orchestrator found the implementer had written its own table (old commit `64025fe`, dropped by a local history rewrite of unpushed commits; the rest of Phase 2 was cherry-picked unchanged on top). **Caveat (verifier):** the synonym table was tuned while the implementer could see its own earlier held-out rows, and some synonyms (`kanban`, `shrink`, `pause`, `cron`, `recurring`, `paired`) overlap words in the blind rows; the 100 % is a clean pass of AC-19 as written, but not a fully independent estimate. The implementer's ablation on its own table was 87.5 % without overlapping synonyms.
**AC-48 (ruling 2):** src-tauri `--no-run` shows exactly BASE's six `^error` lines; schedules.rs unchanged; fresh-target-dir `muya-ssh-mcp` build exit 0; stable clippy 22 = 22 diagnostics, same multiset.
**Commits:** 7ee7dfc (literal moved verbatim), be4d486 (blind held-out table), d02490a (catalog metadata/validate_args/golden), 514de3d (BM25 + synonyms + tables), cf254fe (mcp_tool_mode prefs), 7c57415 (meta-tools, mode filter, 48-tool snapshot), e42bef6 (review follow-up: 1 Low fixed — unbounded id echo).

| Date | File | What Changed | AC |
|---|---|---|---|
| 2026-12-10 | native/crates/muya-tool-catalog/ | new crate: 45-tool literal, metadata, validate_args, BM25 search, digest, held-out table | AC-13, AC-14, AC-19..AC-22 |
| 2026-12-10 | native/crates/muya-mcp/src/ | search_tools / describe_tool / run_tool, tool-mode filter | AC-15..AC-18, AC-23..AC-28, AC-30, AC-50 |
| 2026-12-10 | native/crates/muya-core/src/app_prefs.rs | mcp_tool_mode, lenient read | AC-29 |
| 2026-12-10 | native/crates/muya-core/tests/snapshots/tools-list.json | regenerated (45 prefix + 3) | AC-15 |
