---
status: active
prd: docs/prd-pending-approvals-everywhere.md
branch: fix/gateway-operator-private-egress
---

# Progress — pending approvals on Control and MCP

- 2026-12-15 — Operator asked for the approval area on the Control and MCP pages, so an agent's server can be approved
  without opening the MCP page. Decided (agent): keep the address rule as shipped (approval is the control) and show the
  host's network on the card ("this Mac" / "internal network" / "internet") so the operator sees what they approve.
  Same branch as the private-egress fix: both change agent-added servers and will ship together as 5.0.21.
