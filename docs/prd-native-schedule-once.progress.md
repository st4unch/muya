---
status: active
started: 2026-12-04
---

# Progress — a schedule that runs once

- 2026-12-04: PRD written. Checked that no `once` kind ever existed in classic either
  (`src/lib/schedules.ts:6-9`, `SchedulesPage.tsx:374-377`), so this is a new capability.
- 2026-12-04: implemented. `Schedule::Once { date, time }` in
  `native/crates/muya-core/src/schedules.rs` (variant, `next_after` arm, two `validate`
  messages; `tick` and `refresh` untouched as planned), the editor's fourth timing with
  a date row in `SchedulesPage.swift` (the field prefills today when the form has none),
  `date` through `ScheduleJob`/`ScheduleDraft` and the "Once, <date> at <time>" summary in
  `PageLogic.swift`, and `once` in the `schedule_create` / `schedule_update` schema of the
  MCP sidecar (`src-tauri/src/bin/muya_ssh_mcp.rs`) with the tools/list snapshot regenerated.
- Tests: 4 new Rust tests (AC1–AC4), Swift `PageTests` assertions (AC5 summary),
  and a live section in `native/app/verify-pages.sh` (AC2, AC5 on the real editor).
