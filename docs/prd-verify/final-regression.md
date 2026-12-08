# Final regression, Muya 5 at HEAD 41ef21b (docs/prd-update-keeps-sessions.md)

Branch fix/ssh-session-lockout-and-scp-roots, main checkout, nothing committed. Baseline for classification: 87b322e (temporary worktree, removed). Raw logs: /private/tmp/claude-502/s/665764047706/scratchpad/fr (v/ = HEAD runs, v2/ = reruns and baseline).

| Suite | Runs | Pass / fail | Class of any failure |
|---|---|---|---|
| cargo test --workspace --no-fail-fast | 3 | 941 pass, 0 fail, 23 ignored (each run) | none |
| app/build.sh test | 1 | 454 tests, 0 failures | none |
| app/build.sh | 1 | exit 0 | none |
| verify-update-keeps-sessions (default set, from-5.0.12 via MUYA_OLD_BIN_DIR) | 3 (+2 reruns) | 3 x FAIL(1-2 checks): every scenario PASS except the nopark control, see below | Verify-script drift (stale negative control), not a product failure. Baseline PASS |
| verify-durable-restore | 3 | 74 PASS, 0 FAIL, 1 SKIP (real-keychain half) each | none |
| verify-session-identity (update crash migrate gc early) | 3 | 59 PASS, 0 FAIL each | none |
| verify-service-recovery, verify-stale-service, verify-late-ptyd, verify-ac19 | 3 each | all PASS | none |
| verify-update-takeover | 3 (+1 rerun) | 2 PASS; run 2 FAIL "2 visible copies at once"; rerun PASS; baseline PASS | Flake (desktop windows), not a regression |
| verify-newterminal-split, verify-split-groups, verify-ssh-connect-focus | 1 each | PASS | none |
| Other PASS (once): ac21 agents-density codex codex-ux dividers editor files files-bottom files-flows files-panel inspector markdown notify p12 p4 p6 pages path-links prompt-answer queue rail screen-drift scrollback split switch-guard term-features terminal toast-lift v5-ui workspace-scope | 1 each | 31 PASS | none |
| Other FAIL: 4e ac10 ac9 caller-binding menubar p0 p3 p7 permission-mode text-layout ui502 | 1 + rerun vs baseline | same exit code at HEAD and 87b322e (rerun) | Pre-existing / environment (screen locked=1 in the logs, window not frontmost, missing PIL, screenshots impossible, claude CLI version string) |
| Other FAIL: secrets-parity, vault-unlock | 1 | exit 1 at HEAD and baseline: "classic helper missing" | Pre-existing (prerequisite) |
| Other FAIL: ssh (and p0, which runs it) | 1 | HEAD and baseline both fail to compile: ServiceIdentity.swift:123 cannot find 'ptydProgram' | Harness break introduced by this PRD (4d0fbea, phase 0-1) and present in 87b322e; see below |
| Release bundle (MUYA_FLAVOR=release bundle.sh) + check-no-test-hooks | 1 | exit 0, "7 binaries clean"; strings of all 7 Mach-O: 0 hits for com.staunch.muya.e2e | none |
| Signed e2e-self-update.sh (happy reregister-all crash-after-exec keychain impostor caller-class from-1.3) | 1 | RESULT: PASS, 105 PASS lines, 0 FAIL; identity 4E168557... pinned by sha-1 | none |

## Findings

1. nopark control (AC42) no longer discriminates. At HEAD the control "no park loses deep scrollback" reports rows 5967 before / 5967 after (3 of 3 runs; hash identical in run 1, different in runs 2 and 3). Baseline 87b322e: 5967 before / 4683 after, PASS. Likely cause: the phase 2 durable scrollback (72eb300) brings the full history back even with MUYA_TEST_DISABLE_PARK. This is an inference, not proven by an experiment. The real property (main scenario: full scrollback kept, 5967 rows, counter contiguous) passes 3 of 3. Owner should re-aim the control, because the park mechanism is no longer proven by this script. Severity Medium (test gap).
2. verify-ssh.sh compiles ServiceIdentity.swift without TakeoverPolicy.swift (where ptydProgram lives). Fix is to add Sources/Logic/TakeoverPolicy.swift to its swiftc list. verify-p0.sh fails because of it. Severity Low (harness).
3. Harness hazard: other verify scripts rebuild target/debug/muyad without test-hooks, after which verify-update-keeps-sessions fails with "unknown method debug.history". Run it right after `cargo build -p muyad -p muya-ptyd --features test-hooks`.

