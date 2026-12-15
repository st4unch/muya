---
status: done
prd: docs/prd-pending-approvals-everywhere.md
branch: fix/gateway-operator-private-egress
---

# Progress — pending approvals on Control and MCP

- 2026-12-15 — Operator asked for the approval area on the Control and MCP pages, so an agent's server can be approved
  without opening the MCP page. Decided (agent): keep the address rule as shipped (approval is the control) and show the
  host's network on the card ("this Mac" / "internal network" / "internet") so the operator sees what they approve.
  Same branch as the private-egress fix: both change agent-added servers and will ship together as 5.0.21.
- 2026-12-15 — Implemented. Decisions (agent):
  - Network is stored on `AddedBy.network` (persisted, optional) when the agent adds or edits a server, and
    `host_verdict` now returns the classification, so building a row never resolves a name. Row field: `wants.network`.
  - Classification (`remote::network_of`): loopback or an address of one of this Mac's interfaces (libc `getifaddrs`,
    already a dependency) = "this Mac"; private / unique-local / CGNAT = "internal network"; else "internet". The most
    sensitive address wins for a name with several. `GatewayManager.wantsText` now also prints "(network)" so the
    per-row text matches the card.
  - `PendingApprovalsView` is hosted by frame in `AgentsPanel` (above the filter; `pendingShift` moves filter and list
    down and feeds `wantedHeight`) and in the MCP page's left column above the gateway card (the server list lives in the
    right pane, so the column is the always-visible top of the page). Approve sends the hash of the card shown; after an
    action it posts `.gatewayNotice`, which reloads every instance and the MCP list. Reloads also on window focus and when
    Control is shown again (the app can start before the daemon answers).
  - Debug socket: `gw-pending-rows`, `gw-pending-size`, `gw-pending-press`.
  - Evidence: `cargo test --workspace --no-fail-fast` 1172 passed / 0 failed (new tests: network classification, row
    carries network); `bash app/build.sh test` 506 tests, 0 failures; `bash app/verify-mcp-pending-approval.sh` 25 PASS,
    0 failures (AC1-AC7, real buttons, Approve then the tool answers through the gateway). Screenshots (dark and light,
    both pages) read and compared with the MCP rows: same card style and buttons, Theme tokens only.
  - Not covered by a live check: approving a card whose definition the agent changed in the meantime is covered by the
    Rust consent-hash tests, not by the GUI script.
- 2026-12-15 — Change (operator request, Turkish: "control sayfasında sağda çıkmasın altta update bildirimi gibi çıksın"):
  on the Control page the approvals no longer sit in the agents column. `AgentsPanel` is back to exactly its earlier
  code (no `pendingShift`, `wantedHeight` unchanged). `PendingApprovalsView` has a `compact` mode used by
  `MainController.pendingBar`: a ToastCard-style box (`ThemedBox(.popover)`) over the bottom of the terminal area, above
  the composer and status strip, one compact row per server (3 at most, then "+N more — open MCP page"), Reject / Approve
  on the right, "this Mac" in the danger color. It never resizes the PTY grid, is hidden when nothing is pending, and is
  suppressed while another page or the Files screen is up (`refreshFrame`). Same reloads and same approve-the-shown-hash
  rule. The MCP page keeps its cards. Verify script gained: bar 10 pt above the footer, agents list frame and wanted
  height unchanged, bar hidden on another page and back. Result: verify 29 PASS / 0 failures, cargo 1172 passed.
