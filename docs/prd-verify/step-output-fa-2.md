## Retry 0

Phase fa-2 (app half). Checkpoint a78f056. Model: claude-sonnet-5-5.

| AC | Status | Evidence |
|---|---|---|
| AC7 | done | `native/app/Tests/FolderAccessTests.swift` "the offer rule needs every condition": all-true plus one case per negation |
| AC8 | done | `verify-folder-access.sh`: four stored statuses, three activations each, log and runner counters read `- -`; Continue afterwards makes 9 probe calls |
| AC9 | done | verify: first probe held, only `documents/ptyd` recorded; then the exact 9-call order |
| AC10 | done | verify: card on first launch, key set by Continue and by Not now, hidden after an app relaunch (both), shown again once the key is cleared |
| AC11 | done | verify: ptyd `tooold` + sync = hidden, key unset; `speaks` + sync = shown in the same run |
| AC12 | done | unit: argv list for ptyd-only denied (one call, ptyd's id) and all denied (three); verify also asserts 9 resets for three folders; no `All` / `SystemPolicyAllFiles` / `sudo` |
| AC13 | done | verify: runner failing and probe still denied: `Denied`, fallback sentence, `Open Settings` primary (two cases) |
| AC14 | done | verify: pills `Allowed`/`Denied`/`Not asked`, `Unknown` with Allow access enabled; screenshots `native/app/build/folder-access-settings-{dark,light}.png`, card `folder-access-card-{dark,light}.png` |
| AC15 | done | verify: both due = Folder access first; Not now then FDA; Folder access deferred = FDA shows; only FDA due = FDA shows |
| AC16 | done | verify: empty diff of the two FDA files vs origin/main; Onboarding.swift removes one line (`otherScreenUp`), SettingsPalette.swift removes none (the Folder access group is a pure insertion above the FDA blocks, so the `privacyAnchor` line is untouched) |
| AC17 | done | `check-no-test-hooks.sh` PATTERN gains `folder-access-`; control run on a hit file and on the hooks build exit non-zero; release app binary (`build-release/MuyaNative`) exits 0 and `strings | grep -c folder-access-` prints 0 |
| AC19 | done | verify: Settings open re-probes only granted/denied folders with a completed pass; window closed = 0; unknown / notAsked / passively recorded denied = 0 |
| AC21 | done | verify: interrupted keeps the stored status, shows "Interrupted. Try again.", Continue enabled again; Esc closes the card while a probe is held; the late result still updates the status |
| AC22 | done | verify: live session shows the confirmation with zero calls; Cancel = zero; confirm = re-probe, reset, probe again; no live session = no confirmation |
| AC28 | done | verify over the real wire: ptyd and muyad `skipped` with `com.staunch.muya.ptyd` / `com.staunch.muya.muyad`, app `skipped`; positive control with the injected prober returns the injected statuses |
| AC29 | done | unit mapping table (rows, mixed cases, too-old never overwrites, ptyd below 1.5 / unknown = zero calls); verify: restart hint on every row, buttons disabled, zero calls |
| AC31 | done | unit: different team id or bundle id reads notAsked, equal ids keep the value, `folderAccessOffered` untouched |
| AC32 | done | unit: `Tccutil.execute(["/bin/sleep","30"], timeout: 0.3)` is killed and fails; failed reset ends in the fallback |
| AC33 | done | unit: EPERM on the folder itself records denied; EACCES, below-the-folder path, success change nothing; recorded without a pass marker. Hook: `FileTreeModel.onListFailure` |
| AC34 | done | unit: "unknown method" from `upgrade.status` / `folder_access.probe` maps to unknown/tooOld, counting stub shows only `upgrade.status` is asked |
| AC18 | partial | `bash app/build.sh test`: 499 tests, 0 failures. `cargo test --workspace --no-fail-fast`: run with `--exclude muya-core` (the instruction forbids `cargo test -p muya-core --lib`); result recorded at the end of this file |

### Deviations and notes

- Commits group several ACs each (logic; UI plus hooks; verify; one release-build fix) instead of one commit per AC.
- Test-hooks-only injection added (the smallest one that AC28's positive control needs): probe statuses per `folder/process`, a `hold` status for a pending probe, a runner result, a ptyd availability override, a live-session count. All live in `DebugFolderAccess.swift` and the model's `#if MUYA_TEST_HOOKS` fields; none ship (AC17).
- The dev stack here hangs `upgrade.status` because the host's own `opencode session list` hangs (the same reason `verify-stale-service.sh` uses a stand-in); the verify script puts a stand-in `opencode` on `PATH`.
- A first `upgrade.status` that fails (link dropped) no longer marks ptyd availability unknown: it leaves the last answer and the offer asks `upgrade.status` again once (`Store.refreshPtyd`); only "unknown method" is a definite `unknown`.
- Passive EPERM recording is hooked at the one listing that already existed in `FileTreeModel.list` (file tree); `workspace.set_roots` / resume-on-launch / muyad git calls are not hooked (they are not app listings).
- M1-M7 manual consent tests were not attempted (release gate, non-operator account).

### AC18 result

- `bash app/build.sh test`: 499 tests, 0 failures. `bash app/verify-folder-access.sh`: 63 PASS, 0 failures (including the release-build part of AC17).
- `cargo test --workspace --no-fail-fast --exclude muya-core`: all suites pass except two that this phase does not touch (no Rust file changed in fa-2): `muyad --test broker` `sidecar_talks_to_the_broker_in_muyad` (tools/list snapshot differs from the seeded sidecar binary) and `muyad --test handoff_link` `handoff_link_verifies_ptyd_peer_g_ledger` (the handoff ledger has no 5.0.15 entry). muya-core was excluded on purpose (instruction: never `cargo test -p muya-core --lib`).
