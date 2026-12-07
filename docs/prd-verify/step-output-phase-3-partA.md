# Step Output — Phase: phase-3, part A (daemon) (PRD `docs/prd-update-keeps-sessions.md`)

> Append-only. Each implementation/fix round is added as a new `## Retry N` block. Do not delete earlier retries.
> Created by Claude · Classification: INTERNAL

---

## Retry 0 (part A: P3.5, P3.4 daemon half, `sessions.registry` link facts)

**Date:** 2026-12-07
**Subagent:** backend-developer (model claude-opus-5-5)
**Base:** 72eb300 (phase 2, daemon). Binding plan: `docs/prd-verify/phase-3-plan.md` §4, §6, §7, §9.
**Not in this part:** everything under `native/app` (P3.1-P3.3, app half of P3.4, P3.6, AC28-AC35 live checks).

### Status

Done for part A. New unit/integration tests pass; every new guard has a negative control that fails when the guard
is removed; full `muyad`/`muya-core`/`muya-ptyd`/`muya-peer` suites are green; the release binaries carry no test
hooks. AC28-AC35 are app-side or live (part B); this part supplies the daemon contract they depend on.

### What changed

| File | Change |
|---|---|
| `crates/muyad/src/registry.rs` | `Entry.pid_started` (µs since epoch, additive, optional). `pid_start_time(pid)` (`proc_pidinfo` `PROC_PIDTBSDINFO`). `Unnamed` + `Registry::adopt(unnamed, taken)`: match `(id, pid, pid_started)` else mint + record; reused id/pid with another start time = new uuid and the stale entry loses its id/pid; listed-exited sessions match by `(id, pid)` (their pid may be reused); unreadable registry = no uuid. `on_spawn_started` (on_spawn now records the start time). `reconcile` clears `pid_started` when the pid changes, and applies the idle-replacement (`Planned`) exemption also on this muyad's first judgement (the previous link may have been an unreconciled 1.3 one: without this, sessions the user ended under 1.3 came back after the idle replacement). `known_uuids(path)`. `wire_with(ptyd_linked, unadopted)`; `wire()` = `wire_with(false, 0)`. |
| `crates/muyad/src/lib.rs` | `reconcile_registry` adopts uuid-less listed sessions **before** the D18 judgement (so an adopted session is held); the "not held" judgement stays gated on `ptyd_keeps_uuids`. Spawn under a pre-1.4 ptyd records the entry and keeps the uuid when the registry is readable (replaces `tracked.then_some(uuid)`). `adopted_gen` marks the link whose list + adoption + attach finished. `registry_wire` adds `ptyd_linked` / `unadopted`; without a registry it answers `unreadable: true, ptyd_linked: false`. `start_persistence` runs the scrollback GC once, before the I/O thread. |
| `crates/muyad/src/scrollback_host.rs` | `Gc` + `gc_orphans(state_dir)`: under the registry `flock`, re-reads the registry; deletes only regular files named `<uuid>.bin` whose uuid no entry (any state) names; skips entirely when the file is missing, unparsable or of another schema. |
| `crates/muyad/src/restore.rs` (outside the owned list: one test literal only), `registry.rs` tests | two existing `Entry { .. }` test literals gained `pid_started: None` (required by the new field; no assertion changed). |
| `crates/muyad/tests/registry.rs` | 11 new tests and a local `ListingPtyd` stand-in (lists uuid-less sessions, answers `Attach`). |

`muya-proto` untouched: muyad mints the uuid, `Spawned` needs no field. `rpc.rs` untouched: `sessions.registry` already
returns `registry_wire()` verbatim and stays app-only.

### Contract for part B (`sessions.registry` reply, all additive)

| Field | Type | Meaning |
|---|---|---|
| `schema` | int | unchanged (1) |
| `sessions[]` | array | unchanged: `uuid, id, pid, cwd, kind, agent_session_id, state` |
| `unreadable` | bool | unchanged; now also `true` when this muyad keeps no registry (no state dir) |
| `stale` | bool | unchanged |
| `ptyd_linked` | bool | **new.** `true` only when the ptyd link is up, phase normal, and its list + uuid adoption + attach finished; `false` during a link, handoff or replacement |
| `unadopted` | int | **new.** live sessions in muyad's table still without a uuid (non-zero only when the registry cannot record one: newer schema / no registry) |

Absent fields (old muyad) = not ready. Notes for the migration: `pending_restore` entries carry `id: null, pid: null`
(the reconcile clears them), so legacy `id:pid` keys of those entries cannot be mapped from this reply; and
`sessions.registry` never starts a link itself (unlike `upgrade.status`), so `ptyd_linked` stays `false` until something
else links. `list` (`SessionInfo.uuid`) now carries a uuid for sessions of a 1.3 ptyd
whenever the registry is readable, stable across muyad restarts while the same process runs.

### Tests

