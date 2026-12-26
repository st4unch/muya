---
status: done
prd: docs/prd-mcp-redesign.md
started: 2026-12-25
---

## Phase Outputs

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|

## Decisions

## Lessons

## Baseline (untouched tree at 43fff30)
| Check | Passed / failed |
|---|---|
| verify-laptop-layout | 111 / 0 |
| verify-resources-inventory | 130 / 0 |
| verify-mcp-layout | 96 / 0 |
| verify-mcp-tools | 108 / 0 |
| verify-mcp-pending-approval | 29 / 0 |
| verify-mcp-gateway | 200 / 6 (old tool list counts, two AC2.2 keyword replies and their total, daemon memory) |

Second design review: every P0 closed after the corrections in the PRD.

## Phase 1: shared parts, Servers, drawer
667 unit tests, 0 failures. mcp-layout 97 / 0, mcp-tools 108 / 0, mcp-pending-approval 29 / 0.

Checks changed on purpose:
- The drawer's tabs are Overview, Configuration, Tools, Diagnostics (were Overview, Tools, Activity, Settings). The calls of one server are in Diagnostics.
- The drawer is 380 to 480 points wide, 560 for Tools (was 320 / 560). Rows are 44 points high (were 48).
- "Idle" is shown in the neutral tone (was a warning): the server starts at its first call.
- New: `mcp-state` names cells whose text is cut although it fits ("cut"); the first build had that fault and no check saw it.

## Phase 2: Inventory
Own table, filters, chips, Sources and Warnings panels, Compare and item drawer (`McpInventoryView`). resources-inventory 130 / 0.

## Phase 3: Activity and Gateway
- Activity: one table from `audit_query` and `audit_tail`, filters, a drawer per call. Copy Details leaves out arguments and response.
- Gateway: two columns from 980 points, a footer that is always in sight, one `prefs.set` with the changed keys (`McpGatewayDraft`). Quit asks when there are unsaved changes.
- `GatewayCardView` and `ModelSearchCard` are gone; `gw-mode`, `gw-reply-format` and `gw-search-*` now pick and then save.

668 unit tests, 0 failures. mcp-layout 118 / 0, mcp-tools 108 / 0, mcp-pending-approval 29 / 0.

## Phase 4: Add Server and Import
- `McpDialog` (steps, fixed footer), `McpServerEditor` (Configuration, Review) and `McpImportSheet` (Select, Review, Result) replace `GatewayServerEditor` and `GatewayImportSheet`.
- Import moves accepted servers one after the other, each with its own hash. A changed configuration goes back to Review; a locked Password Store stops the rest.

## Phase 5: the page as a whole
- New check `verify-mcp-redesign.sh`: both dialogs, a server added and servers moved for real, every tab at 1024 to 2560 points and at 640 points high, Tab, and the texts that must stay.
- Faults it found: table titles kept an old width after a resize in the background; the keyboard stayed in the terminal behind the page; Tab skipped buttons and pop-ups unless macOS' "Keyboard navigation" was on; the count was cut at 1024 points.

## Limits
- No Test Connection before a server is stored: the daemon tests stored servers only. No working directory or scope field: the daemon has none.
- Tab does not stop at the page's Close button (shared by all pages) unless "Keyboard navigation" is on; Escape closes the page.

## Final checks
| Check | Passed / failed |
|---|---|
| unit tests | 669 / 0 |
| verify-mcp-redesign (new) | 135 / 0 |
| verify-mcp-layout | 118 / 0 |
| verify-resources-inventory | 130 / 0 |
| verify-mcp-tools | 108 / 0 |
| verify-mcp-pending-approval | 29 / 0 |
| verify-laptop-layout | 111 / 0 |
| verify-mcp-gateway | 200 / 6, the same six as the baseline |
| verify-mcp-private-egress | not run: it needs a trusted TLS folder |
| verify-pages | 180 / 3, the same three as 5.0.28 |
| verify-p6 | 14 / 0 |
| verify-agent-configuration | 252 / 1, the same one on 43fff30 |
| verify-background-agents | 67 / 5 and then stops at a missing field, the same on 43fff30 |

The app also compiles without the test hooks. Rust was not changed and its tests were not run.

Changed on purpose: the count of the Inventory is "15 of 15" (was "15 of 15 entries"); `text-audit` measures the choice a pop-up shows, not its
longest one. Shared controls: Tab stops at controls marked `keyboard` whatever the macOS setting, a switch reacts to Space only, a held
Command-Return acts once.

Security review: 1 High, 4 Medium, 7 Low. The High (masking could hide what a person allows) is closed by the Reveal rule; with the rule
switched off one unit test and four live checks fail. The second pass found no way around it and three Low, fixed.
Accepted: an unknown field of a stored search model is not shown.

## 5.0.30 (2026-12-26)
Merged with 5.0.29. mcp-redesign, mcp-layout, mcp-tools, mcp-pending-approval, pages and rail pass; resources-inventory 130 / 0, mcp-gateway 204 / 0
(memory against 5.0.29). The fallback step of resources-inventory waited a fixed 2 s for an answer that takes 0.5 to 0.9 s on a quiet Mac
and longer on a busy one; it now waits for the answer.
