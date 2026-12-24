# PRD — Find Muya resources from agents

## 1. Problem

An agent in a connected MCP client needs to find resources that Muya already lists. A Claude skill can be visible in Resources while the current Codex session has no entry for it.

## 2. Scope and contract

| Tool | Input | Result |
|---|---|---|
| `search_resources` | Optional `query`, `kind` (`agent`, `skill`, `hook`, `plugin`), `provider` (`claude`, `codex`, `opencode`), `limit`, `offset` | Matching inventory rows with stable IDs and a next offset. Blank query lists resources. |
| `read_resource` | One `id` from search | Resource details. Include bounded Markdown skill content or file-backed agent instructions, including Codex TOML instructions. The source file accompanies instructions so relative references can be resolved. For hooks, describe the event and handler type. For plugins, show the associated inventory rows. |

V1 searches locally by name, description, provider, kind, plugin and event. Exact name matches rank first. Search works across providers by default. Hooks and plugins are returned as inventory data, with no execution or installation. The document reader accepts inventory IDs and reads only regular Markdown or Codex agent sources discovered by the scanner, returning no raw agent configuration. Search results avoid raw configs, hook command lines, environment values and filesystem source paths. The document body is caller-visible local content. It receives the broker's existing Vault redaction when the Vault is unlocked.

## 3. Acceptance

- [x] AC1 — Both tools appear in the full MCP list. The compact list stays at nine tools and can discover and call both through the gateway.
- [x] AC2 — A live sidecar and daemon with an isolated home find a Claude skill by words in its description, return its body by ID, and enumerate all four kinds.
- [x] AC3 — Provider and kind filters compose. Pages have stable order. Exact names rank ahead of description-only matches.
- [x] AC4 — An unknown ID, stale document or unsafe file path fails with an actionable result. Hooks return metadata without exposing inline commands. Disabling Inventory disables both tools.

## 4. Protected interfaces

Keep the app-only full Inventory RPC, the existing scan scheduler and cache schema, the 45 classic tool definitions and the compact tool list. The resource endpoints consume the shared typed snapshot.

## 5. Integration

- `native/crates/muyad/src/inventory_host.rs` owns the snapshot shared with the Resources page.
- `native/crates/muya-core/src/inventory/model.rs` supplies inventory IDs, descriptions and kind/provider fields.
- `native/crates/muya-core/src/broker.rs` serves the resource calls through the existing local socket.
- `native/crates/muya-tool-catalog/src/native_tools.rs` declares both MCP schemas. `native/crates/muya-mcp/src/main.rs` uses the same dispatch for direct calls and the gateway.
