---
status: active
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
