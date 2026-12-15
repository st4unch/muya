---
status: done
prd: docs/prd-mcp-toon-text-only.md
---

## Progress

- 2026-12-15 — Started from `a86a463e`. The visibility experiment reproduced text selection when the structured field was omitted. The installed tool definitions omit `outputSchema`. Compatibility mode restores both previous response fields.
- The v5.0.19 reference is a Cargo debug build from the tag. Live verification uses debug daemons in disposable stacks.
- `1d309fc` moved schema-less Muya results to complete text. Field parity covers all 45 catalog tools plus three gateway calls. The v5.0.19 reference comparison matched all 45 legacy results.
- Operator addendum accepted. Use the existing app prefs and broker, and expose the same choice to agents in Full and Compact mode so it works without restarting an agent. A process override takes priority to preserve client-specific compatibility.

## Implementation

- Default text keeps `list_sessions` fields including `kind`, `waitingFor` and `isCurrent`. A waiting session includes the existing `deliver:"keys"` guidance. Schedule tables preserve nested data by naming the columns encoded as JSON and distinguishing absent cells from explicit nulls. Unprofitable shapes use compact JSON.
- Consumers checked or updated: local and downstream `run_tool`, typed audit outcomes and downstream previews, Rust broker and sidecar tests, the gateway and downstream verifiers, the MCP agent skill, and system documentation. The Swift settings, management and audit views use broker RPC. Third-party results and credential relay preserve their original envelopes.
- Settings and the agent tool share the broker’s app preference update. The sidecar snapshots one format for each call. It uses the process env first, then the saved value, then TOON. The agent tool reports the saved and effective values and the gateway audits its outcome and argument shape.
- Appended `set_reply_format` to the tools list without changing the previous 48 definitions. The regenerated snapshot has 49 tools and hash `ae99fcf5`. Compact lists 8 tools.
- Imported the verified v5.0.19 handoff ledger entry from the release preparation branch in `471629c4`. The base commit did not yet contain the CDHash and the workspace checks require one entry per published tag.

## Model-visible tokens

Measured with Claude Code 2.1.347, Codex 0.177.4 and OpenCode 2.5.1. Each real CLI connected to the same deterministic loopback model endpoint and called both read-only fixture tools. Counts use `tiktoken` `o200k_base` on the exact result sent to the model, including the wrapper text where the client adds it. The final default response bytes matched those captured for the candidate.

| Client route | Tool | v5.0.19 tokens / chars | Candidate tokens / chars | Token change |
|---|---|---:|---:|---:|
| Claude Code | `list_sessions` | 1,147 / 3,344 | 863 / 2,218 | −24.8% |
| Claude Code | `schedules_list` | 3,267 / 10,030 | 2,948 / 8,791 | −9.8% |
| Codex | `list_sessions` | 1,159 / 3,378 | 875 / 2,252 | −24.5% |
| Codex | `schedules_list` | 3,279 / 10,064 | 2,960 / 8,825 | −9.7% |
| OpenCode direct | `list_sessions` | 758 / 1,886 | 863 / 2,218 | +13.9% |
| OpenCode direct | `schedules_list` | 3,267 / 10,030 | 2,948 / 8,791 | −9.8% |
| OpenCode Code Mode | `list_sessions` | 1,147 / 3,344 | 863 / 2,218 | −24.8% |
| OpenCode Code Mode | `schedules_list` | 3,267 / 10,030 | 2,948 / 8,791 | −9.8% |

The old OpenCode direct session list lacked fields that the other routes already saw. Sending them increased the token count on that route.

## Verification

- The headless gateway script, including the downstream verifier, passed 137 checks (31 gateway, 106 downstream). It covered both live setting paths, two process overrides, the audit entry, and TOON secret redaction. The general gateway visual and RSS checks were skipped in headless mode.
- Swift unit tests passed 506 checks.
- An independent sidecar run passed 37 tests (3 ignored), and the exact legacy comparison passed against 45 v5.0.19 tool replies (44 sent a broker request).
- The isolated AppKit fixture passed 8 checks with the live controls. The same sidecar switched TOON → JSON through Settings and JSON → TOON through the agent tool. The UI reloaded the saved agent selection. Visually inspected the corrected one-line helper and right-aligned selector against the surrounding layout in both themes. See [light](../native/app/screenshots/mcp-reply-format-light.png) and [dark](../native/app/screenshots/mcp-reply-format-dark.png).
- Final `cargo test --workspace --no-fail-fast` passed 1,129 tests (0 failed, 28 ignored). The stable-copy assertion accepts the regenerated hash. The Rust implementation uses the standard library and the existing serde dependencies.

## Release integration

- Applied the six feature commits on `release/5.0.20` from `953a5061`. The release already contained the verified handoff ledger entry. Kept both changelog entries and the existing agent and operator approval paths. The 52 definitions from the release candidate are unchanged and `set_reply_format` follows them. The combined tools snapshot advertises 53 tools, with hash `59aecaab`. Compact mode advertises 8.
- The four agent MCP tools now use the common text envelope. Add and update retain their approval instructions in an extra text block when pending. List uses compact JSON because agent, operator, local and remote rows expose different keys. Exact parity tests preserve the operator row's restricted fields, approval state, and names and values across add, update, list and remove.
- Updated the live Muya-owned result consumers to decode text. The reference search comparison retains the release branch's ranking checks, which allow the new catalog tools in the results. Downstream MCP replies keep their server-owned structured data.
- Release-worktree verification passed 1,167 Rust workspace tests (28 ignored), 506 Swift tests and 164 headless checks (31 gateway, 133 downstream, including 24 agent-server checks). The 45-tool oracle comparison passed against the debug binary from v5.0.19. The pending approval, reapproval, removal and text-error paths were exercised through the sidecar. Step 8 checked the boolean session flag in the Codex process. The real Claude session identity assertion applies to a Claude-launched verifier, and the agent fixture independently checked bound audit records.
