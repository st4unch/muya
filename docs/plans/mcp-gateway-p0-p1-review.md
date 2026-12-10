# Code-grounded review of the MCP gateway P0–P1 plan (Fable, 2026-12-10, against origin/main 110d63e)

SC = src-tauri/src/bin/muya_ssh_mcp.rs, BR = native/crates/muya-core/src/broker.rs. Read-only review; nothing built.

## P0
1. preserve_order missing: classic serde_json has `preserve_order` (src-tauri/Cargo.toml:53); workspace dep lacks it (native/Cargo.toml:14), only muya-core adds it (muya-core/Cargo.toml:24). server_version() hashes tools_list().to_string() (SC:33-38) → `-p muya-mcp` build changes key order + hash while Value-equality golden passes. Fix: preserve_order in muya-mcp and muya-tool-catalog; byte-compare.
2. tools/list, initialize, --version must stay broker-free: app_call has no connect/read timeout (SC:51-69); tools/list is broker-free today (SC:2106); initialize → server_version() → tools_list() (SC:2101). A digest fetch at tools/list time can hang MCP connect. Fix: static digest from the linked catalog; hash the static full list; timeouts on every new gw.* call.
3. toolMode has no broker op: prefs.get/set are on muyad RPC (muyad/src/rpc.rs:488-507), not the broker socket. app_prefs.rs stores ~/.claude/muya-app.json (app_prefs.rs:42). Fix: sidecar reads the file itself (unknown/failed → full); field with #[serde(default)] (app_prefs.rs:14-23).
4. "src/src-tauri diff empty" gate cannot hold: src-tauri path-depends on muya-core (src-tauri/Cargo.toml:44), src-tauri/Cargo.lock lists muya-core deps; release bumps src-tauri/tauri.conf.json + Cargo.toml (scripts/check-version.sh:24-25, release-v5.sh:25,45). Fix: gate src/ + src-tauri/src/ only; lockfile + version files allowed.
5. Tests keep passing on the classic binary: muyad/tests/broker.rs:35-58 builds the src-tauri sidecar, :144 byte-compares to muya-core/tests/snapshots/tools-list.json; also ac22.rs:213, launch_agent.rs:22, native/tests/ac4-tools-list.sh:12-14, e2e-ssh/run.sh:13 (default SIDECAR = classic debug binary). Fix: repoint all five to native/target/.../muya-ssh-mcp; reuse the existing snapshot as golden; regenerate in the meta-tool task.
6. gw.* arms behind unrelated failures: handle_request_from returns early if ssh_list_servers() fails (BR:1566-1571) before match req.op.as_str() (BR:1573); older muyad answers `unknown op` (BR:1931); stable sidecar copy refreshed separately from muyad (app_location.rs:96-137). Fix: gw.* before the config load; sidecar answers search/describe for muya.* locally from the linked catalog; broker = audit now, downstream in P2; server_unavailable only for non-muya ids.

## P1
7. reject_unknown_args (SC:806-835, called SC:847) checks unknown keys only; handlers lenient (e.g. SC:2041). Text `"{tool} has no argument '…' (it would have been ignored). Arguments: a, b"` needs the tool name. Keep the direct path unknown-key-only with exact text; required/type/enum only inside run_tool.
8. Not std+serde_json only: e2e-sidecar uses libc:: (SC:2203-2207); bundle.sh:212 greps the sidecar for the guard string. Add libc. muya-core is edition 2021 (muya-core/Cargo.toml:4) → 2021 for a verbatim copy. `#![recursion_limit = "512"]` (SC:17) moves with the literal.
9. "Verified session": CLAUDE_CODE_SESSION_ID is a claim; verified_caller uses PEER_SESSIONS or ancestry under a registered Claude pid (BR:416-431, 476-480). Use the subscribe recipe in muyad/tests/secrets_parity.rs:209-213. AgentSession has no client field (BR:267-288) → allow unknown; never fail a call on it.
10. gw.record not fire-and-forget with app_call (blocks on read): detached thread, ~1 s timeout; loss at stdin EOF acceptable. Broker AuditLog::append is blocking I/O in an async handler → spawn_blocking (e.g. BR:2579). 5 ms p50 budget excludes the first-call ancestry scan (BR:476).
11. Compact mode drops bridge_send that CHANNEL_INSTRUCTIONS tells agents to use (SC:2112). Filter applies to tools/list only, never handle_tools_call. Skills/allowlists/hooks naming mcp__muya-mcp__ssh_run stop matching under compact → default full, no UI toggle yet.
12. Task 2: sidecar block bundle.sh:108-119, copy :133; keep RUSTFLAGS remap (:115); --locked needs new crates in native/Cargo.lock; classic profile lto/codegen-units=1/strip=true (src-tauri/Cargo.toml:86-89) vs native strip="debuginfo" — decide and record. Signing unchanged (sign.sh:29).
13. Overlap with origin/feat/resources-inventory small: muya-core/src/lib.rs (+1 line), codex.rs, fs.rs, muyad rpc.rs/lib.rs/main.rs; not broker.rs, app_prefs.rs, bundle.sh, sidecar. Its inventory/tools.rs is a CLI resolver, not a tool catalog (naming is close).

## P2
14. 45 real tools (comment SC:16 says 37): ssh_list_servers, ssh_open, ssh_send, ssh_session_open, ssh_session_exec, ssh_session_close, ssh_run, open_session, list_sessions, read_session, send_to_session, close_session, open_terminal, send_terminal, broadcast, compact_session, usage, bridge_listen, bridge_invite, bridge_connect, bridge_confirm, bridge_peers, bridge_send, bridge_revoke, track_plan, ssh_add_server, ssh_update_server, ssh_remove_server, ssh_list_psmp_profiles, ssh_scp, list_secrets, add_secret, get_secret, update_secret, run_with_secrets, http_request, list_operations, run_operation, schedules_list, schedule_create, schedule_update, schedule_set_enabled, schedule_delete, schedule_run_now, schedule_history. No search_tools/describe_tool/run_tool collision. update_secret, ssh_scp, compact_session arguably destructive.
15. Review Focus 1 already holds: locked vault → err_resp(LOCKED_MSG) (BR:1855-1857) → tool_error (SC:1895-1918). tool_result(text, structured, is_error) exists (SC:90).
16. bridge_* is a prefix arm (SC:1158) → run_tool must check the id against the catalog before dispatch.
17. ~/.claude/muya-audit/ fits convention (muya-debug.log, muya-schedule-runs). debuglog::log is a no-op when disabled (debuglog.rs:85-97) → "logs once" not guaranteed.
18. Nothing pins the hash value (muyad/tests/broker.rs:192,206 check contains("+tools-")).
19. Budgets trivially met; replace weak `top -l` idle sample with "gateway adds no timer/thread" assertion. build.rs reading package.json fine.

## Proposed 3 phases
- Phase 1 — Native sidecar ships (Tasks 1-2).
- Phase 2 — Catalog + meta-tools working without the broker (Tasks 3, 4, 6).
- Phase 3 — Broker audit, live verify, release 5.0.15 (Tasks 5, 7).
