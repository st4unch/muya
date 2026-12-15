# Mini-PRD — MCP servers waiting for approval, on Control and MCP

Operator, 2026-12-15: an MCP server an agent adds must be approvable without opening the MCP page. Show the approval
area on the Control page and on the MCP page.

## 1. Problem

An agent-added gateway server waits in `pending_approval` until the operator approves it (docs/prd-agent-add-mcp.md).
Today the only Approve / Reject buttons sit inside its row in the MCP page's server list
(`native/app/Sources/Resources/GatewayManager.swift`, `render()`, `waiting` branch). The operator works on the Control
page (the terminal screen) and does not see that an agent is waiting; the system notification is easy to miss.

## 2. What ships

One reusable view, `PendingApprovalsView` (`native/app/Sources/Resources/PendingApprovalsView.swift`):

- Lists every server whose row has `pending == true` (from `gateway.servers`). Hidden (zero height) when none.
- Per server: title "<name> — an agent wants to add this MCP server", the existing `GatewayManager.wantsText(wants)`
  lines (host or program, vault secret NAMES and how they are sent), the network of the host (2.1), the agent session
  (`addedBy.session`, first 12 chars), and two buttons: Reject (ghost) and Approve (primary).
- Approve calls `gateway.server_approve` with `name` + `consent.definitionHash` of the row it SHOWED (never re-read);
  Reject calls `gateway.server_reject`. After either, it reloads itself and posts `.gatewayNotice` so every other
  instance (and the MCP list) reloads too.
- Reloads on `.gatewayNotice` (the broker's `gateway-agent-added/updated/removed` events already post it,
  `App/Notifications.swift`), when its page is shown, and after its own actions. No polling.

Placed in two places:

- **Control page**: at the top of the left column (`App/AgentsPanel.swift`), above the filter, so it is visible
  without scrolling while terminals run.
- **MCP page**: at the top of the page, above the server list (`Resources/ResourcesPage.swift`, scope `.mcp`). The
  per-row buttons in `GatewayManager` stay.

### 2.1 Where the host is (the operator's safeguard)

The broker adds `wants.network` to a pending remote row: `"this Mac"` (loopback or one of this Mac's own interface
addresses), `"internal network"` (private, ULA, CGNAT) or `"internet"`, from the addresses the host resolved to when the
agent added or edited it (`downstream/agent.rs` `host_verdict` already resolves them; store the result with the
pending record, do not resolve while building rows). The card shows "Connects to <host> (<network>)"; "this Mac" is
drawn in the danger color with "an agent could be listening here".

## 3. Not in scope

Changing what an agent may add (the address rule is decided: approval is the control). A badge on the rail or menu bar.
Approving from a notification action.

## 4. Acceptance (binary)

1. With one pending agent server, the Control page shows its card (name, host + network, secret names, agent) with
   Approve and Reject; with none, the area takes no space.
2. The MCP page shows the same card at the top, above the server list.
3. Approve pressed on the Control page: the server leaves `pending_approval`, the card disappears on BOTH pages, and the
   server's tool works through the gateway.
4. Reject on either page: the server is gone from `gateway.servers` and both cards disappear.
5. A card added while the Control page is open appears without switching pages (driven by `.gatewayNotice`).
6. A host resolving to loopback shows "this Mac" in the danger color; a 192.168.x host shows "internal network".
7. Dark and light screenshots of both pages, compared with the existing MCP rows: same Kit / ThemedButton parts,
   colors only from Theme tokens, English text.
8. `cargo test --workspace` (with `CARGO_HOME` set) and `bash app/build.sh test` stay green; the new verify script passes.

## 5. Integration (grounding)

- Rows + approve/reject RPCs: `crates/muya-core/src/gateway/downstream/mod.rs:400-410` (row: `status`, `pending`,
  `wants`, `consent`), `downstream/agent.rs` (approve / reject, `host_verdict`).
- RPC wrapper: `ResourcesService.gateway(...)` (`Resources/ResourcesService.swift`).
- Event → UI: `App/Notifications.swift:90-110` posts `.gatewayNotice`; `GatewayManager.notice()` reloads on it.
- UI parts: `Kit.label`, `Kit.hstack/vstack`, `ThemedButton(.primary/.ghost)`, the card style of
  `GatewayManager.appendCard`.
- Debug socket (for the verify script): add `gw-pending-rows <control|mcp>` (one line per card: name, network) and
  `gw-pending-press <control|mcp> <approve|reject> <name>` pressing the REAL button; register them where the other
  `gw-*` commands are (`Resources/DebugInventory.swift`).

Protect: the per-row Approve / Reject in GatewayManager, the consent-hash binding (approve only what was shown), the
agent tools and their tests (`crates/muyad/tests/agent_mcp.rs`), verify-mcp-downstream, verify-mcp-private-egress.

## 6. Verify

New `native/app/verify-mcp-pending-approval.sh` (`# muya-verify: gui`): throwaway stack + dev app with a debug socket;
an agent (the fake `claude agents --json` trick of verify-mcp-private-egress.sh) adds a server on `http://localhost`
(a local stand-in MCP fixture), then AC 1–6 through the debug commands, and screenshots of both pages in both themes.
