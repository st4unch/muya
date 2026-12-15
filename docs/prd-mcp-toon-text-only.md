# Model-visible MCP text

Approved for Muya 5.0.20. Base: `origin/main` at `a86a463e`. Claude Code, Codex, and OpenCode Code Mode selected the structured JSON in 5.0.19. The compact text therefore reached only OpenCode's direct route in the comparison.

## Decision and scope

Muya's schema-less tools emit the full payload in text blocks. Render flat records as TOON tables and other data as compact JSON. Any field present in the previous structured result, including null values, survives decoding. Preserve all session fields, including `kind`, `waitingFor`, and `isCurrent`. Retain actionable instructions in text. Use lossless schedule tables where they reduce the result and retain compact JSON as the fallback.

Settings › MCP makes TOON and JSON selectable. TOON is the default, and JSON restores the previous text and `structuredContent`, including the previous prose and pretty JSON. The sidecar resolves each call from a valid `MUYA_MCP_TEXT_FORMAT` value, then `mcpReplyFormat` in the existing app prefs, then TOON. Changes apply on the next call. The MCP schema contract still applies to tools declaring `outputSchema`. [MCP tool result specification](https://modelcontextprotocol.io/specification/2025-11-25/server/tools#structured-content)

## Integration and protections

| Boundary | Protection |
|---|---|
| Native sidecar tool dispatch and gateway meta-tools (`native/crates/muya-mcp/src/main.rs:239`, `native/crates/muya-mcp/src/text_output.rs:66`) | Use the tool's advertised schema to choose the envelope. Preserve the first error block and carry typed details in JSON text for schema-less Muya tools. Keep JSON-RPC errors, redaction, prompt guidance and the terminal-tab hints. |
| Local `run_tool`, third-party `run_tool` and credential relay | Local calls follow the direct path. Upstream-owned MCP results keep their original text, structured data and other content blocks. The relay keeps the upstream protocol. |
| Audit, Swift and broker RPC (`native/app/Sources/Resources/GatewayManager.swift`, `native/crates/muyad/src/rpc.rs:613`) | The audit keeps typed outcomes and sanitized previews. The gateway management and audit views use broker RPC JSON. |
| Discovery and clients | Keep the 45 classic definitions, four agent server definitions and three existing gateway definitions in order. Append the audited `set_reply_format` tool. Refresh the published hash. Update the protocol checks and agent skill to use the text payload. |

The Settings row uses the broker’s `prefs.get` and `prefs.set` RPCs. The agent tool appears in Full and Compact discovery. It reports the saved format and the effective format for the next call, and writes the change through the broker so both paths share the same serialized preference update.

## Acceptance

- Compare each affected tool's decoded text to its legacy structured result. Include the four agent server tools and check exact presence or absence of fields in their replies. Include missing fields, explicit nulls, delimiter and escape sentinels, redaction, nested schedules, and a permission-prompt session.
- Check exact compatibility output, a schema-declaring result, downstream passthrough, typed errors and local `run_tool` parity. The golden tests verify the unchanged tools and the new hash.
- Compare the two read-only list tools over real Claude Code, Codex, and both OpenCode routes with the v5.0.19 reference and the candidate. Record the model-visible token counts.
- Run the Rust workspace and Swift suites, and pass the isolated headless gateway and downstream checks. Document the change under Unreleased.
- Change the setting and call the agent tool in an existing sidecar session. The next call observes each change. Check the audit record, both env override directions, and the default. Capture and inspect the MCP Settings row in light and dark.
