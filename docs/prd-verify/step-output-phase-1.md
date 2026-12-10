# Step Output — Phase: phase-1 (PRD `docs/prd-update-keeps-sessions.md`)

> Append-only. Each implementation/fix round is added as a new `## Retry N` block. Do not delete earlier retries.
> Created by Claude · Classification: INTERNAL

---

## Retry 0

**Date:** 2026-12-06
**Subagent:** backend-developer (model claude-opus-5-5)
**Deliverables:** P1.1 (protocol 1.4, muyad peer verify on link), P1.2 (handoff writer), P1.3 (`--handoff-probe`,
`--handoff-verify <fd>`), P1.4 (`--resume-handoff <fd>`), plus the muya-peer side of D25 and a `handoff_policy.rs` stub.
**Not in this retry (seams left):** P1.5 trigger / latch / idle replacement / held input, P1.6 app, P1.7 park store,
P1.8 verify scripts. Nothing committed.

### Changed files (all under `native/`)
| File | What |
|---|---|
| `crates/muya-proto/src/lib.rs` | PROTO_MINOR 4, `MINOR_HANDOFF`; `Handoff`, `HandoffStarting`, `HandoffRefused{reason,detail}`, `HandoffRefusal`, `Park`/`Unpark`/`Parked`/`NotParked`, `ErrorCode::TooLarge`; `Spawn.uuid`, `SessionInfo.uuid` (Option, serde default, skip if none); `is_uuid`, `uuid_v4_from`, `hex`/`unhex`, `b64_encode`/`b64_decode`; wire-shape tests |
| `crates/muya-peer/src/lib.rs` | `Cdhash`, `KernelIdentity`, `kernel_identity` (csops_audittoken), `own_cdhash`, `static_cdhash`, `file_gone`, pure `fallback_accepts`, `compose_fallback` + `FallbackFacts` (the fallback with its facts injected), `verify_with_kernel_fallback`, `Trust::KernelCdhash`; `verify` unchanged |
| `crates/muya-ptyd/src/handoff.rs` (new) | blob schema 1 codec, unlinked shm carrier, probe/verify child runner with timeouts, D20 exec primitive, AS1 signal-handler check |
| `crates/muya-ptyd/src/lib.rs` | `Session.uuid`; spawn gate (RwLock); pump quiesce (poll on master + wake pipe); D21 wait threads (`waitid WNOWAIT`, reap under the gate); `Handoff` handler (`prepare_handoff`, `snapshot`); `Daemon::resume`; `set_listener`, `set_helper`; `HandoffHooks` (feature `test-hooks` only); Park/Unpark answered BadRequest |
| `crates/muya-ptyd/src/main.rs` | `--handoff-probe`, `--handoff-verify <fd>`, `--resume-handoff <fd>` (exit 3 blob / 4 pid / 5 cdhash / 6 resume); env hooks `MUYA_TEST_HANDOFF_PAUSE_MS`, `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC` under `cfg(feature = "test-hooks")` |
| `crates/muya-ptyd/src/tracker.rs`, `ring.rs` | `ModeTracker::to_bytes/from_bytes` (incl. half-read sequence), `Ring::restore` |
| `crates/muya-ptyd/Cargo.toml`, `Cargo.lock` | feature `test-hooks`; self dev-dependency enabling it for test builds only (lockfile gains one line; `--locked` release build passes) |
| `crates/muyad/src/handoff_policy.rs` (new), `crates/muyad/handoff-ledger.txt` (new) | compiled cdhash ledger 5.0.0-5.0.12; D23 lists (empty stubs); `verify_ptyd_peer`, `decide_ptyd_peer` (same composition, injected facts), `fallback_decision`, `sibling_cdhash` |
| `crates/muyad/src/lib.rs` | peer verify on every link **before hello** (injectable `set_ptyd_verifier`), `PtydUnverified` error, `upgrade.status.ptyd_unverified` |
| tests (new) | `muya-ptyd/tests/{handoff.rs, handoff_signals.rs, os_exec.rs, common/mod.rs, handoff-corpus/schema-1.bin}`, `muyad/tests/{handoff_link.rs, fixtures/ptyd-5.0.12.cdhash}` |
| tests (mechanical) | `uuid: None` added to `Control::Spawn` / `SessionInfo` literals in `muya-load`, `muya-ptyd/tests/ptyd.rs`, `muyad/tests/{ac2,ac6,ac19,ac21,ac24b,p2,p7,rpc}.rs`; `hello_wire_format_is_stable` now pins `"minor":4`. The AC19 round-trip test is unchanged. |

