# MCP Gateway P0–P1 Implementation Plan (operator draft, written on the other Mac)

> Input to `docs/prd-mcp-gateway.md`. The PRD and research it cites (`docs/prd-mcp-gateway.md` §4.1–§9,
> `docs/research/mcp-gateway/`) were not pushed; the PRD is re-written on this Mac from this plan.
> Operator direction (2026-12-10): the gateway must work first — code is written securely, but security
> controls must not get in the way of the gateway functioning. Release target **5.0.15** (5.0.14 = resources
> inventory, released from the other Mac). Branch from origin/main once 5.0.14 is pushed.

**Goal:** Move Muya's agent-facing MCP server out of retired classic code into `native/crates/`. Then give
Muya's own tools a catalog, so agents can use `search_tools` / `describe_tool` / `run_tool`, with every
meta-tool call audited by the broker.

**Architecture:** A new tiny crate, `muya-tool-catalog` (serde_json only), owns Muya's tool registry, the
BM25 index and argument validation. The new `muya-mcp` crate (the copied sidecar) and `muya-core`'s new
`gateway` module both use it. The sidecar stays thin: `search_tools` / `describe_tool` go to the broker
(`gw.search` / `gw.describe`), so P2 can add downstream servers without changing the sidecar;
`run_tool("muya.<name>")` dispatches to the sidecar's existing handler (one code path); the sidecar then sends a
`gw.record` audit op, which the broker stamps with the pid-verified session.

**Tech Stack:** Rust 2024 (native workspace), serde_json, tokio (muya-core), bash verify scripts.

## Global Constraints
- Work branch `feat/mcp-gateway`, own worktree.
- Nothing under `src/` or `src-tauri/` is modified (classic is retired). Gate: `git diff --stat <base> -- src src-tauri` empty.
- Shipped file name stays `Contents/MacOS/muya-ssh-mcp`; signing id stays `com.staunch.muya.mcp`.
- Advertised MCP server name stays `muya-mcp`. `serverInfo.version` format stays `<app version>+tools-<8 hex FNV-1a of tools/list>`.
- Every shell, from `native/`: `export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH; eval "$(bash scripts/ghostty-env.sh)"`.
- Tests never touch the operator's running Muya: throwaway `HOME`, own sockets. No `pkill -f muya`.
- No `/Users/...` paths and no private info in committed files; never bypass git-verify.
- Budgets: muyad RSS ≤ +5 MB over baseline; 0 idle wakeups caused by the gateway; `search_tools` p95 ≤ 10 ms over 500 tools; `run_tool` p50 overhead ≤ 5 ms over the direct tool.
- Audit never contains argument values (keys, JSON types, lengths only).
- Tool ids are `<server>.<tool>`; Muya's server is `muya`.

## Review Focus
1. Vault locked while `run_tool("muya.get_secret")` runs → same "password store is locked" tool error as the direct tool, not a JSON-RPC error. (Task 6)
2. Broker not running (socket missing) → `search_tools` returns typed `server_unavailable` tool result, no crash/hang. (Task 6)
3. `run_tool` with `id` naming a meta-tool (`muya.run_tool`) → refused `not_found` (no recursion). (Task 6)
4. Empty or punctuation-only query to `search_tools` → empty list, not an error. (Task 4)
5. Audit file not writable → tool call still succeeds, broker logs once to the debug log. (Task 5)

## Task 1 — `muya-mcp` crate: verbatim copy of the sidecar
Create `native/crates/muya-mcp/{Cargo.toml,build.rs,src/main.rs}` (verbatim copy of `src-tauri/src/bin/muya_ssh_mcp.rs`), `tests/golden/tools_list.json`, `tests/golden.rs`. Binary `muya-ssh-mcp`, feature `e2e-sidecar`; `tools_list()` and `handle_tools_call()` unchanged.
1. Re-check imports (AC0.0): only std + serde_json. Record in progress file.
2. Golden capture: build classic binary once (read-only use of classic), pipe `tools/list` with throwaway HOME, save `result`; record `--version`.
3. Failing test `golden_tools_list_unchanged` (spawn `CARGO_BIN_EXE_muya-ssh-mcp`, Value equality, `--version` equality).
4–6. Copy verbatim; `build.rs` reads `version` from repo-root `package.json` → `MUYA_APP_VERSION`, rerun-if-changed; one changed line `const APP_VERSION: &str = env!("MUYA_APP_VERSION");`. Copied unit tests pass.
7. Commit `feat(mcp-gateway): muya-mcp crate — sidecar copied into native workspace (P0)`.

