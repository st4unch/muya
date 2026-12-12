---
status: done
prd: docs/prd-terminal-groups.md
started: 2026-12-11
phase0_base: "942b2ef604640920886e4f3cc47e765482638286"
prd_hash: "5495074050d67bbc27093bf235514caf07c4a5de6376b1ed5b1b2d9f5a1cf7ba"
tier_acknowledged: config
phases:
  tg-0:
    title: "Logic and persistence"
    status: done
    checkpoint: "942b2ef604640920886e4f3cc47e765482638286"
    wall_clock_started_at: "2026-12-11T22:10:00+03:00"
    retries: 0
    previous_strategy_hashes: []
  tg-1:
    title: "List, menu, debug hooks"
    status: done
    checkpoint: "32b8e00fdce9081cc6d55f4b217ef51c2cc8b2aa"
    wall_clock_started_at: "2026-12-11T22:36:00+03:00"
    retries: 0
    previous_strategy_hashes: []
    depends_on: [tg-0]
  tg-2:
    title: "Group sheet and the old-daemon guard"
    status: done
    checkpoint: "de78fde24063672f07688d7e30cc56dcdceaae5f"
    wall_clock_started_at: "2026-12-11T22:55:00+03:00"
    retries: 0
    previous_strategy_hashes: []
    depends_on: [tg-1]
  tg-3:
    title: "Splits inside groups, lifecycle, accessibility, regression guard"
    status: done
    checkpoint: "699970655bc9ce9a22abeed13f7d1c7a1c59e694"
    wall_clock_started_at: "2026-12-11T23:20:00+03:00"
    retries: 0
    previous_strategy_hashes: []
    depends_on: [tg-2]
---

## Phase Outputs

### tg-0 ✅ — 2026-12-11
**Changed files:** Logic/TerminalGroupLogic.swift (new), Logic/SessionUIStore.swift, App/Model.swift, Tests/TerminalGroupTests.swift (new), Tests/main.swift
**Concrete checks:** build.sh test 485/0; verify: AC-1..AC-7 + AC-23 unit PASS (HIGH).
**Decisions:** C1 forgetUI/GC `ui.tgroups` guards moved into tg-1 scope by the orchestrator (not tested in Phase 0; no consumer yet). `removeUnit` added for AC-3/AC-21.

### tg-1 ✅ — 2026-12-11 (verify PASS; D5 SPLITS defect fixed in tg-3)
**Changed files:** Theme icon + ThemeTests (43), App/TerminalGroups.swift (new), App/DebugGroups.swift (new), AgentsPanel.swift, Model.swift (C1 guards), verify-groups.sh (new)
**Concrete checks:** build.sh test 486/0; verify-groups.sh 0 failures (AC-8, 9, 12-16, AC-17 app-restart half).
**Decisions:** AC-17 daemon-side restore half moved to tg-3 (needs the verify-session-identity.sh ptyd-respawn path; run-dev.sh has none).

### tg-2 ✅ — 2026-12-11
**Changed files:** App/Dialogs.swift (sheet), App/TerminalGroups.swift, App/DebugGroups.swift, verify-groups.sh
**Concrete checks:** build.sh test 486/0; verify-groups.sh 0 failures (AC-10, AC-11, AC-18 incl. schema-2 file → enabled=0).
**Decisions:** tg-1 verify found D5 SPLITS-section defect (a split whose panes are grouped renders under GROUPS and SPLITS; duplicate ⌘1-9 ids) → fixed in tg-3.

### tg-3 ✅ — 2026-12-11 (verify: AC-17..AC-25 + carried items PASS)
**Changed files:** AgentsPanel.swift (nested split units, SPLITS exclusion), Dialogs.swift (AX labels), DebugGroups.swift (tgroup-filter), verify-groups.sh (+restore mode), docs/SYSTEM.md §15.4, CHANGELOG.md
**Concrete checks:** build.sh test 486/0; verify-groups.sh 127 PASS / 0 FAIL (main + restore stacks); verify-split-groups/split/switch-guard exit 0; AC-25 grep checks empty.
**Decisions:** carried tg-1 D5 defect fixed; AC-17 daemon-restore half done in verify-groups.sh `restore` mode (verify-session-identity.sh is not a §5 path).

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|

## Decisions

## Lessons
