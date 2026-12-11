## Retry 0

Phase fa-1 (daemon and wire half, Rust only). Checkpoint aa59513. Model: claude-sonnet-5-5.

| AC | Status | Evidence |
|---|---|---|
| AC1 | done | `muya-proto` test `folder_probe_pair_needs_minor_5_and_has_stable_shapes` |
| AC2 | done | `muya-ptyd` tests/folder_probe.rs `blocked_probe_keeps_the_daemon_responsive_and_the_result_follows_the_release` |
| AC3 | done | `muya-peer` `classifier_maps_errno_to_status` |
| AC4 | done | `muya-peer` `gate_skips_outside_a_real_install_and_calls_once_inside` (0 and 1 calls) |
| AC5 | done | ptyd `unknown_folders_and_the_muyactl_role_are_refused`; muyad `folder_probe_rpc_validates_input_and_is_app_only` |
| AC6 | done | muyad `a_ptyd_below_minor_5_is_unavailable_and_gets_no_frame` |
| AC20 | done | ptyd `upgrade_and_handoff_interrupt_a_pending_probe_first` |
| AC23 | done | `muya-proto` `every_1_4_control_serializes_byte_identically` (fixture tests/fixtures/golden_1_4.jsonl, generated from 1.4 code before the enum change; 40 frames) |
| AC24 | done | ptyd `the_result_goes_only_to_the_requester_and_never_to_a_1_4_connection` |
| AC25 | done | muyad `folder_probe_rpc_completes_on_the_result_frame_and_never_swallows_a_later_reply` |
| AC26 | done | muyad (app-only, no frame) + ptyd (Muyactl refused) tests above |
| AC27 | done | `muya-peer` `inert_prober_...`, ptyd and muyad `the_default_prober_is_inert_in_a_test_build_and_an_injected_one_is_called` |
| AC30 | done | `muya-peer` `deadline_interrupts_and_a_joined_request_does_not_block` |
| AC36 | done | docs/SYSTEM.md §15.2: `Protocol version today: **1.5**` grep 1, `folder_access.probe` grep 1 |

Test runs: `cargo test -p muya-proto` 20 pass; `-p muya-peer` 18 pass; `-p muya-ptyd` all pass; `-p muyad` 264 pass, 2 fail, both pre-existing and unrelated: `handoff_link_verifies_ptyd_peer_g_ledger` (ledger has no 5.0.15 entry yet, a release-time item) and `sidecar_talks_to_the_broker_in_muyad` (tools/list snapshot differs).

### Deviations and decisions
- Existing tests edited because the PRD bumps the minor: `hello_wire_format_is_stable` (minor 4 -> 5) and the final assert of `handoff_messages_have_stable_wire_shapes` (`PROTO_MINOR == MINOR_HANDOFF` -> `>=`).
- AC30 "injected clock": the deadline is an injected `Duration` (real clock, 300 ms in the test) instead of a fake clock.
- `unavailable` is returned as an Ok result `{process:"ptyd", status:"unavailable", bundle_id:""}`, not an RPC error, so the app can tell it from "unknown method" (which stays an RPC error).
- Result frame is idempotent per (connection, folder): a repeated request while pending gets `Ok` and no second frame. Upgrade/Handoff interrupt only when the sender is role Muyad.
- Folder/status are `String` fields on the wire (validated at the daemons; `PROBE_FOLDERS`, `PROBE_STATUSES` consts in muya-proto) so a bad name gets `BadRequest`, not a decode error.
- AC27 default-prober tests are ptyd/muyad integration tests (they run with the test-hooks feature and the real HOME) plus a peer unit test.
- docs/SYSTEM.md carried another agent's uncommitted hunk; only my §15.2 hunk was staged (git apply --cached).
- Not done here (fa-2): a test-hooks env switch letting a throwaway-stack daemon return injected statuses for AC28's positive control; skipped answers over the real wire already work by the inert default.