New (tests/registry.rs): `registry_adopts_pre_1_4_session_by_id_pid_and_start_time`,
`registry_adopts_pre_1_4_session_mints_and_records_a_uuid`,
`registry_adopts_pre_1_4_reused_pid_with_a_new_start_time_gets_a_new_uuid`,
`registry_adopts_pre_1_4_nothing_on_an_unreadable_registry`,
`registry_adopts_pre_1_4_exited_session_is_not_restored_after_idle_replacement`,
`registry_adopts_pre_1_4_session_and_never_restores_it_twice` (real link to a minor-3 and a minor-4 stand-in, two muyad
starts each), `registry_wire_reports_ptyd_linked_and_unadopted`, `registry_wire_is_not_linked_before_adoption_finishes`,
`scrollback_gc_deletes_orphans_and_keeps_known`, `scrollback_gc_leaves_everything_when_the_registry_is_unreadable`
(missing / corrupt / schema 2 / schema 0; registry byte-identical), `scrollback_gc_runs_when_persistence_starts`.

Results (from `native/`, `--features test-hooks`):

| Run | Result |
|---|---|
| `cargo test --test registry` | 25 passed, 0 failed (14 existing + 11 new); `--lib registry` 24 passed |
| `cargo test -p muyad -p muya-core -p muya-ptyd -p muya-peer --no-fail-fast`, final code, sidecar seeded (gitignored, not committed) | 840 passed, 0 failed, 21 ignored across 43 binaries |
| first full run (before the idle-replacement fix, sidecar missing) | 835 passed; only the 4 `tests/broker.rs` tests failed, for the missing sidecar; 4 passed once it was seeded |
| `cargo build --release -p muyad -p muya-ptyd` + `scripts/check-no-test-hooks.sh` | `2 binaries clean` |

Negative controls (each guard removed, the named test run, then the file restored; all 11 fail as they should):

| # | Guard removed | Failing test |
|---|---|---|
| NC1 | adoption result not applied to the listing | `registry_adopts_pre_1_4_session_and_never_restores_it_twice` |
| NC2 | adopted sessions left out of `Held` (judged before adoption) | same (minor-4 round: entry turns `pending_restore`) |
| NC3 | start time ignored in the match | `registry_adopts_pre_1_4_reused_pid_with_a_new_start_time_gets_a_new_uuid` |
| NC4 | uuids minted with an unreadable registry | `registry_adopts_pre_1_4_nothing_on_an_unreadable_registry` |
| NC5 | "not held" judgement ungated for a pre-1.4 ptyd | `registry_pre_1_4_ptyd_is_not_judged` (existing, Phase 2) |
| NC6 | `ptyd_linked` = raw `is_linked()` | `registry_wire_is_not_linked_before_adoption_finishes` |
| NC7 | no-registry reply reads as readable | `registry_wire_reports_ptyd_linked_and_unadopted` |
| NC8 | GC ignores the known uuids | `scrollback_gc_deletes_orphans_and_keeps_known` |
| NC9 | GC runs against a missing/unreadable/other-schema registry | `scrollback_gc_leaves_everything_when_the_registry_is_unreadable` |
| NC10 | GC not called at start | `scrollback_gc_runs_when_persistence_starts` |
| NC11 | `Planned` exemption only after the first judgement (the pre-fix code) | `registry_adopts_pre_1_4_exited_session_is_not_restored_after_idle_replacement` (exited entry came back as `pending`) |

### Security review (rule 6; `company-security-rules.md` not present on this host, checklist applied by hand)

- Caller gate unchanged: `sessions.registry` stays app-only (`rpc.rs` gate untouched).
- MAC on resume facts unchanged: adopted / minted entries are `kind: shell` with no facts and no `facts_mac`; nothing
  in adoption can make a restore run an agent. `pid_started` is not a resume fact.
- File locks: GC holds `session-registry.lock` across read and delete; registry writes keep temp + fsync + rename.
- GC deletes only regular files (`DirEntry::file_type`, no symlink follow) whose stem passes `is_uuid` and ends `.bin`.
- `unsafe` `proc_pidinfo`: zeroed buffer, return size checked; `pid <= 0` refused.
- Finding (Low, accepted): `pid_started` / `id` / `pid` in the `0600` registry are not MAC-bound, so a same-user
  writer of the file could steer which uuid a 1.3 session gets. Such a writer can already rewrite the whole file; it
  cannot gain an agent restore (facts MAC). No fix.
- Security-Review: done (Claude) - 1 findings, 0 fixed (1 Low accepted)

### Open issues

1. A 1.3 link never reconciles, so the liveness marker and `teardown_at` are not written under it. When a 1.3 ptyd
   dies (not an idle replacement), the next 1.4 link judges its entries with no teardown reference: `live` ones and
   also `exited` ones (the user's own exits) are restored once (D18 errs toward restoring). Not a double restore.
2. A live 1.3 session whose start time cannot be read (`proc_pidinfo` fails) gets a fresh uuid at each muyad start.
3. Phase 2 entries written before this change have no `pid_started`; schema 1 is unreleased, so no field data exists.
