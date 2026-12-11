---
status: active
prd: docs/prd-ui-batch-5016.md
prd_hash: "08c5ce957f12b12fef3def66aab16c28729ac1b44001f9877f7c138e2c76c73e"
started: 2026-12-11
tier_acknowledged: config
tier_warning_at_runtime: false
phases:
  ui5016-A:
    title: "Shortcut ⇧⌘B (AC1-AC5)"
    status: done
    checkpoint: "2331bd8137b3bb59bb0de66028f9d686978fbb17"
    wall_clock_started_at: "2026-12-11T19:20:02+03:00"
    retries: 1
    previous_strategy_hashes: ["docs/native/parity.md,docs/prd-verify/step-output-ui5016-A.md,native/app/Sources/App/Shortcuts.swift,native/app/Sources/Logic/ShortcutLogic.swift,native/app/Tests/P3Tests.swift:Shortcuts.swift:46-47,ShortcutLogic.swift:113-117,P3Tests.swift:80-82"]
  ui5016-B:
    title: "MCP page (AC6-AC15)"
    status: in_progress
    depends_on: [ui5016-A]
    checkpoint: "ceac4437a0da0209503d97dc8b5854f56e02d204"
    wall_clock_started_at: "2026-12-11T20:12:00+03:00"
    retries: 0
    previous_strategy_hashes: []
  ui5016-C:
    title: "Appearance sections + font family (AC16-AC25), then AC26"
    status: pending
    depends_on: [ui5016-B]
---

## Phase Outputs

### ui5016-A ✅ — 2026-12-11
**Changed files:** ShortcutLogic.swift, Shortcuts.swift, main.swift, DebugP3.swift, P3Tests.swift, verify-p3.sh, docs/native/parity.md
**Concrete checks:** build.sh test 470/0; verify-p3 (P3_INPROCESS=1) all ⌘B/⇧⌘B/menu-keys checks PASS; 1 FAIL "a file handed over by Finder opens" fails identically on baseline 2331bd8 → pre-existing, AC5 waived by orchestrator (not a regression; none of the changed files touch the open-file path).
**Decisions:** plain ⌘B swallowed in the key monitor before the overlay guard (synthetic events showed AppKit matching the ⇧⌘B menu item on plain ⌘B).

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-11 | native/app/Sources/App/Shortcuts.swift | ⇧⌘B toggles Agents panel; plain ⌘B swallowed | AC1-AC3 |
| 2026-12-11 | native/app/Sources/App/AgentsPanel.swift | Filter tabs shrink/truncate inside the track, stable across selection (operator bug report, out of PRD) | — |

## Decisions
- Operator-reported Agents filter-tab overflow fixed in this branch as a separate commit (ceac443) with verify-agents-filter.sh (12 PASS); not a PRD AC.

## Lessons