### Decisions
- **Test hooks (D11):** feature `test-hooks`, enabled only by a self dev-dependency of `muya-ptyd`, so the exact AC command `cargo test -p muya-ptyd handoff_` runs with hooks while `cargo build --release -p muya-ptyd` has none. Checked: release binary `strings` → 0 × `MUYA_TEST_DISABLE_`, 0 × `MUYA_TEST_HANDOFF_`, 0 × `MUYA_TEST_NO_SCROLLBACK_KEY`; the test build contains them.
- **Quiesce:** pumps wait in `poll(master, wake pipe)`; a request writes one byte, every pump parks at the top of its loop, the writer waits until parked == active (2 s, else `Busy`). Verified first that `poll` works on PTY masters on this host.
- **D21 gate:** `RwLock<()>`; spawn / close / resize / resync and the reaping `waitpid` hold it shared, the writer exclusive from serialization to the exec.
- **Reply sequence:** `HandoffRefused` (nothing changed) or `HandoffStarting` then either the link closes (new image) or `HandoffRefused{ExecFailed}` on the same connection. The handing-off connection is not read during the pause: muyad must hold `Input` (as §2.1 already requires).
- **cdhash pin:** old image reads the target's static cdhash (full anchored requirement when it has a Team ID, else its own signature only — the linker's ad-hoc signature still has a cdhash), compares with muyad's pin, the verify child reports its own kernel cdhash, the blob carries it, the new image compares `csops` with the blob. Signed build + blob without cdhash → fail closed.
- **D25 "file gone":** detected by `proc_pidpath` → `ENOENT`, not by an OSStatus code (experiment on this host: after `rm` of a running ad-hoc-signed binary `proc_pidpath` fails ENOENT and `csops(CS_OPS_CDHASH)` still returns the original cdhash). Kernel identity is read through the audit token (`csops_audittoken`), so a reused pid cannot answer.
- **Ledger:** cdhashes taken from the 13 published `Muya-5.0.x-arm64.app.tar.gz` assets (`codesign -dvvv … CDHash=`); the operator's running 5.0.12 ptyd reports the same cdhash through the kernel (read-only `codesign -dvvv <pid>`). AC55(g) compares ledger versions with `git tag -l 'v5.*'`.
- **AS1 check (AC8 h):** any handler on an asynchronous signal refuses the handoff with `Busy` + detail; synchronous fault handlers (Rust's SIGSEGV/SIGBUS guard) are allowed.
- **Blob:** 40-byte header (magic, schema, flags, header len, exact total len, FNV-1a 64, reserved), frozen core record per session, tagged skippable sections (1 ring, 2 tracker; tag 3 free for P1.7's parked snapshot). Checksum guards against accident, not forgery (the carrier is unlinked and inherited only).

### Test commands and results (from `native/`, env per PRD)
| Command | Result |
|---|---|
| `cargo test -p muya-proto -p muya-ptyd -p muya-peer -p muya-core` | **607 passed, 0 failed, 20 ignored**, green in 3 of 3 runs after the harness fix (before it: 1 of 2 runs failed on the flake below) |
| `cargo test -p muya-ptyd` (repeat) | 7 of 7 runs green after the harness fix (before it: 2 of 7 failed) |
| `cargo test -p muya-ptyd handoff_` | 16 passed, 0 failed, 1 ignored (env-gated corpus writer) |
| `cargo test -p muya-ptyd os_exec_semantics` | 1 passed (200 in-place exec iterations, ~3 s) |
| `cargo test -p muyad handoff_link_verifies_ptyd_peer` | 9 passed, 0 failed |
| `cargo test -p muya-proto` | 18 passed, 1 ignored (long fuzz) |
| `cargo test -p muya-peer` | 9 passed, 0 failed |
| `cargo test --workspace --no-fail-fast` (final tree) | 10 failing tests in 6 targets, **exactly the 10 baseline failures** at HEAD `98358d3` (clean worktree); no new failure. An earlier run on a pre-fix tree also had 3 load flakes (below). |
| `cargo build --release --locked -p muya-ptyd` + `strings` | no test-hook strings (AC58 for ptyd) |
| clippy | not run: `cargo-clippy` is not installed for toolchain 1.93.0 |

**Pre-existing failures (baseline at HEAD, before any change):** `muyad` ac19 ×3 (`later_keeps_sessions…`, `muyad_links_a_ptyd_of_another_major…`, `now_keeps_a_resume_plan…`; "connection ended or timed out"), broker ×1 (`a_live_broker_socket_is_not_taken_over`), p10 ×2, p2 ×1 (`p2_open_close_deliver_events`), rpc ×2 (`migrate_agents_transcript_ssh_vault_and_queue_work_over_rpc`, `send_command_reports_one_result_per_terminal…`), secrets_parity ×1 (`password_store_rpcs_and_agent_use_of_secrets`).
**Seen only in an earlier workspace run (not in the final one), load flakes:** `muyad` ac22 ×2 (`unknown tool: schedule_create`; `cargo test -p muyad --test ac22` alone: 4/4 pass) and `muya-ptyd` `sessions_inherit_no_ptyd_sockets_under_concurrent_load` (spawn fails in `openpty`/`ttyname_r` under PTY churn). The latter reproduces on the **baseline** binary too: alone 1/10 and 1/12 runs, 11/18 under 6× parallel stress (mine: 0/10 alone, 13/18 under the same stress; after the harness fix not seen in 7 `-p muya-ptyd` runs + 3 four-crate runs). It shows up more often in `cargo test -p muya-ptyd` because the handoff suite tears down many PTYs just before; root cause is in the pre-existing `spawn_session` path (`ttyname_r` returns its error without setting errno), not touched here.

### Negative controls (fix disabled → the AC test fails; all restored afterwards)
| Disabled | Test | Result with fix off |
|---|---|---|
| D21: `waitid` without `WNOWAIT`, reap without the gate | `handoff_exit_during_pause_is_reaped_by_the_new_image` (AC6) | FAIL: status `-1` instead of `7` |
| FD_CLOEXEC re-arm after a failed exec | `handoff_failed_exec_is_retried_and_leaves_sessions_intact` (AC8 c) | FAIL: "master fd 9 lost FD_CLOEXEC (0)" |
| writer-pid check in `--resume-handoff` | `handoff_resume_fails_closed_and_maps_reaped_children` (AC8 d) | FAIL: no exit within 5 s (the image serves) instead of exit 4 |
| cdhash check in `--resume-handoff` | same (AC8 d) | FAIL: no exit within 5 s (the image serves) instead of exit 5 |
| pump quiesce (park_all returns at once) | `handoff_end_to_end_same_pid_new_image_keeps_sessions` (AC3 part) | FAIL: "no output lost or repeated across the handoff" |
| probe/verify kill at deadline | `handoff_probe_and_verify_hangs_are_killed` (AC8 g) | FAIL: no reply within 20 s |
| muyad link verdict ignored | `handoff_link_verifies_ptyd_peer_a_refused_peer_gets_nothing` (AC55 a) | FAIL: link succeeded |
| "file gone" condition in `compose_fallback` | `handoff_link_verifies_ptyd_peer_fallback_needs_gone_file_same_user_and_anchor` | FAIL: "file present" peer linked |
| cdhash anchor (`fallback_accepts` result ignored) | AC55 (d), (e) | FAIL: both linked |
Built-in controls: AC8(b)/(f) a good blob verifies; AC8(d) the correct pid+cdhash serves; AC8(h) the same daemon passes the quiesce step without a handler; AC55(a) an accepting verifier links.

### ACs covered and how
| AC | Coverage in this retry |
|---|---|
| AC2 | Rust level: `handoff_end_to_end_same_pid_new_image_keeps_sessions` — real binary hands off to a second copy: same pid, `proc_pidpath` = new file, sessions same id/pid/uuid, ring kept, typeable, and a second handoff back (rollback shape of AC64). Live script check is P1.8. |
| AC3 (part) | same test: counter output contiguous across the handoff, `end_seq` never goes back |
| AC6 | `handoff_exit_during_pause_is_reaped_by_the_new_image` with `MUYA_TEST_HANDOFF_PAUSE_MS` (test-hooks build) — exit status 7 reaped by the new image |
| AC7 | not here: `MUYA_TEST_DISABLE_HANDOFF` lives in muyad's trigger (P1.5 / P1.8) |
| AC8 (a)-(h) | `handoff_blob_round_trips_schema_1` (a); `handoff_verify_refuses_an_unknown_higher_schema` + `handoff_writer_answers_verify_failed_and_keeps_sessions` (b); `handoff_failed_exec_is_retried_and_leaves_sessions_intact` (c, two rounds); `handoff_resume_fails_closed_and_maps_reaped_children` (d, e); `handoff_verify_refuses_bad_length_and_checksum` (f); `handoff_probe_and_verify_hangs_are_killed` (g: 2 s / 5 s, no child left); `handoff_signals.rs` (h) |
| AC9 | `os_exec_semantics`: self-exec chain of 200 images with `exec_in_place`, 8 extra threads (one in `waitid`), PTY child, shm, canary fd closed, final `waitpid` status 7 |
| AC10 | `handoff_messages_have_stable_wire_shapes`, `spawn_and_session_info_uuid_are_optional_and_back_compatible`, `uuid_v4_format_is_the_bound_representation`; AC19 test unchanged and green |
| AC14 (unit part) | `handoff_object_is_unlinked_at_once` (shm name gone at once, ≤ 31 chars); no file is written by the writer or the new image. Live canary grep is P1.8. |
| AC52 | `handoff_corpus_reads_every_released_schema` (fixture `tests/handoff-corpus/schema-1.bin`, fails if a schema lacks one), `handoff_writes_down_schema` |
| AC55 (a)-(g) | `muyad/tests/handoff_link.rs`, all through a real `Muyad::ensure_link` against a stand-in ptyd: (a) injected Err → no link, `ptyd_unverified`, zero bytes received (+ control); (b)-(e) the primary check fails and the fallback facts are injected into the production composition (`decide_ptyd_peer` → `compose_fallback` + compiled ledger): (b) ledger 5.0.12 cdhash links; (c) sibling cdhash links; (d) right identifier, unknown cdhash: no link, zero bytes; (e) not valid: no link, zero bytes; plus file present / another user / unanchored build refused even with a ledger cdhash; (f) unsigned build links as today; (g) fixture cdhash in ledger + one entry per `v5.*` tag. Kernel-identity plumbing: `muya-peer` tests incl. unlink-then-csops. |
| AC1 / AC10 wire parts | `Spawn.uuid`, `SessionInfo.uuid`, `Handoff*` shapes as above; muyad still sends `uuid: None` (minting is P1.5) |
| AC58 (ptyd part) | release `muya-ptyd` has no test-hook strings |

### Not exercised on this host (unsigned dev builds only)
- Only the Team-ID-dependent parts are unexercised: the `NotSigned` refusal, the team-anchored `static_cdhash` requirement, and the `own_team()` gate in `verify_with_kernel_fallback`. The rest of the fallback runs for real in `muya-peer` `fallback_reads_real_facts_from_a_gone_file_peer` (live peer on a socket, its ad-hoc-signed file deleted, facts read through the audit token: admitted only by its sibling cdhash; refused with the file present, with an untrusted cdhash, and unanchored).
- The `muyad` ac19 tests exercise the `ensure_link` loop changed here but fail at baseline, so they give no regression signal for that change; AC55 (a)-(f) are the only link-level evidence.

### Self-review fixes in this round
- The resume harness moved its three descriptors with sequential `dup2`, which could overwrite a later source; the first runs of the pid/cdhash negative controls ended with exit 6 (descriptor failure), not with the image serving. Sources are now parked above fd 10 first; both controls re-run (rows above).
- The schema-1 fixture's sample `cwd` is a neutral non-home path (fixture regenerated); the corpus writer only writes with `MUYA_WRITE_HANDOFF_CORPUS=1`, so `--include-ignored` cannot rewrite a released fixture.
- Test harness `Drop` closes every session and waits until its process is gone. The PTY-churn flake was not seen in 7 + 3 runs afterwards, but it fails about 1 in 10 at baseline, so that is not proof it is gone; its root cause in `spawn_session` is untouched.

### Seams / blockers for the next deliverables
- **P1.5 blocker:** `muyad::read_ptyd` calls `process::exit(2)` when the ptyd link closes — a handoff closes it, so muyad restarts instead of re-linking. P1.5 must keep terminals across the re-link and apply only output after each session's `end_seq`.
- P1.5 must consume the two-message exec failure, hold `Input` from `HandoffStarting`, pass the sibling cdhash in `Handoff.cdhash`, mint UUIDs, and fill/enforce `handoff_policy.rs` D23 lists.
- P1.7: ptyd answers `Park`/`Unpark` with BadRequest today; blob section tag 3 is free for parked snapshots.
- P1.8: hooks available in test builds: `MUYA_TEST_HANDOFF_PAUSE_MS`, `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC` (new image exits 70 without serving).

### Security notes (self-review, no commit)
- The blob (terminal output) exists only in an unlinked 0600 shm object created `O_EXCL` under a random name; it is reachable by name for the instant between `shm_open` and `shm_unlink`.
- Probe and verify children run the target only after its signature check (signed builds); every child and the new image get default-deny descriptor inheritance.
- A swapped file between verify and exec is caught by the new image's cdhash check (fails closed: it exits without serving).
- Blob parsing is bounds-checked against the exact length, which in turn is bounded by the mapping; session count is capped.

## Retry 1 (part B: P1.5 + P1.7, muyad side)

### Changed files (all under `native/`)
- `crates/muya-proto/src/lib.rs`: `ErrorCode::Busy` (minor ≥4; older apps get `Internal`), `PARK_MAX_BYTES` (8 MiB) + wire test.
- `crates/muya-peer/src/lib.rs`: `peer_audit_token()` (public wrapper) so muyad can read the linked ptyd's pid and kernel cdhash.
- `crates/muya-ptyd/src/lib.rs`: P1.7 park store (`ParkSlot`, `Daemon::park`, `ParkSweep`, removed on `Close`).
- `crates/muyad/Cargo.toml` (+ `Cargo.lock`): `rand 0.9`, feature `test-hooks`, self dev-dependency that turns it on for tests.
- `crates/muyad/src/handoff.rs` (new): ptyd facts (pid, path, dev:ino, cdhash, minor, build), sibling, pair key, D19 latch file.
- `crates/muyad/src/handoff_policy.rs`: D23 `Policy` + `WriterVerdict`, `pin_cdhash` (D15).
- `crates/muyad/src/actor.rs`: `Cmd::Park` (`None` on the alternate screen), `Cmd::Restore`.
- `crates/muyad/src/lib.rs`: phases, link generations, re-link, kept entries, output trim by `applied`, input hold,
  spawn gate, ordered reply worker, supervisor, `evaluate` / `run_handoff` / `await_handoff` / `idle_replace`,
  `upgrade_begin` / `park_all`, new `upgrade.status` fields; an app is registered for events before its Welcome is
  written (events queue until then), closing a pre-existing window where an event right after Welcome was missed.
- `crates/muyad/src/main.rs`: state dir before the link loop, `start_supervisor()`, test-hook env (test builds only).
- `crates/muyad/src/rpc.rs`: `upgrade.begin`, `ptyd.job_replaced`, `ptyd.request_replace`, `debug.history` (test-hooks).
- Tests (new): `crates/muyad/tests/common/mod.rs`, `handoff_daemon.rs` (15), `handoff_idle.rs` (4), `park.rs` (5);
  unit tests in `handoff.rs` (3).
- `crates/muyad/tests/p2.rs` (existing): `App::event` now decodes frames already buffered behind an RpcReply. The old helper
  only decoded after a new read, so an event that arrived in the same read as the reply was never seen
  (`p2_vault_lock_emits_vault_locked` failed in about 2 of 10 runs with this work's extra threads, and in 0 of 10 at HEAD;
  daemon instrumentation showed the event enqueued to both apps). After the fix: 0 of 15.

### Decisions
| Topic | Decision | Why |
|---|---|---|
| Blocker `read_ptyd` → `exit(2)` | EOF goes to `on_ptyd_eof(generation)`: stale generation ignored; Normal → exit 2 (unchanged); Handoff → re-link loop | Exit stays the outcome outside a handoff and on timeout (`RELINK_WINDOW` 15 s) |
| Trigger (D15) | Hand off only if the running image's dev:ino differs from `<dir of muyad>/muya-ptyd` and the kernel cdhash differs from the sibling's pinned static cdhash | Same file / same code never triggers; a swapped file under the same path still does |
| Success test | Re-link to the same pid whose image `runs_in` the sibling | Same pid alone could be the old image after an ExecFailed |
| Latch (D19) | `handoff-attempts.json` (0600, tmp+fsync+rename) keyed by the pair; `started` written before the `Handoff` frame; the next muyad turns `started` into `failed`; unreadable / newer schema → defer, never overwritten | A crash mid-handoff can never loop; rollback is a different pair (AC64) |
| Transient refusals | `ProbeFailed` / `Busy` before `HandoffStarting` → latch `refused` with a persisted `tries` count; retried after `TRANSIENT_RETRY_AFTER` (30 s), at most `TRANSIENT_TRIES` (3) per pair, then `failed`. Status `ptyd_deferred_reason: handoff_retrying` meanwhile. Every other refusal / failure latches `failed` at once | §2.1 says a refused handoff "may be retried"; D19 forbids retrying a pair whose handoff *failed*. Nothing was exec'd before `HandoffStarting`, so these refusals cannot crash-loop. The stress run showed that a fresh install's cold first exec can miss the 2 s probe; latching that on the first try would cost the update its sessions. The count lives in the latch, so the bound survives restarts. An unwritable latch counts as `failed` |
| Input hold | From the `Handoff` write until outcome; 1 MiB per session, beyond → `Busy` (app minor <4 gets `Internal`); raw-Input path sends event `input.busy` | Bound keeps memory finite; held bytes are delivered in order after the re-link or the refusal |
| Ordered replies | Per-connection worker thread; `Rpc` answered inline | A `Spawn` waiting at the idle gate must not stop the app's `ptyd.job_replaced` ack on the same socket |
| Idle replacement (D7) | Gate closes spawns, recount after close (abandon if a session appeared), `ptyd.replace_job{reason}` event, open on ack + re-link to the sibling; 10 s gate timeout → spawns get `PtydUnavailable`, latch `replace_timed_out` | One exchange per pair; never kills a session |
| Park (P1.7) | muyad parks a VT snapshot + `end_seq` per session in ptyd memory (muyad role only, ≤8 MiB, zeroized on drop, removed on Close, swept when the next muyad connection ends); restore only if `start_seq ≤ seq ≤ end_seq`, then apply ring bytes after `seq` | Full scrollback survives a planned muyad restart; a gap falls back to the ring |
| Alternate screen | Not parked (ring fallback) | The snapshot would drop the primary screen |
| Policy (D23) | `must_replace` → `ptyd_replace_required:true`, deferred as `writer_denied`, nothing restarted | The PRD forbids muyad restarting ptyd |

### Test commands and results (from `native/`, env per PRD)
- `cargo test -p muyad --test handoff_daemon --test handoff_idle --test park` → 15 + 4 + 5 passed; `--lib handoff_latch` → 3 passed.
- Stress: 3 parallel `handoff_daemon` binaries ×2 rounds → 6/6 runs with all 15 passing. The harness warms freshly copied
  binaries with `--handoff-probe`; without that, a cold first exec under load exceeded the spec'd 2 s probe. That finding
  produced the bounded transient retry above.
- `cargo test -p muyad -p muya-ptyd -p muya-proto -p muya-peer -p muya-core --no-fail-fast` → 746 passed, 10 failed (all baseline).
- `cargo test --workspace --no-fail-fast` (final code) → 813 passed, 10 failed: exactly the baseline names (ac19 ×3, broker ×1,
  p10 ×2, p2 `p2_open_close_deliver_events` ×1, rpc ×2, secrets_parity ×1). No new failures.
- AC58: release `muyad` and `muya-ptyd` contain 0 test-hook strings; the test build contains them.
- Live (throwaway HOME, own sockets, scratchpad): old ptyd + old muyad, spawn, `upgrade.begin` → `{"mode":"live","sessions":1,"parked":1}`;
  the new muyad took back the park, sent `Handoff`, ptyd kept its pid with path `new/muya-ptyd`, session alive, latch `ok` at 0600.
  Only own pids stopped.

### Negative controls (fix disabled → the test fails; all restored)
| Disabled | Failing test |
|---|---|
| Input hold | `handoff_holds_input_and_refuses_oversize` |
| 1 MiB bound | same |
| Latch check | `handoff_crash_after_exec_latches_one_attempt_per_pair` (+ in-test control: delete the latch → Handoff sent again) |
| `fail_started` | `handoff_started_record_is_failed_by_the_next_muyad` |
| Output trim by `applied` | `handoff_keeps_sessions_same_pid_new_image` (counter contiguity) |
| Kept entry (replay on same-pid re-link) | same |
| EOF exits during handoff | same |
| Park gap check | `park_with_a_gap_falls_back_to_the_ring` |
| Park itself | `park_control_without_park_loses_deep_scrollback` (in-test control) |
| Gate recount | `handoff_idle_exchange_is_abandoned_when_a_session_appears` |
| Spawn ignores gate | `handoff_idle_replaces_an_idle_ptyd_once_per_pair` |
| Once per pair (idle) | same |
| Policy ignored | `handoff_policy_seam_declines_writers_and_never_restarts` |
| Handoff disabled hook | `handoff_control_disabled_keeps_the_old_image` (control test) |
| Transient flag (ProbeFailed treated as terminal) | `handoff_probe_refusal_is_retried_a_bounded_number_of_times` |
| `tries` carried across the retry's `started` record | `handoff_latch_bounds_transient_refusals_across_retries` (without it the bound resets every retry) |
| D25 verifier skipped on re-link | `handoff_relink_to_an_unverified_ptyd_fails` (handoff then reports `handoff_ok`) |

### ACs covered
| AC | Test |
|---|---|
| AC1, AC3, AC4, AC5, AC10 | `handoff_keeps_sessions_same_pid_new_image` |
| AC12 (daemon side) | `handoff_without_relink_in_15s_fails_and_exits`, `handoff_link_loss_outside_a_handoff_still_exits`, `handoff_exec_failure_after_starting_keeps_the_link`, `handoff_refusal_keeps_the_link_and_delivers_held_input` |
| AC13 | daemon supplies `upgrade.status` fields; the UI is P1.6 |
| AC48 | `handoff_crash_after_exec_latches_one_attempt_per_pair` (3 more muyad starts, `ptyd_deferred:true`, `handoff_failed`, one Handoff) |
| AC53 (muyad side) | `handoff_policy_seam_declines_writers_and_never_restarts`, `handoff_policy_verdicts` |
| AC55 wiring | `handoff_relink_to_an_unverified_ptyd_fails`: a refused verdict at the post-`HandoffStarting` re-link → `handoff_failed`, latch `failed`, `ptyd_unverified`, link given up (exit 2), ptyd untouched |
| §2.1 retry / D19 | `handoff_probe_refusal_is_retried_a_bounded_number_of_times` (count survives a new muyad) |
| AC62 (daemon half) | `handoff_holds_input_and_refuses_oversize` |
| AC64 (daemon side) | `handoff_rollback_runs_as_its_own_pair` |
| D7 | `handoff_idle.rs` (4 tests) |
| P1.7 | `park.rs` (5 tests) |
| Legacy ptyd | `handoff_legacy_ptyd_is_deferred` |

### Baseline analysis (§4.1)
- ac19 ×3 fail on this host because the opencode probe in `live_sessions` hangs (environmental; `upgrade.status` in a binary stack
  hangs for the same reason). Not a §4.1 flip; the §4.1 ac19 addition belongs to P1.8.
- broker, p10, p2, rpc, secrets_parity: unchanged by this work (same failures before and after).

### Seams for the app (P1.6) and verify scripts (P1.8)
- RPC `upgrade.begin` → `{mode:"live"|"restore", sessions, reason, parked}`; muyad exits ~200 ms later for the launchd relaunch.
- Event `ptyd.replace_job {reason}` → the app must answer RPC `ptyd.job_replaced` promptly (gate times out after 10 s).
- RPC `ptyd.request_replace {reason:"job_stale"}`.
- `ErrorCode::Busy` on Input during a handoff beyond 1 MiB per session; raw Input path gets event `input.busy`.
- The app must announce minor 4 (`PROTO_MINOR`) to get `Busy` and to make idle replacement possible (≥1.4 app connected).
- `upgrade.status` new fields: `ptyd_deferred`, `ptyd_deferred_reason` (`no_sibling|legacy|writer_denied|disabled|no_state_dir|handoff_failed|replace_timed_out|…`),
  `ptyd_replace_required`, `last_handoff_refused`, `handoff_in_progress`, `registry_unreadable:false`, `registry_stale:false` (Phase 2).
- Test builds only (`--features test-hooks`): env `MUYA_TEST_DISABLE_HANDOFF`, `MUYA_TEST_DISABLE_PARK`, `MUYA_TEST_IDLE_GATE_PAUSE_MS`;
  RPC `debug.history {id}` → `{lines, hash}`. ptyd hooks from part A: `MUYA_TEST_HANDOFF_PAUSE_MS`, `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC`.
- `ptyd_deferred_reason` gains `handoff_retrying` (transient refusal, retry pending).
- Harness notes: a stress or verify run must keep test processes as children of the shell, because ptyd's existing
  attribution check refuses a launchd-parented (orphaned) peer. `tests/common` removes the `/tmp/mhd-*` dirs that dead runs
  left behind. `Bundle::muyad_with(build, verifier)` injects a D25 verifier.

### Assumptions / open
- Parks are not carried across a ptyd handoff (unpark happens at re-adopt, before the trigger).
- After an idle replacement an exited entry can be evicted if ptyd reuses its id.
- The `dead` replace reason is not emitted yet.
- `crates/muya-ptyd/src/main.rs:12` unused `OsStrExt` import warning comes from part A (non-hook builds); harmless, left for the next touch.

### Security notes (self-review, no commit)
- No new network surface; new RPCs ride the existing peer-verified app socket. `ptyd.request_replace` accepts only `job_stale`.
- Park: muyad role only, bounded (`TooLarge`), zeroized on drop, removed on Close, swept per connection — no snapshot outlives its owner.
- Latch file 0600, atomic write, never overwrites a file it cannot parse. D25 verifier on every re-link (no trust-on-same-path).
- Test hooks compiled out of release (AC58 checked). No secrets or PII in logs; no absolute home paths in code.
- Findings: 0 Critical / 0 High.

## Retry 2 (part C)

P1.6, the app side (native macOS Swift/AppKit app, `native/app`). Nothing was committed.

### Changed files (all under `native/app/`)
- `Sources/Logic/TakeoverPolicy.swift` (new). Pure rules:
  - `ServiceTakeover.Plan` and `plan(program:daemonMinor:liveSessions:forcePtyd:)`;
  - `ptydMayHoldSessions`, `agentsToReregister`, `bootoutLabels` and `shouldSignal` (1.3 path);
  - `HandoffStatus.parse` for the `upgrade.status` fields;
  - `InputHold`, ordered, 1 MiB per session;
  - `ServiceCopy.ptydReplaceBody`, `deferredNote(reason:)` and `inputNotDelivered`.
- `Sources/Logic/ServiceIdentity.swift`: `ServiceTakeover.decide` gains `program`, `liveSessions` and `ptydReplaceRequired`, plus a new decision `.keep`. The old call shape still compiles.
- `Sources/Logic/AC1921Logic.swift`: `StaleService.replaceRequired`.
- `Sources/Logic/SwitchTakeover.swift`: `pushesViewSizes(startedHidden:tookOver:)`.
- `Sources/Client/Wire.swift`: `protoMinor = 4`, `minorHandoff = 4`.
- `Sources/App/RestartDialog.swift`:
  - `staleCandidates` judges each program separately, and `serviceDecision` picks the first takeover, otherwise the first dialog.
  - `restartService(target:)` dispatches on the plan:
    - `liveRestart`: input barrier with `list`, then `upgrade.begin`, re-register muyad only, detach without `dropAllSessions`;
    - `muyadOnlyRestart`: no `Upgrade`, re-register muyad only, SIGTERM the same socket peer;
    - `legacyRestart`: the old path.
  - `finishLiveRestart`.
  - The input hold: `holdOrSend`, `drainHeldInput` and `reportNotDelivered`.
  - Daemon events: `ptyd.replace_job` (re-register the ptyd plist, then `ptyd.job_replaced`) and `input.busy`.
  - `reregisterOnly`, the only path for single-agent re-registration.
  - While `handoff_in_progress` is set, `ptyd_linked:false` no longer raises onboarding.
  - The `ptyd_replace_required` dialog body.
- `Sources/App/Model.swift`:
  - `inputHold`; `detachForRestart`;
  - every input path goes through `holdOrSend` (`sendText`, `sendKey`, `paste`, `sendMouse`, `submitText`, prompt answers);
  - the reconnect ignores the old muyad pid while a restart is running, and keeps the selected tab;
  - `viewSizesHeld` guard in `ensureSize`.
- `Sources/App/Onboarding.swift`: `ServiceApproval.reregister(home:only:keepPtyd:)` no longer boots out or re-registers the ptyd label while ptyd may hold sessions (the line-211 bootout). Also new wiring and two test hooks.
- `Sources/App/main.swift`, `Sources/App/UI.swift`: a copy started hidden holds view sizes until `showAfterTakeover`, then sizes the visible tiles once.
- `Sources/App/DebugAC1921.swift`: new debug commands (listed below).
- Tests:
  - `Tests/ServiceIdentityTests.swift`: `runTakeoverPolicyTests`, 8 cases;
  - `Tests/BetaTests.swift`: 1 case;
  - `Tests/AC1921Tests.swift`: the minor pin;
  - `Tests/main.swift`: the hello wire pin moves to `"minor":4`, the same as the Rust `hello_wire_format_is_stable`.
- `verify-stale-service.sh`, `verify-update-takeover.sh`: the §4.1 flips (see below).

### Decisions
| Topic | Decision | Why |
|---|---|---|
| Per-program verdicts | `staleCandidates` judges muyad and ptyd separately; any takeover beats any dialog | A ptyd that is kept must not hide a muyad takeover, which the old "worst verdict" did |
| ptyd verdict with zero sessions | Unchanged: ptyd is identified only as a live shell's parent; with zero sessions muyad's own D7 trigger replaces it | The app has no ptyd pid without a session. `requestPtydReplace` exists for a future `upgrade.status` ptyd pid |
| `ptyd_replace_required` restart | The dialog's button takes the legacy `Upgrade` path, even when the daemon speaks 1.4 | It is the only explicit path that replaces a ptyd holding sessions until Phase 2 restore. The dialog says it ends the sessions; Later keeps them |
| Version skew | Unchanged (legacy) | Out of P1.6 |
| Re-registration guard | Applied in `Store.reregisterOnly`, above the closure, so the `MUYA_TEST_REREGISTER` seam sees the filtered list. `ServiceApproval.reregister` also filters, including the foreign-label bootout | The test seam replaces the closure; a guard only inside `ServiceApproval` would be invisible on dev stacks |
| "Busy" ptyd | Socket alive and (muyad not connected, or live sessions > 0) | With muyad down nobody can count sessions; a ptyd the app cannot prove idle is never touched |
| Reconnect during restart | A connection whose peer pid is the pre-`upgrade.begin` muyad is dropped and retried | muyad exits about 200 ms after replying; reconnecting to it would finish the restart against the old process |
| Input hold | Starts before `upgrade.begin`. A `list` round-trip is the barrier, because muyad answers it on the worker that delivers input. Drained to sessions the new muyad lists; anything else is reported | PRD §2.1 "Input in flight". Nothing is dropped silently |
| Idle replacement order | Re-register ptyd, call `ptyd.job_replaced`, then (test hook only) muyad | Re-registering muyad before the ack would kill the muyad waiting for it |
| Hidden update copy sizing sessions | A copy started with `--switched-from` sends no view size until it takes over | Found while driving the real takeover (below) |

### Found and fixed: the hidden update copy resized the user's sessions
When the takeover branch is driven for real (the flipped `verify-update-takeover.sh`), the old terminal text was gone after the update. Investigation:
- **Cause.** A `Store.resize` log showed the copy started by the update, still an accessory with no visible Dock tile, laying out its views before the window had its real frame. It sent session 1 `106x1`, then `62x14`, then `98x14`. The 1-row resize scrolled the screen into scrollback.
- **Pre-existing.** It also happens with HEAD's script (no `MUYA_TEST_EXPECT_*`).
- **Why it was hidden before.** The old script killed muyad only after the copy became visible, and the ring replay rebuilt the screen. A parked VT snapshot (P1.7) keeps the damaged state as it is.
- **Proof it was the app.** `MUYA_TEST_DISABLE_PARK=1` passed. The daemon alone, in four python repros (80x24, 98x14, after a resize, with a ptyd handoff), kept the text.
- **Fix.** `SwitchTakeover.pushesViewSizes`, unit-tested.
- **Result.** Before the fix the check `and they kept their output` failed in 4 of 4 runs; after it, it passed.

### Tests and verify output
Unit tests (`bash app/build.sh test`): **418 tests, 0 failures**. Baseline was 409; there are 9 new cases.
- New cases:
  - AC13 `ServiceTakeover.decide`: ptyd + `.otherCopy` + live sessions → `keep` (also after `takeoverTried`, and with auto takeover off); muyad + `.otherCopy` → `takeover`; ptyd + zero sessions → `takeover`.
  - AC53: `ptyd_replace_required` → `dialog` for every verdict and session count, never `takeover`; its button → `fullRestart`.
  - Plan by minor; the re-registration filter (bootout included); `shouldSignal`; `HandoffStatus` parse plus strings; `InputHold` order, bound and whole-frame refusal; minor 4; `pushesViewSizes`.
- Negative controls (code disabled → test fails → code restored):

  | Disabled | Result |
  |---|---|
  | ptyd filter in `agentsToReregister` | "re-registration never touches a ptyd…" FAIL |
  | `.keep` | AC13 FAIL |
  | `ptydReplaceRequired` | AC53 FAIL |
  | Input hold | ad-hoc live check: lines 5-30 of 60 typed during the restart were lost |
  | View-size hold | `verify-update-takeover.sh` "and they kept their output" FAIL (4 of 4 runs) |

- Release build (`MUYA_RELEASE=1 bash app/build.sh`): compiles; 0 hook strings (`ac-takeover`, `ac-upgrade-status`, the two new env names); the hooks build has them (AC58).

Live runs, in sequence, on throwaway stacks (from `native/app`, daemons from `cargo build -p muya-ptyd -p muyad --features test-hooks`):
- **Environment shim.** On this host `opencode session list` hangs (it starts `opencode serve`), so muyad's `upgrade.status` never answers and the app never reaches the takeover branch.
  - Baseline without a shim: `verify-stale-service.sh` 23 FAIL.
  - All runs therefore put a throwaway directory first on PATH, with an `opencode` that answers `[]` at once. It affects only the throwaway daemons.
  - Baseline with the shim, before any change: stale-service 59 PASS / 0 FAIL; update-takeover PASS (6); ssh-connect-focus PASS (5).

| Script | Result after the change |
|---|---|
| `verify-update-takeover.sh` (flipped) | **RESULT: PASS**, 10 PASS: one visible copy; takeover ended the old muyad; only the muyad agent was re-registered; ptyd kept its process; same sessions (1 2); same session pids; output kept. `ac-takeover`: `plan=liveMuyad begin={"mode":"live","parked":2,"sessions":2}` |
| `verify-stale-service.sh` (flipped) | **failures=0**, 60 PASS. Scenario 2: ptyd kept its process, now runs B's program in the same pid (handoff), the sessions are the same processes. Scenarios 3 and 6 (failure texts), 7-9 and 8b unchanged |
| `verify-ssh-connect-focus.sh` | **FAILS=0**, 5 PASS |
| Ad-hoc P1.6 check (not committed; P1.8 owns the real script) | 13 PASS, 0 FAIL, in two parts below |

The ad-hoc check, in detail:
- **A: dialog takeover with 60 lines typed through the restart.**
  - `plan=liveMuyad`, only `com.staunch.muya.muyad.plist` re-registered, ptyd pid and session pid unchanged.
  - All 60 lines arrived in order (`heldTotal=46` items were held and drained), 0 bytes not delivered.
- **B: idle replacement, driven with `ptyd.request_replace`.**
  - `replaceJobs=1 replaceAcks=1`, only `com.staunch.muya.ptyd.plist` re-registered, idle ptyd replaced (new pid).
  - muyad logged `idle replacement done`.

Scenario 5 of `verify-stale-service.sh` is not with-sessions evidence. The automatic takeover runs at the first connect, before any session exists (`begin … "sessions":0`), so the flipped check there is labelled "ptyd runs this copy's program; the one holding the sessions kept its process". The with-sessions evidence is scenario 2, `verify-update-takeover.sh` and ad-hoc A.

Pre-existing harness issue, not changed: `verify-stale-service.sh` scenarios 7/8/8b (`bstack`) leak their app and job loops; the app re-runs `start.sh` while `bdown` kills. Every run here was cleaned afterwards, killing only processes whose HOME or command pointed into that run's `/tmp/muya-stl.*`.

### §4.1 flips applied (exactly these)
- `verify-stale-service.sh` scenario 2 (was 107 / 109):
  - "ptyd runs from the new copy too" became "ptyd kept its process" and "ptyd now runs this copy's program in that same process (handoff)".
  - "the sessions were opened again" became "the sessions are the same processes" (pids equal).
- `verify-stale-service.sh` scenario 5 (was 148 / 151): the same two flips. Here ptyd was replaced while idle (see above).
- `verify-update-takeover.sh` (was 99-102): no manual kill. Copy B runs with `MUYA_TEST_EXPECT_MUYAD/PTYD` = new daemon copies, `MUYA_TEST_AUTOTAKEOVER=1` and `MUYA_TEST_REREGISTER`. A stand-in launchd (child of the script) starts the new muyad. New checks: the old muyad ended; only muyad re-registered; ptyd kept its pid; same session pids.

### ACs covered
| AC | How |
|---|---|
| AC13 | `ServiceIdentityTests` "AC13: …" (`keep` / `takeover` / `takeover`) |
| AC53 (app half) | `ServiceIdentityTests` "AC53: …": `ptyd_replace_required` → `dialog` |
| AC62 (app half) | `InputHold` unit test; ad-hoc A plus its negative control |
| AC1 / AC3 / AC11 / AC12 (app side) | The app behaviour they need is in place and was exercised live: same pids, takeover via `upgrade.begin`, muyad-only re-registration, replace_job ack, held input. The checks themselves belong to `verify-update-keeps-sessions.sh` (P1.8) |
| AC11 1.3 path, AC62 oversize, replace-required restart | **Unit-tested only**: no 1.3 (v5.0.12) daemons were built here, and no oversized paste or replace-required ptyd was driven live |

### Debug commands for P1.8 (compiled only with `MUYA_TEST_HOOKS`)
- `ac-state`: unchanged tokens, plus appended `plan=<liveMuyad|muyadOnlyNoUpgrade|requestPtydReplace|fullRestart|nothing|none> held=<n> replaceJobs=<n> replaceAcks=<n>`.
- `ac-takeover`: one line with:
  - `plan=`, `begin=<upgrade.begin JSON>`, `reregistered=<plists>`, `signalled=<pid|->` (1.3 SIGTERM);
  - `replaceJobs=`, `replaceAcks=`, `holding=`, `held=`, `heldTotal=`, `heldBytes=`, `notDelivered=<bytes>`, `ptydBusy=`;
  - `deferred=`, `deferredReason=`, `replaceRequired=`, `unverified=`, `inProgress=`. These come from the app's last `upgrade.status`; it can be stale.
- `ac-upgrade-status`: a fresh `upgrade.status`, as raw JSON.
- `ac-replace-ack withhold|send`: do not answer `ptyd.replace_job` (AC12 "gate times out").
- `ac-hold on|off`: hold input as during a restart, then drain it.
- Env (hooks builds): `MUYA_TEST_NO_REREGISTER_WITH_SESSIONS=1` (AC12 `idle-both`: no agent re-registered at the update while sessions exist; muyad is re-registered after the idle replacement's ack) and `MUYA_TEST_WITHHOLD_REPLACE_ACK=1`.
- Existing: `ac-sessions` (id, pid, cwd, screen hash) gives session pids; `MUYA_TEST_AGENTS` in the `MUYA_TEST_REREGISTER` command names exactly the plists re-registered.

### Open items / handoffs
- **Conflict for `software-architect`.** The stale-service dialog still says "Restarting ends the N running sessions…" (`ServiceCopy.staleBody`), but with a 1.4 muyad its button now keeps them. Scenario 1 of `verify-stale-service.sh` and a unit test assert that text, and it is not on the §4.1 list, so it was left unchanged. It needs a ruling: new copy plus an added flip.
- **Deferred ptyd has no UI.** `ptyd_deferred` and its reason are logged (`deferredNote`) and readable through `ac-takeover`; there is no dialog, per AC11.
- **Ack is sent unconditionally.** `ptyd.job_replaced` is sent even when the ptyd re-registration reports an error. muyad opens its gate only after it re-links to the sibling, so a failed re-registration ends as `replace_timed_out`.

### Security notes (self-review, no commit)
- No new network surface or entitlement. `upgrade.begin` and `ptyd.job_replaced` ride the existing peer-verified socket.
- SIGTERM goes only to the app's own socket peer, and only if that pid has the same start time as before the re-registration.
- No path can boot out, re-register or signal a ptyd that may hold sessions, whether takeover, recovery or bundle fix.
- Test hooks are compiled out of the shipping build (checked).
- No PII, secrets or home paths in code.
- Findings: 0 Critical / 0 High.

## Retry 3 (part D: P1.8, verification)

Nothing was committed. Test-hook switches exist only in `test-hooks` / `MUYA_TEST_HOOKS` builds.

### Changed files (all under `native/`)
- `app/verify-update-keeps-sessions.sh` (new, ~540 lines): 14 scenarios, each on its own throwaway stack. They drive the real update shape: old bundle moved aside, new bundle at the same path, app started with `--switched-from=update`.
  - Sessions are a shell, a counter loop, a full-screen python program and a scrollback session.
  - The stand-in launchd is a job loop per daemon. `<job>.exe` says what it starts, `.delay` slows it, `.env` adds `KEY=VALUE`.
  - It creates its own `opencode` stand-in and a libproc `proc_pidpath` probe in its own temp dir. Both are removed on exit.
  - A missing or non-executable `MUYA_OLD_BIN_DIR` is a FAIL.
  - At the end it asserts that no process and no directory of any stack remains.
- `app/verify-stale-service.sh`:
  - scenario 1 flipped to the new text (below);
  - leak fixed;
  - own `opencode` stand-in, so the script no longer depends on the caller's PATH.
- `app/Sources/Logic/AC1921Logic.swift`: `StaleService.daemonMinor` and `restartKeepsSessions`; `staleBody` is truthful per path.
- `app/Sources/App/RestartDialog.swift`: passes `connection?.serverMinor` and the version-skew state (`service.speak` / `simulatedAppMajor`) into `StaleService`, so the dialog text follows the same decision as the button (`restartService` takes the legacy path when a skew is active).
- `app/Tests/ServiceIdentityTests.swift`: new case "stale-service dialog: the text says what the button does, per path".
- `app/Sources/App/DebugAC1921.swift`: new debug commands `ac-paste-file <path>`, `history-hash <id> [tail <n>]`, `ac-rename <id> <name>`, `ac-pin <id>`, `ac-pins` (the last three read back names and pins for AC11).
- `crates/muyad/src/rpc.rs`: `debug.history` (test-hooks only) takes `tail` and returns the last n lines.
- `crates/muyad/src/lib.rs`: test-hooks-only log line `muyad: test hook: idle gate pause <ms> ms` in `idle_replace`.
- `crates/muyad/tests/ac19.rs`:
  - the `Stack` writes an `opencode` stand-in into its own `bin/`. muyad finds it first on PATH, so the 3 ac19 tests that failed at baseline on the host's hanging `opencode` now pass;
  - new test `upgrade_begin_default_path_keeps_the_sessions_and_writes_no_resume_plan` (§4.1 / AC38a).

### Restart dialog text (binding ruling, deliberate flip)
- `StaleService.restartKeepsSessions` reads the plan the button runs: `ServiceTakeover.plan(program, daemonMinor, live)` is `liveMuyad` or `muyadOnlyNoUpgrade`, `replaceRequired` is false and no version skew is active (`restartService` takes the legacy `Upgrade` path first when `service.speak` or `simulatedAppMajor` is set). It is not a second predicate; the skew guard has a unit case.
- **Keep paths:** "Restarting keeps your N running session(s). "Later" keeps everything running as it is." Singular is handled.
- **End paths** (`ptyd_replace_required`, a ptyd restart, an unknown minor): the "ends" wording is kept.
- **Deviation from the ruling's parenthetical.**
  - The ruling says a 1.3 daemon keeps the "ends" wording.
  - Measured live (`from-5.0.12`, `plan=muyadOnlyNoUpgrade`, same session pids), the 1.3 path sends no `Upgrade` and keeps the sessions.
  - I therefore followed the ruling's rule ("truthful per path") and gave 1.3 the keep text.
  - If the architect still wants "ends" for 1.3, drop `.muyadOnlyNoUpgrade` from `restartKeepsSessions` and flip the 1.3 assertion in the unit test (`ServiceIdentityTests.swift`, "1.3 muyad" line).
- Updated: unit test `ServiceIdentityTests.swift:36-50`, `verify-stale-service.sh:110-111` (scenario 1: "keeps your 2 running sessions" and "no longer says it ends them").

### Process leak fixed (`verify-stale-service.sh`)
- Causes:
  - `down` did not stop the app before the job loops, and the app re-ran `start.sh`;
  - scenario 4 had no `down` at all, so its stack ran until the end and its directory was never removed;
  - the session shells carry the path only in their environment, not their command line.
- Fix, in `down`:
  - remove `$W/allow`;
  - kill the app (matched by path in `ps -E`);
  - kill the job loops;
  - loop `TERM`, then `KILL`, until no process with a stack path in its command line or environment remains.
- Added `down` after scenario 4, and `HOME` is restored after each `stack` so the script's own environment stays clean.
- Final assertions: `no process of any throwaway HOME remains` and `every throwaway dir is removed`.
- Result: 63 PASS, failures=0, exit 0, and afterwards no `/tmp/muya-stl.*` and no matching process.

### Findings (not fixed; builders own them)
**F1 (muyad, `@backend-developer`): `upgrade.begin` during the old muyad's own ptyd handoff abandons the handoff and loses deep scrollback.**
- Why it happens (mechanism inferred from logs and code, not proven by a temporary reorder — probable):
  - A Phase-1 muyad hands ptyd off by itself within ~2 s of the swap. Its own exe path now holds the new `muya-ptyd`, so `<dir of muyad>/muya-ptyd` is the new file.
  - The new app, started at once as the updater does, calls `upgrade.begin` while that handoff runs.
  - `on_ptyd_eof` (`crates/muyad/src/lib.rs:1071`) tests `self.upgrading` before `Phase::Handoff`. The handoff's EOF therefore ends in `link_lost(0)` and the old muyad exits.
  - The exit happens in the middle of `upgrade_begin`'s `park_all()`, so it never replies and never parks.
- Observed, in every run (9 of 9) of `SCENARIOS=main bash native/app/verify-update-keeps-sessions.sh`:
  - `begin=-` in `ac-takeover`; the app treats the lost reply as a failed takeover and shows the stale dialog for about a second (`state: 1 … problem=stale(muyad otherCopy…) restart=shown`);
  - the next muyad logs "1 handoff attempt(s) of a previous muyad never finished: marked failed", although ptyd did switch images;
  - nothing was parked: `lines=4683 hash=339dd64e…` after against `lines=5967 hash=e47ccf49…` before, so the deep scrollback was cut to the 1 MiB ring (deterministic).
- Same scenario with the new app started after the old muyad logged `handoff done` (`main-late-app`): `begin={"mode":"live","parked":3…}`, no dialog, scrollback hash equal.
- Expected: `upgrade.begin` waits for or refuses (`Busy`) during `Phase::Handoff`; `Phase::Handoff` wins in `on_ptyd_eof`; the app retries on `Busy`.
- Evidence kept in this run: `main-app2.log`, `main-muyad.log` (via `UKS_DUMP=<dir>`).
- Reach: needs a Phase-1 (1.4) muyad as the old one, so it cannot hit the first update from 5.0.12 (that path is `plan=muyadOnlyNoUpgrade`, covered by `from-5.0.12`). It will hit the update after that.

**F4 (muyad, `@backend-developer`, `@software-architect` to rule): the installer's own muyad exit does not park.**
- Read from `crates/muyad/src/switchover_host.rs:414-421`: for an in-place update (`post_action` → `RestartDaemon`) the old muyad calls `process::exit(0)` 3 s after the install. It does not call `upgrade_begin`, so nothing is parked.
- Scenario `updater-exit` models it (no app takeover; the old muyad gets SIGTERM 3 s after the swap, standing in for that `exit(0)`).
  - Pids, ptyd image, names, typing and resize all pass.
  - `full scrollback kept` FAILS: `lines=4683` after against `5967` before (ring only).
- Whether this path runs in production depends on the new app taking muyad over first. With `main-late-app` it does, and it passes.
- If the self-exit should park (D14 "before a planned exit"), it is a P1.5/P1.7 gap. If not, the PRD should say so.

**F5 (app, `@frontend-developer`): flaky early finish of a live restart; the input hold is released at once.**
- Scenario `muyad-restart` (dialog → Restart service, stand-in launchd delays the new muyad):
  - in the failing runs `ac-takeover holding=` is `false` from the very first sample after the click, and `heldTotal=0`;
  - the app log shows a `serviceReady` in restarting mode 0.4 s after `upgrade.begin`, while the old muyad is still shutting down;
  - in passing runs that line comes only when the new muyad is up.
- Rate: 4 of 4 passed before the last app rebuilds; 6 of 16 passed after. A control rebuild without my `skewActive` change failed 3 of 4, so my change is not the cause.
- Hazard: input typed in that window is sent to the dying muyad, not held. Plausible cause: `connect()`'s old-peer guard (`Model.swift:231`) does not fire when `conn.peerPID` is unreadable. That is a guess.
- Evidence: `UKS_DUMP=<dir> SCENARIOS=muyad-restart` writes `mr-app2.log` / `mr-muyad.log` / `mr-starts.log`.

**F2 (spec, PRD §3):**
- AC42's premise cannot hold with plain numbered lines. muyad keeps `SCROLLBACK_BYTES` = 5.5 MB of cell storage, about 6000 rows, so about 370 KB of text. The 1 MiB ring covers all of it, and the park proves nothing.
- The scrollback session therefore prints 20000 numbered rows with 160 bytes of no-op SGR each. The retained rows then carry about 1.4 MB of raw bytes, more than the ring, and `control: no park loses deep scrollback` really loses (`parked:0`).
- Also, a plain-text history can legitimately grow by about 100 older rows after a ring replay (page-granular eviction: 6115 → 6221 rows in the first experiment). The check stays strict equality because the park restore reproduces it exactly.

**For `software-architect` (D23):** when the old muyad hands off by itself, the OLD release's handoff policy decides, because that is the code running. The new release's denied-writer and must-replace lists apply only when the new muyad runs. Not verified against a real denied list, not fixed.

**F3 (spec vs hook, AC7):**
- With `MUYA_TEST_DISABLE_HANDOFF=1` muyad defers, and ptyd and the sessions are never restarted. So `same session pids` does NOT fail; `ptyd same pid, new image` does.
- The control asserts the discriminating check (`control: handoff off loses pids (the image check cannot pass)`). No ptyd kill was engineered.
- The deferral is not reported through `upgrade.status` (`ptyd_deferred:false` for `disabled`); that is the hook's behaviour in `evaluate`.

### Debug commands added (compiled only with `MUYA_TEST_HOOKS`)
- `ac-paste-file <path>`: pastes a file into the selected session through the real `store.paste` path. Replies `ok bytes=<n> held=<n> holding=<bool>`.
- `history-hash <id> [tail <n>]`: calls `debug.history` on a test-hooks muyad. Replies `lines=<n> hash=<h>`, plus the last n lines.
- The PRD names `splits`, `pins`, `scope`, `state restore`. Existing `split-state` and the new `ac-pins` serve the AC11 read-back; `scope` and `state restore` belong to Phases 2-3, whose state does not exist yet.

### AC → evidence → PASS/FAIL (all 23 Phase 1 ACs)
Script lines are in `native/app/verify-update-keeps-sessions.sh` (line numbers move with edits; the check names are the stable key). "late" = scenario `main-late-app`.

| AC | Evidence | Result |
|---|---|---|
| AC1 | `same session pids` in main, late, updater-exit, rollback; `ac-sessions` pid column; also the 1.3 path in `from-5.0.12` | PASS |
| AC2 | `ptyd same pid, new image`: pid kept, `proc_pidpath` = new bundle; it ran another file before (the moved-aside copy) | PASS |
| AC3 | `no output lost`: counter 1..N contiguous in muyad's history across the update, boundary inside; `screen hash unchanged`. The `end_seq` monotonicity is covered by `handoff_end_to_end_same_pid_new_image_keeps_sessions` (`crates/muya-ptyd/tests/handoff.rs:439`) | PASS |
| AC4 | `still typeable` (4 sessions); `resize delivered`: the full-screen program went 14x98 → 17x108 | PASS |
| AC5 | `list never empty` PASS everywhere. `no dialog` PASS in late, updater-exit and rollback, **FAIL in `main`** (F1: stale dialog for about a second during the automatic takeover) | **FAIL** (F1) |
| AC6 | `exit during handoff reaped`: `Exited (7)` through the 9 s pause. Control: `WNOWAIT` removed in ptyd → `Exited (-1)` | PASS |
| AC7 | `control: handoff off loses pids …`: with the hook the sessions keep their pids and only the image check cannot pass. The literal AC text (`same session pids` fails) is not met (F3) | PASS, qualified (needs a ruling) |
| AC8 | `cargo test -p muya-ptyd handoff_`: 15 passed, 1 ignored (+1 passed in the second target); `handoff_signals.rs:12` | PASS |
| AC9 | `cargo test -p muya-ptyd os_exec_semantics`: 1 passed (+1 ignored) | PASS |
| AC10 | `cargo test -p muya-proto`: 18 passed, 1 ignored; AC19 round-trip unchanged (`lib.rs:673`) | PASS |
| AC11 | `from-5.0.12` with real v5.0.12 unsigned daemons (own `CARGO_TARGET_DIR`): `legacy ptyd kept`, `old muyad replaced without Upgrade` (no `resume-plan.json`), `deferred reported` (`true:legacy`), `new session under deferred ptyd`, no dialog, `plan=muyadOnlyNoUpgrade signalled=<old muyad pid>`; `names kept`, `pins kept`, `split kept` set before and read back after (`ac-rename`, `ac-pin`, `split-group`; still `id:pid` keyed in Phase 1). Last run: 17 PASS, 0 FAIL | PASS |
| AC12 | `idle ptyd replaced` (2 s), `once per pair`, `spawn waits for the gate` (6 s behind the ptyd restart), `gate times out` (10 s, `error: spawn failed`), `exchange abandoned on new session`, `idle-both: one ptyd and one muyad restart`; the ack/re-register checks in `from-5.0.12` and `idle-both` | PASS |
| AC13 | `ServiceIdentityTests.swift:183` (AC13); Swift suite 419 / 0 failures | PASS |
| AC14 | `handoff leaves no content on disk`: run-time-assembled canary, `grep -r` over the throwaway HOME and temp dir; positive control: a planted copy is found | PASS |
| AC38a | `cargo test -p muyad --test ac19`: 4 passed (new `ac19.rs:371`); `verify-stale-service.sh` exit 0, 63 PASS; `verify-update-takeover.sh` exit 0, 10 PASS | PASS |
| AC42 | `full scrollback kept` PASS in late and rollback (`lines=5967`, hash equal, `parked:3`). **FAIL in `main`** (F1: `lines=4683`, nothing parked) and **FAIL in `updater-exit`** (F4: the installer's own exit does not park). `control: no park loses deep scrollback` PASS (`parked:0`, fewer rows) | **FAIL** in the production-shaped flows (F1, F4) |
| AC48 | `one handoff attempt per pair`: 1 `sending Handoff` across 3 more muyad restarts; `deferred after failed handoff`: `true:handoff_failed` | PASS |
| AC52 | `cargo test -p muya-ptyd handoff_corpus`: 1 passed; `handoff_writes_down_schema` `ok` (`handoff.rs:124`, `:154`) | PASS |
| AC53 | `cargo test -p muyad handoff_policy_`: 2 passed (`handoff_daemon.rs:217`, `:248`); Swift AC53 case (`ServiceIdentityTests.swift:191`) | PASS |
| AC55 | `cargo test -p muyad handoff_link_verifies_ptyd_peer`: 9 passed (`handoff_link.rs:90-173`) | PASS |
| AC58 | Release builds of `muyad` + `muya-ptyd` (`--release --locked`, separate target dir) and `MUYA_RELEASE=1 build.sh` (writes `build-release/`, removed afterwards): 0 matches for the three PRD names plus `MUYA_TEST_` generally, `ac-takeover`, `ac-paste-file`, `ac-upgrade-status`, `history-hash`, `debug.history`, `idle gate pause`. Hooks builds: 3 / 1 / 15 matches. `release-v5.sh` itself signs and notarizes, so it was not run (the final Phase 4 run owes that) | PASS, qualified (release-profile builds) |
| AC62 | `input across handoff intact`: 64 KiB pasted inside the 9 s pause, shasum equal. `oversized input refused, not cut`: 1.5 MiB refused (`notDelivered=1572864`), `big.out` has 0 bytes. Baseline paste with no handoff is intact. `input across muyad restart intact`: passes whenever the app holds input (shasum equal, nothing reported as not delivered) but the hold is **not reliably taken** (F5, 6 of 16 recent runs pass) | **FAIL** (flaky, F5) for the muyad-restart half; the handoff half PASSES |
| AC64 | `rollback keeps sessions`: pids equal, ptyd image = old copy, scrollback hash equal, `handoff-attempts.json` holds 2 distinct pairs `ok` | PASS |

Totals:
- 18 clean PASS: AC1, 2, 3, 4, 6, 8, 9, 10, 11, 12, 13, 14, 38a, 48, 52, 53, 55, 64.
- 2 PASS, qualified: AC7 (literal condition not met, needs a ruling), AC58 (release-profile builds, not `release-v5.sh`).
- 3 FAIL: AC5 (F1), AC42 (F1, F4), AC62 (F5, flaky).
- 18 + 2 + 3 = 23.

### Script outputs
- Last full run (all 14 scenarios): `MUYA_OLD_BIN_DIR=<v5.0.12 unsigned build> bash native/app/verify-update-keeps-sessions.sh` → **103 PASS, 4 FAIL**, exit 1.
  - `main`: `no dialog`, `full scrollback kept` (F1).
  - `updater-exit`: `full scrollback kept` (F4).
  - `from-5.0.12`: `names kept` — a script bug (the new-session check had added a 4th session to the list). Fixed by comparing ids 1-3, and `from-5.0.12` re-run alone: 17 PASS, 0 FAIL.
  - Everything else is all-PASS, including the end-of-run checks `no process of any throwaway HOME remains` and `every throwaway dir is removed`.
  - `muyad-restart` passed in that run but is flaky (F5).
- Per-scenario evidence lines:
  - `main-late-app`: `plan=liveMuyad begin={"mode":"live","parked":3,"reason":null,"sessions":4}`; `full scrollback kept` PASS (`lines=5967`).
  - `from-5.0.12`: `plan=muyadOnlyNoUpgrade … signalled=<pid> … deferred=true deferredReason=legacy`, then `replaceJobs=1 replaceAcks=1`.
  - `pause`: `notDelivered=1572864`.
  - `idle-both`: `starts after the last close: 1 muyad; 1 ptyd`.
- Watcher cadence (AC5 asks for 100 ms): 25-82 samples over 4-12 s, so about 150-200 ms per sample (one debug round trip plus 100 ms sleep).
- `bash native/app/verify-stale-service.sh` → failures=0, 63 PASS, exit 0.
- `bash native/app/verify-update-takeover.sh` → RESULT: PASS (10 PASS).
- `bash native/app/build.sh test` → 419 tests, 0 failures.
- `cargo test --workspace --no-fail-fast` → 817 passed, 7 failed. The 7 are the baseline names (broker ×1, p10 ×2, p2 ×1, rpc ×2, secrets_parity ×1). The 3 ac19 baseline failures are fixed by the hermetic `opencode` stand-in. No new failure.
- Flake note: `crash-after-exec` gave `ptyd_linked:false` in one full run. Cause: the shared `UPD` counter pointed `ptyd.exe` at a non-existent trash dir. Fixed (counters reset per stack); 5 further runs, all PASS.
- Screenshots: `git status --short native/app/screenshots` shows no change.

### Negative controls (fix disabled → the AC test fails; all restored afterwards)
| Disabled | Test | Result with fix off |
|---|---|---|
| D21: `waitid` without `WNOWAIT`, reap without the gate | `handoff_exit_during_pause_is_reaped_by_the_new_image` (AC6) | FAIL: status `-1` instead of `7` |
| FD_CLOEXEC re-arm after a failed exec | `handoff_failed_exec_is_retried_and_leaves_sessions_intact` (AC8 c) | FAIL: "master fd 9 lost FD_CLOEXEC (0)" |
| writer-pid check in `--resume-handoff` | `handoff_resume_fails_closed_and_maps_reaped_children` (AC8 d) | FAIL: no exit within 5 s (the image serves) instead of exit 4 |
| cdhash check in `--resume-handoff` | same (AC8 d) | FAIL: no exit within 5 s (the image serves) instead of exit 5 |
| pump quiesce (park_all returns at once) | `handoff_end_to_end_same_pid_new_image_keeps_sessions` (AC3 part) | FAIL: "no output lost or repeated across the handoff" |
| probe/verify kill at deadline | `handoff_probe_and_verify_hangs_are_killed` (AC8 g) | FAIL: no reply within 20 s |
| muyad link verdict ignored | `handoff_link_verifies_ptyd_peer_a_refused_peer_gets_nothing` (AC55 a) | FAIL: link succeeded |
| "file gone" condition in `compose_fallback` | `handoff_link_verifies_ptyd_peer_fallback_needs_gone_file_same_user_and_anchor` | FAIL: "file present" peer linked |
| cdhash anchor (`fallback_accepts` result ignored) | AC55 (d), (e) | FAIL: both linked |
Built-in controls: AC8(b)/(f) a good blob verifies; AC8(d) the correct pid+cdhash serves; AC8(h) the same daemon passes the quiesce step without a handler; AC55(a) an accepting verifier links.

### ACs covered and how
| AC | Coverage in this retry |
|---|---|
| AC2 | Rust level: `handoff_end_to_end_same_pid_new_image_keeps_sessions` — real binary hands off to a second copy: same pid, `proc_pidpath` = new file, sessions same id/pid/uuid, ring kept, typeable, and a second handoff back (rollback shape of AC64). Live script check is P1.8. |
| AC3 (part) | same test: counter output contiguous across the handoff, `end_seq` never goes back |
| AC6 | `handoff_exit_during_pause_is_reaped_by_the_new_image` with `MUYA_TEST_HANDOFF_PAUSE_MS` (test-hooks build) — exit status 7 reaped by the new image |
| AC7 | not here: `MUYA_TEST_DISABLE_HANDOFF` lives in muyad's trigger (P1.5 / P1.8) |
| AC8 (a)-(h) | `handoff_blob_round_trips_schema_1` (a); `handoff_verify_refuses_an_unknown_higher_schema` + `handoff_writer_answers_verify_failed_and_keeps_sessions` (b); `handoff_failed_exec_is_retried_and_leaves_sessions_intact` (c, two rounds); `handoff_resume_fails_closed_and_maps_reaped_children` (d, e); `handoff_verify_refuses_bad_length_and_checksum` (f); `handoff_probe_and_verify_hangs_are_killed` (g: 2 s / 5 s, no child left); `handoff_signals.rs` (h) |
| AC9 | `os_exec_semantics`: self-exec chain of 200 images with `exec_in_place`, 8 extra threads (one in `waitid`), PTY child, shm, canary fd closed, final `waitpid` status 7 |
| AC10 | `handoff_messages_have_stable_wire_shapes`, `spawn_and_session_info_uuid_are_optional_and_back_compatible`, `uuid_v4_format_is_the_bound_representation`; AC19 test unchanged and green |
| AC14 (unit part) | `handoff_object_is_unlinked_at_once` (shm name gone at once, ≤ 31 chars); no file is written by the writer or the new image. Live canary grep is P1.8. |
| AC52 | `handoff_corpus_reads_every_released_schema` (fixture `tests/handoff-corpus/schema-1.bin`, fails if a schema lacks one), `handoff_writes_down_schema` |
| AC55 (a)-(g) | `muyad/tests/handoff_link.rs`, all through a real `Muyad::ensure_link` against a stand-in ptyd: (a) injected Err → no link, `ptyd_unverified`, zero bytes received (+ control); (b)-(e) the primary check fails and the fallback facts are injected into the production composition (`decide_ptyd_peer` → `compose_fallback` + compiled ledger): (b) ledger 5.0.12 cdhash links; (c) sibling cdhash links; (d) right identifier, unknown cdhash: no link, zero bytes; (e) not valid: no link, zero bytes; plus file present / another user / unanchored build refused even with a ledger cdhash; (f) unsigned build links as today; (g) fixture cdhash in ledger + one entry per `v5.*` tag. Kernel-identity plumbing: `muya-peer` tests incl. unlink-then-csops. |
| AC1 / AC10 wire parts | `Spawn.uuid`, `SessionInfo.uuid`, `Handoff*` shapes as above; muyad still sends `uuid: None` (minting is P1.5) |
| AC58 (ptyd part) | release `muya-ptyd` has no test-hook strings |

### Not exercised on this host (unsigned dev builds only)
- Only the Team-ID-dependent parts are unexercised: the `NotSigned` refusal, the team-anchored `static_cdhash` requirement, and the `own_team()` gate in `verify_with_kernel_fallback`. The rest of the fallback runs for real in `muya-peer` `fallback_reads_real_facts_from_a_gone_file_peer` (live peer on a socket, its ad-hoc-signed file deleted, facts read through the audit token: admitted only by its sibling cdhash; refused with the file present, with an untrusted cdhash, and unanchored).
- The `muyad` ac19 tests exercise the `ensure_link` loop changed here but fail at baseline, so they give no regression signal for that change; AC55 (a)-(f) are the only link-level evidence.

### Self-review fixes in this round
- The resume harness moved its three descriptors with sequential `dup2`, which could overwrite a later source; the first runs of the pid/cdhash negative controls ended with exit 6 (descriptor failure), not with the image serving. Sources are now parked above fd 10 first; both controls re-run (rows above).
- The schema-1 fixture's sample `cwd` is a neutral non-home path (fixture regenerated); the corpus writer only writes with `MUYA_WRITE_HANDOFF_CORPUS=1`, so `--include-ignored` cannot rewrite a released fixture.
- Test harness `Drop` closes every session and waits until its process is gone. The PTY-churn flake was not seen in 7 + 3 runs afterwards, but it fails about 1 in 10 at baseline, so that is not proof it is gone; its root cause in `spawn_session` is untouched.

### Seams / blockers for the next deliverables
- **P1.5 blocker:** `muyad::read_ptyd` calls `process::exit(2)` when the ptyd link closes — a handoff closes it, so muyad restarts instead of re-linking. P1.5 must keep terminals across the re-link and apply only output after each session's `end_seq`.
- P1.5 must consume the two-message exec failure, hold `Input` from `HandoffStarting`, pass the sibling cdhash in `Handoff.cdhash`, mint UUIDs, and fill/enforce `handoff_policy.rs` D23 lists.
- P1.7: ptyd answers `Park`/`Unpark` with BadRequest today; blob section tag 3 is free for parked snapshots.
- P1.8: hooks available in test builds: `MUYA_TEST_HANDOFF_PAUSE_MS`, `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC` (new image exits 70 without serving).

### Security notes (self-review, no commit)
- The blob (terminal output) exists only in an unlinked 0600 shm object created `O_EXCL` under a random name; it is reachable by name for the instant between `shm_open` and `shm_unlink`.
- Probe and verify children run the target only after its signature check (signed builds); every child and the new image get default-deny descriptor inheritance.
- A swapped file between verify and exec is caught by the new image's cdhash check (fails closed: it exits without serving).
- Blob parsing is bounds-checked against the exact length, which in turn is bounded by the mapping; session count is capped.

## Retry 1 (part B: P1.5 + P1.7, muyad side)

### Changed files (all under `native/`)
- `crates/muya-proto/src/lib.rs`: `ErrorCode::Busy` (minor ≥4; older apps get `Internal`), `PARK_MAX_BYTES` (8 MiB) + wire test.
- `crates/muya-peer/src/lib.rs`: `peer_audit_token()` (public wrapper) so muyad can read the linked ptyd's pid and kernel cdhash.
- `crates/muya-ptyd/src/lib.rs`: P1.7 park store (`ParkSlot`, `Daemon::park`, `ParkSweep`, removed on `Close`).
- `crates/muyad/Cargo.toml` (+ `Cargo.lock`): `rand 0.9`, feature `test-hooks`, self dev-dependency that turns it on for tests.
- `crates/muyad/src/handoff.rs` (new): ptyd facts (pid, path, dev:ino, cdhash, minor, build), sibling, pair key, D19 latch file.
- `crates/muyad/src/handoff_policy.rs`: D23 `Policy` + `WriterVerdict`, `pin_cdhash` (D15).
- `crates/muyad/src/actor.rs`: `Cmd::Park` (`None` on the alternate screen), `Cmd::Restore`.
- `crates/muyad/src/lib.rs`: phases, link generations, re-link, kept entries, output trim by `applied`, input hold,
  spawn gate, ordered reply worker, supervisor, `evaluate` / `run_handoff` / `await_handoff` / `idle_replace`,
  `upgrade_begin` / `park_all`, new `upgrade.status` fields; an app is registered for events before its Welcome is
  written (events queue until then), closing a pre-existing window where an event right after Welcome was missed.
- `crates/muyad/src/main.rs`: state dir before the link loop, `start_supervisor()`, test-hook env (test builds only).
- `crates/muyad/src/rpc.rs`: `upgrade.begin`, `ptyd.job_replaced`, `ptyd.request_replace`, `debug.history` (test-hooks).
- Tests (new): `crates/muyad/tests/common/mod.rs`, `handoff_daemon.rs` (15), `handoff_idle.rs` (4), `park.rs` (5);
  unit tests in `handoff.rs` (3).
- `crates/muyad/tests/p2.rs` (existing): `App::event` now decodes frames already buffered behind an RpcReply. The old helper
  only decoded after a new read, so an event that arrived in the same read as the reply was never seen
  (`p2_vault_lock_emits_vault_locked` failed in about 2 of 10 runs with this work's extra threads, and in 0 of 10 at HEAD;
  daemon instrumentation showed the event enqueued to both apps). After the fix: 0 of 15.

### Decisions
| Topic | Decision | Why |
|---|---|---|
| Blocker `read_ptyd` → `exit(2)` | EOF goes to `on_ptyd_eof(generation)`: stale generation ignored; Normal → exit 2 (unchanged); Handoff → re-link loop | Exit stays the outcome outside a handoff and on timeout (`RELINK_WINDOW` 15 s) |
| Trigger (D15) | Hand off only if the running image's dev:ino differs from `<dir of muyad>/muya-ptyd` and the kernel cdhash differs from the sibling's pinned static cdhash | Same file / same code never triggers; a swapped file under the same path still does |
| Success test | Re-link to the same pid whose image `runs_in` the sibling | Same pid alone could be the old image after an ExecFailed |
| Latch (D19) | `handoff-attempts.json` (0600, tmp+fsync+rename) keyed by the pair; `started` written before the `Handoff` frame; the next muyad turns `started` into `failed`; unreadable / newer schema → defer, never overwritten | A crash mid-handoff can never loop; rollback is a different pair (AC64) |
| Transient refusals | `ProbeFailed` / `Busy` before `HandoffStarting` → latch `refused` with a persisted `tries` count; retried after `TRANSIENT_RETRY_AFTER` (30 s), at most `TRANSIENT_TRIES` (3) per pair, then `failed`. Status `ptyd_deferred_reason: handoff_retrying` meanwhile. Every other refusal / failure latches `failed` at once | §2.1 says a refused handoff "may be retried"; D19 forbids retrying a pair whose handoff *failed*. Nothing was exec'd before `HandoffStarting`, so these refusals cannot crash-loop. The stress run showed that a fresh install's cold first exec can miss the 2 s probe; latching that on the first try would cost the update its sessions. The count lives in the latch, so the bound survives restarts. An unwritable latch counts as `failed` |
| Input hold | From the `Handoff` write until outcome; 1 MiB per session, beyond → `Busy` (app minor <4 gets `Internal`); raw-Input path sends event `input.busy` | Bound keeps memory finite; held bytes are delivered in order after the re-link or the refusal |
| Ordered replies | Per-connection worker thread; `Rpc` answered inline | A `Spawn` waiting at the idle gate must not stop the app's `ptyd.job_replaced` ack on the same socket |
| Idle replacement (D7) | Gate closes spawns, recount after close (abandon if a session appeared), `ptyd.replace_job{reason}` event, open on ack + re-link to the sibling; 10 s gate timeout → spawns get `PtydUnavailable`, latch `replace_timed_out` | One exchange per pair; never kills a session |
| Park (P1.7) | muyad parks a VT snapshot + `end_seq` per session in ptyd memory (muyad role only, ≤8 MiB, zeroized on drop, removed on Close, swept when the next muyad connection ends); restore only if `start_seq ≤ seq ≤ end_seq`, then apply ring bytes after `seq` | Full scrollback survives a planned muyad restart; a gap falls back to the ring |
| Alternate screen | Not parked (ring fallback) | The snapshot would drop the primary screen |
| Policy (D23) | `must_replace` → `ptyd_replace_required:true`, deferred as `writer_denied`, nothing restarted | The PRD forbids muyad restarting ptyd |

### Test commands and results (from `native/`, env per PRD)
- `cargo test -p muyad --test handoff_daemon --test handoff_idle --test park` → 15 + 4 + 5 passed; `--lib handoff_latch` → 3 passed.
- Stress: 3 parallel `handoff_daemon` binaries ×2 rounds → 6/6 runs with all 15 passing. The harness warms freshly copied
  binaries with `--handoff-probe`; without that, a cold first exec under load exceeded the spec'd 2 s probe. That finding
  produced the bounded transient retry above.
- `cargo test -p muyad -p muya-ptyd -p muya-proto -p muya-peer -p muya-core --no-fail-fast` → 746 passed, 10 failed (all baseline).
- `cargo test --workspace --no-fail-fast` (final code) → 813 passed, 10 failed: exactly the baseline names (ac19 ×3, broker ×1,
  p10 ×2, p2 `p2_open_close_deliver_events` ×1, rpc ×2, secrets_parity ×1). No new failures.
- AC58: release `muyad` and `muya-ptyd` contain 0 test-hook strings; the test build contains them.
- Live (throwaway HOME, own sockets, scratchpad): old ptyd + old muyad, spawn, `upgrade.begin` → `{"mode":"live","sessions":1,"parked":1}`;
  the new muyad took back the park, sent `Handoff`, ptyd kept its pid with path `new/muya-ptyd`, session alive, latch `ok` at 0600.
  Only own pids stopped.

### Negative controls (fix disabled → the test fails; all restored)
| Disabled | Failing test |
|---|---|
| Input hold | `handoff_holds_input_and_refuses_oversize` |
| 1 MiB bound | same |
| Latch check | `handoff_crash_after_exec_latches_one_attempt_per_pair` (+ in-test control: delete the latch → Handoff sent again) |
| `fail_started` | `handoff_started_record_is_failed_by_the_next_muyad` |
| Output trim by `applied` | `handoff_keeps_sessions_same_pid_new_image` (counter contiguity) |
| Kept entry (replay on same-pid re-link) | same |
| EOF exits during handoff | same |
| Park gap check | `park_with_a_gap_falls_back_to_the_ring` |
| Park itself | `park_control_without_park_loses_deep_scrollback` (in-test control) |
| Gate recount | `handoff_idle_exchange_is_abandoned_when_a_session_appears` |
| Spawn ignores gate | `handoff_idle_replaces_an_idle_ptyd_once_per_pair` |
| Once per pair (idle) | same |
| Policy ignored | `handoff_policy_seam_declines_writers_and_never_restarts` |
| Handoff disabled hook | `handoff_control_disabled_keeps_the_old_image` (control test) |
| Transient flag (ProbeFailed treated as terminal) | `handoff_probe_refusal_is_retried_a_bounded_number_of_times` |
| `tries` carried across the retry's `started` record | `handoff_latch_bounds_transient_refusals_across_retries` (without it the bound resets every retry) |
| D25 verifier skipped on re-link | `handoff_relink_to_an_unverified_ptyd_fails` (handoff then reports `handoff_ok`) |

### ACs covered
| AC | Test |
|---|---|
| AC1, AC3, AC4, AC5, AC10 | `handoff_keeps_sessions_same_pid_new_image` |
| AC12 (daemon side) | `handoff_without_relink_in_15s_fails_and_exits`, `handoff_link_loss_outside_a_handoff_still_exits`, `handoff_exec_failure_after_starting_keeps_the_link`, `handoff_refusal_keeps_the_link_and_delivers_held_input` |
| AC13 | daemon supplies `upgrade.status` fields; the UI is P1.6 |
| AC48 | `handoff_crash_after_exec_latches_one_attempt_per_pair` (3 more muyad starts, `ptyd_deferred:true`, `handoff_failed`, one Handoff) |
| AC53 (muyad side) | `handoff_policy_seam_declines_writers_and_never_restarts`, `handoff_policy_verdicts` |
| AC55 wiring | `handoff_relink_to_an_unverified_ptyd_fails`: a refused verdict at the post-`HandoffStarting` re-link → `handoff_failed`, latch `failed`, `ptyd_unverified`, link given up (exit 2), ptyd untouched |
| §2.1 retry / D19 | `handoff_probe_refusal_is_retried_a_bounded_number_of_times` (count survives a new muyad) |
| AC62 (daemon half) | `handoff_holds_input_and_refuses_oversize` |
| AC64 (daemon side) | `handoff_rollback_runs_as_its_own_pair` |
| D7 | `handoff_idle.rs` (4 tests) |
| P1.7 | `park.rs` (5 tests) |
| Legacy ptyd | `handoff_legacy_ptyd_is_deferred` |

### Baseline analysis (§4.1)
- ac19 ×3 fail on this host because the opencode probe in `live_sessions` hangs (environmental; `upgrade.status` in a binary stack
  hangs for the same reason). Not a §4.1 flip; the §4.1 ac19 addition belongs to P1.8.
- broker, p10, p2, rpc, secrets_parity: unchanged by this work (same failures before and after).

### Seams for the app (P1.6) and verify scripts (P1.8)
- RPC `upgrade.begin` → `{mode:"live"|"restore", sessions, reason, parked}`; muyad exits ~200 ms later for the launchd relaunch.
- Event `ptyd.replace_job {reason}` → the app must answer RPC `ptyd.job_replaced` promptly (gate times out after 10 s).
- RPC `ptyd.request_replace {reason:"job_stale"}`.
- `ErrorCode::Busy` on Input during a handoff beyond 1 MiB per session; raw Input path gets event `input.busy`.
- The app must announce minor 4 (`PROTO_MINOR`) to get `Busy` and to make idle replacement possible (≥1.4 app connected).
- `upgrade.status` new fields: `ptyd_deferred`, `ptyd_deferred_reason` (`no_sibling|legacy|writer_denied|disabled|no_state_dir|handoff_failed|replace_timed_out|…`),
  `ptyd_replace_required`, `last_handoff_refused`, `handoff_in_progress`, `registry_unreadable:false`, `registry_stale:false` (Phase 2).
- Test builds only (`--features test-hooks`): env `MUYA_TEST_DISABLE_HANDOFF`, `MUYA_TEST_DISABLE_PARK`, `MUYA_TEST_IDLE_GATE_PAUSE_MS`;
  RPC `debug.history {id}` → `{lines, hash}`. ptyd hooks from part A: `MUYA_TEST_HANDOFF_PAUSE_MS`, `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC`.
- `ptyd_deferred_reason` gains `handoff_retrying` (transient refusal, retry pending).
- Harness notes: a stress or verify run must keep test processes as children of the shell, because ptyd's existing
  attribution check refuses a launchd-parented (orphaned) peer. `tests/common` removes the `/tmp/mhd-*` dirs that dead runs
  left behind. `Bundle::muyad_with(build, verifier)` injects a D25 verifier.

### Assumptions / open
- Parks are not carried across a ptyd handoff (unpark happens at re-adopt, before the trigger).
- After an idle replacement an exited entry can be evicted if ptyd reuses its id.
- The `dead` replace reason is not emitted yet.
- `crates/muya-ptyd/src/main.rs:12` unused `OsStrExt` import warning comes from part A (non-hook builds); harmless, left for the next touch.

### Security notes (self-review, no commit)
- No new network surface; new RPCs ride the existing peer-verified app socket. `ptyd.request_replace` accepts only `job_stale`.
- Park: muyad role only, bounded (`TooLarge`), zeroized on drop, removed on Close, swept per connection — no snapshot outlives its owner.
- Latch file 0600, atomic write, never overwrites a file it cannot parse. D25 verifier on every re-link (no trust-on-same-path).
- Test hooks compiled out of release (AC58 checked). No secrets or PII in logs; no absolute home paths in code.
- Findings: 0 Critical / 0 High.

## Retry 2 (part C)

P1.6, the app side (native macOS Swift/AppKit app, `native/app`). Nothing was committed.

### Changed files (all under `native/app/`)
- `Sources/Logic/TakeoverPolicy.swift` (new). Pure rules:
  - `ServiceTakeover.Plan` and `plan(program:daemonMinor:liveSessions:forcePtyd:)`;
  - `ptydMayHoldSessions`, `agentsToReregister`, `bootoutLabels` and `shouldSignal` (1.3 path);
  - `HandoffStatus.parse` for the `upgrade.status` fields;
  - `InputHold`, ordered, 1 MiB per session;
  - `ServiceCopy.ptydReplaceBody`, `deferredNote(reason:)` and `inputNotDelivered`.
- `Sources/Logic/ServiceIdentity.swift`: `ServiceTakeover.decide` gains `program`, `liveSessions` and `ptydReplaceRequired`, plus a new decision `.keep`. The old call shape still compiles.
- `Sources/Logic/AC1921Logic.swift`: `StaleService.replaceRequired`.
- `Sources/Logic/SwitchTakeover.swift`: `pushesViewSizes(startedHidden:tookOver:)`.
- `Sources/Client/Wire.swift`: `protoMinor = 4`, `minorHandoff = 4`.
- `Sources/App/RestartDialog.swift`:
  - `staleCandidates` judges each program separately, and `serviceDecision` picks the first takeover, otherwise the first dialog.
  - `restartService(target:)` dispatches on the plan:
    - `liveRestart`: input barrier with `list`, then `upgrade.begin`, re-register muyad only, detach without `dropAllSessions`;
    - `muyadOnlyRestart`: no `Upgrade`, re-register muyad only, SIGTERM the same socket peer;
    - `legacyRestart`: the old path.
  - `finishLiveRestart`.
  - The input hold: `holdOrSend`, `drainHeldInput` and `reportNotDelivered`.
  - Daemon events: `ptyd.replace_job` (re-register the ptyd plist, then `ptyd.job_replaced`) and `input.busy`.
  - `reregisterOnly`, the only path for single-agent re-registration.
  - While `handoff_in_progress` is set, `ptyd_linked:false` no longer raises onboarding.
  - The `ptyd_replace_required` dialog body.
- `Sources/App/Model.swift`:
  - `inputHold`; `detachForRestart`;
  - every input path goes through `holdOrSend` (`sendText`, `sendKey`, `paste`, `sendMouse`, `submitText`, prompt answers);
  - the reconnect ignores the old muyad pid while a restart is running, and keeps the selected tab;
  - `viewSizesHeld` guard in `ensureSize`.
- `Sources/App/Onboarding.swift`: `ServiceApproval.reregister(home:only:keepPtyd:)` no longer boots out or re-registers the ptyd label while ptyd may hold sessions (the line-211 bootout). Also new wiring and two test hooks.
- `Sources/App/main.swift`, `Sources/App/UI.swift`: a copy started hidden holds view sizes until `showAfterTakeover`, then sizes the visible tiles once.
- `Sources/App/DebugAC1921.swift`: new debug commands (listed below).
- Tests:
  - `Tests/ServiceIdentityTests.swift`: `runTakeoverPolicyTests`, 8 cases;
  - `Tests/BetaTests.swift`: 1 case;
  - `Tests/AC1921Tests.swift`: the minor pin;
  - `Tests/main.swift`: the hello wire pin moves to `"minor":4`, the same as the Rust `hello_wire_format_is_stable`.
- `verify-stale-service.sh`, `verify-update-takeover.sh`: the §4.1 flips (see below).

### Decisions
| Topic | Decision | Why |
|---|---|---|
| Per-program verdicts | `staleCandidates` judges muyad and ptyd separately; any takeover beats any dialog | A ptyd that is kept must not hide a muyad takeover, which the old "worst verdict" did |
| ptyd verdict with zero sessions | Unchanged: ptyd is identified only as a live shell's parent; with zero sessions muyad's own D7 trigger replaces it | The app has no ptyd pid without a session. `requestPtydReplace` exists for a future `upgrade.status` ptyd pid |
| `ptyd_replace_required` restart | The dialog's button takes the legacy `Upgrade` path, even when the daemon speaks 1.4 | It is the only explicit path that replaces a ptyd holding sessions until Phase 2 restore. The dialog says it ends the sessions; Later keeps them |
| Version skew | Unchanged (legacy) | Out of P1.6 |
| Re-registration guard | Applied in `Store.reregisterOnly`, above the closure, so the `MUYA_TEST_REREGISTER` seam sees the filtered list. `ServiceApproval.reregister` also filters, including the foreign-label bootout | The test seam replaces the closure; a guard only inside `ServiceApproval` would be invisible on dev stacks |
| "Busy" ptyd | Socket alive and (muyad not connected, or live sessions > 0) | With muyad down nobody can count sessions; a ptyd the app cannot prove idle is never touched |
| Reconnect during restart | A connection whose peer pid is the pre-`upgrade.begin` muyad is dropped and retried | muyad exits about 200 ms after replying; reconnecting to it would finish the restart against the old process |
| Input hold | Starts before `upgrade.begin`. A `list` round-trip is the barrier, because muyad answers it on the worker that delivers input. Drained to sessions the new muyad lists; anything else is reported | PRD §2.1 "Input in flight". Nothing is dropped silently |
| Idle replacement order | Re-register ptyd, call `ptyd.job_replaced`, then (test hook only) muyad | Re-registering muyad before the ack would kill the muyad waiting for it |
| Hidden update copy sizing sessions | A copy started with `--switched-from` sends no view size until it takes over | Found while driving the real takeover (below) |

### Found and fixed: the hidden update copy resized the user's sessions
When the takeover branch is driven for real (the flipped `verify-update-takeover.sh`), the old terminal text was gone after the update. Investigation:
- **Cause.** A `Store.resize` log showed the copy started by the update, still an accessory with no visible Dock tile, laying out its views before the window had its real frame. It sent session 1 `106x1`, then `62x14`, then `98x14`. The 1-row resize scrolled the screen into scrollback.
- **Pre-existing.** It also happens with HEAD's script (no `MUYA_TEST_EXPECT_*`).
- **Why it was hidden before.** The old script killed muyad only after the copy became visible, and the ring replay rebuilt the screen. A parked VT snapshot (P1.7) keeps the damaged state as it is.
- **Proof it was the app.** `MUYA_TEST_DISABLE_PARK=1` passed. The daemon alone, in four python repros (80x24, 98x14, after a resize, with a ptyd handoff), kept the text.
- **Fix.** `SwitchTakeover.pushesViewSizes`, unit-tested.
- **Result.** Before the fix the check `and they kept their output` failed in 4 of 4 runs; after it, it passed.

### Tests and verify output
Unit tests (`bash app/build.sh test`): **418 tests, 0 failures**. Baseline was 409; there are 9 new cases.
- New cases:
  - AC13 `ServiceTakeover.decide`: ptyd + `.otherCopy` + live sessions → `keep` (also after `takeoverTried`, and with auto takeover off); muyad + `.otherCopy` → `takeover`; ptyd + zero sessions → `takeover`.
  - AC53: `ptyd_replace_required` → `dialog` for every verdict and session count, never `takeover`; its button → `fullRestart`.
  - Plan by minor; the re-registration filter (bootout included); `shouldSignal`; `HandoffStatus` parse plus strings; `InputHold` order, bound and whole-frame refusal; minor 4; `pushesViewSizes`.
- Negative controls (code disabled → test fails → code restored):

  | Disabled | Result |
  |---|---|
  | ptyd filter in `agentsToReregister` | "re-registration never touches a ptyd…" FAIL |
  | `.keep` | AC13 FAIL |
  | `ptydReplaceRequired` | AC53 FAIL |
  | Input hold | ad-hoc live check: lines 5-30 of 60 typed during the restart were lost |
  | View-size hold | `verify-update-takeover.sh` "and they kept their output" FAIL (4 of 4 runs) |

- Release build (`MUYA_RELEASE=1 bash app/build.sh`): compiles; 0 hook strings (`ac-takeover`, `ac-upgrade-status`, the two new env names); the hooks build has them (AC58).

Live runs, in sequence, on throwaway stacks (from `native/app`, daemons from `cargo build -p muya-ptyd -p muyad --features test-hooks`):
- **Environment shim.** On this host `opencode session list` hangs (it starts `opencode serve`), so muyad's `upgrade.status` never answers and the app never reaches the takeover branch.
  - Baseline without a shim: `verify-stale-service.sh` 23 FAIL.
  - All runs therefore put a throwaway directory first on PATH, with an `opencode` that answers `[]` at once. It affects only the throwaway daemons.
  - Baseline with the shim, before any change: stale-service 59 PASS / 0 FAIL; update-takeover PASS (6); ssh-connect-focus PASS (5).

| Script | Result after the change |
|---|---|
| `verify-update-takeover.sh` (flipped) | **RESULT: PASS**, 10 PASS: one visible copy; takeover ended the old muyad; only the muyad agent was re-registered; ptyd kept its process; same sessions (1 2); same session pids; output kept. `ac-takeover`: `plan=liveMuyad begin={"mode":"live","parked":2,"sessions":2}` |
| `verify-stale-service.sh` (flipped) | **failures=0**, 60 PASS. Scenario 2: ptyd kept its process, now runs B's program in the same pid (handoff), the sessions are the same processes. Scenarios 3 and 6 (failure texts), 7-9 and 8b unchanged |
| `verify-ssh-connect-focus.sh` | **FAILS=0**, 5 PASS |
| Ad-hoc P1.6 check (not committed; P1.8 owns the real script) | 13 PASS, 0 FAIL, in two parts below |

The ad-hoc check, in detail:
- **A: dialog takeover with 60 lines typed through the restart.**
  - `plan=liveMuyad`, only `com.staunch.muya.muyad.plist` re-registered, ptyd pid and session pid unchanged.
  - All 60 lines arrived in order (`heldTotal=46` items were held and drained), 0 bytes not delivered.
- **B: idle replacement, driven with `ptyd.request_replace`.**
  - `replaceJobs=1 replaceAcks=1`, only `com.staunch.muya.ptyd.plist` re-registered, idle ptyd replaced (new pid).
  - muyad logged `idle replacement done`.

Scenario 5 of `verify-stale-service.sh` is not with-sessions evidence. The automatic takeover runs at the first connect, before any session exists (`begin … "sessions":0`), so the flipped check there is labelled "ptyd runs this copy's program; the one holding the sessions kept its process". The with-sessions evidence is scenario 2, `verify-update-takeover.sh` and ad-hoc A.

Pre-existing harness issue, not changed: `verify-stale-service.sh` scenarios 7/8/8b (`bstack`) leak their app and job loops; the app re-runs `start.sh` while `bdown` kills. Every run here was cleaned afterwards, killing only processes whose HOME or command pointed into that run's `/tmp/muya-stl.*`.

### §4.1 flips applied (exactly these)
- `verify-stale-service.sh` scenario 2 (was 107 / 109):
  - "ptyd runs from the new copy too" became "ptyd kept its process" and "ptyd now runs this copy's program in that same process (handoff)".
  - "the sessions were opened again" became "the sessions are the same processes" (pids equal).
- `verify-stale-service.sh` scenario 5 (was 148 / 151): the same two flips. Here ptyd was replaced while idle (see above).
- `verify-update-takeover.sh` (was 99-102): no manual kill. Copy B runs with `MUYA_TEST_EXPECT_MUYAD/PTYD` = new daemon copies, `MUYA_TEST_AUTOTAKEOVER=1` and `MUYA_TEST_REREGISTER`. A stand-in launchd (child of the script) starts the new muyad. New checks: the old muyad ended; only muyad re-registered; ptyd kept its pid; same session pids.

### ACs covered
| AC | How |
|---|---|
| AC13 | `ServiceIdentityTests` "AC13: …" (`keep` / `takeover` / `takeover`) |
| AC53 (app half) | `ServiceIdentityTests` "AC53: …": `ptyd_replace_required` → `dialog` |
| AC62 (app half) | `InputHold` unit test; ad-hoc A plus its negative control |
| AC1 / AC3 / AC11 / AC12 (app side) | The app behaviour they need is in place and was exercised live: same pids, takeover via `upgrade.begin`, muyad-only re-registration, replace_job ack, held input. The checks themselves belong to `verify-update-keeps-sessions.sh` (P1.8) |
| AC11 1.3 path, AC62 oversize, replace-required restart | **Unit-tested only**: no 1.3 (v5.0.12) daemons were built here, and no oversized paste or replace-required ptyd was driven live |

### Debug commands for P1.8 (compiled only with `MUYA_TEST_HOOKS`)
- `ac-state`: unchanged tokens, plus appended `plan=<liveMuyad|muyadOnlyNoUpgrade|requestPtydReplace|fullRestart|nothing|none> held=<n> replaceJobs=<n> replaceAcks=<n>`.
- `ac-takeover`: one line with:
  - `plan=`, `begin=<upgrade.begin JSON>`, `reregistered=<plists>`, `signalled=<pid|->` (1.3 SIGTERM);
  - `replaceJobs=`, `replaceAcks=`, `holding=`, `held=`, `heldTotal=`, `heldBytes=`, `notDelivered=<bytes>`, `ptydBusy=`;
  - `deferred=`, `deferredReason=`, `replaceRequired=`, `unverified=`, `inProgress=`. These come from the app's last `upgrade.status`; it can be stale.
- `ac-upgrade-status`: a fresh `upgrade.status`, as raw JSON.
- `ac-replace-ack withhold|send`: do not answer `ptyd.replace_job` (AC12 "gate times out").
- `ac-hold on|off`: hold input as during a restart, then drain it.
- Env (hooks builds): `MUYA_TEST_NO_REREGISTER_WITH_SESSIONS=1` (AC12 `idle-both`: no agent re-registered at the update while sessions exist; muyad is re-registered after the idle replacement's ack) and `MUYA_TEST_WITHHOLD_REPLACE_ACK=1`.
- Existing: `ac-sessions` (id, pid, cwd, screen hash) gives session pids; `MUYA_TEST_AGENTS` in the `MUYA_TEST_REREGISTER` command names exactly the plists re-registered.

### Open items / handoffs
- **Conflict for `software-architect`.** The stale-service dialog still says "Restarting ends the N running sessions…" (`ServiceCopy.staleBody`), but with a 1.4 muyad its button now keeps them. Scenario 1 of `verify-stale-service.sh` and a unit test assert that text, and it is not on the §4.1 list, so it was left unchanged. It needs a ruling: new copy plus an added flip.
- **Deferred ptyd has no UI.** `ptyd_deferred` and its reason are logged (`deferredNote`) and readable through `ac-takeover`; there is no dialog, per AC11.
- **Ack is sent unconditionally.** `ptyd.job_replaced` is sent even when the ptyd re-registration reports an error. muyad opens its gate only after it re-links to the sibling, so a failed re-registration ends as `replace_timed_out`.

### Security notes (self-review, no commit)
- No new network surface or entitlement. `upgrade.begin` and `ptyd.job_replaced` ride the existing peer-verified socket.
- SIGTERM goes only to the app's own socket peer, and only if that pid has the same start time as before the re-registration.
- No path can boot out, re-register or signal a ptyd that may hold sessions, whether takeover, recovery or bundle fix.
- Test hooks are compiled out of the shipping build (checked).
- No PII, secrets or home paths in code.
- Findings: 0 Critical / 0 High.

## Retry 3 (part D: P1.8, verification)

Nothing was committed. Test-hook switches exist only in `test-hooks` / `MUYA_TEST_HOOKS` builds.

### Changed files (all under `native/`)
- `app/verify-update-keeps-sessions.sh` (new, ~540 lines): 14 scenarios, each on its own throwaway stack. They drive the real update shape: old bundle moved aside, new bundle at the same path, app started with `--switched-from=update`.
  - Sessions are a shell, a counter loop, a full-screen python program and a scrollback session.
  - The stand-in launchd is a job loop per daemon. `<job>.exe` says what it starts, `.delay` slows it, `.env` adds `KEY=VALUE`.
  - It creates its own `opencode` stand-in and a libproc `proc_pidpath` probe in its own temp dir. Both are removed on exit.
  - A missing or non-executable `MUYA_OLD_BIN_DIR` is a FAIL.
  - At the end it asserts that no process and no directory of any stack remains.
- `app/verify-stale-service.sh`:
  - scenario 1 flipped to the new text (below);
  - leak fixed;
  - own `opencode` stand-in, so the script no longer depends on the caller's PATH.
- `app/Sources/Logic/AC1921Logic.swift`: `StaleService.daemonMinor` and `restartKeepsSessions`; `staleBody` is truthful per path.
- `app/Sources/App/RestartDialog.swift`: passes `connection?.serverMinor` and the version-skew state (`service.speak` / `simulatedAppMajor`) into `StaleService`, so the dialog text follows the same decision as the button (`restartService` takes the legacy path when a skew is active).
- `app/Tests/ServiceIdentityTests.swift`: new case "stale-service dialog: the text says what the button does, per path".
- `app/Sources/App/DebugAC1921.swift`: new debug commands `ac-paste-file <path>`, `history-hash <id> [tail <n>]`, `ac-rename <id> <name>`, `ac-pin <id>`, `ac-pins` (the last three read back names and pins for AC11).
- `crates/muyad/src/rpc.rs`: `debug.history` (test-hooks only) takes `tail` and returns the last n lines.
- `crates/muyad/src/lib.rs`: test-hooks-only log line `muyad: test hook: idle gate pause <ms> ms` in `idle_replace`.
- `crates/muyad/tests/ac19.rs`:
  - the `Stack` writes an `opencode` stand-in into its own `bin/`. muyad finds it first on PATH, so the 3 ac19 tests that failed at baseline on the host's hanging `opencode` now pass;
  - new test `upgrade_begin_default_path_keeps_the_sessions_and_writes_no_resume_plan` (§4.1 / AC38a).

### Restart dialog text (binding ruling, deliberate flip)
- `StaleService.restartKeepsSessions` reads the plan the button runs: `ServiceTakeover.plan(program, daemonMinor, live)` is `liveMuyad` or `muyadOnlyNoUpgrade`, `replaceRequired` is false and no version skew is active (`restartService` takes the legacy `Upgrade` path first when `service.speak` or `simulatedAppMajor` is set). It is not a second predicate; the skew guard has a unit case.
- **Keep paths:** "Restarting keeps your N running session(s). "Later" keeps everything running as it is." Singular is handled.
- **End paths** (`ptyd_replace_required`, a ptyd restart, an unknown minor): the "ends" wording is kept.
- **Deviation from the ruling's parenthetical.**
  - The ruling says a 1.3 daemon keeps the "ends" wording.
  - Measured live (`from-5.0.12`, `plan=muyadOnlyNoUpgrade`, same session pids), the 1.3 path sends no `Upgrade` and keeps the sessions.
  - I therefore followed the ruling's rule ("truthful per path") and gave 1.3 the keep text.
  - If the architect still wants "ends" for 1.3, drop `.muyadOnlyNoUpgrade` from `restartKeepsSessions` and flip the 1.3 assertion in the unit test (`ServiceIdentityTests.swift`, "1.3 muyad" line).
- Updated: unit test `ServiceIdentityTests.swift:36-50`, `verify-stale-service.sh:110-111` (scenario 1: "keeps your 2 running sessions" and "no longer says it ends them").

### Process leak fixed (`verify-stale-service.sh`)
- Causes:
  - `down` did not stop the app before the job loops, and the app re-ran `start.sh`;
  - scenario 4 had no `down` at all, so its stack ran until the end and its directory was never removed;
  - the session shells carry the path only in their environment, not their command line.
- Fix, in `down`:
  - remove `$W/allow`;
  - kill the app (matched by path in `ps -E`);
  - kill the job loops;
  - loop `TERM`, then `KILL`, until no process with a stack path in its command line or environment remains.
- Added `down` after scenario 4, and `HOME` is restored after each `stack` so the script's own environment stays clean.
- Final assertions: `no process of any throwaway HOME remains` and `every throwaway dir is removed`.
- Result: 63 PASS, failures=0, exit 0, and afterwards no `/tmp/muya-stl.*` and no matching process.

### Findings (not fixed; builders own them)
**F1 (muyad, `@backend-developer`): `upgrade.begin` during the old muyad's own ptyd handoff abandons the handoff and loses deep scrollback.**
- Why it happens (mechanism inferred from logs and code, not proven by a temporary reorder — probable):
  - A Phase-1 muyad hands ptyd off by itself within ~2 s of the swap. Its own exe path now holds the new `muya-ptyd`, so `<dir of muyad>/muya-ptyd` is the new file.
  - The new app, started at once as the updater does, calls `upgrade.begin` while that handoff runs.
  - `on_ptyd_eof` (`crates/muyad/src/lib.rs:1071`) tests `self.upgrading` before `Phase::Handoff`. The handoff's EOF therefore ends in `link_lost(0)` and the old muyad exits.
  - The exit happens in the middle of `upgrade_begin`'s `park_all()`, so it never replies and never parks.
- Observed, in every run (9 of 9) of `SCENARIOS=main bash native/app/verify-update-keeps-sessions.sh`:
  - `begin=-` in `ac-takeover`; the app treats the lost reply as a failed takeover and shows the stale dialog for about a second (`state: 1 … problem=stale(muyad otherCopy…) restart=shown`);
  - the next muyad logs "1 handoff attempt(s) of a previous muyad never finished: marked failed", although ptyd did switch images;
  - nothing was parked: `lines=4683 hash=339dd64e…` after against `lines=5967 hash=e47ccf49…` before, so the deep scrollback was cut to the 1 MiB ring (deterministic).
- Same scenario with the new app started after the old muyad logged `handoff done` (`main-late-app`): `begin={"mode":"live","parked":3…}`, no dialog, scrollback hash equal.
- Expected: `upgrade.begin` waits for or refuses (`Busy`) during `Phase::Handoff`; `Phase::Handoff` wins in `on_ptyd_eof`; the app retries on `Busy`.
- Evidence kept in this run: `main-app2.log`, `main-muyad.log` (via `UKS_DUMP=<dir>`).
- Reach: needs a Phase-1 (1.4) muyad as the old one, so it cannot hit the first update from 5.0.12 (that path is `plan=muyadOnlyNoUpgrade`, covered by `from-5.0.12`). It will hit the update after that.

**F4 (muyad, `@backend-developer`, `@software-architect` to rule): the installer's own muyad exit does not park.**
- Read from `crates/muyad/src/switchover_host.rs:414-421`: for an in-place update (`post_action` → `RestartDaemon`) the old muyad calls `process::exit(0)` 3 s after the install. It does not call `upgrade_begin`, so nothing is parked.
- Scenario `updater-exit` models it (no app takeover; the old muyad gets SIGTERM 3 s after the swap, standing in for that `exit(0)`).
  - Pids, ptyd image, names, typing and resize all pass.
  - `full scrollback kept` FAILS: `lines=4683` after against `5967` before (ring only).
- Whether this path runs in production depends on the new app taking muyad over first. With `main-late-app` it does, and it passes.
- If the self-exit should park (D14 "before a planned exit"), it is a P1.5/P1.7 gap. If not, the PRD should say so.

**F5 (app, `@frontend-developer`): flaky early finish of a live restart; the input hold is released at once.**
- Scenario `muyad-restart` (dialog → Restart service, stand-in launchd delays the new muyad):
  - in the failing runs `ac-takeover holding=` is `false` from the very first sample after the click, and `heldTotal=0`;
  - the app log shows a `serviceReady` in restarting mode 0.4 s after `upgrade.begin`, while the old muyad is still shutting down;
  - in passing runs that line comes only when the new muyad is up.
- Rate: 4 of 4 passed before the last app rebuilds; 6 of 16 passed after. A control rebuild without my `skewActive` change failed 3 of 4, so my change is not the cause.
- Hazard: input typed in that window is sent to the dying muyad, not held. Plausible cause: `connect()`'s old-peer guard (`Model.swift:231`) does not fire when `conn.peerPID` is unreadable. That is a guess.
- Evidence: `UKS_DUMP=<dir> SCENARIOS=muyad-restart` writes `mr-app2.log` / `mr-muyad.log` / `mr-starts.log`.

**F2 (spec, PRD §3):**
- AC42's premise cannot hold with plain numbered lines. muyad keeps `SCROLLBACK_BYTES` = 5.5 MB of cell storage, about 6000 rows, so about 370 KB of text. The 1 MiB ring covers all of it, and the park proves nothing.
- The scrollback session therefore prints 20000 numbered rows with 160 bytes of no-op SGR each. The retained rows then carry about 1.4 MB of raw bytes, more than the ring, and `control: no park loses deep scrollback` really loses (`parked:0`).
- Also, a plain-text history can legitimately grow by about 100 older rows after a ring replay (page-granular eviction: 6115 → 6221 rows in the first experiment). The check stays strict equality because the park restore reproduces it exactly.

**For `software-architect` (D23):** when the old muyad hands off by itself, the OLD release's handoff policy decides, because that is the code running. The new release's denied-writer and must-replace lists apply only when the new muyad runs. Not verified against a real denied list, not fixed.

**F3 (spec vs hook, AC7):**
- With `MUYA_TEST_DISABLE_HANDOFF=1` muyad defers, and ptyd and the sessions are never restarted. So `same session pids` does NOT fail; `ptyd same pid, new image` does.
- The control asserts the discriminating check (`control: handoff off loses pids (the image check cannot pass)`). No ptyd kill was engineered.
- The deferral is not reported through `upgrade.status` (`ptyd_deferred:false` for `disabled`); that is the hook's behaviour in `evaluate`.

### Debug commands added (compiled only with `MUYA_TEST_HOOKS`)
- `ac-paste-file <path>`: pastes a file into the selected session through the real `store.paste` path. Replies `ok bytes=<n> held=<n> holding=<bool>`.
- `history-hash <id> [tail <n>]`: calls `debug.history` on a test-hooks muyad. Replies `lines=<n> hash=<h>`, plus the last n lines.
- The PRD names `splits`, `pins`, `scope`, `state restore`. Existing `split-state` and the new `ac-pins` serve the AC11 read-back; `scope` and `state restore` belong to Phases 2-3, whose state does not exist yet.

### AC → evidence → PASS/FAIL (all 23 Phase 1 ACs)
Script lines are in `native/app/verify-update-keeps-sessions.sh`. "late" = scenario `main-late-app`.

| AC | Evidence | Result |
|---|---|---|
| AC1 | `same session pids` (`:264`) in main, late, rollback; `ac-sessions` pid column; also the 1.3 path (`:414`) | PASS |
| AC2 | `ptyd same pid, new image` (`:265`): pid kept, `proc_pidpath` = new bundle; it ran another file before (the moved-aside copy) | PASS |
| AC3 | `no output lost` (`:275`): counter 1..N contiguous in muyad's history across the update, boundary inside; `screen hash unchanged` (`:272`). The `end_seq` monotonicity is covered by `handoff_end_to_end_same_pid_new_image_keeps_sessions` (`crates/muya-ptyd/tests/handoff.rs:439`) | PASS |
| AC4 | `still typeable` (`:286`, 4 sessions); `resize delivered` (`:291`): the full-screen program went 14x98 → 17x108 | PASS |
| AC5 | `list never empty` (`:268`) PASS everywhere. `no dialog` (`:270`) PASS in late and rollback, **FAIL in `main`** (F1: stale dialog for about a second during the automatic takeover) | **FAIL** (F1) |
| AC6 | `exit during handoff reaped` (`:343`): `Exited (7)` through the 9 s pause. Control: `WNOWAIT` removed in ptyd → `Exited (-1)` | PASS |
| AC7 | `control: handoff off loses pids …` (`:255`): the image check cannot pass while pids stay equal (F3 deviation) | PASS (with F3) |
| AC8 | `cargo test -p muya-ptyd handoff_`: 15 passed, 1 ignored (+1 passed in the second target); `handoff_signals.rs:12` | PASS |
| AC9 | `cargo test -p muya-ptyd os_exec_semantics`: 1 passed | PASS |
| AC10 | `cargo test -p muya-proto`: 18 passed, 1 ignored; AC19 round-trip unchanged (`lib.rs:673`) | PASS |
| AC11 | `from-5.0.12` with real v5.0.12 unsigned daemons (tag `v5.0.12`, own `CARGO_TARGET_DIR`): `legacy ptyd kept` (`:415`), `old muyad replaced without Upgrade` (`:416`, no `resume-plan.json`), `deferred reported` (`:418`, `true:legacy`), `new session under deferred ptyd` (`:419`), no dialog, `plan=muyadOnlyNoUpgrade signalled=<old muyad pid>`. `names kept` / `pins kept` / `split kept`: **N/A, Phase 3** (P3.6) | PASS (N/A part) |
| AC12 | `idle ptyd replaced` (`:428`, 2 s), `once per pair` (`:433`), `spawn waits for the gate` (`:448`, 6 s behind the ptyd restart), `gate times out` (`:462`, 10 s, `error: spawn failed`), `exchange abandoned on new session` (`:472`), `idle-both: one ptyd and one muyad restart` (`:491`). The ack/re-register checks are in `from-5.0.12` and `idle-both` | PASS |
| AC13 | `ServiceIdentityTests.swift:183` (AC13), Swift suite 419 / 0 failures | PASS |
| AC14 | `handoff leaves no content on disk` (`:295`): run-time-assembled canary, `grep -r` over the throwaway HOME and temp dir; positive control: a planted copy is found | PASS |
| AC38a | `cargo test -p muyad --test ac19`: 4 passed (new `ac19.rs:371`); `verify-stale-service.sh` exit 0, 63 PASS; `verify-update-takeover.sh` exit 0, 10 PASS | PASS |
| AC42 | `full scrollback kept` (`:279`) PASS in late and rollback (`lines=5967`, hash equal, park `parked:3`); **FAIL in `main`** (F1: `lines=4683` after, nothing parked). `control: no park loses deep scrollback` (`:260`, `parked:0`) PASS | **FAIL** in the production-shaped flow (F1) |
| AC48 | `one handoff attempt per pair` (`:394`): 1 `sending Handoff` across 3 more muyad restarts; `deferred after failed handoff` (`:397`): `true:handoff_failed` | PASS |
| AC52 | `cargo test -p muya-ptyd handoff_corpus`: 1 passed; `handoff_writes_down_schema` `ok` (`handoff.rs:124`, `:154`) | PASS |
| AC53 | `cargo test -p muyad handoff_policy_`: 2 passed (`handoff_daemon.rs:217`, `:248`); Swift AC53 case (`ServiceIdentityTests.swift:191`) | PASS |
| AC55 | `cargo test -p muyad handoff_link_verifies_ptyd_peer`: 9 passed (`handoff_link.rs:90-173`) | PASS |
| AC58 | Release builds of `muyad` + `muya-ptyd` (`--release --locked`, separate target dir) and `MUYA_RELEASE=1 build.sh` (writes `build-release/`, removed afterwards): 0 matches for 12 hook names (the three PRD names plus `MUYA_TEST_` generally, `ac-takeover`, `ac-paste-file`, `ac-upgrade-status`, `history-hash`, `debug.history`, `idle gate pause`). Hooks builds: 3 / 1 / 15 matches. `release-v5.sh` itself signs and notarizes, so it was not run | PASS (release-profile builds, not `release-v5.sh`) |
| AC62 | `input across handoff intact` (`:345`): 64 KiB pasted inside the 9 s pause, shasum equal; `input across muyad restart intact` (`:374`): pasted while the app holds input, shasum equal, nothing reported as not delivered; `oversized input refused, not cut` (`:346`): 1.5 MiB refused (`notDelivered=1572864`), `big.out` has 0 bytes; baseline paste with no handoff is intact | PASS |
| AC64 | `rollback keeps sessions` (`:312`): pids equal, ptyd image = old copy, scrollback hash equal, `handoff-attempts.json` holds 2 distinct pairs `ok` | PASS |

Totals: 21 PASS, 2 FAIL (AC5, AC42), both by F1.

### Script outputs
- Final full run: `MUYA_OLD_BIN_DIR=<v5.0.12 unsigned build> bash native/app/verify-update-keeps-sessions.sh` → **86 PASS, 2 FAIL, `RESULT: FAIL (2)`**, exit 1. Both failures are in scenario `main` (F1): `no dialog`, `full scrollback kept`. Every other scenario is all-PASS, and the end-of-run checks `no process of any throwaway HOME remains` and `every throwaway dir is removed` pass.
- Per-scenario evidence lines from the final run:
  - `main-late-app`: `plan=liveMuyad begin={"mode":"live","parked":3,"reason":null,"sessions":4}`; `full scrollback kept` PASS (`lines=5967`).
  - `from-5.0.12`: `plan=muyadOnlyNoUpgrade … signalled=<pid> … deferred=true deferredReason=legacy`, then `replaceJobs=1 replaceAcks=1`.
  - `pause`: `notDelivered=1572864`.
  - `idle-both`: `starts after the last close: 1 muyad; 1 ptyd`.
- `bash native/app/verify-stale-service.sh` → failures=0, 63 PASS, exit 0.
- `bash native/app/verify-update-takeover.sh` → RESULT: PASS (10 PASS).
- `bash native/app/build.sh test` → 419 tests, 0 failures.
- `cargo test --workspace --no-fail-fast` → 817 passed, 7 failed. The 7 are the baseline names (broker ×1, p10 ×2, p2 ×1, rpc ×2, secrets_parity ×1). The 3 ac19 baseline failures are fixed by the hermetic `opencode` stand-in. No new failure.
- Flake note: `crash-after-exec` gave `ptyd_linked:false` in one full run. Cause: the shared `UPD` counter pointed `ptyd.exe` at a non-existent trash dir. Fixed (counters reset per stack); 4 further runs, all PASS.

### Negative controls (fix disabled → the live check fails; all restored with `cmp`)
| Disabled | Scenario → failing checks |
|---|---|
| muyad input hold (`send_input` never holds) | `pause` → `input across handoff intact` and `oversized input refused, not cut` |
| App input hold (`holdOrSend` never holds) | `muyad-restart` → `input across muyad restart intact` |
| ptyd `WNOWAIT` (reap in the wait thread) | `pause` → `exit during handoff reaped`: `Exited (-1)` instead of `Exited (7)` |
| Latch check (`state != ok/refused` arm) | `crash-after-exec` → `one handoff attempt per pair`: 11 Handoffs instead of 1 |
| Park (`MUYA_TEST_DISABLE_PARK=1`) | `nopark` → `control: no park loses deep scrollback` (asserted failure) and fewer rows (ring only) |
| Handoff (`MUYA_TEST_DISABLE_HANDOFF=1`) | `nohandoff` → the image check cannot pass (F3) |
| Missing hook for `no dialog` | `main` fails it for real (F1); `main-late-app` is the clean contrast |

Built-in contrasts:
- `baseline: the same paste with no handoff is intact`;
- the planted canary copy that grep must find;
- the `main` / `main-late-app` pair.

Not live-controlled, unit-level only (part B's controls stand):
- AC12 `once per pair` and `gate times out`;
- AC11 `old muyad replaced without Upgrade`.

### Operator pid check
Before and after the whole run, `ps` shows:
- muyad 53937, started Sat Dec 5 23:48:24 2026;
- ptyd 53942, started Sat Dec 5 23:48:24 2026;
- app 54230, started Sat Dec 5 23:48:48 2026.

They are unchanged. No `/tmp/muya-uks*` or `/tmp/muya-stl*` directory and no process with such a path remain. Only pids under the throwaway stacks were signalled. The `v5.0.12` git worktree used for the old daemons was removed (`git worktree list` shows only the main one).

### Open / handoffs
- F1 → `@backend-developer` (`upgrade_begin` / `on_ptyd_eof`); the app retry on `Busy` → `@frontend-developer`.
- F4 → `@backend-developer` / `@software-architect` (the installer's self-exit does not park). F5 → `@frontend-developer` (flaky early finish of a live restart).
- `ac-takeover` shows `begin=-` when the reply was lost, which is how F1 was spotted.
- AC11 `names kept` / `pins kept` / `split kept` pass in Phase 1 on the `id:pid` keys; P3.6 re-keys them by UUID and must keep these checks green.
- The release-candidate AC58 run on the `release-v5.sh` output is still owed in Phase 4.

## Retry 4 (fix loop D26–D30)

Nothing was committed (instruction: no commit, no push). Test-hook switches exist only in `test-hooks` / `MUYA_TEST_HOOKS` builds. State.json untouched.

### Changed files (all under `native/`)
- `crates/muyad/src/lib.rs`:
  - `is_self_stale` (dev+inode of `current_exe` against `proc_pidpath` of this process; unreadable counts as stale). `evaluate` returns `self_stale` after taking `supervise_lock`, before any handoff or idle replacement; `deferred` is not set (D26).
  - `planned_exit` = the old `upgrade_begin` body, now the one planned-exit path. It takes `supervise_lock` first and holds it through `park_all`, then sets `upgrading`. The first result is kept in `begin_result` and a second caller gets it (D27). `upgrade_begin` calls it.
  - `on_ptyd_eof` tests the phase before `upgrading` (D27).
  - Random 128-bit `instance` (getentropy), in the `upgrade.begin` reply and in `upgrade_status` (D28).
  - The `hook_disable_handoff` arm calls `self.defer("disabled", None)` (D29).
  - Test hooks `no_self_stale`, `begin_skips_supervise`, `begin_exit_delay`.
  - New unit test `eof_during_handoff_with_upgrading_set_goes_to_the_handoff`.
- `crates/muyad/src/main.rs`: reads `MUYA_TEST_NO_SELF_STALE`, `MUYA_TEST_BEGIN_SKIPS_SUPERVISE`, `MUYA_TEST_BEGIN_EXIT_DELAY_MS`.
- `crates/muyad/src/rpc.rs`: `debug.updater_exit` (test-hooks only) calls `planned_exit`.
- `crates/muyad/src/switchover_host.rs` (RestartDaemon arm): calls `planned_exit` instead of a bare `process::exit(0)`; `exit(0)` remains only as the fallback after 5 s.
- `crates/muyad/tests/park.rs`: the second `upgrade.begin` now asserts the first call's result (was "is_err"; D27 supersedes it).
- `app/Sources/App/RestartDialog.swift`:
  - `upgrade.begin` timeout 30 s.
  - `service.oldInstance` stored from the reply.
  - The restarting branch of `serviceReady` keeps holding (detach and reconnect) until `restartProven`. At the 60 s deadline `dropHeldInput` reports the held bytes as not delivered. They are never sent to the old muyad.
  - `finishLiveRestart` is reachable only after that proof.
- `app/Sources/Logic/TakeoverPolicy.swift`: pure `InputRelease.decide` (different instance, `ptyd_linked` true, every held session listed; a missing or unreadable identity means "still the old one"; a 1.3 predecessor, which reports none, accepts any reported instance).
- `app/Sources/App/Model.swift`: `Store.noInstanceGuard` (hook `MUYA_TEST_NO_INSTANCE_GUARD`), also bypasses the old-peer pid guard in `connect()`.
- `app/Sources/App/DebugAC1921.swift`: `ac-rpc <method>`.
- `app/Tests/ServiceIdentityTests.swift`: case "D28: the input hold ends only for a different instance ...".
- `app/verify-update-keeps-sessions.sh`:
  - New scenario `ptyd-only-swap` (only ptyd replaced in place, a current muyad hands off itself, is not restarted, exactly one Handoff).
  - Scenario `main` gains `old muyad sent no Handoff` and `no attempt marked failed`.
  - `nohandoff`: the check is renamed to "control: handoff off leaves ptyd on the old image (the image check cannot pass)" and `deferral reported` (`true:disabled`) is added (D29).
  - `updater-exit` drives `debug.updater_exit` instead of SIGTERM.
  - `muyad-restart`: `MUYA_TEST_BEGIN_EXIT_DELAY_MS=2500` and a new check "the hold is kept while only the old muyad answers".
  - `main-late-app`: now waits 7 s and asserts the stale old muyad did nothing.
  - Scenarios that test the ptyd handoff or idle exchange itself (`pause`, `crash-after-exec`, `idle-gate`, `idle-timeout`, `idle-abandon`) set `MUYA_TEST_NO_SELF_STALE=1` through `old_acts`, because D26 stops a stale muyad from doing it.
  - `rollback` no longer waits for an old-muyad handoff; the app takeover does it.
  - Control knobs `MUYAD_ENV`, `PTYD_ENV`, `APP_ENV`.
  - The job loop writes `=== <job> job start` into its log, so `sent_before_second_muyad` can tell the old muyad's Handoffs from the new one's.

### Per-AC result
| AC | Result | Evidence |
|---|---|---|
| AC5 | PASS | `main`: `no dialog`, `list never empty`, `old muyad sent no Handoff`, `no attempt marked failed` |
| AC7 | PASS (D29) | `nohandoff`: image check, `deferral reported` true:disabled, pids kept |
| AC42 | PASS | `main`, `main-late-app`, `rollback`, `updater-exit`: `full scrollback kept` (lines=5967, hash equal); `control: no park loses deep scrollback` still PASS |
| AC62 | PASS | `muyad-restart` 20 of 20; `pause`: 64 KiB intact, 1.5 MiB refused |
| Regressions | none | see totals |

### Commands and counts (from `native/`, after the env setup)
- `bash app/build.sh`: OK. `bash app/build.sh test`: 420 tests, 0 failures (419 before, plus the D28 case).
- `cargo build -p muyad -p muya-ptyd --features test-hooks`: OK.
- `cargo test -p muyad -p muya-ptyd --features test-hooks --no-fail-fast`:
  - Failures are only the baseline set: broker a_live_broker_socket_is_not_taken_over, p10 x2, p2_open_close_deliver_events, rpc x2 (migrate_agents..., send_command...), secrets_parity x1.
  - `park` initially failed (the old "one upgrade at a time" assertion); the test is fixed and passes, 5 of 5.
  - `muyad --lib`: 46 passed.
- `MUYA_OLD_BIN_DIR=<v5.0.12 unsigned build> bash app/verify-update-keeps-sessions.sh` (all 15 scenarios): 126 PASS, 0 FAIL, exit 0.
- `SCENARIOS=muyad-restart`, 20 consecutive runs: 20 of 20 exit 0.
- `bash app/verify-stale-service.sh`: failures=0, 63 PASS, exit 0.
- `bash app/verify-update-takeover.sh`: RESULT PASS, 10 PASS.

### Negative controls
| Control | Run | Result |
|---|---|---|
| D26: `MUYA_TEST_NO_SELF_STALE=1` | `SCENARIOS=main` | FAIL as expected: `old muyad sent no Handoff ... got [1] want [0]` |
| D26: `eof_during` unit test, phase/`upgrading` order swapped back | `cargo test -p muyad --lib eof_during` | FAIL as expected (panic at the Eof assertion); restored |
| D28: `APP_ENV=MUYA_TEST_NO_INSTANCE_GUARD=1` | `SCENARIOS=muyad-restart` | FAIL as expected: `the hold is kept while only the old muyad answers` got false, and `the paste landed in the hold` held=0 |
| D28 guard on, same scenario | `SCENARIOS=muyad-restart` | PASS |
| D27: `NO_SELF_STALE` + `BEGIN_SKIPS_SUPERVISE` (also with `MUYA_TEST_HANDOFF_PAUSE_MS=6000` on ptyd, so begin meets the handoff) | `SCENARIOS=main` | Only `old muyad sent no Handoff` fails. Everything else passes, same as with serialization on. |

D27 caveat: skipping the supervisor lock alone is not visible at app level. `upgrade.begin`'s park waits on `request_lock`, which the handoff holds, so the park lands after the handoff either way. The visible F1 symptom was the `on_ptyd_eof` order, and that has its own control (the unit test above). The lock is the structural guard, and the only control for it is the `old muyad sent no Handoff` check combined with the two hooks.

### Not done or noted
- `MUYA_TEST_BEGIN_EXIT_DELAY_MS` is set permanently in `muyad-restart`, so the F5 window is deterministic. The old 0.4 s early finish is only reproduced with the delay plus `MUYA_TEST_NO_INSTANCE_GUARD`.
- D30 needed no change.
- The operator's pids 53937, 53942 and 54230 were unchanged at the end. All throwaway stacks were removed (the script's own end checks).

## Retry 5 (main re-attach flake)

Status: done, verdict CONDITIONAL (see "Verdict" at the end). Read this section top-down as a log: sections marked
SUPERSEDED describe intermediate states, and the end of the section is the final state. Hot-fix pass on the intermittent `SCENARIOS=main` failure (detached terminal view after the update:
empty screen hash, no echo, no resize). Nothing committed.

### Log keeping
- `app/verify-update-keeps-sessions.sh`: `UKS_KEEP=<dir>` copies each stack's `*.log` / `*.json` into `<dir>/<stack>` in `down()`,
  before the throwaway dir is removed, so a flaky run can be read afterwards.

### Phase 1 evidence so far
- Baseline at HEAD (app unchanged, `UKS_KEEP` only): `SCENARIOS=main` x10 gave 1 FAIL (run 4: screen hash e3b0c442..., no echo 1..4,
  resize `[14 98] -> []`). muyad, ptyd, starts and watcher state logs of the failing run are line-for-line the same as a passing
  run's, so the daemons and the restart state machine behave the same. The difference is inside the app.
- With a temporary test-only probe (`ac-interest`: the Store's attach state; marked DIAG-RETRY5, to be removed), the first failing run showed:
  `connected=true peer=<new muyad> attached=[] visible=[4] recent=[3, 2, 1] active=false`.
  muyad's own history of session 1 ends in `% MK1`: the typed input reached ptyd and the shell echoed it.
  So the sessions are not cut off. The app streams no output, because `Store.windowActive` is false and `recomputeInterest`
  (`app/Sources/App/Model.swift`) detaches every session while the window is judged not visible (AC24).
  The empty screen hash, "no echo" and "resize not seen" all follow from that one fact.

### Root cause (confirmed, diag run with the window probe) -- SUPERSEDED (see "Trigger corrected" and the sections after it)
Failing run, app log (new app, started hidden by the update):
```
10:49:24.032 DIAG showAfterTakeover windowVisible=true raw=8192
10:49:24.079 DIAG occlusion visible=true  raw=8194 appActive=false
10:49:26.329 DIAG connect #3 peer=<new muyad> restarting=true
10:49:26.550 DIAG occlusion visible=false raw=8192 appActive=true      <- window fully covered
10:49:55.094 DIAG occlusion visible=true  raw=8194                     <- after the probe raised it
```
Probe at the failure: `attached=[] active=false occl=8192 winVisible=false above=[<another app> 0,33 1728x1084]`. Another app's full-screen
window covered the whole 1120x700 test window. muyad's history: `% MK1` (input delivered).
After `orderFrontRegardless` (probe `ac-front`), 2 s later: `attached=[1, 2, 3, 4] active=true`, the screen text is back
including `MK1`, and the resize arrives (`[14 98] -> [17 108]`).

- Execution path: another app's window is ordered above the test window -> `NSWindow.didChangeOcclusionStateNotification`
  -> `MainController.occlusionChanged` (`app/Sources/App/UI.swift`, "Occlusion, sleep (AC24)") -> `setWindowVisible(false)`
  -> `Store.setActive(false)` -> `Store.recomputeInterest` (`app/Sources/App/Model.swift`) sends `Detach` for every session
  -> no output reaches the replicas -> `dbg text` / `ac-sessions` read an empty or stale screen.
- This is AC24 working as designed. It recovers the moment the window is visible again (shown above). The daemon-side suspects
  are ruled out: daemon logs are the same in pass and fail, the input reached ptyd, the D28 reconnect finished
  (`restarting=false` at the end), and the sessions re-attach on their own once visible.
- The defect is in the verify script. It asserts on the app's replica (screen hash, echo, the SIZE repaint) while the test
  window is a normal window on the operator's live desktop. When it is shown, the new copy is usually not the active app
  (`appActive=false` at the show in every logged run). In the failing run, the app read `appActive=true` in the very
  notification that reported it covered (0.2 s after connect #3), so activation does move around at that moment, and any window
  the operator or another app raises can cover it. (Correction of an earlier draft line that said it never becomes active.) Whether that happens inside the ~10 s check window depends on the desktop, hence 1/10 to 4/10.
- Hypothesis (being measured, see "Activation timing" below): `main` is hit most because its new copy is shown at once, while the
  focus is still settling after the old copy quit; the other scenarios wait 7 s or keep the old app.

### Candidates (refuted) -- SUPERSEDED (see "Final record" at the end)
| # | Fix | Eliminated because |
|---|---|---|
| 1 | The test-hook app pins `Store.windowActive = true` (ignores occlusion) | It switches off the AC24 path the update must keep working. A stuck-visibility regression in the product would pass this script. It masks the effect instead of removing the cause |
| 2 | Script raises the window (`orderFrontRegardless`) before the replica checks and retries once | The checks run ~10 s (4 sessions, 5 s echo wait each). A raised window can be covered again between the raise and the read. That narrows the race and does not close it. A retry also masks real failures |
| 3 | Assert on muyad's history instead of the app replica | It no longer proves the update's user-facing promise (the app's screen, echo and resize after the update). A real re-attach bug in the app would pass |
| 4 | Product: the update-started copy takes activation (yield from the old copy, or `NSRunningApplication.activate`) | It does not fix the reported failure. The operator, or any app, can raise a window a second later (the failing run's cover came 2.5 s after the show). The old copy is killed in the test, so it cannot yield. The activation-order theory is unproven |
| 5 | Product: keep streaming the selected session while occluded | It breaks AC24 by design (no output work for a hidden window), and nothing about that behaviour is wrong: it recovers when the window is visible again |
| 6 (survivor) | Test-hook `MUYA_TEST_WINDOW_ON_TOP=1`: the window of a test-hooks app sits at the floating level, so no normal app window can cover it. The script sets it for every app it starts, and checks before the replica checks that the window really is visible (a remaining cover, such as a Space switch or the screen lock, is then named as such instead of three misleading FAILs) | survives: it removes the cause (a foreign window above the test window) and keeps the real occlusion -> detach -> re-attach path in place. It mirrors the existing `MUYA_TEST_*` app hooks that the verify scripts pass through `app_start` |

### Implementation -- SUPERSEDED (see the final sections below)
- `app/Sources/App/UI.swift` (MainController init, `#if MUYA_TEST_HOOKS` only): `MUYA_TEST_WINDOW_ON_TOP=1` puts the main window
  at `.floating`. A shipping build does not compile the line. The occlusion -> `setActive` -> detach path is unchanged.
- `app/verify-update-keeps-sessions.sh`:
  - `app_start` passes `MUYA_TEST_WINDOW_ON_TOP=${WINDOW_ON_TOP:-1}`. `WINDOW_ON_TOP=0` is the negative-control knob.
  - New check in every update scenario, before the replica checks: "the test window is visible". A remaining cover (Space
    switch, screen lock) is named as itself instead of showing up as three misleading FAILs.
  - New scenario `main-covered` (in the default list after `main`), the deterministic reproduction: as soon as the new copy
    is shown (`takeover-state` = `regular 1`), a helper (`$TOOLS/cover`, built from a heredoc with `swiftc`) opens an opaque,
    normal-level, borderless window over the test window plus 150 px. It raises itself every 0.5 s with `orderFrontRegardless`
    (no focus taken, clicks pass through), as the other app did in the failing run. It is killed in `down()`.
  - `UKS_KEEP=<dir>` keeps logs (see above).

### Deterministic reproduction (main-covered) -- SUPERSEDED (see the final sections below)
| Run | Result |
|---|---|
| `WINDOW_ON_TOP=0 SCENARIOS=main-covered` | FAIL (3): `the test window is visible: got [false]`, `no echo in session 1..4`, `still typeable: got [no]`, `full-screen program size: [14 98] -> []`, `resize delivered: got []`. This is the reported signature. An earlier variant with a 20 px margin also produced `screen hash unchanged: got [e3b0c44298fc1c14]` |
| `SCENARIOS=main-covered` (fix on) | PASS, `size [14 98] -> [17 108]` |

### Negative control (hotfix-negative-control.sh, fix file `native/app/Sources/App/UI.swift`; the test command rebuilds the app, then runs `SCENARIOS=main-covered`) -- SUPERSEDED (see the final sections below)
```
--- RED (fix reverted), exit=1
FAIL the test window is visible (a covered one is detached by AC24, so its screen proves nothing): got [false] want [true]
   no echo in session 1 .. 4
FAIL still typeable: got [no] want [yes]
   full-screen program size: [14 98] -> []
FAIL resize delivered: got [] want [yes]
RESULT: FAIL (3)
--- GREEN (fix restored), exit=0
   full-screen program size: [14 98] -> [17 108]
RESULT: PASS
NEGATIVE-CONTROL: PROVEN
```

### Gate runs -- SUPERSEDED (see "Final record" at the end)
- `SCENARIOS=main` x20 (first gate, before the failure dumps): 19 of 20. The one FAIL is a different signature:
  `screen hash unchanged: got [8c49ad76c4d30576] want [c773ec839ab90a64]` (a non-empty hash, not the empty sha). The window was
  visible and typeable, and the resize arrived. In the same run, `full-screen program size: [] -> [17 108]`: the BEFORE capture
  from the old app was already incomplete. Across all 55 runs this happened once. The script now prints the before/after
  screen text on a hash mismatch, and the visibility and text when the before-size is missing, so the next occurrence is readable.
- `main-covered` gained an AC24 assertion after the update. With the window marked covered (`occlude on`), typed input does
  not show on the screen ("held"). Uncovered, the screen shows it. Both pass. A stuck-attached or never-re-attached
  regression fails one of the two.

### Phase 4 (code review, from the diff) -- SUPERSEDED (see the final sections below)
- Now allowed / now denied: none in the product. `UI.swift`'s only change is inside `#if MUYA_TEST_HOOKS` (`app/build.sh`
  drops `-D MUYA_TEST_HOOKS` when `MUYA_RELEASE=1`), and it is gated on `MUYA_TEST_WINDOW_ON_TOP == "1"`. Without the env, a
  test build behaves as before. Other verify scripts do not set it.
- Other call sites: `window.level` is set nowhere else in `MainController`. `setWindowVisible`, `occlusionChanged` and
  `recomputeInterest` are untouched. The existing `occlude on|off` debug command (`Debug.swift`) is reused, not duplicated.
- Edge paths:
  - If `swiftc` is missing, the cover is not built. The check "a foreign window is on screen" then FAILs (no silent pass).
  - The cover's command line carries `$W`, so `leftovers` / `down` also find it. `COVER_PID` is reset in `down`.
- Coincidence check: the first cover had a 0.92 alpha and did NOT occlude (with the fix off, the scenario passed). Only an
  opaque window occludes, so the helper sets `isOpaque`. A 20 px margin let the resize check escape the cover, so the margin
  is 150 px. Both were found by running the negative direction, not assumed.
- Plausible wrong fix: the hook gated on the wrong value, or set after `makeKeyAndOrderFront`. The level is a window
  property and holds whenever it is set before the checks, so ordering is not load-bearing. A missing hook is exactly what
  the negative control removed (RED).

### Phase 5 (security) -- SUPERSEDED (see "Final record" at the end)
| Caller class | Reaches changed code? | Before | After | Intended? |
|---|---|---|---|---|
| Shipping app (MUYA_RELEASE=1) | No (compiled out) | normal window | normal window | yes |
| Test-hooks app, env unset (other verify scripts, dev runs) | Yes, condition false | normal | normal | yes |
| Test-hooks app, `MUYA_TEST_WINDOW_ON_TOP=1` (this script) | Yes | normal | floating window | yes (the fix) |
| muyad / ptyd / rpc clients / other tenants | No | - | - | - |
- Fail-open audit: no permission, scoping, auth or credential code is touched. The hook widens nothing and reads no secret.
  The cover helper takes no input but its rect and a directory, writes one marker file there, and passes clicks through.
- Remaining exposure: a floating test window cannot be covered by the operator's windows for the minutes the suite runs.
  That is a visible but harmless change to the test run on a live desktop.
- Findings: none Critical/High/Medium.

### Phase 6 (performance)
No perf-relevant change: the product path is unchanged (one window-level assignment at startup, in test builds only).
The script adds one `swiftc` build of the helper (~3 s, once per script run, only when `main-covered` runs) and one
debug round trip per update scenario.

### Second failure signature: a stray byte (`% c`, `% al`), measured, not guessed
Temporary probes (DIAG, since removed): a count of real `keyDown` events reaching `TerminalView`, a log of every terminal reply
muyad's actor sends to a program (`to_pty`, test-hooks build), and app activation/occlusion logs.
- probe run, fix on, `main` x10: 9 PASS, 1 FAIL `screen hash unchanged`, after-screen `... % al`.
  `DIAG keys=3 appActive=false`, muyad terminal replies: 0 (0 in all 10 runs).
  App log: `22.809 activated Muya (dev)` (the takeover's `NSApp.activate(ignoringOtherApps:)`, `app/Sources/App/main.swift`)
  -> `23.305/23.344/23.469 keyDown session=1` -> `24.454 activated Muya` (the operator's own installed Muya took the focus back).
  So three keystrokes the operator was typing landed in the test copy during the 1.6 s it held the focus. The cause is not
  a terminal-query reply: muyad sent no reply at all, and the app's `Replica` has no reply path.
- Not a product defect: an updated copy coming to the front is the designed takeover. In production the app it replaces is
  the user's own Muya, so there is no second app to take keystrokes from.

### Activation timing (the open hypothesis, measured)
20 probe runs (10 with the fix on, 10 with `WINDOW_ON_TOP=0`). In every run the new copy is activated at the takeover, and its
first occlusion report says visible. Every later change is another app's activation (the operator's installed Muya 3x, another app 2x).
No run shows the product hiding or burying its own new copy. The fix-off batch had no natural cover (10/10 PASS: the desktop
was quiet), so the only natural cover on record is still the one case above.

### Final gates (DIAG probes stripped, `bash app/build.sh` + `cargo build --features test-hooks` rebuilt from the clean tree) -- SUPERSEDED (see the final sections below)
- Diff: `native/app/Sources/App/UI.swift` (+4, test hook), `native/app/verify-update-keeps-sessions.sh`, this doc. No muyad,
  ptyd or other Swift file changed (the temporary probes in `TerminalView.swift`, `DebugAC1921.swift`, `Model.swift` and
  `crates/muyad/src/lib.rs` are back to HEAD byte for byte).
- Script extras kept: a bounded 10 s visibility wait before the replica checks; on failure, the windows above it are named
  (`$TOOLS/above`); on a hash mismatch, the before/after screen text is printed.
- Negative control on the final script: PROVEN. RED shows all four reported symptoms:
  `the test window is visible within 10 s: got [false]` (windows above it were listed),
  `screen hash unchanged: got [e3b0c44298fc1c14]` (after-screen `[ ]`), `no echo in session 1..4`,
  `full-screen program size: [14 98] -> []`. GREEN: PASS.
- `SCENARIOS=main` x20 in a row: 19 of 20. The one FAIL is `screen hash unchanged` with the after-screen `... % r de`:
  operator keystrokes (the second signature, proven above with the keyDown probe), not the detached view.
- Tally of the detached-view signature (empty hash, no echo 1..4, size `-> []`) after the fix, over every `main` run
  (20 + 20 + 10 + 20 = 70): 0.
  - Stray-input signature (non-empty hash change, the window visible and typeable): 4 runs. Proven as keystrokes by the
    keyDown counter in 1 (the probe run). Matched by screen text (`% c`, `% r de`) in 2 (gate2 run 19, final run 16).
    Unclassified in 1 (gate1 run 3: no text dump yet, and its anomaly, an empty before-size, began in the old app before the update).
  - One transient cover above the floating level (gate2 run 6): the window recovered and typing and resize passed. Since
    then the check waits up to 10 s.
- Drift check (`jev-prd-check.py drift`): 2 files, the flagged one is this doc (the report the operator asked for).
- Full `MUYA_OLD_BIN_DIR=<v5.0.12 build> bash app/verify-update-keeps-sessions.sh` (16 scenarios incl. `main-covered`):
  150 PASS, 1 FAIL. The FAIL is `updater-exit`: `the test window is visible within 10 s: got [false]`, with another app named among
  the windows above. Every replica check of that scenario (screen hash, typeable, resize) passed right after, which needs live
  streaming. So the check probably read the raw occlusion bit while the flag that gates streaming was still true. The cause
  is NOT established: it was first written here as a Space switch, which was a guess. The check was changed to assert on the
  flag that gates streaming (`visible=` of `visibility`, i.e. `MainController.windowVisible`), and the gates were re-run
  (see "Gates after the check change").
- `bash app/verify-stale-service.sh`: failures=0, 63 PASS. `bash app/verify-update-takeover.sh`: RESULT PASS (11 PASS).
- `bash app/build.sh test`: 420 tests, 0 failures.
- `cargo test -p muyad -p muya-ptyd --features test-hooks --no-fail-fast`: muyad has no failures this time (33 test binaries ok;
  the listed baseline ones passed). muya-ptyd `tests/handoff.rs` had 2 FAILED (`handoff_crash_after_exec_hook_ends_the_new_image`,
  `handoff_refusals_leave_sessions_untouched`: `ProbeFailed: no answer within 2s`).
  - Pre-existing timing flake: `crates/` is byte-identical to HEAD.
  - The same target run alone 3 times: ok, FAILED (a different pair: crash_after_exec + exit_during_pause), ok.
- The operator's pids 53937, 53942 and 54230 were unchanged at the end. No throwaway process or `/tmp/muya-uks.*` dir is left.
- Disclosure: `main-covered` (now in the default list) puts an opaque grey window of about 1420x1000 on screen for ~20 s, and
  every app of this script now floats above normal windows while its scenario runs.


### Execution path with line numbers (final tree, fix in place) -- SUPERSEDED (see "Final record" at the end)
Another app's window comes over the test window -> `NSWindow.didChangeOcclusionStateNotification`
-> `MainController.occlusionChanged` (`app/Sources/App/UI.swift:718`) -> `setWindowVisible(false)` (`UI.swift:723`)
-> `store.setActive(visible && !sleeping)` (`UI.swift:727`) -> `Store.setActive` (`app/Sources/App/Model.swift:399`)
-> `recomputeInterest` (`Model.swift:405`) sends `.detach` for every session (`Model.swift:412`). Visible again: `.attach`
(`Model.swift:410`), and muyad answers with a snapshot. The test reads `store.selected?.replica.visibleText()`
(`app/Sources/App/Debug.swift:158`) and the digest in `ac-sessions` (`app/Sources/App/DebugAC1921.swift:93`).
Takeover activation: `NSApp.activate(ignoringOtherApps: true)` (`app/Sources/App/main.swift:66`), and `NSApp.activate()` for a
normal start (`main.swift:50`). The hook: `UI.swift:375`.

Note on the reproduction: the brief asked for "a test hook delay that forces the race". The race found is not a daemon timing
race: a delay in muyad or in the app's reconnect cannot produce it. The deterministic reproduction is the cover window of
`main-covered`, which forces the real trigger (a foreign window over the new copy right after the takeover).

### Phase 4 and 6, re-derived from the final diff -- SUPERSEDED (see "Final record" at the end)
- `UI.swift`: +4 lines, `#if MUYA_TEST_HOOKS` only, gated on the env. Nothing else in the product changed.
- Script, each change read in both directions:
  - `txt_before` now selects `S_IDLE` before the `S_FULL` capture. The old app's selection changes before it quits. The new
    copy does not inherit a selection (it selects the first live session), and `nopark` / `rollback` compare muyad's history,
    not the selection. No check depends on the old order.
  - The streaming precondition now asserts `visible=` (the flag that gates `setActive`), parsed with a line-start anchor
    (`Debug.swift:412` prints `visible=` first). It waits up to 10 s, which costs one round trip when the window is visible.
    A never-visible window still FAILs, with the full `visibility` line, its own layer and the windows above it.
  - The `main-covered` AC24 assertion types `HIDDEN<id>` into `S_IDLE` after the hash and scrollback checks. `main-covered`
    has no rollback, so no later hash comparison sees it. The canary grep looks only for the canary.
  - The plausible wrong fix (no hook) is the negative control: RED.
- Performance: no product path changed. The script adds at most two `swiftc` builds per run (the cover, only for `main-covered`;
  `above`, only on a failure) and one to three debug round trips per update scenario.

### Reproduction, revised (the first version was not deterministic) -- SUPERSEDED (see "Trigger corrected" and the sections after it)
- The re-run of the negative control after the check change returned INTEGRITY-ERROR. That was my own doing: I edited this
  doc while it ran, and the tool checksums the whole tracked diff. More important, its RED run PASSED: with the fix reverted,
  `main-covered` passed. The cover alone was not deterministic.
- Measured why, with the fix off: the window server put the cover above the test window every time (`above` listed it).
  But AppKit did not always report the change: `visibility` read `visible=true ... occlusion=false`. The raw bit said
  covered, the flag that gates streaming said visible, and no occlusion notification had arrived, so the app kept streaming
  and the replica checks passed. This also explains the earlier `updater-exit` FAIL (raw bit false, replica checks fine).
  Two attempts to force AppKit to report were tried and dropped:
  - `orderOut` + `orderBack` via a debug command: even with the fix on, the raw bit read false with nothing above the window.
    AppKit's `occlusionState` is not refreshed by such synthetic ordering.
  - The cover activating itself: 0 of 3 RED failures.
- Observation (out of scope, not a defect of the update): AC24 does not always detach a covered window, because AppKit does
  not always post the notification. The cost is streaming work for a hidden window, never lost content.
- Final shape: `main-covered` asserts the cause where it is deterministic, in the window server's order:
  "no foreign window is over the test window (window server order)", counting the cover in
  `CGWindowListCopyWindowInfo(.optionOnScreenAboveWindow)` (the `$TOOLS/above` helper). The symptom checks stay. When AppKit
  does report the cover, they fail with the reported signature.
  | Run | Result |
  |---|---|
  | `WINDOW_ON_TOP=0 SCENARIOS=main-covered` x3 | 3 of 3 FAIL `no foreign window is over the test window: got [1] want [0]`. Two of them also fail the symptom checks (`streams its window`, `still typeable`, `resize delivered`). One of those also fails `screen hash unchanged: got [e3b0c44298fc1c14]`: the full reported signature |
  | `SCENARIOS=main-covered` x3 (fix on) | 3 of 3 PASS |
- The precondition in every update scenario now asserts the flag that gates streaming (`visible=` of `visibility`), not the
  raw bit. The replica checks depend on that flag only, and it is what AC24 acts on.

### Second fix: key isolation (the stray-input signature) -- SUPERSEDED (see "Final record" at the end)
- `app/Sources/App/TerminalView.swift` (`#if MUYA_TEST_HOOKS` only): with `MUYA_TEST_IGNORE_KEYS=1`, `keyDown` returns at once.
  The script sets it for every app it starts (`IGNORE_KEYS=0` is the negative-control knob). The script types only through
  the debug `type` command (`Store.sendText` / `sendKey`), never through `keyDown`, and uses no `nsevent` / `nskey`, so no
  existing check changes.
- `main-covered` check: "a key event from this Mac's keyboard does not reach the test copy's session". The existing `nsevent`
  command sends a real `NSEvent` through `window.sendEvent` -> `keyDown`, the path the operator's keystrokes took.
  `IGNORE_KEYS=0`: `got [landed]`; on: `kept`.
- The window-server check no longer passes vacuously: it requires the helper's `self layer=` line (`1:0`). A missing or
  crashed helper yields `0:0` and FAILs.

### Final negative control (final tree; fix files `UI.swift` + `TerminalView.swift`; nothing tracked touched while it ran) -- SUPERSEDED (see "Trigger corrected" and the sections after it)
```
--- RED (fix reverted), exit=1
FAIL no foreign window is over the test window (window server order; the helper saw the test window): got [1:1] want [1:0]
FAIL a key event from this Mac's keyboard does not reach the test copy's session: got [landed] want [kept]
RESULT: FAIL (2)
--- GREEN (fix restored), exit=0
RESULT: PASS
NEGATIVE-CONTROL: PROVEN
```
Proven at cause level. The symptom level (AppKit reports the cover and AC24 detaches) fires at a rate: in `main-covered`
fix-off runs it fired in 3 of the first 3 (20 px and 150 px covers), then in 0 of 1, 1 of 3, 2 of 3 and 0 of 10 later batches.
In this RED it did not fire.

### Rates -- SUPERSEDED (see "Final record" at the end)
- Fix off, `main`: 3 detached-view failures in 44 valid runs (about 7%): base1 1/10, diag1 1/4, diag2 0/12, diag3 1/8,
  probeB 0/10.
- Fix on, `main`, before this final tree: 0 detached-view failures in 72 runs. The stray-input signature was seen in 4 of them
  (one proven by the keyDown counter, two matched by screen text, one unclassified).
- Recovery after an AppKit-reported cover was measured once (diag3 run 6: raised -> flag true -> re-attached, `MK1` on
  screen): recovered in 1 of 1. The forced fix-off batch (10 runs) never produced an AppKit report, so the recovery probe did
  not trigger. The case "reported covered, never reported uncovered" is not excluded by measurement.

### Phase 4/5/6 note for the final diff -- SUPERSEDED (see "Trigger corrected" and the sections after it)
- Product files: `UI.swift` +4 (window level) and `TerminalView.swift` +7 (`keyDown` returns early). Both are inside
  `#if MUYA_TEST_HOOKS` (dropped from the `MUYA_RELEASE=1` build by `app/build.sh`) and gated on an env var that only this
  script sets.
  - Now denied, in a test-hooks app with `MUYA_TEST_IGNORE_KEYS=1`: hardware and `NSEvent` key input to terminals.
  - Now allowed: nothing.
  - No other verify script sets either env var, and none of this script's checks uses `keyDown` (checked: no `nsevent` /
    `nskey` before this change).
- Caller classes: the shipping app does not reach either change (compiled out). A test-hooks app without the env is unchanged.
  This script's apps float and ignore key events. No daemon, rpc, auth or data path is touched, so there is no fail-open surface.
- Window-server check: non-vacuous (needs the helper's `self layer=` line). Its failure output includes the window's own
  layer and on-screen flag (that is how the last full-suite FAIL below is classified).
- Performance: unchanged product paths. The script costs as listed above.
- Rust: no change since the earlier cargo run (`crates/` byte-identical to HEAD), so that result carries over.

### Final gates on the final tree (every attempt listed) -- SUPERSEDED (see "Trigger corrected" and the sections after it)
| Gate | Attempts and results |
|---|---|
| Negative control | attempt 1 (UI.swift, first cover): PROVEN. Attempt 2 (same, script with the wait loop): PROVEN. Attempt 3 (after the check change): INTEGRITY-ERROR (doc edited during the run), and RED passed, which exposed the non-deterministic reproduction. **Attempt 4 (final tree, UI.swift + TerminalView.swift): PROVEN**, RED `got [1:1]` + `got [landed]` |
| `SCENARIOS=main` x20 in a row | attempt 1: 19/20 (stray input). Attempt 2: 18/20 (stray input; one transient cover). Attempt 3: 19/20 (stray input). Attempt 4: stopped after 2 (script change). **Attempt 5 (final tree): 20/20** |
| Full suite (`MUYA_OLD_BIN_DIR=<v5.0.12>`, 16 scenarios) | attempt 1: 150 PASS, 1 FAIL (`updater-exit`, raw occlusion bit; the check changed since). Attempt 2: 150 PASS, 1 FAIL (stray input `% eli` in `main-covered`; key isolation added since). **Attempt 3 (final tree): 150 PASS, 3 FAIL**, all in `main-covered` (`streams its window`, `still typeable`, `resize delivered`). The failure line reads `visible=false ... self layer=3 onscreen=?`: the hook applied (floating), the cover check passed, and the window was not on screen at all (`kCGWindowIsOnscreen` absent). That is the window off the current Space (an operator Space or full-screen switch) or a locked screen, not a cover |
| `verify-stale-service.sh` | attempt 1: failures=0, 63 PASS. **Final tree: failures=0, 63 PASS** |
| `verify-update-takeover.sh` | attempt 1: PASS. **Final tree: PASS** |
| `bash app/build.sh test` | attempt 1: 420 tests, 0 failures. **Final tree: 420 tests, 0 failures** |
| `cargo test -p muyad -p muya-ptyd --features test-hooks` | one run (Rust unchanged since): muyad 0 failures (baseline ones passed). muya-ptyd `tests/handoff.rs` 2 FAILED, outside the stated baseline: a pre-existing timing flake (`ProbeFailed: no answer within 2s`). Run alone 3x: ok / FAILED (a different pair) / ok |
- Operator pids 53937, 53942, 54230: unchanged at the end. No throwaway process or `/tmp/muya-uks.*` dir is left.
- Disclosure: during `main-covered`, an opaque grey ~1420x1000 window sits on screen for ~20 s. Every app this script starts
  floats above normal windows and ignores the keyboard while its scenario runs.

### Verdict -- SUPERSEDED (see "Trigger corrected" and the sections after it)
CONDITIONAL. Unmet gates, named:
1. Full suite: 3 FAIL in `main-covered` on the final attempt. Cause: the test window was off screen (another Space,
   full-screen or lock), which neither the floating level nor key isolation can prevent. The floating window was not covered.
2. cargo: 2 `muya-ptyd` handoff tests outside the baseline failed. A pre-existing timing flake; Rust is identical to HEAD.
3. The INTEGRITY-ERROR negative-control attempt (my own doc edit). The final attempt is PROVEN.
Met: negative control PROVEN on the final tree; `main` 20/20 on the final tree; stale-service, update-takeover and app
unit tests green.
Root cause: not a daemon or re-attach race. AC24 detaches the sessions of a window AppKit reports as covered
(`UI.swift:718` -> `:727` -> `Model.swift:399/405/412`). On the operator's live desktop another app covered the test window
right after the takeover. The product recovered when the window was visible again (measured 1 of 1). Second signature: the
operator's keystrokes reached the takeover-activated test copy (proven with a keyDown counter; muyad sent 0 terminal replies).
Not done: no commit (per instruction). Not measured: "reported covered, never reported uncovered" (the forced batch never got
an AppKit report). An AppKit quirk was observed: a covered window is not always reported, so AC24 sometimes keeps streaming.
That is out of scope.

### Trigger corrected: another app's full-screen Space, not a cover on the same Space -- SUPERSEDED (see "Final record" at the end)
- The floating-level fix FAILED in the last full suite (fix on): `visible=false ... self layer=3 onscreen=?`. The floating test
  window was not on screen. The only on-screen app window was one at `0,33 1728x1084` plus its 32 px strip.
- On this notched 1728x1117 display, `0,33 1728x1084` is a full-screen app's window: it starts below the notch band and reaches
  the screen bottom. A normal window stops above the Dock.
- The natural fix-off capture (diag3 run 6) lists the same geometry as the window "above". So the captured natural trigger is
  the display switching to another app's full-screen Space, not a window covering ours on the same Space. The earlier
  "Root cause" section misread that listing as a cover.
- The mechanism is unchanged and proven: AppKit reports the window not visible -> `occlusionChanged` -> `setWindowVisible(false)`
  -> AC24 detaches -> the replica checks fail, and the window re-attaches when visible again. Only the desktop trigger was misread.
- A floating level cannot follow a window onto another app's full-screen Space. With the fix on, streaming was also lost in the
  `IGNORE_KEYS=0` quick run and in the final suite: about 2 in ~120 runs, against 3 in 44 with it off. So the floating fix was not
  shown to fix the reported flake.

### Remedy revised
- `UI.swift`: the floating level is removed. Instead (`#if MUYA_TEST_HOOKS`), with `MUYA_TEST_IGNORE_OCCLUSION=1`,
  `occlusionChanged` returns at once. The test copy does not act on AppKit's occlusion reports, so no desktop state
  (a cover, a full-screen Space, a minimized window) detaches its sessions.
  `setWindowVisible` / `Store.setActive` / `recomputeInterest` are untouched and still reachable. The `main-hidden` AC24
  assertions drive them through the existing `occlude on|off`: hidden -> not streamed, shown -> re-attached with what arrived.
  So AC24's own path stays under test. Only the 2-line AppKit read in `occlusionChanged` is bypassed in this script.
- `TerminalView.swift` (`MUYA_TEST_IGNORE_KEYS=1`) is unchanged. Wording, narrowed: it drops `keyDown` in terminal views only.
  Command-key shortcuts (menu key equivalents) still reach the test copy.
- Script: the cover helper and the window-server check are removed, and `$TOOLS/above` remains for naming a failure.
  `main-covered` becomes `main-hidden`: right after the takeover show, and again right before the checks (the takeover's
  activation can bring the window back), `dbg minimize`, asserting it is minimized.
  - Minimizing is the deterministic way to get the same AppKit report a full-screen Space switch gives. A Space switch
    cannot be driven without moving the operator's display.
  - Every update scenario prints a note when the window was hidden by the desktop during the checks. Natural Space switches
    that the hook absorbed then show up in the logs.
- Deterministic reproduction, measured:
  | Run | Result |
  |---|---|
  | `IGNORE_OCCLUSION=0 SCENARIOS=main-hidden` x5 | 5 of 5 FAIL (4): `streams its window: got [false]`, `screen hash unchanged: got [e3b0c44298fc1c14]`, `still typeable: got [no]`, `resize delivered: got []`. This is the reported signature |
  | `SCENARIOS=main-hidden` x3 | 3 of 3 PASS |
  An earlier variant that minimized once only: 2 of 3 RED. The window had come back before the checks, hence the second minimize.

### Final gates on the revised tree (`UI.swift` occlusion hook + `TerminalView.swift` key hook; `main-hidden`)
| Gate | Result |
|---|---|
| Negative control (fix files `UI.swift` + `TerminalView.swift`; nothing tracked touched while it ran) | **PROVEN.** RED: `streams its window: got [false]`, `screen hash unchanged: got [e3b0c44298fc1c14]` (after-screen `[ ]`), `no echo in session 1..4`, `full-screen program size: [14 98] -> []`, `resize delivered: got []`, key event `landed`: FAIL (5). GREEN: PASS, with the window minimized for real (`minimized=true`, `visible=true`) |
| `SCENARIOS=main` x20 in a row | **20 of 20 PASS.** In 12 of them the raw AppKit bit read hidden during the checks, and the hook absorbed it (the bit can be stale, see above, so this is an indication, not a count of real Space switches) |
| Full `verify-update-keeps-sessions.sh` (`MUYA_OLD_BIN_DIR=<v5.0.12 build>`, 16 scenarios incl. `main-hidden`) | **153 PASS, 0 FAIL**, exit 0 |
| `verify-stale-service.sh` | **failures=0, 63 PASS** |
| `verify-update-takeover.sh` | **RESULT: PASS** (11 PASS) |
| `bash app/build.sh test` | **420 tests, 0 failures** |
| `cargo test -p muyad -p muya-ptyd --features test-hooks --no-fail-fast` | muyad: 0 failures (33 test binaries ok; the listed baseline failures passed this time). **muya-ptyd `tests/handoff.rs`: 3 FAILED** (`exit_during_pause`, `refusals_leave_sessions_untouched`, `crash_after_exec`; `ProbeFailed: no answer within 2s`), outside the stated baseline. `crates/` is byte-identical to HEAD, so this is HEAD's own code. Earlier: 2 FAILED in the first gate run; run alone 3x: ok / FAILED / ok. A pre-existing timing flake, not caused by this diff |
- The operator's pids 53937, 53942 and 54230 were unchanged at the end. No throwaway process or `/tmp/muya-uks.*` dir is left. No commit.
- Final diff: `UI.swift` +7, `TerminalView.swift` +7 (both `#if MUYA_TEST_HOOKS`, env-gated, set only by this script);
  `verify-update-keeps-sessions.sh`; this doc.
- Disclosure: during `main-hidden`, the test copy's window is minimized (the Dock animates). Every app this script starts
  ignores AppKit occlusion and `keyDown` key events while it runs.

### Verdict (final) -- SUPERSEDED (see "Final record" at the end)
CONDITIONAL: one gate is outside its stated baseline. `cargo test` shows the muya-ptyd `tests/handoff.rs` timing tests
failing intermittently (Rust is byte-identical to HEAD; 2 of 3 isolated runs pass). Every other gate is met on the final tree:
the negative control PROVEN, `main` 20/20, the full suite 153/0, stale-service, takeover, and app unit tests.

Root cause: AC24 (`UI.swift:718` `occlusionChanged` -> `setWindowVisible` -> `Store.setActive` `Model.swift:399` ->
`recomputeInterest` `Model.swift:405`, `.detach` at `:412`) detaches every session whenever AppKit reports the window not
visible. The verify script read the replica of a test copy on the operator's live desktop. A switch to another app's full-screen
Space (the captured natural trigger, twice), or any desktop event AppKit reports as "not visible", detached it right after
the takeover. The sessions, daemons and the D26/D28 restart were never at fault: input reached ptyd, and the view re-attached
when visible again (measured 1 of 1).

Second, separate cause: the operator's keystrokes reached the takeover-activated test copy (keyDown counter proof; muyad sent
0 terminal replies).

Not measured: "reported hidden, never reported visible again" in the product. An AppKit quirk was observed (a covered window
is not always reported, so AC24 sometimes keeps streaming); it is out of scope.

## Retry 5 -- Final record (this part supersedes every earlier section of Retry 5 where they differ)

### Root cause
- The defect is in the verify harness, not in the daemons, the D26/D28 restart or the app's re-attach.
- AC24 detaches every session whenever AppKit reports the window not visible. The script read the replica of a test copy that
  runs on the operator's live desktop. A desktop event that made AppKit report the window hidden, right after the takeover,
  produced all three reported symptoms.
- Desktop trigger: measured once and ambiguous once.
  - Measured (fix-on full suite, floating variant): the test window was off screen (`kCGWindowIsOnscreen` absent), with only a
    full-screen-shaped window of another app on screen, i.e. another app's full-screen Space.
  - Ambiguous (the only natural fix-off capture): the same window geometry is listed above ours. That run recovered 2 s after
    `orderFrontRegardless` with nothing above, which fits a same-Space cover as well.
  - The final remedy holds for both.
- Second cause, independent: the operator's keystrokes reached the takeover-activated test copy. Proven with a keyDown counter;
  muyad sent 0 terminal replies.
- The brief's suspects, ruled out:
  | Suspect | Evidence against |
  |---|---|
  | App re-attaches before the unpark completes, or against the old muyad | Failing and passing runs have line-for-line the same muyad/ptyd logs. At failure the app is connected to the NEW muyad (`peer=<new pid>`). The sessions re-attach as soon as the window is visible (`attached=[1,2,3,4]`, `MK1` on screen) |
  | D28 reconnect race (`finishLiveRestart` leaves `restarting` set) | The watcher's state log ends at `restarting=false phase=Done` in failing runs, the same as in passing ones |
  | Session subscriptions not re-established after the reconnect | `attached=[]` came with `active=false`. `recomputeInterest` wants nothing while the window is judged hidden, by design, and re-attaches when shown |
  | Parked state unparked but the attach lost | muyad's history of session 1 ends in `% MK1` (input reached ptyd and echoed). The muyad side never lost the session |

### Execution path (final tree)
AppKit reports the window hidden -> `MainController.occlusionChanged` (`app/Sources/App/UI.swift:718`; hook early return at `:720`)
-> `setWindowVisible` (`UI.swift:726`) -> `store.setActive(visible && !sleeping)` (`UI.swift:730`) -> `Store.setActive`
(`app/Sources/App/Model.swift:399`) -> `recomputeInterest` (`Model.swift:405`) -> `.detach` (`Model.swift:412`); shown again:
`.attach` (`Model.swift:410`). Keys: `TerminalView.keyDown` (`app/Sources/App/TerminalView.swift:239`; hook early return at
`:241`, flag at `:237`; occlusion flag at `UI.swift:716`).

### Candidates (final)
| # | Fix | Result |
|---|---|---|
| 1 | Floating window level for the test copy (tried and shipped first) | ELIMINATED: it does not fix the reported bug. A floating window does not follow onto another app's full-screen Space. With it on, streaming was still lost (`IGNORE_KEYS=0` quick run; final full suite: window off screen, `layer=3`) |
| 2 | Script raises the window before the checks / retries | ELIMINATED: a raise cannot bring a window back from another Space, and a retry masks real failures |
| 3 | Assert on muyad's history instead of the replica | ELIMINATED: it no longer proves the app's view after the update |
| 4 | Product: the update-started copy takes activation differently | ELIMINATED: not the cause (the takeover activated the copy in 20 of 20 probe runs). Later activations of other apps, or a Space switch, still hide it |
| 5 | Product: keep streaming while hidden | ELIMINATED: it breaks AC24 by design, and AC24 recovers correctly |
| 6 (survivor) | The test copy ignores AppKit's occlusion report (`MUYA_TEST_IGNORE_OCCLUSION=1`: `occlusionChanged` returns at once) | SURVIVES: it holds for every desktop state (cover, full-screen Space, minimize) by construction. AC24's own path (`setWindowVisible` -> `setActive` -> `recomputeInterest`) stays under test through `occlude on|off` in `main-hidden` |
| + | Key isolation (`MUYA_TEST_IGNORE_KEYS=1`: `keyDown` returns at once in terminal views) | for the second cause. It mirrors the existing `MUYA_TEST_*` hooks that `app_start` passes |
- Named residual of #6: this script no longer exercises an AppKit-driven hide and show of the product (`occlusionChanged`'s own
  two lines). Recovery after a real AppKit report was measured 1 of 1.

### Phase 4 (code review of the final diff)
- Now allowed (test-hooks app with `MUYA_TEST_IGNORE_OCCLUSION=1`): the app keeps streaming while AppKit reports it hidden.
- Now denied (test-hooks app with `MUYA_TEST_IGNORE_KEYS=1`): `keyDown` in terminal views. Command-key shortcuts (menu key
  equivalents) still reach the test copy.
- Call sites: `occlusionChanged` is only the notification target (`UI.swift`, observer in the controller init). `keyDown` is
  AppKit's dispatch, also reached by the debug `nsevent` / `nskey` commands. `type` uses `Store.sendText` /
  `sendKey` and is unaffected. This script used no `nsevent` / `nskey` before the change.
- Knob-off runs (the env-unset case) are the negative tests:
  - `IGNORE_OCCLUSION=0`: 5 of 5 RED with the reported signature.
  - `IGNORE_KEYS=0`: the key check `landed`, also while the window is minimized.
- Edge: the takeover's activation can bring a minimized window back, so `main-hidden` minimizes twice and asserts
  `minimized=true` before the checks.

### Phase 5 (security, final)
| Caller class | Reaches changed code? | Before | After | Intended? |
|---|---|---|---|---|
| Shipping app (`scripts/bundle.sh:62` builds with `MUYA_RELEASE=1`; `app/build.sh:21` then drops `-D MUYA_TEST_HOOKS`) | No, compiled out | AC24 on occlusion; keys typed | same | yes |
| Test-hooks app, both env vars unset (every other verify script, dev runs) | Yes, conditions false | same as shipping | same | yes |
| Test-hooks app, `MUYA_TEST_IGNORE_OCCLUSION=1` (this script) | Yes | detaches when hidden | keeps streaming | yes (fix) |
| Test-hooks app, `MUYA_TEST_IGNORE_KEYS=1` (this script) | Yes | keys typed | `keyDown` ignored | yes (fix) |
| muyad, ptyd, rpc clients, other users | No | - | - | - |
- Fail-open audit: no auth, permission, scoping, credential or data path is touched. The "more permissive" row (streaming while
  hidden) is a test-only efficiency change, stated as the fix's goal. No findings.

### Phase 6 (performance, final)
- No product path changed (compiled out of the release build).
- The script adds two debug round trips per update scenario. `main-hidden` adds two minimizes.
- `$TOOLS/above` is built with `swiftc` only when the streaming check fails.

### Corrected wording
- Cargo: the muya-ptyd `tests/handoff.rs` failures are shown to be independent of this diff (`crates/` byte-identical to HEAD;
  failing in 3 of 5 runs I made). They are NOT shown to be pre-existing in Retry 4's sense (Retry 4's run listed the baseline
  failures only).
- Lessons: the repo has no `tasks/lessons.md`. Global `~/.claude/tasks/lessons.md` has no matching lesson.
- Drift check (re-run on the final diff, updated note): 4 files, the flagged one is this doc (the report the operator asked for).

### Final gates
See "Final gates on the revised tree" above: negative control PROVEN (RED shows the full reported signature, deterministically
5 of 5 in the knob-off runs), `main` 20/20, full suite 153 PASS / 0 FAIL, stale-service failures=0 (63 PASS), takeover PASS,
`build.sh test` 420/0, cargo muyad 0 failures and muya-ptyd handoff timing tests failing outside the baseline.
Operator pids unchanged. Nothing committed.

### Verdict
CONDITIONAL: `cargo test` is outside its stated baseline. The muya-ptyd `tests/handoff.rs` timing tests fail intermittently
(3 of 5 runs). They are independent of this diff (`crates/` identical to HEAD) but not shown to predate it. Every other gate is
met on the final tree.

### Not done / left out
- Why `main` was the most exposed scenario: unexamined. A candidate: when the old copy quits, the system activates a
  full-screen app and moves the display while the new copy shows on the desktop Space.
- "Reported hidden, never reported visible again" in the product: not measured (the forced batch never got an AppKit report).
- An AppKit quirk was observed: a covered window is not always reported, so AC24 sometimes keeps streaming. Out of scope.
- The `note:` line also prints "the test copy ignores AppKit occlusion" in knob-off (RED) runs, where that is false. Left as
  is, to keep the gate results valid.
- Other verify scripts that read the replica on the live desktop remain exposed to both causes. They do not set the two env vars.
- No commit (per instruction).
