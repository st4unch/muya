# Mini-PRD — `list_terminals` MCP tool

Operator, 2026-12-15: "list_terminals adında bir tool'a ihtiyacımız var." An agent can type into a terminal tab
(`send_terminal`) and read it (`read_session` with `shell:<id>`), but nothing tells it which terminal tabs exist:
`list_sessions` lists Claude sessions only, so a tab where opencode or codex was started by hand cannot be found.

## 1. What ships

A new Muya MCP tool `list_terminals` (group `sessions`, read-only, no arguments) in the native sidecar
(`native/crates/muya-mcp`) and broker (`native/crates/muya-core/src/broker.rs`), listing EVERY terminal tab of the
Muya app the caller talks to, from the existing `BrokerHost::terminal_list()` (`TerminalInfo`, broker.rs:237):

| Field | Source | Notes |
|---|---|---|
| `id` | `TerminalInfo.id` | the number `send_terminal` / `read_session` (`shell:<id>`) / `close_session` accept |
| `name` | `TerminalInfo.name` | the tab's title |
| `kind` | `TerminalInfo.kind` | `shell`, `claude`, `codex`, `opencode` |
| `cwd` | `TerminalInfo.cwd` | |
| `waitingFor` | `TerminalInfo.waiting_for` | null when not blocked |
| `isCurrent` | caller's ancestry vs `TerminalInfo.pid` | true for the tab the caller runs in, if any |
| `claudeSession` | `TerminalInfo.claude_session_id` | so a Claude tab can be matched to `list_sessions` |

Not returned: the pid (internal), screen contents (that is `read_session`).

Reply: the TOON/JSON text format every other list tool uses (setting `mcpReplyFormat`, no `structuredContent`, field
parity in JSON mode), like `list_sessions`.

Descriptions: `list_terminals` says what it is for ("find a terminal tab to use with send_terminal / read_session");
`send_terminal`'s and `list_sessions`' descriptions point to it ("terminal tabs: see list_terminals").

## 2. Access

Same caller rule as `list_sessions` (any caller that may list sessions may list terminals; no secrets are involved).
Read-only: `readOnlyHint: true`. Muya's compact tool mode: it is reachable through search/run_tool like other
non-core tools unless `list_sessions` is in the compact core, in which case it joins it (follow the existing rule).

## 3. Not in scope

Writing to a tab (exists: `send_terminal`), closing tabs, tabs of another Mac (bridge).

## 4. Acceptance (binary)

1. `tools/list` contains `list_terminals` with an empty-object input schema and `readOnlyHint: true`; the tool
   catalog snapshot/hash and golden files are updated and their tests pass.
2. With a dev stack that has a shell tab, an opencode-kind tab and a Claude tab, `list_terminals` returns all three
   with the right `kind`, `name`, `cwd`, numeric `id`; the ids work with `send_terminal` and `read_session shell:<id>`.
3. Called from inside one of those tabs, that row has `isCurrent: true` and no other row does.
4. TOON by default; JSON when `mcpReplyFormat` = json; same fields both ways.
5. `cargo test --workspace` and `bash app/build.sh test` green; a verify script (extend an existing sessions/terminal
   verify, or a new `verify-list-terminals.sh`) proves 2–4 live.

## 5. Integration (grounding)

- Broker tool dispatch and `terminal_list()` users: `native/crates/muya-core/src/broker.rs` (e.g. lines 483, 2391, 2605).
- Sidecar tool table, descriptions and text format: `native/crates/muya-mcp/src/`, catalog in
  `native/crates/muya-tool-catalog` (golden `tests/golden/tools-list-*.json`, snapshot hash in the version string).
- Gateway's own copy of the tool list, if any (search for `list_sessions` across `native/crates`).
- Docs for agents: `claude-plugin/muya-mcp` skill text if it lists the tools (do not touch classic `src/`/`src-tauri/`).

Protect: every existing tool's name, schema and reply; `list_sessions` behaviour.
