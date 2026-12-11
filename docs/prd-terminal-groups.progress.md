---
status: active
prd: docs/prd-terminal-groups.md
started: 2026-12-11
phase0_base: "942b2ef604640920886e4f3cc47e765482638286"
prd_hash: "5495074050d67bbc27093bf235514caf07c4a5de6376b1ed5b1b2d9f5a1cf7ba"
tier_acknowledged: config
phases:
  tg-0:
    title: "Logic and persistence"
    status: in_progress
    checkpoint: "942b2ef604640920886e4f3cc47e765482638286"
    wall_clock_started_at: "2026-12-11T22:10:00+03:00"
    retries: 0
    previous_strategy_hashes: []
  tg-1:
    title: "List, menu, debug hooks"
    status: pending
    depends_on: [tg-0]
  tg-2:
    title: "Group sheet and the old-daemon guard"
    status: pending
    depends_on: [tg-1]
  tg-3:
    title: "Splits inside groups, lifecycle, accessibility, regression guard"
    status: pending
    depends_on: [tg-2]
---

## Phase Outputs

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|

## Decisions

## Lessons
