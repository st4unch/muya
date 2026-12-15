---
status: active
prd: docs/prd-agent-add-mcp.md
started: 2026-12-15
branch: feat/agent-add-mcp
---

# Progress: agents add an MCP server

## Decisions

- Tools `mcp_add_server`, `mcp_list_servers`, `mcp_remove_server` in a new group `mcp`; appended after the frozen 45.
- Agent removal only for servers with a stored `addedBy` mark; operator edit in the UI clears the mark (operator owns it).
- The mark lives on the `Record` (not in `Definition`), so consent hashes of existing servers do not change.
- Cap of 16 agent-added servers; first discovery failure rolls the add back.
- Local credentials go to env vars by vault name; sandbox is always on, no extra paths.
- Audit lines go to the Gateway's own home (`<home>/.claude/muya-audit`), which equals the production audit dir and
  keeps unit tests out of the operator's real audit.

- DECISION 2026-12-15 (security review HIGH + MEDIUM): agent-added servers are pending operator approval. Reason: the
  add used to run `discover()` in the same call, so a vault secret named by an agent for a server the agent controls
  (any URL, or `curl` + env) was sent before the operator saw a notice; and the tools of a new server were offered to
  every session at once (prompt-injection relay). Approve is an app-only RPC bound to the consent hash of what the row
  showed; an agent re-point makes it pending again; the operator toggle cannot enable a pending server.
- DECISION: pending = `enabled:false` + `addedBy.approvedAt` empty, so every existing `enabled`-filtered path (catalog,
  search, run, OAuth, idle) already excludes it; `record()` also refuses it explicitly as a second guard.
- DECISION: old configs: `approvedAt` missing on an `addedBy` record would read as pending, but an add on the old
  code started enabled with tools; those 5.0.20-unreleased records never shipped, so no migration.
- DECISION: DNS: remote.rs `client()` already refuses non-public answers for every remote server at connect time; the
  agent-only check adds refusal at definition time. Unit tests prove hostnames with injected answers.
- DECISION: loopback fixtures for tests only via `test-hooks` + `MUYA_TEST_AGENT_ALLOW_LOOPBACK`; a release build has
  no switch.

## Log
- 2026-12-15 scope addition from the operator: `mcp_update_server` (see PRD "Update rules", AC9-AC13).
- Local command argument is `program` (BM25 table, see PRD "Naming decision").
- A changed definition: new consent hash, empty tool list, connection stopped, rediscovered; failure restores the old
  record exactly (checked byte for byte in `agent_mcp.rs`).
- `cwd` and description/label are not part of `Definition`; not editable, recorded in the PRD.
- Known unrelated failure on this base: `muyad --test handoff_link handoff_link_verifies_ptyd_peer_g_ledger` (the
  release ledger lacks 5.0.19); `gateway::rerank::tests::cli_failures_are_bounded...` is a 1.3 s timing bound that
  failed once under full parallel load and passes alone.

- Release integration preserves all four agent MCP tools in the 53-tool snapshot (`59aecaab`). Exact text/JSON parity covers the agent tools. The release worktree passed 1,167 Rust tests, 506 Swift tests and 164 headless checks, including all 24 agent-server checks and the bound-session audit assertions.
