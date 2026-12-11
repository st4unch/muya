---
status: done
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
    status: done
    depends_on: [ui5016-A]
    checkpoint: "ceac4437a0da0209503d97dc8b5854f56e02d204"
    wall_clock_started_at: "2026-12-11T20:12:00+03:00"
    retries: 0
    previous_strategy_hashes: []
  ui5016-C:
    title: "Appearance sections + font family (AC16-AC25), then AC26"
    status: done
    depends_on: [ui5016-B]
    checkpoint: "f5ae25a4a809063dde9c72583edda0c618c23879"
    wall_clock_started_at: "2026-12-11T20:50:00+03:00"
    retries: 0
    previous_strategy_hashes: []
---

## Phase Outputs

### ui5016-A ✅ — 2026-12-11
**Changed files:** ShortcutLogic.swift, Shortcuts.swift, main.swift, DebugP3.swift, P3Tests.swift, verify-p3.sh, docs/native/parity.md
**Concrete checks:** build.sh test 470/0; verify-p3 (P3_INPROCESS=1) all ⌘B/⇧⌘B/menu-keys checks PASS; 1 FAIL "a file handed over by Finder opens" fails identically on baseline 2331bd8 → pre-existing, AC5 waived by orchestrator (not a regression; none of the changed files touch the open-file path).
**Decisions:** plain ⌘B swallowed in the key monitor before the overlay guard (synthetic events showed AppKit matching the ⇧⌘B menu item on plain ⌘B).

### ui5016-B ✅ — 2026-12-11
**Changed files:** Frame.swift, FrameWiring.swift, ScreenRoute.swift, UI.swift, main.swift, ResourcesModel.swift (new), ResourcesPage.swift, DebugP3/P4/P7/Inventory/Theme, IconData.swift, SidebarTests, ThemeTests, verify-rail.sh, verify-resources-inventory.sh, verify-p7.sh, SYSTEM.md §15.8, muya-mcp skill + plugin.json 1.0.15
**Concrete checks:** build.sh test 471/0; verify-rail fails=0; verify-resources-inventory 128 PASS fails=0; verify-p7 fails=0 (fake-claude harness logged $1 = --permission-mode since 5.0.10 — fixed, no expectation changed; closes the pre-existing todo item).
**Decisions:** AC6 unit assertion on RailTarget (RailItem not linked into tests), RailItem covered live by verify-rail.

### ui5016-C ✅ — 2026-12-11
**Changed files:** Renderer.swift, Popovers.swift, Appearance.swift, Shortcuts.swift, FrameWiring.swift, DebugTheme.swift, Logic/TerminalFontLogic.swift (new), Tests/TerminalFontTests.swift (new), verify-appearance.sh (new)
**Concrete checks:** verify-appearance all passed; build.sh test 474/0; AC26: verify-p7, verify-rail, verify-resources-inventory, verify-term-features exit 0; verify-p3 1 FAIL = the Finder open-file check, pre-existing on baseline 2331bd8 → waiver from phase A extended to AC26.
**Decisions:** OverlayPopover re-clamps on window resize only for scrolling cards (`scrolls`), other users unchanged. `terminal-font` field order family/resolved/bold/fallback/scale/cell/tiles/tileCells; checks match fields individually.
**Not done:** dark/light popover screenshots (screen locked; screencapture cannot capture).

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-11 | native/app/Sources/App/Shortcuts.swift | ⇧⌘B toggles Agents panel; plain ⌘B swallowed | AC1-AC3 |
| 2026-12-11 | native/app/Sources/App/AgentsPanel.swift | Filter tabs shrink/truncate inside the track, stable across selection (operator bug report, out of PRD) | — |

## Decisions
- Operator-reported Agents filter-tab overflow fixed in this branch as a separate commit (ceac443) with verify-agents-filter.sh (12 PASS); not a PRD AC.

## Lessons