## Task 2 — Ship the native sidecar
Modify `native/scripts/bundle.sh` sidecar block (~:108-118, e2e feature line ~:113) and any other `native/scripts/*` that builds the sidecar from src-tauri (`grep -rn "bin muya-ssh-mcp" native/scripts`); leave `e2e/build-classic-e2e.sh`.
1. Build via `(cd "$NATIVE" && cargo build --release --locked -p muya-mcp --bin muya-ssh-mcp --target-dir "$SIDECAR_TARGET" …features…)`; keep `-x` check and copy to `Contents/MacOS/muya-ssh-mcp`.
2. Bundle contains it; `--version` equals golden; `codesign -dv` shows `com.staunch.muya.mcp` once signed.
3. `bash native/scripts/e2e-ssh/run.sh` against the new binary (AC0.3): same pass count as base.
4. Gate: src/src-tauri diff empty (AC0.4).
5. Commit `build(mcp-gateway): bundle builds muya-ssh-mcp from native/crates/muya-mcp (P0)`.

## Task 3 — `muya-tool-catalog` crate: registry + tool metadata
Create `native/crates/muya-tool-catalog/{Cargo.toml,src/lib.rs,src/muya_tools.rs,src/entry.rs,src/validate.rs}`; sidecar `tools_list()` becomes `muya_tool_catalog::muya_tools_json()` (literal moved verbatim).
Produces: `muya_tools_json() -> Value`; `enum Group { Ssh, Sessions, Secrets, Operations, Schedules, Bridge, Misc }`; `struct ToolMeta { name, group, read_only, destructive }`, `static MUYA_TOOL_META`; `struct ToolEntry { id, server, name, description, input_schema, read_only: Option<bool>, destructive: Option<bool>, group: Option<String> }` (serde camelCase); `muya_entries()` (ids `muya.<name>`); `validate_args(schema, args) -> Result<(), Vec<String>>` (required, unknown keys when additionalProperties:false, top-level JSON types, enum; messages name the key).
Tests: `meta_covers_every_tool`; `read_only_table` (exactly `ssh_list_servers, ssh_list_psmp_profiles, list_sessions, read_session, list_secrets, list_operations, schedules_list, schedule_history, bridge_peers, usage`); `validate_args_cases`. destructive=true: `ssh_remove_server, close_session, schedule_delete, bridge_revoke, ssh_session_close`. Replace `reject_unknown_args` with `validate_args`, keeping its unknown-key error text. Golden unchanged.
Commit `feat(mcp-gateway): tool catalog crate with Muya registry and metadata (P1)`.

## Task 4 — BM25 search index
`native/crates/muya-tool-catalog/src/search.rs` + `tests/search_table.rs`. `Index::build(&[ToolEntry])`, `search(query, limit) -> Vec<Hit{id,score}>`, `digest(entries, max_bytes) -> String` (one line per server, capped).
Tests: `search_table` (PRD AC1.2 rows + ≥6 own, ≥20 total, top-3, limit 3); `empty_query_returns_empty` (`""`, `"!!!"`); `limit_is_respected`; `search_500_tools_p95_under_10ms` (release, `#[ignore]` in debug).
Okapi BM25 k1=1.2 b=0.75; tokenizer lowercase, split on non-alphanumerics and `_`, stop-list `a an the to of on in for with my me i what is are`; field weights name×3, schema property names×2, description×1; query-only synonyms `command→run exec, password→secret, remote→ssh, copy→scp, message→send, job→schedule, mac→bridge`.
Commit `feat(mcp-gateway): BM25 tool search (P1)`.

