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

- The records commit follows (progress file `### Phase 3 records`, this file).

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
- PASS: AC-10, 12, 16, 18, 24, 26, 27, 28, 30 (reruns), 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 48, 49, 51, 52.
- CONDITIONAL: AC-47 (durable-restore agrees; update-keeps-sessions agrees only on the second run, so it holds only with the architect's sign-off of the label).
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
- Operator on the publishing machine: client connect check, signed-bundle evidence step, publish. Not tagged, not pushed.
