# Step Output — Phase: phase-3

> This file is append-only. Each implementation/fix round adds a new `## Retry N` block. Never delete earlier retries.

---

## Retry 0

**Time:** 2026-12-10
**Subagent:** prd-run-impl
**Model (probe):** claude-sonnet-5-5

### Target ACs
AC-10, AC-12, AC-16, AC-18, AC-24, AC-26, AC-27, AC-28, AC-30, AC-31..AC-43, AC-44, AC-45, AC-46, AC-47, AC-48, AC-49, AC-51, AC-52 (status per AC below; the list is also in the dispatch).

### Changed Files
- `native/crates/muya-core/src/gateway/mod.rs`, `native/crates/muya-core/src/gateway/audit.rs` (new): `gw.record` handler, sanitizer, audit writer (UTC day files, 0700/0600, O_NOFOLLOW, 30 days / 50 MB, `spawn_blocking`, one debug-log line per outage); unit tests `audit_rotation_drops_old_and_caps_size`, `modes_and_whole_lines`, `sanitizer_keeps_only_the_whitelist`.
- `native/crates/muya-core/src/lib.rs` (+1 line), `native/crates/muya-core/src/broker.rs` (+9 lines, 0 deleted: the `gw.` branch before the config load).
- `native/crates/muya-mcp/src/audit.rs` (new: bounded sender, clientInfo capture), `native/crates/muya-mcp/src/gateway.rs` (record builder, `reply_then_record`, tests `reply_is_written_before_the_record_is_queued`, `args_summary_has_no_values`), `native/crates/muya-mcp/src/main.rs` (initialize captures the client name; the main loop audits a top-level meta-tool call after its reply is written).
- `native/crates/muya-mcp/tests/gateway.rs`: new tests `audit_record_by_case`, `audit_goes_after_the_reply_and_never_holds_it`, `direct_calls_write_no_record_and_the_three_meta_tools_one_each`; the stub grew scripted close / hold / socket-removal; one assertion of `connect_and_discovery_never_wait_on_a_silent_broker` changed (see Decisions).
- `native/crates/muyad/tests/gateway_audit.rs` (new: AC-31..34, 37, 33/35 through a real broker), `native/crates/muyad/tests/stable_copy.rs` (new: AC-46), `native/crates/muyad/handoff-ledger.txt` (+ the 5.0.14 line).
- `native/app/verify-mcp-gateway.sh`, `native/app/verify-mcp-gateway.py` (new: AC-41).
- Docs: `CLAUDE.md`, `README.md`, `docs/SYSTEM.md` (15.8), `docs/native/release.md` (Agent client connect check + evidence step), `claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md`, `claude-plugin/muya-mcp/.claude-plugin/plugin.json` (1.0.14).
- Release prep: `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` (5.0.15), `CHANGELOG.md`.

### Commits
- d304a4d: broker gw.record + audit writer (AC-31..34, 37, 38, 39)
- ec5d359: sidecar audit sender + record builder (AC-33, 35, 36, 51)
- 0dd1d43: docs, SYSTEM.md 15.8, stable-copy test (AC-46, 49, 43 docs)
- d108252: 5.0.14 ledger line (ruling 1)
- b8ab17a: 5.0.15 version bump + changelog (AC-43)
- 2343af3: verify-mcp-gateway.sh (AC-39, 40, 41)

- 8d3c394: phase-3 records (progress file `### Phase 3 records`) and this step output
- the follow-up commit that drops a dead cleanup line from `verify-mcp-gateway.sh` and records the bundle release-check run

