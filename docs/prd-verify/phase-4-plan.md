# Phase 4 execution plan (e2e variant, signed runs, regression, docs)

Base: 26eb855. PRD Phase 4: P4.1-P4.4; AC36-AC41, AC44, AC45, AC49, AC50, AC51, AC58 (final), AC59, AC59b. Owed from earlier phases: AC43 Keychain half, Phase 2 security fix M3 (signed caller mapping).

## Starting state
- `native/scripts/e2e-self-update.sh` is the old Native-beta updater test (happy|badsha|wrongsigner|readonly) with a hand-started muyad and a fake launchd loop; the PRD's D17 e2e variant does not exist yet.
- `bundle.sh` has `MUYA_E2E_ID` for the bundle id only; `muya_peer` ids (muya-peer/src/lib.rs ~24-30) and `LegacyJobs.serviceLabels`/`schedulerLabel` (V5Logic.swift ~89) are hard-coded.
- `muyad/tests/ac19.rs` lacks the two AC40 tests.
- `docs/native/fallbacks.md`, `docs/native/release.md`, `docs/prd-native-rewrite.md` have no pointer to this PRD; SYSTEM.md heading done.
- Two identical Developer ID Application identities (team 7PG95YYJ64): pin `SIGN_IDENTITY` by sha, as the Phase 0 spike did.

## Per-AC route
| AC | Verify | Part |
|---|---|---|
| AC36, AC37, AC44 | new signed e2e scenario `happy` under real launchd in the `com.staunch.muya.e2e.*` namespace; isolation checks (a)-(e) inside it | C |
| AC38 | rerun the 7 verify scripts unsigned | B |
| AC39 | `cargo test --workspace --no-fail-fast` + `build.sh test` | B |
| AC40 | two new tests in `muyad/tests/ac19.rs` | B |
| AC41 | doc pointers + grep | D |
| AC45 | scenario `reregister-all` (signed test-hooks e2e build, never shipped) | C |
| AC49 | scenario `crash-after-exec` under launchd (signed test-hooks e2e build) | C |
| AC50 | scenario `keychain` against a throwaway file keychain at an explicit path (not on the search list) | C |
| AC51, AC59, AC59b | scenarios `from-1.3` (+ empty-trash) and `impostor`; needs a v5.0.12 build re-cut with the e2e namespace (worktree) | C |
| AC58 final | `check-no-test-hooks.sh` on the unsigned `bundle.sh` release-flavour output (agent); the literal `release-v5.sh` signed/notarized run publishes nothing and is done in C if notarization credentials work non-interactively | D / C |
| AC43 Keychain half | operator runs one read-only `security find-generic-password -s com.staunch.muya.scrollback` before/after (agents never query the real login keychain) | operator, at the end |
| M3 | in the signed run: app identity answered on `sessions.registry`/`restore.status`; a client signed as e2e muyactl claiming role App is refused | C |

## Orchestrator rulings
1. Keychain: agents exercise Keychain behaviour only in a throwaway file keychain at an explicit path, created, unlocked and deleted by the test, never added to the search list; `security list-keychains` must be identical before/after. Creating/unlocking a test-owned keychain file is outside the PRD's "never locks or unlocks a keychain", which protects the user's keychains. The real-login-keychain checks (AC43 half, AC44(d)) are a single read-only command each, run by the operator at the end.
2. AC39 requires exit 0. Known flaky tests (broker/p10/rpc/secrets_parity/p2/ptyd handoff timeouts under load) passed in recent runs; if any fails, root-cause it (load-induced timeout -> make the test robust, never delete or ignore it).
3. launchd bootstrap of `com.staunch.muya.e2e.*` jobs in the operator's GUI session is allowed (PRD D17); production `com.staunch.muya.*` jobs and pids are never touched.
4. Signing: pin the identity by sha-1; signed test-hooks builds live only under the e2e root, never in `target-release` or a bundle path the release scripts read.

## Parts
- A (P4.1 plumbing): muya-peer id constants under a cfg/feature for the e2e namespace, Swift label constants, muyad/muya-ptyd main.rs (HOME guard, explicit sockets), bundle.sh/build.sh, generated plists within the 103-byte socket path limit; production build byte-for-byte free of e2e ids (`strings` check). Blocks C.
- B (tests + regression): AC40 tests, handoff-blob corpus / down-schema tests, AC38 and AC39 reruns.
- D (docs): P4.4 pointers, release.md runbook (read `upgrade.status`, force the restore path, clear a failed-handoff latch, recover a damaged registry, run the signed e2e), CHANGELOG AS13 line, e2e script header note on `~/.Trash`, AC58 unsigned checker run.
- C (signed scenarios, after A): extend `e2e-self-update.sh` with happy, reregister-all, crash-after-exec, from-1.3, impostor, keychain, caller-class.
