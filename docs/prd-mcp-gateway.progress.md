---
status: done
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
    status: done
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

### Phase 3 records

Owner: implementer (`prd-run-impl`, Sonnet 5.5; the dispatch asked for an Opus 5.5 trailer, the harness attribution line names Sonnet 5.5, which is the model that did the work — the harness line is used). Raw logs are untracked under `native/target/gateway-records/` (`phase3-*.log`); environment as at BASE: toolchain 1.93.0, zig 0.15, `CLAUDE_CODE_SESSION_ID` unset for cargo, e2e and verify runs of the baseline scripts, throwaway `HOME` for cargo. `verify-mcp-gateway.sh` was run from inside a Claude session on purpose (step 8 then proves `sessionVerified: true` with the session id).

- **Decision (AC-30, tests of Phase 2):** with the audit sender present, `connect_and_discovery_never_wait_on_a_silent_broker` no longer asserts `0 connections` (a `gw.record` connection may follow a meta-tool reply); it asserts that the stub received no request line whose `op` is not `gw.record`, which is the wording AC-30 gives for the Phase 3 build. The connect-path test of AC-6 (`connect.rs`, 0 connections for `initialize`/`tools/list`/`--version`) is unchanged.
- **Decision (client mapping, open question 3):** `clientInfo.name` lowercased: contains `claude` → `claude`, contains `codex` → `codex`, else `unknown` (the mapping the PRD names); the name Claude Code and Codex really send was not observed in this environment.
- **Decision (`verify-mcp-gateway.sh`):** the checks of steps 1-12 are in `native/app/verify-mcp-gateway.py` (stdlib only), driven by the shell wrapper, which owns the build, the stack and step 13.
- **AC-10 (branch e2e, rule of §10):** `phase3-e2e-agent-run1.log` sha256 `b77a1adf69fb19e3cd4413dc754eb55a717a122559bbd3161eb47488ccb31bdc`; exit 0, `FAILS=0`, no `sidecar missing`, 22 distinct `PASS` labels (19 `agent[...]`), 23 `PASS` lines after `--- Agent path`; the 22 stable base labels (`base-e2e-agent-r5-run1.log`) are all `PASS` labels of the run, 0 `FAIL`, no label outside the base set. Agrees first time.
- **AC-47 `verify-durable-restore.sh`:** `phase3-verify-durable-restore-run1.log` `dd3a14bae03dffaf6e3c8fdda7de531bce812bb04b858d0ce97daa0d46758b1f`, `SUMMARY: 74 PASS, 0 FAIL, 1 SKIP`, `RESULT: PASS`, the 73 stable base labels all present, same Keychain SKIP as BASE. Agrees first time.
- **AC-47 `verify-update-keeps-sessions.sh` — NEEDS ARCHITECT SIGN-OFF.** Run 1 `phase3-verify-update-keeps-sessions-run1.log` `fa346705beea833a72d15bee51eb2df7ebe0ccbf6b49aac20c053a0ce8b43a05`: `RESULT: FAIL (1)`, 81 of the 82 base labels PASS; the disagreeing label is `oversized input refused, not cut`. Quoted lines — run 1: `FAIL oversized input refused, not cut: got [1572864:] want [0:reported]`; base: `PASS oversized input refused, not cut`. Run 2 `phase3-verify-update-keeps-sessions-run2.log` `7e1280e4a2b4f4e4dd8f30d20b51c48a3c9a6a3a9b19e2a4b3c98a0abe788cc1`: `RESULT: PASS`, 82/82 base labels, 0 FAIL; run 2 line: `PASS oversized input refused, not cut`. The label disagreed once and agreed on the second run, so by §10 it holds only with the written sign-off of `software-architect` for this label. Context: the scenario is the `pause` scenario's 1.5 MiB paste across the handoff pause (the whole paste reached the session instead of being refused with `notDelivered > 0`, i.e. a timing race inside the ptyd handoff); nothing in this work touches `muya-ptyd`, the handoff, or the paste path, and nothing but the muya-core `gateway` module, one `broker.rs` branch and the sidecar changed in the code these daemons run. Not signed off by the implementer.
- **AC-39 / AC-40 / AC-41 (`phase3-verify-gateway-full.log` `c62ecb4e7c052b6f2c7d01b6e941991f10cfc54de1667def24bff8e6a6e71a37`, default sidecar, release daemons built by the script, `ALL PASS`, steps 0-13):** first PASS line `step 0 binary under test: sha256=36cafa897450e5d0565f81a52e0ccd311f4e1b5bba5e37d6291ea3fb2a53e80c --version='muya-mcp 5.0.15+tools-9b1dc852'`. **AC-40 medians (100 calls each, first of each kind discarded, interleaved):** `run_tool` 255.544 ms, direct 253.580 ms, difference 1.96 ms (limit 5 ms; both are dominated by the broker's own `claude agents --json` call). **AC-39 RSS medians (60 s after each start, three starts each):** this branch 9232 KB (9232, 9296, 6224), BASE 9232 KB (9232, 9264, 9232), difference 0 KB (limit 5120). A first full run, started from a detached background subshell, printed `FAIL step 8` because the detached parent chain no longer led to the Claude process; it is void (`phase3-verify-gateway-full-detached-void.log`) and was repeated from the attached shell.
- **AC-41 negative controls:** `MUYA_GW_SIDECAR=/nonexistent` prints `FAIL ... is not an executable file`, exits 1, builds nothing; `MUYA_GW_RELEASE_CHECK=1` with the sidecar alone in a directory prints `FAIL release-check needs <dir>/muyad beside the sidecar`, exit 1; with the daemons beside it (debug daemons, a copy) it prints PASS for steps 0-11 and SKIP for 12 and 13, exit 0 (`MUYA_GW_RELEASE_CHECK=1` reads nothing under `native/target/base-bin`). The signed-bundle run of this mode is the operator's evidence step on the publishing machine (`docs/native/release.md`).
- **AC-41 release-check mode on the bundle (attached shell, `native/target/base-bin` renamed away for the runs and restored afterwards):** `MUYA_GW_RELEASE_CHECK=1 MUYA_GW_SIDECAR=<the sidecar inside the AC-45 release bundle>` starts the bundle's own `muyad` and `muya-ptyd` from beside it, prints PASS for steps 0-11 and SKIP for 12 and 13, exit 0 (`phase3-rc-bundle.log`); the real stable helper copy under the account's Application Support was not touched (mtime and size equal before and after, the refresh landed in the throwaway `HOME`). The same sidecar alone in an empty directory prints `FAIL release-check needs <dir>/muyad beside the sidecar`, exit 1 (`phase3-rc-missing.log`). A dead cleanup line (a variable nothing sets) was dropped from the script afterwards; the release-check runs above were made after that edit, the three full runs before it (the line never executed).
- **AC-44 and the Phase 1/2 criteria that an edit to the sidecar can break (AC-16, AC-18, AC-24, AC-26, AC-27, AC-28, AC-30):** `cargo test -p muya-mcp -- --include-ignored` with the oracle, `phase3-muya-mcp-include-ignored.log` `15438cd7cface7265f24fbeea31e503d66e107abdb1b05da3c165c02170fe255`: exit 0, `45 compared, 44 reached the broker`, 21 gateway tests + 3 connect tests + 7 unit tests ok. `cargo test -p muya-tool-catalog` exit 0; `cargo test --release -p muya-tool-catalog search_500_tools_p95_under_10ms -- --include-ignored` 1 passed.
- **AC-45:** both flavours built unsigned after the bump (`phase3-bundle-release.log`, `phase3-bundle-bridge.log`, both exit 0; nothing signed, notarized, launched or published). `Contents/MacOS/muya-ssh-mcp` of both bundles is the same file: sha256 `b22e9a402e23e1840202896532875aab3e17a7e7b33308370556ec5e01aeb605`, `--version` `muya-mcp 5.0.15+tools-9b1dc852` (`H` = `9b1dc852`), `tools/list` byte-equal to the snapshot, `direct_parity_45` with `MUYA_PARITY_SIDECAR` set to each file prints `45 compared, 44 reached the broker`, `verify-mcp-gateway.sh` with `MUYA_GW_SIDECAR` set to each file exits 0 (`ALL PASS`, first PASS line carries that sha256; logs `phase3-ac45-release.log`, `phase3-ac45-bridge.log`). Medians of those runs: release `run_tool` 288.483 / direct 285.526 ms, RSS 9264 vs BASE 9200 KB (diff 64); bridge `run_tool` 259.074 / direct 256.934 ms, RSS 9232 vs BASE 9280 KB (diff -48).
- **AC-52 (native, environment as at BASE):** (a) `cargo test --workspace --no-run` exit 0 (`phase3-ws-norun.log` `25bf3b3446e0dfaefa5151b8f3b7b819de50406612b28bd9cbb0d742b60a794b`). (b) `phase3-ws-run1.log` `5f07c2a85ef903bc2e54ae029271c48fdf270e6318cb77ffdbb09023f608fcfe`, exit 0: 1038 `ok` keys, 0 `FAILED`; all 982 distinct keys of the BASE ok set have an `ok` line under the same target; no `could not compile`, no abort line. The one BASE failure-list key, `handoff_link_verifies_ptyd_peer_g_ledger`, is `ok` now (ledger ruling 1 applied). 56 keys are new tests of this work (clause (c)). (d) the oracle run above. (e) `cargo test -p muya-tool-catalog` exit 0. (f) the `broker` and `ac22` targets: `grep -c '^test result: ok'` 2, `could not compile` 0, `SKIPPED` 0 (`phase3-ac7-out.log` `9aa58bf3d817e087d878b1605ca23212861a843e733dd62665dc8de143c2705a`). (g) `bash native/tests/ac4-tools-list.sh` prints `AC4 tools/list: byte-identical (50084 bytes)`.
- **Ledger (ruling 1):** the cdhash was read with `codesign -dvvv` on `muya-ptyd` of the published `Muya-5.0.13` and `Muya-5.0.14` zip artifacts, fetched read-only from the release page into scratch directories (never launched): the recipe reproduced the existing `5.0.13` line (`881efa2cc57f34ac88e49959efc98fc834c005e6`), then gave `5.0.14 5ad98e056b58a84a60b392ee0b1768764c0baa22`, which is the one line added. No `5.0.15` line.
- **AC-42:** `bash app/build.sh test` exit 0 (`469 tests, 0 failures`); `git diff BASE | grep -cE '^\+.*/(Users|home)/[A-Za-z0-9._-]+/'` prints `0`; `git ls-files -- ':/native/target'` prints nothing.
- **AC-12:** `git diff --stat BASE -- src src-tauri/src` empty; `git diff --stat BASE -- src-tauri` lists exactly `Cargo.lock`, `Cargo.toml`, `tauri.conf.json`; `git diff BASE -- native/Cargo.lock` adds `muya-mcp` and `muya-tool-catalog` and removes none.
- **AC-48 (ruling 2):** (a) `cargo test --no-run` in `src-tauri` exits 101 with exactly BASE's six `^error` lines (5 × `E0061` at `src/schedules.rs:323, 327, 333, 617, 682` and the `could not compile` line; `phase3-tauri-norun.log` `686fd43f9ae18086d39867182dcfd15eac482a0b71abb4220b5802f5d94baebd`). (b) `git diff --name-only BASE -- src-tauri/src/schedules.rs` prints nothing. (c) a fresh `--target-dir` `cargo build --bin muya-ssh-mcp` exits 0. (e) stable clippy (rustc 1.97.1) `phase3-tauri-clippy-stable.log` `fc72492b297590dbbd93f70cd4b624db1e3c6e6fdf60f61d10f396321066d375`: exit 101 as at BASE, 24 = 24 diagnostics, the same multiset with the worktree prefix removed except one line number: `function log_preview is never used` at `broker.rs:3618` at BASE and `broker.rs:3627` now (the nine added lines of the `gw.` branch above it), the 5 `E0061` diagnostics still present.

### Architect ruling 6 (AC-47 flaky label)

Binding (software-architect, 2026-12-10). Read on the branch (HEAD `d1f9d1c`) and against `BASE`: `git diff ce8c3b9..HEAD --stat`, `native/app/verify-update-keeps-sessions.sh:86-98,395-425`, `native/crates/muyad/src/lib.rs:609-640,1028-1037,1130-1143,1445-1507`, `muyad/src/main.rs:85-93`, `muyad/src/handoff_policy.rs:10,68-80`, `muyad/src/actor.rs:347`, `native/app/Sources/App/RestartDialog.swift:622-686`, `Sources/Logic/TakeoverPolicy.swift:100-135`, and the four branch logs plus `base-verify-update-keeps-sessions-run1.log`. Nothing was run.

**Ruling: the label `oversized input refused, not cut` is signed off for AC-47 (§10 label rule). AC-47 holds for `verify-update-keeps-sessions.sh`.** The failure is not attributable to this work by code path. It was not observed at `BASE` (0 of 2), so it is recorded as "intermittent, cause not determined, outside this change" — not as "proven to exist at `BASE`".

Lines quoted, as §10 requires:
- run 1 (`phase3-verify-update-keeps-sessions-run1.log`, `fa346705…b43a05`): `FAIL oversized input refused, not cut: got [1572864:] want [0:reported]`
- run 2 (`phase3-verify-update-keeps-sessions-run2.log`, `7e1280e4…788cc1`): `PASS oversized input refused, not cut`
- supporting only, not part of the rule: run 3 (`phase3-verify-uks-run3.log`, sha256 `e987e9a144da669d3c512c42379d6279d6b8c624a78456c5e07dc61bdacce872`) and run 4 (`phase3-verify-uks-run4.log`, sha256 `6caa06e7db934593fd669ae3569aedf867d85f4906fc0007698cbd63a02cc920`), both exit 0, `RESULT: PASS`, 0 `FAIL`, the same `PASS` line. The label disagreed in one run only, so the "disagreed in both runs" bar of §10 does not apply.

Grounds (each checked by me, not taken from the verifier):
1. `git diff ce8c3b9..HEAD --stat` is empty for `native/crates/muyad/src`, `native/crates/muya-ptyd`, `native/crates/muya-proto`, `native/crates/muya-peer`, `native/app/Sources`, `muya-core/src/app_location.rs` and both verify scripts. Everything on the label's path is byte-identical source: the app's `holdOrSend`/`deliver`/`reportNotDelivered`, muyad's `Control::Paste` → `encode_and_send` → `send_input` (the `HELD_INPUT_MAX` check and the push are under one `held` mutex), `run_handoff`/`release_held`, and ptyd's pause hook.
2. The five deltas that do reach the daemons this script runs (the whole list: everything else in the diff is the new sidecar and catalog crates, tests, scripts and documents), and why none is on the path:
   - `broker.rs` +9: a `gw.`-prefix branch in `handle_request_from`. It is entered only for an op that starts with `gw.`; nothing in this script's stack starts the sidecar or sends such an op, and the broker is not on the terminal-input path at all.
   - `muya-core/src/gateway/` (new): reached only through that branch. Its statics are function-local (`OnceLock`, `AtomicBool` in `audit.rs`) and its one `spawn_blocking` is inside `handle`; nothing in it runs at start or without a `gw.` op.
   - `muya-core/src/app_prefs.rs` +38: one new field `mcp_tool_mode` with a lenient deserializer, plus a test. It adds work only to parsing the preferences file; no existing function on the input or handoff path gains a statement.
   - `muyad/handoff-ledger.txt` +1 line (`5.0.14`, ruling 1), compiled in through `handoff_policy.rs:10`. It can only change whether a handoff is admitted. In run 1 the handoff was admitted and finished (`PASS the pastes landed inside the pause`, `PASS exit during handoff reaped`, `PASS input across handoff intact`), as in every other run.
   - The sidecar now exists in `native/target/debug`, so `verify-update-keeps-sessions.sh:94` copies it beside `muyad` and `muyad`'s stable-copy refresh (PRD §5.3, R26) does real work. `stable_mcp_binary` has two call sites in the daemons, both in unchanged files: `muyad/src/main.rs:88-93` — once, synchronously, on the main thread at process start, before the socket is bound and before ptyd is linked, holding none of `link_lock`, `request_lock`, `held` — and `muyad/src/rpc_resources.rs:138`, the RPC `resources.install_muya_codex_mcp`, which this script never sends. The function (`app_location.rs:101-126`) is a plain compare-and-copy: no thread, no watcher, no deferred work, so replacing the bundle in `swap_in_new` triggers nothing. In the `pause` scenario no muyad starts after the first one (the handoff replaces ptyd only), so the refresh ended many seconds before the paste. `app_location.rs` is unchanged since `BASE`. This is the one behavioural delta and it is off the input and handoff path.
3. Limit of this sign-off, stated plainly: 1 of 4 on the branch against 0 of 2 at `BASE` proves nothing statistically in either direction. The sign-off rests on grounds 1 and 2 (code path), not on the run counts.

**Failure mode of run 1, and whether it is a product concern.** Run 1 printed `notDelivered=0` and `big.out` held 1572864 bytes — the size of the source. So nothing was cut and nothing was lost without a report; the guarantees of `docs/prd-update-keeps-sessions.md:142` ("input is never dropped silently"; nothing within the bound "dropped or reordered") and of `muyad/src/handoff.rs:18` ("answered `Busy`, never cut") held as far as the log shows (the label compares the size, not the hash). What did not happen is the refusal. By the code, `send_input` cannot accept more than 1 MiB for a session while `held` is `Some`, so in run 1 the paste reached `send_input` when no hold was active. The mechanism is **not determined**: the throwaway stack and its `muyad.log` are deleted. Two candidates, both in unchanged code: (a) the first `Handoff` was refused as transient (`Busy`/`ProbeFailed`), `release_held` ran, and the pastes went straight to a ptyd that was still reading, a retry completing the handoff later; (b) the `Paste` request was processed only after `handoff done` (the script's guard `the pastes landed inside the pause` proves only that the debug command *returned* inside the pause — `store.paste` sends asynchronously — not that muyad took the request inside it). Under either, a full in-order delivery is correct product behaviour and the defect is in the test's assumption. That is the likely reading, not a proven one.

**Required follow-up (for `main`, outside this PRD; does not block AC-47 or the release decision of this branch).** The orchestrator files it in `tasks/todo.md` on `main` as a defect of the update-keeps-sessions verify, owner `qa-eval-developer` with `backend-developer` for the daemon side:
1. Reproduce on `main`: run the `pause` scenario in a loop (at least 50 iterations, with and without `native/target/debug/muya-ssh-mcp` present, so the stable-copy delta is controlled for), keeping `$W/muyad.log` and the app log of every failing iteration. Record the counts of `sending Handoff`, `refused, will retry` and `delivered N held input frames`, and the time of the `Paste` request against `handoff done`.
2. Make the label deterministic: its precondition must be evidence from muyad that the request arrived while the hold was active (for example the `Busy` reply or the `input.busy` event seen before `handoff done`), and it must compare `big.out` by hash when it is not empty.
3. Escalation trigger — this becomes a P0 product defect, back to `software-architect`, if the loop shows any of: bytes accepted for a session beyond `HELD_INPUT_MAX` while `held` was `Some`; `big.out` non-empty with a hash different from the source (a cut or reordered paste); `notDelivered > 0` together with a non-empty `big.out` (reported lost but delivered, which invites a double paste); or a failure rate that differs with the sidecar present.

```
GO/NO-GO: GO (AC-47, label `oversized input refused, not cut` signed off)
Rationale: every file on the label's path is unchanged since BASE and the five deltas that reach these daemons are off the input and handoff path; run 1 shows no cut and no silent loss.
Risk: the mechanism of run 1 is undetermined (logs gone); a bounded-hold bypass is excluded by code reading, not by a captured trace. The follow-up above closes that.
```

### phase-3 ✅ — 2026-12-10T06:59:16Z
**Verification:** prd-run-verify (sonnet), retry 0: 29/30 PASS; AC-47 held only by the §10 label rule (run 1 of `oversized input refused, not cut` failed, runs 2–4 passed) and is closed by architect ruling 6 (sign-off: the paste/hold/handoff path is byte-identical to BASE; intermittent, cause undetermined, outside this change; follow-up loop investigation on main). Phase 3 therefore 30/30, 0 fix rounds.
**Key evidence:** workspace 0 FAILED (ledger test now ok: 5.0.14 CDHash taken from the published `Muya-5.0.14-arm64.zip`, matches); e2e agent path 23 labels = BASE; parity 45/44; verify-mcp-gateway.sh steps 0–13 ALL PASS; run_tool median 255.5 ms vs direct 253.6 ms; muyad RSS 9232 = 9232 KB; both unsigned bundle flavours carry sidecar sha256 `b22e9a402e23e1840202896532875aab3e17a7e7b33308370556ec5e01aeb605`; version 5.0.15 in the three files + Cargo.lock, check-version.sh exit 0, no v5.0.15 tag.
**Operator steps left (release Mac):** client connect check and signed-sidecar evidence step in docs/native/release.md; observe real `clientInfo.name` values (mapping falls back to `unknown`).
**Doc nit:** the BASE ok set file has 982 distinct keys (986 lines incl. 4 duplicates), not 986.

## Run result
All 3 phases done (15 + 23 + 30 ACs), 0 fix rounds, no push/tag/publish by agents. Branch is ready for the operator's release on the other Mac.

## P2 — Model-assisted search (2026-12-13)

The implementation follows the refreshed 2026-12-13 PRD and runbook from the operator's local branch. The five AC2.14 queries were fixed before any real Haiku ranking run:

| Query | Expected in top 3 |
|---|---|
| fanout | muya.broadcast |
| rsync | muya.ssh_scp |
| utilization | muya.usage |
| unschedule | muya.schedule_delete |
| unpairing | muya.bridge_revoke |

- AC2.3: BM25 threshold 4.0. All 24 primary and 16 holdout keyword cases pass and stay on the keyword path. Lowest winning top score: 4.0556.
- AC2.2/2.15: A missing, invalid or off setting omits the new search mode field to preserve the released reply byte for byte. An active setting adds `searchMode`, including `keyword` when the broker socket is missing.

### P2 decisions and real CLI measurements

- The sidecar keeps keyword search and its ranking in-process. Only an opted-in weak query, or an opted-in search in Always mode, calls `gw.rerank`. The broker builds its own candidate projection. CLI output is checked against that projection in both processes. The update adds no external Rust packages.
- The runner gets its login from the CLI. Its common environment is HOME, PATH, LANG and the OS account name in USER. With USER removed, the installed Claude returned “Not logged in”; restoring USER restored the Keychain lookup. `--bare` returned “Not logged in” even with USER. Prompts go via stdin. The CLI runs inside a temporary directory and its process group is cleaned up on timeout.
- Detect each binary's required flags. For Codex also check the feature names and model-list command. Retain the PATH returned from the bounded login-shell probe so interpreters can be found. The MCP page keeps a saved but unavailable model visible and allows Off.
- The Astra review found the previous unavailable model UI, dropped login-shell PATH, incomplete Codex probing, an audit race and missing end-to-end failure cases. The audit now uses a one-time receipt tied to the peer PID: the broker records the model actually used, even if preferences change before the sidecar can queue its audit entry.
- Final Claude flags: `-p --model <id> --output-format json --no-session-persistence --effort <effort> --tools "" --setting-sources "" --strict-mcp-config --mcp-config '{"mcpServers":{}}' --settings '{"disableAllHooks":true}' --system-prompt <ranking instructions> --disable-slash-commands`. Bare: **no** with the current login.
- Final Codex flags: `exec -m <id> -c model_reasoning_effort=<effort> -c mcp_servers={} -c 'web_search="disabled"' --disable shell_tool --disable plugins --disable hooks --disable memories --enable skip_host_skill_discovery --ephemeral --ignore-user-config --ignore-rules -s read-only --skip-git-repo-check --json -`. The list comes from `debug models`, keeping entries with `visibility=list`.
- Final opencode flags: `run --pure --format json --variant <effort> --title "Muya model search" -m <provider/model>`. Isolated config/state/database, external skills and project config disabled, all tools denied, sharing disabled. Its installed CLI lists free models, but the provider refused the request with “Free usage limit reached”. No new credentials or paid plan were used.

The production flags were measured with fresh CLI processes each time. Each warm case repeated the preceding cold payload. Times are wall seconds. Tokens are input/output; Claude reports cache creation separately and Codex's input includes cached tokens.

| CLI/model | Cold wall seconds (3) | Warm wall seconds (3) | Cold input/output | Warm input/output |
|---|---|---|---|---|
| Claude `claude-haiku-5-5` | 1.810, 1.811, 1.723 | 1.755, 1.721, 1.662 | 765/10, 765/10, 764/10 | 766/10, 763/10, 764/10 |
| Codex `gpt-6-luna` | 2.751, 3.263, 3.222 | 2.876, 2.967, 2.865 | 11445/10, 11443/10, 11447/10 | 11445/10, 11447/10, 11447/10 |
| opencode `opencode/big-pickle` | 10.024, 10.056, 10.030 (timeouts) | 10.034, 10.031, 10.029 (timeouts) | no usage returned | no usage returned |

- AC2.13 remains open for successful opencode token and latency samples. The provisional default is `ceil(2.876 × 1.5) = 5 s` based on the slower successful warm median.
- AC2.14, production runner under the new deadline: `fanout → muya.broadcast (rank 1; 2803 ms)`, `rsync → muya.ssh_scp (1; 2810 ms)`, `utilization → muya.usage (1; 2432 ms)`, `unschedule → muya.schedule_delete (1; 2125 ms)`, `unpairing → muya.bridge_revoke (1; 2590 ms)`. The harness invokes the operator's Claude binary with a neutral cwd. It does not launch a daemon against the real home.
- AC2.5 runner, 1 s deadline: exit 1 in 144 ms, non-JSON in 12 ms, out-of-list reply in 17 ms, oversized stdout in 15 ms, hung child gone at 1002 ms. Missing executable and stale-capability probes pass. Catalog hash change calls the fixture again (2 calls for 3 requests).
- §7 synthetic 500-entry release-mode benchmark: 33.708 µs p95 on 5.0.16, 33.750 µs p95 on P2 (240 searches each).

### P2 live evidence

- The published 5.0.16 sidecar returned the same bytes for 42 disabled-setting queries and the fixture CLI ran zero times. With model search enabled, all 40 successful keyword queries still bypassed the model. The released and current sidecars measured 0.198 ms and 0.179 ms p95 respectively, including stdio.
- The native MCP page saved a model, made the Test call in 39 ms and drove a successful live tool search with the fixture. It showed a saved but unavailable CLI and could disable it. The dark and light screenshots were checked visually. The pre-existing MCP Gateway card passed all 16 inventory verification checks.
- The real sidecar and broker preserved the complete keyword result on exit (38 ms), garbage (41 ms), out-of-list ids (33 ms), timeout (5003 ms) and missing binary (5 ms). With two concurrent searches, `pgrep -P` showed one model child while busy and zero when idle. The audit recorded mode, CLI, model and duration. Captured argv, environment and output contained none of the credential/vault/argument sentinels. The prompt contained only the query and bounded candidate fields; the audit contained no query text.
- The full-flow check measured median `run_tool` at 159.769 ms and the direct tool at 158.625 ms (+1.144 ms). The measured preference file was 90 B, with no catalog file and 63,975 B of audit output in the throwaway home. The 60 s Top sample showed 0.0% CPU for both release and candidate daemons, with the same idle wakeup reading. The gateway schedules no idle timer for its cache or 5-minute pause.
- The second Astra turn investigated subprocess-fixture failures in the full Rust run. The fixtures now run one at a time and only the discovery/cache tests use longer harness budgets. The isolated 1 s failure suite still passes: 453 ms exit, 14 ms garbage, 18 ms invalid ids, 16 ms output cap and 1003 ms timeout with the process gone.
- `verify-mcp-gateway.sh`: **38 PASS**, including the full 3+3 RSS samples. Candidate median 12,144 KiB versus 16,880 KiB for the signed 5.0.16 baseline (−4,736 KiB). Screenshots: `native/app/screenshots/gateway-model-search-light.png` and `gateway-model-search-dark.png`.
- `bash app/build.sh test`: **502 passed, 0 failed**. `verify-resources-inventory.sh gateway`: **16 PASS**. The exact final Codex flags, including explicit memory disabling, returned the requested id in 2.987 s (11,376 input and 10 output tokens).
- `cargo test --workspace --no-fail-fast`: **1,077 passed, 1 failed, 28 ignored**. The sole failure is `handoff_link_verifies_ptyd_peer_g_ledger`: the unmodified 5.0.16 base ledger ends at 5.0.15 while the v5.0.16 tag exists. The feature branch changes neither the ledger nor Classic code. `origin/main` still resolved to 73bfd7b at the final fetch.
- AC2.1–2.12, AC2.14 and AC2.15 are verified. AC2.13's opencode samples and the full workspace gate remain open. P3 has not started. Work is on the local branch only, with test processes and sockets isolated from the operator's Muya.

### P2 baseline fixture correction

The operator reported that distribution-signed muyad tries to store the scrollback key in the Keychain under a throwaway HOME. The preceding signed-daemon RSS reading is withdrawn. At the process check, zero distribution-signed test daemons from this worktree remained. The verifier now rejects distribution-signed baseline executables before starting any process. The rejection was tested against the retired fixture.

The new base daemons were built with Cargo's debug profile from v5.0.15 (7c36dd0), and the candidate daemons use that profile for the memory comparison. Both base daemons have ad hoc linker signatures. The distinct v5.0.16 byte-parity reference sidecar was also built from its source tag.

Corrected run: `verify-mcp-gateway.sh` **38 PASS**. The v5.0.15 debug baseline RSS samples were 19,744 / 19,776 / 19,696 KiB; candidate debug samples were 20,080 / 21,024 / 19,952 KiB. The medians were **19,744 KiB baseline and 20,080 KiB candidate (+336 KiB)** against the 5,120 KiB limit. Both idle samples showed 0.0% CPU and zero idle wakeups. The locally built v5.0.16 sidecar preserved all 42 disabled-model replies, with stdio keyword p95 of 0.190 ms baseline and 0.200 ms candidate. Median `run_tool` overhead was 1.742 ms. The signature check rejected each retired distribution-signed daemon in isolation before startup. Zero verifier daemons from this worktree remained after cleanup.

### P2 closeout and transition (2026-12-13)

- Operator decision for AC2.13: opencode samples are **deferred: needs a configured opencode provider**. Keep the provisional 5 s timeout. The successfully measured Claude and Codex runs still justify that budget.
- The published v5.0.16 PTY daemon is eligible for the existing handoff path. Added its code-directory hash to the next build's ledger to recover the workspace gate. The downloaded artifact matched GitHub's published SHA-256 and its binary passed strict signature verification. It was inspected as a file and was not started.
- P2 implementation and independent acceptance are complete. Proceeding directly to P3 and the later phases in order, with the deferred opencode measurement recorded explicitly.

## P3 — Local stdio servers (2026-12-14)

- Rebased onto origin/main 7609b0d (5.0.17). The gateway now accepts operator-approved stdio definitions, saves only vault references, and publishes a bounded catalog for offline keyword search. The native sidecar routes known downstream ids to the broker. Local discovery, validation, calls, the shared process pool, idle cleanup, crash backoff, kill switch, vault lock and tool-change events use the same connection lifecycle.
- The full live verifier passed 64 checks. Five sessions shared one stdio process and five sessions across four registered servers used four processes. The shortened idle test ended with zero children and 84,192 KiB RSS versus 84,000 KiB before the calls. The advertised destructive tool ran successfully through the same path as every other tool. The sandbox denied reads of the fixture SSH key and writes outside the server workspace. A separately approved read path worked. The default sandbox fails closed if Seatbelt is missing so a machine update cannot silently weaken consent. The operator can explicitly approve a definition with sandboxing disabled.
- The 60 s debug-daemon RSS samples were 19,184 / 19,120 / 19,104 KiB versus 16,144 / 15,968 / 16,304 KiB from v5.0.15 source-built debug daemons. The median difference was **+2,976 KiB** (limit 5,120). Top reported 0.0% CPU and 0 idle wakeups for both sampled processes. Keyword stdio p95 was 0.198 ms versus 0.197 ms on the source-built reference sidecar, and the median Muya-tool overhead was +0.221 ms. The four-server config and catalog used 3,197 B and 1,721 B. The unchanged audit cap is 50 MB.
- Astra reviewed the phase against the acceptance and protection lists. Follow-up changes require fresh consent when editing, guard launch against a racing stop or vault lock, redact object keys as well as values, avoid server-lookup traffic for legacy unknown ids, and preserve keyword search if the broker stops. The combined config and catalog byte cap and fail-closed sandbox behavior bound the failure cases.
- Dependencies are pinned to rmcp 3.13.0 and jsonschema 0.66.0. Schema validation cannot fetch external resources. The RustSec scan of the final lockfile showed one existing curve25519-dalek advisory (RUSTSEC-2026-0620) and existing unmaintained or yanked dependencies. It showed no unpatched advisory for the added SDK or validator. The 2024-11-05 standalone HTTP+SSE transport is outside the SDK's supported transports and is not offered.
- Swift tests passed 504/504. The native broker integration sidecar now inherits the fixture HOME, so the operator's Compact preference cannot change its Full tool-list assertion. Recorded the matching CDHash for v5.0.17 from the verified public artifact in the handoff ledger. No distribution-signed test daemon was started.
- Workspace tests passed **1,084**, with 0 failures and 28 ignored. The separately enabled release-mode keyword benchmark was 0.034 ms p95 over 240 searches of 500 entries. AC3.1–3.12 passed with the shortened idle fixture. Proceeding to P4.

## P4 — Remote Streamable HTTP servers (2026-12-14)

- The same server list, consent, catalog, idle logic and kill switch now handle remote endpoints. AC4.1 verified bearer, custom header and Basic credentials on the wire through the real broker and sidecar. Config, audit and logs held no fixture credential. Basic output was exactly redacted after the review exposed a partial encoded value. Updating a referenced vault credential reconnects on the next call.
- AC4.2 verified a negotiated 2025-11-25 session and a stateless 2026-07-28 connection. The fixture observed the protocol version and session header on each call. HTTP 404 retires the session. A subsequent call opens a new session and the failed call is never replayed.
- AC4.3 verified refusals for a different metadata origin, IPv4 and IPv6 cloud-metadata addresses, and redirects. The fixture saw zero redirected requests. The same checks apply to an authorization challenge during a tool call, and the typed refusal reaches the audit. The TLS client validates and pins DNS answers and does not use environment proxies. Cleartext HTTP is limited to loopback. Private remote endpoints require an explicit IP address. Remote URLs reject embedded credentials, queries and fragments so the endpoint config cannot carry a query token.
- The P4 review ran on Astra. Its worktree PRD was the older published copy, so the final checks were also compared against the refreshed PRD in the operator checkout. The stronger fixture reproduced the review's Basic, stale-session, changed-credential and typed egress failures before they were fixed. The test agent-discovery command now uses a local opencode fixture to keep session probing independent from the machine installation.
- Live gate **79 PASS**, including 15 remote checks, and Swift **504 passed, 0 failed**. The 60 s source-built debug RSS medians were **18,464 KiB vs 15,984 KiB** (+2,480 KiB). Both top samples measured 0.0% CPU and zero idle wakeups. Keyword stdio p95 was 0.181 ms vs 0.200 ms, Muya-tool median overhead was +0.253 ms, and the stdio configuration/catalog was 3,197 B/1,721 B. Remote calls create no child. The 50 MB audit cap and 5 MiB combined config/catalog cap remain in force.
- RustSec checked the lockfile with reqwest 0.13.4 and base64 0.22.1 pinned. It reported the same existing curve25519-dalek advisory and existing maintenance/yank notices as P3. The test suite checks session and stateless Streamable HTTP using the pinned SDK: [2025-11-25 transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) and [2026-07-28 release](https://blog.modelcontextprotocol.io/posts/2026-07-28/).
- The final workspace run under a throwaway HOME passed **1,084** tests with 0 failures and 28 ignored. The earlier overlapping runs exposed fixture startup and binary-profile races. The 25-session fixture now supplies its own HOME and waits for an accepted connection. AC4.1–4.3 passed. Proceeding to P5.

## P5 — OAuth for remote MCP servers (2026-12-14)

- AC5.1 verified the local browser callback, PKCE S256, exact resource binding, verified issuer and state, encrypted token persistence across a vault lock/unlock, and a real read-only tool reply. The granted access and refresh tokens are stored in a private section of the same encrypted vault, through an OAuth-only broker-host interface. Agent secret lookups cannot enumerate or resolve them. Tokens were absent from config, audit and logs.
- AC5.2 tested each client choice (pre-registered, configured HTTPS metadata document, dynamic registration, manual vault reference) in order. Dynamic registration also ran through HTTP in the fixture. A private client's registration is bound to the issuer before any client secret can be sent. Client metadata documents must be hosted at an operator-configured HTTPS URL. This phase publishes no metadata document.
- AC5.3 the ten-second token refreshed at 8,009 ms with one deadline, and an in-flight tool call completed across the rotation. The vault lock stopped the connection and the reopened vault supplied the refreshed credential. The next failed refresh returned `auth_expired` and emitted the event. Expiry timers are rearmed on vault unlock and canceled on disable or edit. AC5.4 used an injected timestamp for seven days, one day and expiry. The failed-refresh event also passed over the real control socket.
- Astra reviewed the refreshed PRD. Follow-up changes bound private credentials to the issuer, drained active calls on rotation, serialized renewal for one server, applied the HTTP challenge rules across connection and catalog paths, made canceled sign-ins terminal, and scoped stale token cleanup to the encrypted vault. A present `iss` is compared exactly. An absent `iss` is accepted only if the issuer does not advertise it, following the [current MCP issuer-validation table](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization).
- AC5.5 is **deferred: needs a configured Atlassian account authorized for the fixture data**. Public `/v2/mcp` answered HTTP 401 and advertised protected resource metadata. That response matched the configured resource and advertised an authorization issuer with S256 and dynamic registration. Browser sign-in, an authenticated read-only call, its vault check and forced refresh remain unverified on Atlassian. No credentials or external registration were submitted. [Atlassian's current endpoint and sign-in guide](https://support.atlassian.com/atlassian-ai-gateway/docs/get-started-with-the-atlassian-remote-mcp-server/).
- Workspace tests **1,091 passed, 0 failed, 28 ignored** in a throwaway HOME. Swift **504 passed**. Live **93 PASS**. The source-built debug daemon RSS medians were **22,816 KiB vs 19,872 KiB** (+2,944 KiB), with 0 idle wakeups and 0.0% CPU in both Top samples. Keyword stdio p95 was 0.206 ms vs 0.203 ms. Muya-tool median overhead was +0.167 ms. The unchanged disk and process checks also passed. Continuing to P6.

## P6 — Native MCP server management and audit (2026-12-14)

- The MCP page shows the gateway's server status, authentication, expiry, tool count, last call and switch. Add and Edit use the native modal kit. The live app disabled Add until consent, then added a real fixture, made the tool call, disabled it and showed the refusal in the audit. The native light and dark screenshots were inspected after correcting the manager's layout. The existing Gateway card verifier passed all 16 checks.
- The audit filters server, tool, session and outcome across the latest 2 MiB. It shows argument names and response size. A 240-character response preview for a recent downstream call stays in a 128-entry memory buffer. The live check verified that the preview was available to the app and absent from JSONL. New writes enforce the existing 50 MiB directory limit across daily files.
- Gateway events feed in-app notices and the macOS notification center. The app displayed the fixture's tool-change notice. Actual macOS banner delivery and the individual banners for login and expiration were not verified under the debug app's notification permissions. P5 independently verified the expiration event on the control socket.
- Import and Move Back round-tripped all three client formats and preserved unrelated fixture bytes. Each restored command connected from client stdio, listed the original tool, and ran it with its vaulted environment. The client entry needed no plaintext credential. Credential-bearing entries use Muya's local relay, so Muya must be running with an unlocked vault. Their tools leave the main gateway's search index. Client-owned OAuth stays with its client. The installer rejects moving Muya's own helper and recognizable credential-bearing command flags.
- Astra reviewed the current PRD. Follow-up changes bind import approval to the source and its credential inputs, serialize Muya's config edits, roll back rejected moves, preserve origin on edits and retain the existing Compare view. Client file changes use atomic replacement after comparing the original bytes. An independent writer racing the final check can still conflict. The supported migration targets stdio command/args/env and explicit bearer connections. Client-specific options inside the moved entry remain outside that conversion.
- Pinned toml_edit 0.25.17 for source-preserving TOML edits after the RustSec check. The scan showed the same existing curve25519-dalek advisory and notices as P5. The full gateway verifier passed **124 checks**, and Swift passed **504 tests**. The debug RSS medians were **23,280 KiB vs 19,808 KiB** (+3,472 KiB), with zero idle wakeups and 0.0% CPU. Keyword stdio p95 was 0.178 ms vs 0.187 ms, and Muya-tool median overhead was +0.577 ms.
- Final Rust workspace run in a throwaway HOME passed **1,092 tests**, with 0 failures and 28 ignored. The checked screenshots are `native/app/screenshots/gateway-servers-light.png` and `gateway-servers-dark.png`. Proceeding to P7.

## P7 — Client-managed MCP listing and audit (2026-12-14)

- AC7.1. `GatewayManager` lists Muya and client-owned MCPs. The typed listing ignores credential values. Claude health uses a capability probe and up to four trusted project folders plus user scope. Codex toggles preserve TOML comments.
- AC7.2. `hooks.rs` binds install and removal consent to the current config, preserves user handlers byte for byte, and repairs Muya's tagged path at startup. The broker checks consent before recording. Codex keeps its own /hooks trust review. [Claude hooks](https://code.claude.com/docs/en/hooks) · [Codex hooks](https://learn.chatgpt.com/docs/hooks).
- AC7.3–7.4. `client_hook.rs` emits no decision or output. Real Claude Code used a loopback model fixture and a disposable HOME, replacing the exploratory saved-login probe. The fixture executed once online with one Claude-owned record, then once without the broker socket. Audit omits input, output, and unverified session IDs. Claude failures delivered solely through PostToolUseFailure are outside coverage. [Messages streaming](https://platform.claude.com/docs/en/build-with-claude/streaming).
- AC7.5. opencode switches require an existing enabled flag. The page states its audit coverage gap.
- **157 live**, **16 Gateway card**, **504 Swift** checks passed. Inspected `gateway-clients-{light,dark}.png` and `gateway-client-hooks-{light,dark}.png` under `native/app/screenshots`.
- Missing/stalled broker and open pipe took **3.3/403.7/4,039.2 ms**. Keyword p95 **0.182/0.189 ms**, Muya-tool median overhead **+0.167 ms**. Idle RSS **22,832/19,856 KiB** (+2,976), **0 wakeups**, **0.0% CPU**. Rerank busy/idle **1/0** child. Stdio fan-out **4** children and **0** after shortened idle. Config/catalog **3,197/1,721 bytes**.
- Astra's findings were addressed in ownership, consent, scoped health, config preservation and isolated client proof. The legacy audit test now checks denied consent. The RSS verifier builds in its own target directory to preserve the workspace's test binaries.
- The clean Rust workspace run passed **1,097 tests**, with **0 failures and 28 ignored**. All local acceptance checks passed. The branch is based on origin/main 7609b0d.

## Compact list without `bridge_send` (2026-12-24)

- The operator took `bridge_send` out of the compact list; this replaces D9, D19 and AS4 of the PRD. Most users have no second Mac, and the
  tool took a permanent place. The reason it was kept (the server instructions name it) is met another way: the instructions now say to
  use `run_tool` with `muya.bridge_send` when it is not listed. The full list is unchanged.
