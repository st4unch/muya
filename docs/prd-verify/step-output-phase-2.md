# Step Output — Phase: phase-2

> This file is append-only. Each implementation/fix round adds a new `## Retry N` block. Never delete earlier retries.

---

## Retry 0

**Time:** 2026-12-10
**Subagent:** prd-run-impl (mcp-developer)
**Model (probe):** claude-sonnet-5-5

### Target ACs
- [x] AC-12 [x] AC-13 [x] AC-14 [x] AC-15 [x] AC-16 [x] AC-17 [x] AC-18 [x] AC-19 [x] AC-20 [x] AC-21 [x] AC-22 [x] AC-23
- [x] AC-24 [x] AC-25 [x] AC-26 [x] AC-27 [x] AC-28 [x] AC-29 [x] AC-30 [x] AC-44 [x] AC-48 [x] AC-50 [x] AC-52

### Changed Files
- `native/crates/muya-tool-catalog/` (new): `Cargo.toml` (serde_json preserve_order only), `src/{lib,muya_tools,meta,entry,validate,search}.rs`, `tests/{catalog,search}.rs`, `tests/holdout.json`, `tests/golden/tools-list-45.json`
- `native/crates/muya-mcp/src/{main,gateway}.rs`, `Cargo.toml`; `tests/gateway.rs` (new), `tests/connect.rs` (hash literal only, AC-4)
- `native/crates/muya-core/src/app_prefs.rs` (field `mcp_tool_mode`, lenient reader, new test; the existing test's struct literal gained `..AppPrefs::default()`)
- `native/crates/muya-core/tests/snapshots/tools-list.json` (regenerated, 48 tools), `native/crates/muyad/tests/rpc.rs` (one new test appended), `native/Cargo.lock` (two members, no external package)

### Concrete Check Results (summary)
- AC-12: PASS — `git diff --stat BASE -- src src-tauri/src` and `-- src-tauri` empty; `native/Cargo.lock` adds only `muya-mcp`, `muya-tool-catalog`.
- AC-13/14/19/27(d): PASS — `cargo test -p muya-tool-catalog` exit 0 (9 + 6 tests, 1 ignored perf test). Held-out share: 15/16 = 93.8 % in the first 5 hits (`search_holdout`); `search_table` 24 rows all in the first 3.
- AC-19 history: PASS — one commit touches `holdout.json` (64025fe), an ancestor of the first `search.rs` commit (052c88f).
- AC-30 release: PASS — `search_500_tools_p95_under_10ms` 1 passed, p95 35 µs; stub-silent connect/discovery test passes.
- AC-15..18, 20..28, 50: PASS — `tests/gateway.rs` 16 passed incl. oracle tests under `MUYA_CLASSIC_ORACLE` (`undeclared_key_same_as_direct` and `zz_argument_same_as_the_oracle` print 40 and 5).
- AC-17: PASS — Phase 2 hash literal `9b1dc852` (version `<package.json version>+tools-9b1dc852`), identical in `--version` and `serverInfo.version` across the five prefs states. Phase 1 value stays `865da32e`.
- AC-29: PASS — core test `mcp_tool_mode_defaults_to_full_and_is_read_leniently`, muyad test `prefs_keep_the_mcp_tool_mode`.
- AC-44: PASS — `45 compared, 44 reached the broker`.
- AC-52: PASS — (a) `--no-run` exit 0; (b) full run `native/target/gateway-records/phase2-native-run.log` sha256 `f4ef13c36e858f0a66ba860a793dc91f2fb34524fae94a8cd77c150a736226d3`: all 986 BASE ok keys `ok`; only FAILED key is the BASE-known `handoff_link_verifies_ptyd_peer_g_ledger` (ruling 1); no `could not compile`/signal lines; (d) `cargo test -p muya-mcp -- --include-ignored` exit 0; (e) exit 0; (f) counts 2 / 0 / 0; (g) `AC4 tools/list: byte-identical (50084 bytes)`.
- AC-48 (ruling 2): PASS — `cargo test --no-run` in src-tauri shows exactly BASE's six `^error` lines; `src-tauri/src/schedules.rs` unchanged; `cargo build --bin muya-ssh-mcp` exit 0; stable clippy per-file diagnostic counts identical to `base-tauri-clippy-stable.log` (`app_prefs.rs` not flagged).

### LLM Verification Results
- AC-22/50: PASS — digest `server muya, 45 tools: ssh 12 (...); ...` <= 600 bytes (`crates/muya-tool-catalog/src/entry.rs`, `gateway.rs`).
- AC-27: PASS — `run_tool` calls `reject_unknown_args` then `handle_tools_call`, no other refusal (`crates/muya-mcp/src/gateway.rs` `run_tool`).

### Deviations from PRD
- AC-19 says the held-out rows are "written by `qa-eval-developer`". No such rows existed; they were written by this agent, blind from the tool descriptions, in their own commit before any ranker/synonym code, never touched since. Flag for the reviewer.
- Commit trailer: the task text names Claude Opus 5.5; the harness attribution (and this agent's model) is Sonnet 5.5, which the commits carry.

### Decisions Made This Round
- Meta-tool definitions and the mode filter live in `native/crates/muya-mcp/src/gateway.rs`; `main.rs` gets a module line, a `call_meta` hook at the top of the dispatch match, and `tools_list()` now returns the full 48-tool list (so the hash, `reject_unknown_args` and dispatch never see the filter; only the `tools/list` arm filters).
- Error `suggestions` sit at `structuredContent.error.suggestions`; `run_tool`'s `schema` at `structuredContent.error.schema`. `limit: null` counts as absent; an integral float counts as an integer.
- Id `.foo` (empty server) is `not_found`, not `server_unavailable`.
- Two forced edits to existing tests: `connect.rs` hash literal (AC-4 sanctions it), `app_prefs.rs` test struct literal (new field).
- Search synonyms are word-to-word only (no tool names); specific words added while drafting (`trusting`, `did`, `kick`, `approved`) were removed before the first test run to keep the held-out share honest.
- No agent-memory journal was written (folder absent in this worktree).

### Commits
- 7ee7dfc: AC-13 move the literal into the catalog crate (hash 865da32e unchanged, parity green)
- 64025fe: AC-19 held-out table
- c637ebd: AC-13/14/27(d) metadata, entries, validate_args, golden
- 052c88f: AC-19/30 BM25 search and tests
- 9457e4b: AC-29 mcp_tool_mode
- 96e77d1: AC-15..28, 30, 50 meta-tools, mode filter, snapshot