### Concrete Check Results (summary)
- `cargo test --workspace --no-run`: PASS exit 0. `cargo test --workspace --no-fail-fast`: PASS exit 0, 1038 ok, 0 FAILED, all 982 BASE ok keys ok, no compile/abort line (the BASE failure-list key `handoff_link_verifies_ptyd_peer_g_ledger` is now ok).
- `cargo test -p muya-mcp -- --include-ignored` (oracle): PASS; `direct_parity_45` prints `45 compared, 44 reached the broker`, also with `MUYA_PARITY_SIDECAR` set to each bundle's sidecar.
- `bash native/app/verify-mcp-gateway.sh`: PASS steps 0-13 (default, and with each bundle sidecar); release-check mode PASS 0-11, SKIP 12/13; negative controls FAIL as required.
- e2e agent path (AC-10): PASS, 22/22 base labels. `verify-durable-restore.sh`: PASS, 73/73 labels.
- `verify-update-keeps-sessions.sh`: run 1 one label disagreed (`oversized input refused, not cut`), run 2 agreed 82/82; needs the architect's per-label sign-off (see Open items).
- `bash app/build.sh test`: PASS (469 tests). `bash native/tests/ac4-tools-list.sh`: PASS. AC-7 counts 2 / 0 / 0. Search 500 release test: PASS.
- src-tauri (ruling 2): `--no-run` equals BASE's six errors; schedules.rs unchanged; fresh-dir `muya-ssh-mcp` build exit 0; stable clippy 24 = 24 (one line-number shift 3618 to 3627 in broker.rs, from the nine added lines).
- Both shipping bundle flavours built unsigned; same sidecar sha256 `b22e9a402e23e1840202896532875aab3e17a7e7b33308370556ec5e01aeb605`.

