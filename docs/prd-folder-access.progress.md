---
status: active
prd: docs/prd-folder-access.md
started: 2026-12-11
prd_hash: "12cec2ff056dab2f7c679436bbebe471564e9c2e582291cfcafb77f7afd73f51"
tier_acknowledged: config
phases:
  fa-1:
    title: "Daemons and wire (muya-peer probe, proto 1.5, ptyd FolderProbe, muyad folder_access.probe, SYSTEM.md 15.2): AC1-AC6, AC20, AC23-AC27, AC30, AC36"
    status: done
    checkpoint: "59e920c21f9e9d538ca4116b573c26d84360f2a2"
    wall_clock_started_at: "2026-12-11T23:30:00+03:00"
    retries: 0
    previous_strategy_hashes: []
  fa-2:
    title: "App (offer rule, card, Settings rows, Ask again, hooks, verify-folder-access.sh): AC7-AC17, AC19, AC21, AC22, AC28, AC29, AC31-AC34, then AC18"
    status: in_progress
    depends_on: [fa-1]
    checkpoint: "b8475faba7f1372bbb5652cb81bae894f63c3551"
    wall_clock_started_at: "2026-12-12T00:05:00+03:00"
    retries: 0
    previous_strategy_hashes: []
---

## Phase Outputs

### fa-1 ✅ — 2026-12-11
**Changed files:** muya-proto (1.5, golden 1.4 fixture), muya-peer/src/folder_probe.rs, muya-ptyd (FolderProbe thread, tests/folder_probe.rs), muyad/src/folder_access.rs + rpc.rs gate + read_ptyd arm (tests/folder_access.rs), docs/SYSTEM.md §15.2
**Concrete checks:** proto 20, peer 18, ptyd all green, muyad folder_access 4; full muyad 264/2 — 2 pre-existing (handoff ledger lacks 5.0.15 entry at base aa59513; sidecar tools/list snapshot vs seeded sidecar binary). Verify: all 14 ACs PASS.
**Decisions:** ptyd < minor 5 → Ok {status:"unavailable"} (PRD "answers the RPC with unavailable"); AC30 uses a short real deadline instead of an injected clock; the muyad leg blocks only its own RPC call thread (muyad runs each Rpc concurrently, lib.rs serve_inner), cancel is ignored there.

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|

## Decisions

## Lessons
