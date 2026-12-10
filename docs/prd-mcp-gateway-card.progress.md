---
status: active
prd: docs/prd-mcp-gateway-card.md
started: 2026-12-10
max_retries_per_phase: 4
tier_acknowledged: config
phases:
  phase-1:
    status: in_progress
    checkpoint: "c0b3b6a9c2babbbf188a6855a2f955d5c1149934"
    wall_clock_started_at: "2026-12-10T20:09:49+03:00"
    retries: 0
    previous_strategy_hashes: []
---

## Phase Outputs
PRD drafted 2026-12-10 (round 0 drafter pass: cite check 0 broken, prd-lint 0 P0 / 0 P1). `prd-review` has not run yet and must APPROVE before `prd-run`.

## Changes table
| File | Change | Phase |
|---|---|---|
| docs/SYSTEM.md | §15.8: four rows added (prefs.set key set and whole-file rewrite, audit record fields, scheduled launch argv, Resources page render-skip) | pre-PRD |
| docs/prd-mcp-gateway-card.md | new PRD | PRD |

## Decisions
- D1 mode written through `prefs.set` (validated key), daemon-only write.
- D2 audit list read by a new operator-only muyad RPC `gateway.audit_tail`, parser beside the writer, 256 KiB budget.
- D3 (superseded by D8, software-architect): in Compact a non-bypass Claude scheduled job gets `--allowedTools` for all three meta-tools when any `permissions.allow` entry names muya-mcp (rule c6).
- `prd-review` round 1: APPROVE (P0 = 0), score 82. P1 fixes applied afterwards by software-architect (PRD §0 row R1, §15.5 D16 to D22):
  - D16 (supersedes D8 as the primary answer): scheduled runs keep the Full list. The sidecar's `compact_mode()` answers Full when its environment has `MUYA_SCHEDULE=1`, the marker the scheduler already sets; no scheduler change. Step 0 of Phase 1 is the probe OQ-2 (PRD §17), owned by prd-run-impl: pass builds c3 (AC-6), fail or not runnable builds the launch rule c6 (AC-13). Record the probe result, `claude --version` and the branch taken here.
  - D17: `gateway.audit_tail` has no operator-only guard (AC-5 is the operator call only; `restore.rs` is not extended).
  - D18: the card sits in its own host above `listStack`, outside the rebuilt rows; loads from `select(tab:)` to MCPs, `didShow` on MCPs and the top of `refreshInventory()`.
  - D19: the card shows at most 8 records; any list failure shows "Call list unavailable." and the switch stays usable.
  - D20: an unparsable `muya-app.json` is copied to `muya-app.json.bak` before a save rewrites it.
  - D21: classic Muya 4's Settings save resets `mcpToolMode` to Full (whole-struct write with two keys); accepted, recorded as R11 / AS11, classic not edited.
  - D22: corrections F4, F7 to F13 (AC-3 fixture, AC-11 order, UTC formatter test, cites, counts).
- OQ-2 probe (Phase 1, step 0, 2026-12-10): `MUYA_SCHEDULE=1` on `claude -p "say ok" --strict-mcp-config --mcp-config <tmp>` (Claude Code 2.1.341), one throwaway stdio stub outside the repository that writes the value of `MUYA_SCHEDULE` it sees to a scratch file at start. The file held `1`: the variable reaches a stdio MCP server under `claude -p`. Result: PASS, branch taken: c3 (sidecar `compact_mode()` marker condition); AC-6 applies, AC-13 not applicable.
- Reverses gateway PRD G11, D36, the §UI line and the out-of-scope line; R6 and R25 re-answered as R5 and R4.

## Lessons
(none yet)