### LLM Verification Results (per AC; evidence in the progress file `### Phase 3 records`)
- AC-10: PASS — `phase3-e2e-agent-run1.log`, 22/22 base labels, no `sidecar missing`, 23 PASS after `--- Agent path`.
- AC-12: PASS — `git diff --stat BASE -- src src-tauri/src` empty; src-tauri diff = Cargo.lock, Cargo.toml, tauri.conf.json; native/Cargo.lock adds muya-mcp and muya-tool-catalog only.
- AC-16, AC-18: PASS — `phase3-muya-mcp-include-ignored.log` (`initialize_equals_the_oracle_but_for_the_version`, `zz_argument_same_as_the_oracle`).
- AC-24, AC-26, AC-27, AC-28: PASS — same log (`run_tool_equals_the_direct_call`, `run_tool_refuses_unknown_ids_without_touching_the_broker`, `undeclared_key_same_as_direct`, `schema_mismatch_passes_through`, `meta_tool_stray_key_is_ignored`, `compact_mode_lists_seven_and_dispatches_everything`); the "no non-gw.record line" clauses now bite and hold.
- AC-30: PASS — `connect_and_discovery_never_wait_on_a_silent_broker` (stub sees no line whose op is not gw.record); `search_500_tools_p95_under_10ms` 1 passed.
- AC-31, AC-32: PASS — `muyad/tests/gateway_audit.rs` `record_writes_one_line_even_when_the_ssh_config_is_unparsable`, `audit_line_shape_modes_and_sanitizing`; `git diff BASE --numstat -- native/crates/muya-core/src/broker.rs` = 9 added, 0 deleted.
- AC-33: PASS — `sidecar_audit_holds_no_value_and_direct_calls_write_nothing` (sentinel absent, four calls, empty `tool`), `args_summary_has_no_values`, hand-written line in `audit_line_shape_modes_and_sanitizing`.
- AC-34: PASS — `session_is_stamped_by_the_broker_only_when_verified`.
- AC-35: PASS — `direct_calls_write_no_record_and_the_three_meta_tools_one_each`, and the same through a real broker in `sidecar_audit_holds_no_value_and_direct_calls_write_nothing`.
- AC-36: PASS — `audit_goes_after_the_reply_and_never_holds_it` (three conditions, 50 ms, exit under 2 s after 100 calls), `reply_is_written_before_the_record_is_queued`.
- AC-37: PASS — `an_unwritable_audit_directory_is_recorded_false_and_logged_once` (3 requests, one `] [gateway]` line); the "debug log disabled, nothing fails" clause is covered by verify step 11 (unwritable directory with the log off), there is no dedicated assertion.
- AC-38: PASS — `audit_rotation_drops_old_and_caps_size`.
- AC-39: PASS — greps clean on the committed tree (no thread/timer token, `spawn_blocking` in `gateway/mod.rs`, no `AuditLog` / `gateway::audit` in broker.rs); RSS medians 9232 vs 9232 KB in `phase3-verify-gateway-full.log`.
- AC-40: PASS — medians 255.544 vs 253.580 ms (same log).
- AC-41: PASS — `phase3-verify-gateway-full.log` ALL PASS; first PASS line carries sha256 and `--version`; `MUYA_GW_SIDECAR=/nonexistent` FAIL exit 1; release-check run with the AC-45 release bundle sidecar and its own `muyad` + `muya-ptyd` beside it, `native/target/base-bin` renamed away: PASS steps 0-11, SKIP 12/13, exit 0 (`phase3-rc-bundle.log`); the real stable helper copy was not touched (mtime and size equal before and after); sidecar alone in an empty directory: FAIL naming the missing `muyad` path, exit 1 (`phase3-rc-missing.log`).
- AC-42: PASS — workspace run (AC-52), `bash app/build.sh test` (469 tests), home-path grep 0, no tracked `native/target` file, progress file holds no whole record.
- AC-43: PASS — three version files 5.0.15, `check-version.sh` exit 0, Cargo.lock muya 5.0.15, CHANGELOG `## [5.0.15]` above 5.0.14 with `mcp__muya-mcp__run_tool` and "permission", `--version` `muya-mcp 5.0.15+tools-9b1dc852`, no `v5.0.15` tag, SYSTEM.md 15.8 greps all >= 1.
- AC-44: PASS — `direct_parity_45` prints `45 compared, 44 reached the broker` (default and both bundle sidecars).
- AC-45: PASS — both bundles exit 0 unsigned, sidecar sha256 `b22e9a40...eb605` (same bytes), version, tools/list vs snapshot, verify ALL PASS, parity.
- AC-46: PASS — `muyad/tests/stable_copy.rs` `stable_copy_receives_the_native_sidecar`.
- AC-48: PASS (ruling 2) — see Concrete Check Results; the clippy multiset (level, message, file, no line/column) is equal.
- AC-49: PASS — CLAUDE.md / README.md / release.md greps, `Agent client connect check` section pipelines, SKILL.md terms, plugin 1.0.13 to 1.0.14, CHANGELOG pipelines; `git diff BASE --stat -- native/scripts/publish-v5.sh native/scripts/release-v5.sh` empty.
- AC-51: PASS — `audit_record_by_case` (13 rows + extras) and the real-broker tail in `sidecar_audit_holds_no_value_and_direct_calls_write_nothing`.
- AC-52: PASS — see Concrete Check Results (a)-(g).
- AC-47: CONDITIONAL — durable-restore agrees; update-keeps-sessions agrees only on the second run, so it holds only with the architect's sign-off of the label.
- Not run by design: signed-bundle evidence step (the operator's step, `docs/native/release.md`); client connect check with the current Claude Code and Codex (publishing machine).

### Deviations from PRD
NONE. Notes: the Phase 2 test `connect_and_discovery_never_wait_on_a_silent_broker` was moved from "0 connections" to "no line whose op is not gw.record" (AC-30 prescribes this for the build with an audit sender). The commit trailer names Sonnet 5.5 (the harness attribution), not the Opus 5.5 the dispatch named.

### Decisions Made This Round
- Client mapping: contains `claude` is claude, contains `codex` is codex, else unknown.
- The sender thread starts on the first record (AC-6's zero connections for the connect path holds); the record is built after the reply line is written (`reply_then_record`).
- The broker module returns `Option<String>`; the broker's own `unknown op` arm answers every other `gw.` op, so the answer is byte-equal by construction.
- Audit file name from the clock only; `O_NOFOLLOW` on the file; retention applies the size cap to all regular files in the directory but deletes only `YYYY-MM-DD.jsonl` files other than today's.

### Open items
- `software-architect`: sign off the label `oversized input refused, not cut` (AC-47, update-keeps-sessions). Run 1 FAIL line `FAIL oversized input refused, not cut: got [1572864:] want [0:reported]`, run 2 line `PASS oversized input refused, not cut` (both quoted in the progress file).
- Known, not changed (no code change after the gates): the failure latch in `muya-core/src/gateway/audit.rs` is spent even when the debug log is off, so enabling the log in the middle of an outage shows no `[gateway]` line until a write has succeeded and failed again. Cosmetic; the call is never affected.
- Operator on the publishing machine: client connect check, signed-bundle evidence step, publish. Not tagged, not pushed.
