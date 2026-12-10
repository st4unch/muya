---
status: done
prd: docs/prd-mcp-gateway-card.md
started: 2026-12-10
max_retries_per_phase: 4
tier_acknowledged: config
phases:
  phase-1:
    status: done
    checkpoint: "c0b3b6a9c2babbbf188a6855a2f955d5c1149934"
    wall_clock_started_at: "2026-12-10T20:09:49+03:00"
    retries: 0
    previous_strategy_hashes: []
---

## Phase Outputs

### phase-1 ✅ — 2026-12-10
**Changed files:** native/crates/muyad/src/rpc.rs, native/crates/muyad/tests/rpc.rs, native/crates/muya-core/src/app_prefs.rs, native/crates/muya-core/src/gateway/audit.rs, native/crates/muya-mcp/src/gateway.rs (compact_mode only), native/crates/muya-mcp/tests/gateway.rs, native/app/Sources/Resources/{GatewayCardLogic,GatewayCard,ResourcesService,ResourcesPage,DebugInventory}.swift, native/app/Tests/{GatewayCardTests,main}.swift, native/app/build.sh, native/app/verify-resources-inventory.sh, CHANGELOG.md, claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md, docs/SYSTEM.md
**Concrete checks:** verify-resources-inventory.sh gateway fails=0 (screenshot checked: card first on MCPs, Compact helper, 3 rows); perf + fallback 20 PASS (click 6.6/5.8 ms, listBuilds unchanged); Swift 470/0; muya-mcp 20+7+3 pass incl. hash pin 9b1dc852; new Rust tests for AC-1/3/5/6 pass. Verifier: 8/8 PASS; AC-12 rated MEDIUM confidence only because `cargo test -p muyad` was not fully green (the pre-existing socket timeouts below), not because of the protection diff, which listed exactly the two allowed files. OQ-2 passed (MUYA_SCHEDULE=1 reaches a stdio server under claude -p 2.1.341) → c3; AC-13 not applicable.
**Pre-existing, not this phase:** muyad tests `broker` (a_live_broker_socket_is_not_taken_over) and `gateway_audit` (4) and two pty tests in `rpc` time out on the broker/terminal socket. The same `broker`/`gateway_audit` failures reproduce on e6ceeaf (before any of today's changes; no Rust diff e6ceeaf..c0b3b6a). They passed in the parent PRD run earlier the same day, so the cause looks environmental; tracked in tasks/todo.md.
**After done:** `3c2a079` fixed two Low security-review findings (audit tail opens day files with O_NONBLOCK so a FIFO is skipped; the prefs `.bak` is created with create_new, never written through a symlink); muya-core audit 8/0 and muyad rpc prefs 3/0 + gateway_audit_tail 1/0 rerun green; no new test (the FIFO case needs a planted FIFO in the 0700 audit dir). Pre-PR review: restored main's `docs/prd-verify/step-output-phase-{1,2}.md` (prd-update-keeps-sessions evidence the gateway run had overwritten); Compare-matrix detail key now uses the snapshot generation (it was keyed on workspace-scoped rows and could stay stale).
**Decisions:** card split into GatewayCardLogic.swift (pure, unit-tested) + GatewayCard.swift (view); card host in a listColumn stack beside listStack, hidden off the MCPs tab; plugin.json not bumped (release step).
PRD drafted 2026-12-10; `prd-review` APPROVE after 2 rounds (P0 = 0 both rounds); `prd-run` phase-1 done the same day.

## Changes table
| File | Change | Phase |
|---|---|---|
| docs/SYSTEM.md | §15.8: four rows added (prefs.set key set and whole-file rewrite, audit record fields, scheduled launch argv, Resources page render-skip) | pre-PRD |
| docs/prd-mcp-gateway-card.md | new PRD | PRD |
| native/crates/muyad/src/rpc.rs, native/crates/muyad/tests/rpc.rs | prefs.set accepts validated mcpToolMode; gateway.audit_tail RPC (da88bfd, 58f9525) | AC-1, AC-5 |
| native/crates/muya-core/src/app_prefs.rs | .bak before rewriting an unparsable file (da88bfd; hardened 3c2a079) | AC-1 |
| native/crates/muya-core/src/gateway/audit.rs | tail(): byte-bounded newest records, six fields (241ed33; O_NONBLOCK 3c2a079) | AC-3 |
| native/crates/muya-mcp/src/gateway.rs, tests/gateway.rs | compact_mode() answers Full under MUYA_SCHEDULE=1; scheduled-run test (c3802d7) | AC-6 |
| native/app/Sources/Resources/GatewayCardLogic.swift, ResourcesService.swift, Tests/GatewayCardTests.swift | card logic and RPC calls, unit tests (701ce6f) | AC-8 |
| native/app/Sources/Resources/GatewayCard.swift, ResourcesPage.swift, DebugInventory.swift, verify-resources-inventory.sh | card view, page wiring, gw-card/gw-mode hooks, gateway step (f87264d, 3f70b32) | AC-9 |
| native/app/verify-resources-inventory.sh | perf step guards the render-skip across card updates (b93cd65) | AC-11 |
| CHANGELOG.md, claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md, docs/SYSTEM.md | 5.0.15 entry, skill wording, SYSTEM rows, OQ-2 result (cb65b75) | AC-12 |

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
