# PRD: A compact Schedules page (Muya 5)

## Goal
The Schedules page was a grid of big cards, three stat tiles' worth of header and a tall runner box before the first
schedule. With more than a few schedules you scroll to find one. Make it dense and scannable: one row per schedule.

## What changes
- Schedule cards become a table: one row (42 pt) per schedule under a column header. Columns: on/off switch, name with a
  state pill (Success / Failed / Running / Waiting / Never run), when, folder or target session (middle-truncated, full
  text in the tooltip), last run, next run, runs "12 ✓ 1 ✗", and icon buttons Run now, History, Edit, Delete (tooltips).
- Rows sorted: running first, then soonest next run, then off schedules. Hover highlight; double-click or Return edits.
- Intro paragraph becomes one secondary line (full text in the tooltip).
- "Run when Muya is closed" becomes one thin strip: title, state ("Run by the Muya service" etc.), short note.
- The four stat tiles become one summary line: "1 schedule · 1 on · 4 runs · 75% success · last failure: none".
- Narrow windows: folder, runs, last run, then when drop out in that order (`ScheduleListLayout`, unit-tested);
  switch, name, next run and the action buttons are always shown and never clipped.

## What must not break (protection list)
Toggle on/off; Run now (disabled and labelled while running/waiting); History sheet; Edit sheet; Delete (confirm sheet,
disabled while running); New schedule; Scheduled prompt…; the runner states (service / here / other / none) and the
warning banner; running state; once-schedules; session-target schedules ("Session · name"); empty state; keyboard
(arrows move, Return edits); daemon `schedules-changed` reloads; `sched-view` debug output (the verify script reads it).

## Verify plan
- Unit tests: sort order, summary line, column layout at 1200/900/700/560/460 pt.
- `native/app/verify-pages.sh` (Schedules section) drives create/validate/toggle/run/history/edit/delete/once through
  the debug socket and screenshots light and dark: pages-schedules, -running, -schedule-editor, -history, -once.
- Look at the screenshots: dense, aligned, nothing clipped, consistent with the MCP and Sessions pages.