## upgrade.status can wait up to 20 s (reported Low)

Daemon: rpc.rs:528-536 calls ensure_link() when phase is Normal; it takes link_lock/request_lock (lib.rs:379-385), held by a handoff for up to HANDOFF_REPLY_WINDOW = 20 s (handoff.rs:15). Each rpc is answered on its own thread (lib.rs:1035), so other calls on the connection are not held.
App callers of upgrade.status in native/app/Sources:
- RestartDialog.swift:130 (serviceConnected, production): Store.call, completion hops to the main queue (Model.swift:713-730). Never blocks the main thread. It also re-polls every 2 s via a Timer while unlinked, still async.
- DebugAC1921.swift:57 (ac-upgrade-status, ac-rpc): Store.blockingCall with a 40 s timeout. The debug server runs it inside DispatchQueue.main.sync (Debug.swift:64), so it can freeze the main thread up to 20 s. Compiled only under MUYA_TEST_HOOKS (Debug.swift:1); the release build is clean.
No production UI-freeze risk. Related, not asked: RestartDialog.swift:443 (liveRestart, upgrade.begin) uses blockingCall with a 30 s timeout on the main thread; check whether it can wait on the link.

## Side effects

- Production pids 53937 (muyad), 53942 (muya-ptyd), 54230 (app) unchanged at the end (same pids, elapsed time advanced only), never signalled. The e2e run printed 6 "production untouched" checks; the MuyaE2E root is gone, no com.staunch.muya.e2e launchd job is left. The login keychain was not queried (only security find-identity -v -p codesigning).
- The verify scripts rewrote checked-in files (not reverted): native/app/measurements.json and 50 PNGs under native/app/screenshots (ac19-*, ac21-*, editor-*, files-panel-*, rail-*, ui502-*, v5-*). Full list: /private/tmp/claude-502/s/665764047706/scratchpad/fr/modified-files.txt
- Temporary worktree wt-base removed (git worktree prune done). Other worktrees under .claude/worktrees are not mine.

## Final verification (e9a089d)

HEAD e9a089d, main checkout, nothing committed. Old daemons for from-5.0.12: debug `cargo build -p muyad -p muya-ptyd` of tag v5.0.12 (worktree, removed afterwards). Raw logs: /private/tmp/claude-502/s/665764047706/scratchpad/fv.

| Suite | Result | Class of any failure |
|---|---|---|
| cargo test --workspace --no-fail-fast | 945 pass, 0 fail, 23 ignored | none |
| app/build.sh test | 457 tests, 0 failures | none |
| verify-update-keeps-sessions (default 18 scenarios incl. from-5.0.12, nopark, begin-wait-auto, begin-wait-dialog; MUYA_OLD_BIN_DIR set) | RESULT: PASS, 167 PASS lines, 0 FAIL | none (the nopark control that failed at 41ef21b passes now) |
| verify-durable-restore, verify-session-identity, verify-newterminal-split, verify-update-takeover | RESULT: PASS each | none |
| verify-split-groups, verify-stale-service, verify-ac19, verify-service-recovery, verify-ssh, verify-p0, verify-ssh-connect-focus | exit 0, 0 failures each | none (ssh and p0 compile again) |
| Release bundle + check-no-test-hooks.sh (native/scripts/) | bundle exit 0; "7 binaries clean" | none |

No failures, so no reruns. Files rewritten by the scripts and left modified: native/app/measurements.json plus 30 PNGs under native/app/screenshots (ac19-*, ssh-*, vault-*, and others); list in .../scratchpad/fv/modified.txt.