## Task 5 — Broker `gateway` module: `gw.search`, `gw.describe`, `gw.record`, audit log
Create `native/crates/muya-core/src/gateway/{mod.rs,audit.rs}`; modify muya-core Cargo.toml (path dep), lib.rs (`pub mod gateway;`), broker.rs (three arms in the op dispatch; caller from `verified_caller`). Integration test `gateway_ops` (muyad tests).
Ops: `gw.search {query,limit}` → `{ok,hits:[{id,description,readOnly,destructive,server,inputSchema?}],digest}` (inputSchema on top 3; limit clamped 1..=10, default 5). `gw.describe {id}` → `{ok,tool}` or `{ok:false,kind:"not_found",suggestions:[≤3]}`. `gw.record {id,argsSummary:{k:{type,len}},outcome,durationMs}` → `{ok:true}`.
Rust: `Gateway { index, entries, audit }` built lazily behind OnceLock; `args_summary(&Value) -> Value`; `AuditLog::append(&AuditRecord)`.
Audit storage `~/.claude/muya-audit/<YYYY-MM-DD>.jsonl`, dir 0700, files 0600, append-only; on first write of a day delete files >30 days and drop oldest while dir >50 MB; no background timer. Record: `ts, session (verified), client:"claude"|"codex"|"unknown", server, tool, decision:"allow", outcome, durationMs, argsSummary`.
Tests: `args_summary_has_no_values`; `audit_rotation_drops_old_and_caps_size` (injected clock/size); `audit_unwritable_does_not_fail_call`; `gateway_ops` (search "store a password" hits `muya.add_secret`; describe `muya.nope` → not_found+suggestions; record writes one line whose session = verified caller label). Workspace green.
Commit `feat(mcp-gateway): broker gateway module with search/describe and audit log (P1)`.

## Task 6 — Meta-tools in the sidecar + `toolMode`
Modify sidecar main.rs (three tool defs, three arms, mode filter); `native/crates/muya-core/src/app_prefs.rs` new pref `mcpToolMode` `"full"|"compact"` default `"full"`, served via existing prefs op or new `{"op":"gw.config"}` → `{ok,toolMode}`. Golden regenerated only by appending the 3 new tools (first N entries byte-identical).
Schemas: `search_tools {query:string req, limit:integer 1..10}`, `describe_tool {id:string req}`, `run_tool {id:string req, arguments:object}`, all additionalProperties:false. `search_tools` description ends with the `digest` from `gw.search` fetched once at tools/list time; static digest from `muya_entries()` on broker failure. Typed error result `tool_result(text, Some({"error":{kind,message,hint}}), true)`; kinds `not_found`, `invalid_arguments` (with `schema`), `server_unavailable`. Compact `tools/list` = `search_tools, describe_tool, run_tool, list_sessions, send_to_session, usage`.
Tests (binary vs stub broker socket): `run_tool_matches_direct`, `run_tool_invalid_args`, `run_tool_meta_refused`, `run_tool_locked_vault`, `search_without_broker`, `compact_mode_list`, `record_sent_after_run`.
`run_tool` strips `muya.`, refuses meta names, `validate_args`, calls `handle_tools_call({name,arguments})`, times it, sends `gw.record` fire-and-forget, returns the result unchanged.
Commit `feat(mcp-gateway): search_tools / describe_tool / run_tool + compact tool mode (P1)`.

## Task 7 — Live verify + measurements
`native/app/verify-mcp-gateway.sh` (verify-*.sh pattern). Drives the bundled `muya-ssh-mcp` over stdio with `CLAUDE_CODE_SESSION_ID` set. Asserts: tools/list has 3 meta-tools + full set; `search_tools "run a command on a server"` → `muya.ssh_run` top 3; `run_tool muya.list_sessions` succeeds; audit line exists with verified session and no argument value; pref `compact` + reconnect → 6 tools. Measurements: muyad RSS 60 s after start (median of 3) vs baseline (≤ +5 MB); `run_tool` vs direct `list_sessions` 100 calls each (p50 delta ≤ 5 ms); 60 s idle `top -l` CPU sample. Full gates: workspace cargo, `bash app/build.sh test`, src/src-tauri diff empty, git-verify.
Commit `test(mcp-gateway): live verify + P0–P1 measurements`.

## After this plan
Separate plans: P2 stdio downstream servers (rmcp spike: license, vault-backed credential store, legacy SSE, both spec revisions; pool, Seatbelt sandbox, PATH resolution, quarantine, UI "Add server"); P3 remote static auth; P4 OAuth 2.1 + token lifecycle; P5 approval policy + audit UI; P6 Claude/Codex-managed MCPs and hooks.
