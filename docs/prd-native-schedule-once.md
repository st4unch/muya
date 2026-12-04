# Mini-PRD — a schedule that runs once

## 1. Why

A schedule can run every few minutes, daily or weekly. There is no way to say
**"run this once, at this date and time"** — the operator asked for it
("schedule artık 1 kerelik sunmuyor", 2026-12-04). The only one-time path today is
the separate *Scheduled prompt…* sheet, which types a prompt into a terminal that
must be open, lives in memory only and is lost when Muya quits. A one-off headless
run ("tomorrow 08:00, write the release notes") has nowhere to go.

Checked first: no `once` kind ever existed. Classic's `Schedule` union
(`src/lib/schedules.ts:6-9`) and its editor (`src/components/SchedulesPage.tsx:374-377`)
offer interval / daily / weekly, exactly like Muya 5. So this is a missing feature,
not a regression — the operator is right that they cannot do it, and wrong that it
used to be there. Building it is the honest answer either way.

## 2. What the user gets

* A fourth timing in the schedule editor: **Once**, with a date and a time.
* The card shows "Once, 5 Dec 2026 08:00" and, after it has run, no next run.
* A missed one-off (Mac asleep / Muya quit past the moment) is skipped, exactly
  like a missed daily run — it does not fire late at the next launch.
* Agents can create one through `schedule_create`.

## 3. Model

```rust
Schedule::Once { date: String /* "YYYY-MM-DD" */, time: String /* "HH:MM", local */ }
```

Serialized as `{"kind":"once","date":"2026-12-05","time":"08:00"}`. `next_after`
returns that local instant when it is still in the future, otherwise `None` —
which is all the scheduler needs: `tick` already drops a job from the due map when
`next_after` gives `None` (`schedules.rs:1424-1427`), and `refresh` only re-seeds a
due time from `next_after` (`:1017-1021`). So a one-off fires once and never again,
and a restart after its moment leaves it unseeded = skipped. No new timer code.

## 4. Acceptance criteria

* **AC1** `next_after(Once{future}, now) == that instant`; `next_after(Once{past}, now) == None`.
* **AC2** Creating a `once` job with a past date/time is refused with "Pick a date and
  time in the future."; a bad date with "Use a date like 2026-12-05."
* **AC3** A due `once` job fires exactly once: after `tick` runs it, its due entry is
  gone and a second `tick` fires nothing.
* **AC4** The job survives a round trip through the store as `{"kind":"once",…}` and an
  existing store of interval/daily/weekly jobs still loads unchanged.
* **AC5** The editor offers four timings; picking **Once** shows a date field and a time
  field, and the summary line reads "Once, <date> at <time>".
* **AC6** `schedule_create` accepts `{"kind":"once","date":"…","time":"…"}` and its
  tool description names the option; `tools/list` snapshot updated.
* **AC7** Everything that already passes still passes: Rust workspace suite, Swift suite,
  `verify-schedules*.sh`.

## 5. Integration (grounded, no new invention)

| Touch point | Evidence | What happens |
|---|---|---|
| Enum + serde tag | `native/crates/muya-core/src/schedules.rs:37-57` | add the `Once` variant; `#[serde(tag="kind", rename_all="lowercase")]` gives `"once"` for free |
| Next run | `schedules.rs:234` `next_after` | one arm; no change to callers |
| Validation message | `schedules.rs:292-304` | one match arm (the generic fallback says "Use times like 09:30." today) |
| Firing once | `schedules.rs:1419-1427` `tick` | **unchanged** — `None` already removes the due entry |
| Seeding after restart | `schedules.rs:1013-1021` `refresh` | **unchanged** — a past one-off seeds nothing |
| Editor | `native/app/Sources/App/SchedulesPage.swift:476` (`IconSegmented`), `:620, :635, :707` (kind mapping) | a fourth option and a date row, built from the same `Kit.field` rows as the time row |
| Agent tool | `src-tauri/src/bin/muya_ssh_mcp.rs:618-648` (the sidecar Muya 5 still ships), snapshot `native/crates/muya-core/tests/snapshots/tools-list.json` | `kind` enum gains `once`, plus a `date` property; snapshot regenerated |
| Existing jobs | `Store`/`Job` in `schedules.rs:86-123` | untouched fields; adding an enum variant does not change how the three old kinds serialize |

Protected (must not change behaviour): the *Scheduled prompt…* sheet
(`ScheduledPromptSheet.swift`), interval/daily/weekly timing, the multi-times
feature (`extraTimes`), the window/service lock hand-over in `tick`, and
`schedule_run_now`.
