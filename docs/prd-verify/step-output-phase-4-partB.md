# Phase 4 Part B: tests and regression (base 26eb855)

## AC40 (N-1 matrix), `native/crates/muyad/tests/ac19.rs`
| Test | What it proves |
|---|---|
| `new_muyad_keeps_sessions_of_a_1_3_ptyd` | A real ptyd sits behind `MinorProxy` that rewrites the welcome to 1.3 and records any message above minor 3. New muyad: `upgrade.status` ptyd minor 3, reason `legacy`; `upgrade.begin` gives mode live, 2 sessions, 0 parked; muyad exits, ptyd is not restarted, no resume plan; a second muyad lists the same ids and pids; the proxy saw nothing for 3 s. |
| `old_app_gets_legacy_resume_plan_from_new_muyad` | An app that announced 1.3 is refused a 1.4 message (`needs protocol minor`); legacy `Upgrade` returns the plan (with the Claude id), both daemons exit, sessions end, the new daemons serve the plan by `upgrade.resume_plan` to a 1.3 app, `resume_done` clears it. |
| control `control_a_1_4_ptyd_is_sent_a_handoff` | Same stack at cap 4: muyad does send `Handoff`, so the 1.3 test's "saw nothing" check can fail. |
| control `control_an_old_app_using_upgrade_begin_gets_no_plan` | A 1.3 app using `upgrade.begin` gets no plan and loses no session, so the plan comes only from `Upgrade`. |

A 1.4 app on an idle 1.3 ptyd makes muyad replace it at once (D7), so the sessions are spawned by a 1.3 app first.
`cargo test -p muyad --test ac19`: 8 passed.

## Handoff corpus and down-schema (P4.3)
Already present from Phase 1 (`muya-ptyd/tests/handoff.rs`): `handoff_corpus_reads_every_released_schema` (fixture `handoff-corpus/schema-1.bin`) and `handoff_writes_down_schema`. They pass. Negative control: with the fixture removed the corpus test fails ("every schema needs a fixture"); the writer test asserts `choose_schema((2,2),(1,1)) == None`. Appending a byte to the fixture is tolerated by `decode` (length-prefixed), so that is not a control.

## AC39
`cargo test --workspace --no-fail-fast`: three consecutive green runs on the final tree (wsE1-3: exit 0, 929 passed, 0 failed). `bash app/build.sh test`: exit 0, 444 tests, 0 failures.
Flakes found on the way, all test-side, none deleted or ignored:
- `restore_survives_muyad_death_mid_restore`: `RealApp::connect` hit ConnectionRefused (socket file before accept) and the in-flight log parse met a line cut by the SIGKILL. Fix: connect retry; skip a cut line.
- `handoff_refusals_leave_sessions_untouched`, `handoff_probe_and_verify_hangs_are_killed`: a 2 s probe timeout under load on a scripted child. Fix: `handoff_when_probe_answers` retries on exactly that timeout; the 2 s limit is still asserted by the hang test.
- `handoff_crash_after_exec_hook_ends_the_new_image` (and the other copied-binary tests): macOS serializes a new binary's first launch. Same helper, and `common::Conn::connect` retries a refused connect.

## AC38 (unsigned, throwaway stacks)
| Script | Result |
|---|---|
| verify-stale-service | exit 0 |
| verify-update-takeover | exit 0 |
| verify-ac19 | exit 0 |
| verify-late-ptyd | exit 0 |
| verify-workspace-scope | exit 0 |
| verify-service-recovery | exit 1 at the start (13 FAIL, pre-existing, same as Phase 2 notes); fixed in the script, now exit 0 in 2 runs |
| verify-split-groups | exit 1, 2 FAIL: `list not longer than the column (432/432)`, `selected row not revealed (offset 0)`. Not edited (other agent). |

verify-service-recovery root cause: the app only repairs a service when `managedInstall` is true (`RestartDialog.swift:309`, set from `MUYA_TEST_EXPECT_MUYAD`, `Onboarding.swift:288`). Scenarios 1, 2 and 4 never set it. Scenario 3 relied on the dialog, but an auto takeover with no sessions now runs first. Fix, script only: pass `MUYA_TEST_EXPECT_MUYAD/PTYD` in 1, 2, 4 and `MUYA_TEST_AUTOTAKEOVER=0` in 3, 4.

## Product bugs
None found. AC38 is not met until verify-split-groups passes (2 FAIL, owned by the triage agent).
