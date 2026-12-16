---
status: done
prd: docs/prd-schedules-compact.md
started: 2026-12-16
---

## Phases
- Logic: `sortedForList`, `scheduleSummaryParts`, `ScheduleListLayout` in `PageLogic.swift` + tests in `PageTests.swift`.
- View: `SchedulesPage.swift` — `ScheduleRowView` / `ScheduleHeaderView` replace `ScheduleCardView`.

## Decisions
- Frame-based row layout driven by one pure function so header and rows align and narrow widths are testable.
- The old runner box had no control, only a state line; the strip keeps that state and its colours.
