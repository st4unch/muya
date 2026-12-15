---
status: active
prd: docs/prd-list-terminals.md
branch: feat/list-terminals
---

# Progress — list_terminals

- 2026-12-15 — Operator asked for the tool and a release (5.0.22). Decided: separate tool (keeps list_sessions meaning), fields from the existing TerminalInfo, TOON/JSON like other lists.
- 2026-12-16 — Implemented. Broker op `list_terminals` (`handle_list_terminals`, `terminal_rows`; isCurrent = tab pid is an ancestor of the
  socket peer, any tab kind), tool in `native_tools.rs` (5th Muya 5 tool, group sessions, read-only), sidecar arm in `muya-mcp/src/main.rs`,
  compact core gets it next to `list_sessions` (decision: follows the existing rule). Tool count 53 -> 54, hash 59aecaab -> e3d0a258.
  send_terminal / list_sessions descriptions point to it; golden `tools-list-45.json` and `tools-list.json` regenerated. Skill 1.0.17.
- Evidence: `native/app/verify-list-terminals.sh` (headless, real muyad + ptyd + sidecar): 18 PASS — AC2 (kinds shell/opencode/claude, ids work with
  send_terminal and read_session shell:<id>), AC3 (only the caller tab isCurrent), AC4 (TOON default, JSON via saved `mcpReplyFormat`, same 7 fields).
  Unit/integration: broker `terminal_rows`, `list_terminals_answers_toon_by_default_and_json_with_the_same_fields`, muyad `term_tools`
  `list_terminals_lists_every_tab_marks_the_callers_own_and_its_ids_work`. `bash app/build.sh test`: 506 tests, 0 failures.
- AC5 caveat: `cargo test --workspace` has one red test not from this change: `muyad --test handoff_link` (ledger lacks 5.0.21 although tag v5.0.21
  exists; the release step adds it). Four other tests failed in the full run while the disk was full and pass alone. Status stays active until the
  ledger entry exists.
