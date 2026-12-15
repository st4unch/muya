# Token-oriented MCP tool output

Approved 2026-12-15 for Muya 5.0.19.

## Goal

Reduce tokens in the success text that models receive from the native `muya-mcp` sidecar. Encode flat lists as TOON 4.4 tables with a row count and column names in the header. Missing optional cells become `null` in text. Use compact JSON for single objects and nested or irregular payloads. Keep human instructions, error messages, and free-form command output intact.

Set `MUYA_MCP_TEXT_FORMAT=json` in the **MCP server process** environment and reconnect it to restore the exact previous text. Tools that already returned JSON restore their previous pretty JSON. Tools that returned prose restore that prose.

## Integration

Locations below refer to the starting commit `c068d47d`.

| Existing result boundary | Change |
|---|---|
| `native/crates/muya-mcp/src/main.rs:73–98` builds MCP error and success envelopes. | Render only selected successful text blocks. The tool's original `structuredContent` goes through the same builder. |
| `native/crates/muya-mcp/src/main.rs:234–248, 474–541, 659–679, 1202–1225, 1334–1344, 1414–1465` builds server, session, usage, profile, secret, operation, and schedule results. | Render uniform rows as tables, use compact JSON for nested schedule definitions and single records, and retain the list's wait-for-input instruction. Shell terminal rows are part of `list_sessions`. |
| `native/crates/muya-mcp/src/gateway.rs:302–327, 371–417` builds search and describe results and delegates `run_tool` to its target. `native/crates/muya-core/src/gateway/downstream/mod.rs:521–556` builds broker-side downstream descriptions. | Render a search hit table from the existing text summary and compact descriptions. Preserve schemas and other structured search metadata. Calls to downstream tools and the client-owned MCP relay keep their original result blocks. |
| `native/crates/muya-core/src/broker.rs:1543–1561, 1655–1665, 1811–1826, 3677–3687` performs redaction, selects vault metadata, and builds terminal-tab hints before the sidecar sees the reply. | Keep these paths intact. Test that redacted text survives the new renderer. |
| `native/crates/muyad/src/rpc.rs:460, 657–669` serves the gateway server list and audit tail to the app. | Those calls return app RPC JSON. There is no MCP text block for either. `tools/list` is an MCP discovery response and also has no tool-result text block. |

Use a small Rust encoder limited to tables with primitive values, optionally inside an object with scalar metadata. Reuse `serde_json` for compact JSON and keep the Rust dependency set unchanged. See the [TOON 4.4 syntax specification](https://github.com/toon-format/spec/blob/main/SPEC.md).

## Acceptance

- Compare normal and compatibility modes against the baseline sidecar over stdio. Structured JSON stays byte-identical, including optional-key presence and field order. Errors and terminal-tab hints stay exact.
- Exercise missing optional values, empty lists, delimiters, escaping, redaction, nested JSON, ranked results, and a direct call versus `run_tool`.
- Verify the frozen tool prefix, current tool-list snapshot and version hash. The snapshot is the second stdout line after `initialize` and `tools/list` per `native/tests/ac4-tools-list.sh`. The hash is the suffix printed by the standalone sidecar's `--version`. Refresh these expectations if the advertised list changes.
- Count decoded text tokens before and after with `tiktoken` `o200k_base` and representative fixture payloads. Record actual text counts and the compact JSON comparison for tables.
- Run the Rust workspace and Swift test suites and an isolated headless verification of the MCP gateway, caller binding, and vault parity. Keep the live Muya and GUI outside the test runs.
