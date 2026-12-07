# Step Output — Phase: phase-3, part B (app) (PRD `docs/prd-update-keeps-sessions.md`)

> Append-only. Each implementation/fix round is added as a new `## Retry N` block. Do not delete earlier retries.
> Created by Claude · Classification: INTERNAL

---

## Retry 0 (part B: P3.1-P3.3, app half of P3.4, P3.6, AC11 additions, AC28-AC35)

**Date:** 2026-12-07
**Subagent:** frontend-developer (model claude-opus-5-5)
**Base:** 496ccb3 (phase 3 part A, daemon). Binding plan: `docs/prd-verify/phase-3-plan.md` §1-§5, §7 part B, §8, §9.
**Not in this part:** `native/crates` (part A, untouched).

### Status

Done. Every AC of part B passes live. `verify-session-identity.sh` ran 3 times in a row, plus a 4th full run after the review edits: 43 PASS, 0 FAIL each time.
AC11 (`from-5.0.12`, real unsigned v5.0.12 daemons built from the tag) passes with the migration and the new uuid
check. All required regressions are green. Three code-level negative controls each fail exactly the check they target.

### Design (as built)

| Piece | Where | What |
|---|---|---|
| State + file | `Sources/Logic/SessionUIStore.swift` (new) | `SessionUIState` (schema 1, `migrated` marker, names, order, pins, openers, selected, groups). `SessionUIFile` writes it with `SecureFile.write` only when migrated, only when the bytes change, and never over a file of a newer schema (AC35). An `id:pid` key is never written. `SessionUIMigration`: `readiness` (reply readable, schema 1, `ptyd_linked`, `unadopted == 0`; a missing field means not ready), `mapping`, `migrate`, `collect` (GC) |
| Store | `Sources/App/Model.swift` | `SessionModel.uiKey` is the uuid once migrated, else `id:pid`. Before migration, `legacyUI` (the 5.0.12 files) is the working copy. It is written back only while the link is older than 1.4 (`legacyWrites`), so a new muyad never sees a legacy write. After migration everything reads and writes `ui`. A spawn learns its uuid from `sessions.registry` right away (muyad records the entry before `Spawned`), and a late uuid goes through one hook, `learnedUUID`, which rekeys. Selection is saved only when the operator chooses it (`select(_:persist:)`); a fallback choice gives way to the saved uuid once that session is back. Saved order is re-applied after every adoption |
| Migration + GC | `Store.uiRegistryAnswer` (from `applyRestore`, every `sessions.registry` answer) | The migration runs once and only when ready. Overlay edits made before it are part of `legacyUI`. GC runs only when ready and no restore runs; it keeps registry uuids ∪ live ∪ placeholders. Close and a placeholder's × call `forgetUI` |
| Splits | `SplitPanes.swift`, `SplitControl.swift`, `UI.swift`, `SessionsRail.swift`, `AgentsPanel.swift` | Groups load and save through the store. The resolve in `storeDidChangeSessions` drops only `id:pid` keys that are not live; uuid keys leave only through GC. The panel and the rail draw `live` groups (members running now). `SplitLogic.dropLegacyKeys` runs only on the legacy pref at load |
| Pins | `FrameWiring.swift`, `AgentsPanel.swift` | `store.isPinned(s)` / `togglePin`: by uuid after migration (a rename keeps the pin, twins are independent), by name before (5.0.12) |
| Placeholders | `RestoreLogic.placeholders(..., names:)` (defaulted) | A restore row shows the session's saved name |
| Workspace scope | none | `apex.selectedRoot` is unchanged (P3.2); checked live |

Rulings applied: §9.1 every registry entry with an id/pid is mapped. §9.2 selection persisted by uuid. §9.3 readiness from
`ptyd_linked` / `unadopted`. §9.4 legacy files only on an older link (stricter than per session). §9.5 pins follow the
session. §9.6 GC every registry answer under the guards.

### Debug commands (`MUYA_TEST_HOOKS` only; `Sources/App/DebugIdentity.swift`)

| Command | Answer |
|---|---|
| `ui-sessions` | per session: `id, uuid, key, name, pinned 0/1, opener, list index, * if selected` |
| `ui-file` | flushes, then `exists= sha= path=` and the file |
| `ui-migration` | `state=done/waiting marker= readonly= status=<reason> gc=<last GC report>` |
| `ui-gc` | one GC pass now with fresh registry + restore status; prints the report |
| `ui-move <from> <to>` | the list's drag-to-reorder (`Store.moveSession`) |
| `splits` / `pins` / `scope` | groups (`id, uuid keys, member names`); pinned sessions (`key, name`); `scope=<root> sessions=<names>` |
| `split-state` | unchanged output, but a uuid key prints as its live session's `id:pid` so older scripts keep working |

App test switch: `MUYA_TEST_DISABLE_UUID=1` keys the UI state by `id:pid` again and leaves `SessionModel.uuid` alone,
so restore, placeholders and annotation still work. Compiled only with `MUYA_TEST_HOOKS`; the release binary has 0 matching strings.

### AC results (live, throwaway stacks; `verify-session-identity.sh` 3 runs: 43 PASS / 0 FAIL each)

| AC | Result | Evidence |
|---|---|---|
| AC11 | PASS | `MUYA_OLD_BIN_DIR=<v5.0.12 unsigned> SCENARIOS=from-5.0.12`: 18 PASS, `RESULT: PASS`. New check `uuid for every 1.3 session, UI state migrated` (3 uuids, `state=done`), plus `names kept`, `pins kept`, `split kept` after the migration |
| AC28 | PASS | scenario `update`: `names`, `order`, `pins`, `selection`, `split group`, `opener`, `workspace scope`, each read back by uuid after the real same-path update (same pids) |
| AC29 | PASS | scenario `crash`: `kill -9` of the stack's ptyd; `...restored with new processes and ptyd ids from 1`, then the same seven checks with suffix `after restore` |
| AC30 | PASS | scenario `migrate`: 138 stale `id:pid` keys plus stale order, opener, pin and group. `migration waits for registry` (schema-2 registry: no file, `waiting: registry unreadable`; ptyd stopped: no file, app not connected, `waiting: no registry answer`; done after `SIGCONT`), `migrated live keys` (schema 1, exactly 3 names, pin, group, opener), `no stale key` |
| AC31 | PASS | `legacy untouched` (sha256 of names/order/openers.json and of the `pinnedAgents` / `muya.splitGroups` values), `migration idempotent` (sha equal after a second launch, `done (from file)`) |
| AC32 | PASS | scenario `gc`: `gc on close` (name, pin and group of the closed uuid gone), `gc on connect` (an injected uuid removed, its group dissolved), `no gc on unreadable registry` (schema-2 registry: file sha unchanged, `skipped: registry unreadable`) |
| AC33 | PASS | `pin is per session` before the update, after the update, before the crash and after the restore (two sessions named `twin`, one pinned) |
| AC34 | PASS | `crash` runs the control body too (`MUYA_TEST_DISABLE_UUID=1`): all 5 sessions came back, the names fell back to the folder names, so the script asserts `control: id:pid keys lose names` |
| AC35 | PASS | `bash app/build.sh test`: 444 tests, 0 failures. 10 new `session ui:` tests: schema-1 round trip, no rewrite of an unchanged state, newer schema left byte-identical, no `id:pid` key on disk, migration mapping (138 stale keys, bare-id groups dropped), pinned name shared by two sessions pins both, rename keeps pin / forget, rekey, readiness matrix, GC; plus the placeholder name |

### Negative controls (code change → rebuild → targeted scenario → revert; final code rebuilt and re-tested)

| # | Change | Result |
|---|---|---|
| NC1 | GC without the readiness guard | `gc`: `no gc on unreadable registry` FAIL (file rewritten), `...reports why it skipped` FAIL, `...uuid still in the file` FAIL |
| NC2 | uuid split keys resolved against live sessions only (the old `UI.swift` rule) | `crash`: `split group after restore` FAIL (`got [;]`); every other check PASS |
| NC3 | pins matched by display name | `update`: `pin is per session` FAIL before and after the update |
| AC34 | `MUYA_TEST_DISABLE_UUID=1` | in-script control, asserted every run |

### Regression

| Command | Result |
|---|---|
| `bash app/build.sh test` | 444 tests, 0 failures (434 before) |
| `SCENARIOS=main bash app/verify-update-keeps-sessions.sh` | `RESULT: PASS` |
| `bash app/verify-durable-restore.sh` | `SUMMARY: 74 PASS, 0 FAIL, 1 SKIP` (the planned AC43 keychain SKIP) |
| `bash app/verify-stale-service.sh` | `failures=0` |
| `bash app/verify-update-takeover.sh` | `RESULT: PASS` |
| `bash app/verify-ssh-connect-focus.sh` | `FAILS=0` |
| `bash app/verify-split.sh` (added) | `failures=0` |
| `bash app/verify-newterminal-split.sh` (added) | 11 FAIL vs 4 FAIL on the baseline app; the 7 new ones are intended flips (open issue 6) |
| Operator pids 53937 / 53942 / 54230 | alive after every run (`ps -p`); the scripts `kill -9` / `kill -STOP` only the pids of their own stacks |
| PRD §4 Protection List, D9 | read; nothing touched is listed; legacy files are never rewritten on a 1.4 link |
| `bash app/verify-split-groups.sh` (added, reads `split-state`) | 2 FAIL, **pre-existing**: `list not longer than the column (432/432)` and `selected row not revealed`. The baseline app built at 496ccb3 fails the same two on this host (window-geometry checks). All persistence and grouping checks PASS |
| `MUYA_RELEASE=1 bash app/build.sh` | builds; `strings` finds 0 of `MUYA_TEST_DISABLE_UUID`, `ui-sessions`, `ui-migration` |
| Checked-in screenshots | none modified by any run |

### Security review (rule 6; `company-security-rules.md` not present on this host, checklist applied by hand)

- **Injection:** none. Names and openers are JSON strings, shown only. No command is built from them.
- **AuthZ:** no new RPC. Only the existing app-only `sessions.registry` is read. The debug commands are `MUYA_TEST_HOOKS`
  only (0600 socket, peer uid check).
- **Input validation:** `session-ui.json` is decoded with type checks. A forged file (same user) can only rename, pin or
  group sessions. It cannot start anything: resume facts stay in muyad's MAC'd registry. GC deletes entries, never files.
- **Secrets / PII:** no new logging. The file is 0600 in the 0700 app dir via `SecureFile` (temp `O_EXCL|O_NOFOLLOW`,
  fsync, rename), the same handling `names.json` had.
- Finding (Low, accepted): `spawnedUUID` blocks the main thread up to 3 s if muyad stalls between `Spawned` and the
  registry read (availability only).
- Finding (Low, accepted): the file is read with no size bound; it is the user's own 0600 file.
- Security-Review: done (Claude) - 2 findings, 0 fixed (2 Low accepted)

### Open issues

1. Legacy keys of `pending_restore` entries cannot be mapped. Part A clears their id/pid, and a restore renumbers them,
   so a 5.0.12 name for a session that is still waiting to be restored at the first migration is not carried over.
   The legacy files keep it (downgrade copy).
2. Edits made before the migration while the link is ≥ 1.4 live in memory only. They are lost if the app quits before
   the registry becomes ready.
3. If `session-ui.json` has a newer schema, it is left alone and the state lives in memory only. The same holds with a
   higher-schema registry that is never ready: then nothing is persisted.
4. The live `ptyd_linked: false` reply is not reachable with a connected app. A muyad that cannot link ptyd cannot list
   either, and killing the stack's ptyd also drops the app's connection (tried: `ui-gc` answered `not connected`). The
   reply rule is unit-tested; live, the wait shows as "no registry answer".
5. `verify-split-groups.sh` has two pre-existing geometry failures on this host (same with the baseline app).
6. **`verify-newterminal-split.sh` needs its assertions flipped (outside this part's files; not edited).** Baseline app:
   4 FAIL. This build: 11 FAIL. The 4 baseline failures come from Phase 2: the script restarts "fresh" daemons on the
   same state dir, so the durable restore brings the earlier sessions back. The 7 new ones are intended:
   - D9 (3 checks): on a 1.4 link the app no longer writes or prunes `muya.splitGroups`. These are phase 1's
     "persisted under muya.splitGroups" and "keys are id:pid", and phase 3's "stale groups still in the prefs".
   - AC29 (4 checks): restored sessions keep their split group, but the script counts groups globally and expects none.
   The bug the script guards still does not occur: the new ⌘T terminal is never in a group, and "no split panes in view"
   passes in every phase. Proposed §4.1 flip: assert that the ⌘T terminal's own key is in no group, and read the groups
   from `session-ui.json`.

## Security fixes (Phase 3)

**Date:** 2026-12-08 · **Agent:** hot-fix (model claude-opus-5-5) · **Base:** 26eb855.
Scope gate: hot-fix applies. Non-trivial defects in registry adoption, scrollback GC and state-file reads; no new
dependency, table or capability. `Entry` gains two optional serde fields (`ptyd_pid`, `ptyd_started`): schema 1 is
unreleased, so no bump, and they are not part of `resume_facts`.

| Finding | Root cause | Fix |
|---|---|---|
| M1 (Medium) | `gc_orphans` ran in `start_persistence`, before the first link, against the file alone | GC runs once inside the first `link_held`, after `reconcile_registry`, before any actor of that link writes (under `request_lock`). It keeps in-memory registry ∪ uuids ptyd listed ∪ table ∪ file. Skipped (`Gc::Skipped`) while the registry is unreadable, stale, or was not loaded from a same-schema file (missing/corrupt start); never runs without a link |
| L4 (Low) | blocking `flock` at start | `muya_core::scrollback::try_lock_file` (`LOCK_NB`); busy → `Gc::Busy`, one log line, nothing deleted |
| L1 (Low) | exited adoption matched `(id, pid)` across ptyd processes | entries carry the ptyd process (pid + start time), stamped on spawn, adopt and reconcile. Adoption matches `(id, pid)` only within the same ptyd process (ids never repeat in one), else only by `(id, pid, pid_started)`. Unknown ptyd identity never matches by instance. App: a spawn's uuid is resolved asynchronously (see "Follow-up" below) and taken only from a unique registry match in the session's own state (`RegistryEntry.matchUUID`) or from `list` |
| L2 (Low) | unreadable start time minted a new uuid each start and left the old entry live without an id | same-ptyd `(id, pid)` match keeps one uuid. A superseded non-exited entry is removed. Not marked Exited: `restore_rule` restores an Exited entry with no teardown or inside the grace window, so that would still allow a ghost |
| L3 (Low) | `Data(contentsOf:)` unbounded, followed symlinks, blocked on FIFOs; keys unvalidated | `BoundedFile.read`: `O_RDONLY\|O_NOFOLLOW\|O_NONBLOCK\|O_CLOEXEC`, `fstat` regular file, reads at most 1 MiB + 1. A refused file makes `SessionUIFile` read-only (memory only, never overwritten, `ui-migration` status names why), like a newer schema. Non-uuid keys (`muya_proto::is_uuid` form) dropped at decode. The three legacy reads in `Store.init` use the same helper |

### Tests (real entry points)

- `tests/registry.rs` (muyad, real ptyd or the in-process `ListingPtyd` via `Bundle::muyad`, production start order
  offline → state dir → hooks → `start_persistence` → `ensure_link`): `scrollback_gc_waits_for_the_first_link`,
  `scrollback_gc_keeps_the_file_of_a_session_ptyd_holds_but_the_registry_lost`,
  `scrollback_gc_skips_after_a_link_without_a_trustworthy_registry` (missing / corrupt / higher schema / stale),
  `scrollback_gc_does_not_wait_for_a_held_registry_lock`, `registry_adopts_exited_session_only_within_the_same_ptyd`,
  `registry_adopts_exited_session_of_a_dead_ptyd_gets_a_new_uuid_on_a_link` (with a same-ptyd control),
  `registry_adopts_live_session_with_unreadable_start_time_keeps_one_uuid`,
  `registry_adopts_unreadable_start_time_on_a_link_keeps_one_uuid` (pid 1, whose start time this uid cannot read).
  Updated: the three P3.5 adoption tests set the ptyd process; the superseded entry is now asserted gone.
- `Tests/SessionUIStoreTests.swift`: >1 MiB refused and byte-identical after a save attempt; symlink and FIFO refused
  without blocking (3 s guard); non-uuid keys dropped; `matchUUID` unique-only, in the session's own state.

### Negative controls (manual; one mutation each → targeted tests red → file restored byte-identical → green)

`hotfix-negative-control.sh` reverts whole files to HEAD, which removes APIs the new tests call; its red would be a
compile error, not proof. Each control below disables one behaviour and keeps everything compiling.

| Control | Red with the fix disabled | Restored |
|---|---|---|
| M1: GC back in `start_persistence` against the file | `keeps_the_file...`: scrollback files 0 vs 2; `waits_for_the_first_link`: `Deleted([orphan])` vs `None` | 2 passed |
| M1: skip guard reduced to `!unreadable` | `skips_after_a_link...`: `Deleted([orphan])` vs `Skipped` | passed |
| L4: blocking `lock_file` | `does_not_wait...`: `None` vs `Some(Busy)` after 3 s | passed |
| L1: exited matched on `(id, pid)` again | both L1 tests (uuid PRE handed to another ptyd's session) | 2 passed |
| L2: superseded entry kept | `reused_pid...` and `unreadable_start_time_keeps_one_uuid` (id-less live entry) | 2 passed |
| L2: live match by start time only | both unreadable-start-time tests (a new uuid each start) | 2 passed |
| L3: no size cap / no `O_NOFOLLOW\|O_NONBLOCK` / names unfiltered | 4 / 3 / 1 FAIL in `build.sh test` | 448 tests, 0 failures |
| L1 app: first registry match | `two matches: wait for the listed uuid` FAIL (test since replaced by the `matchUUID` test) | 448 tests, 0 failures |

### Caller classes (before → after)

| Caller / input | Before | After | Intended |
|---|---|---|---|
| muyad start, 1.4 ptyd holds a session missing from the file | its `.bin` deleted before the link | kept (listed uuid is known) | yes (M1) |
| muyad start, 1.3 / compat ptyd | GC against the file | GC after the link against memory ∪ adopted uuids ∪ file; nothing is removed from the registry there | yes |
| muyad start, ptyd not reachable | GC against the file | no GC until a link | yes (more conservative) |
| registry missing, corrupt, newer or stale | missing/corrupt/newer skipped; stale not checked | all skipped | yes |
| registry lock held by another process | start blocked | `Gc::Busy`, nothing deleted | yes (L4) |
| exited uuid-less session, same 1.3 ptyd | matched by (id, pid) | matched (same ptyd process) | yes |
| exited uuid-less session, another ptyd process | matched by (id, pid): stale uuid inherited | new uuid | yes (L1) |
| ptyd identity unreadable | n/a | never matched by instance; start-time match only | yes (fails closed) |
| live leader with unreadable start time, same ptyd | new uuid each start, old entry live without id | one stable uuid | yes (L2) |
| superseded live entry (other ptyd or start time) | kept live without id (later restored as a ghost) | removed | yes (L2) |
| exited entries written by 26eb855 dev builds (no ptyd stamp) | matched | new uuid once (unreleased schema, accepted) | accepted |
| uuid-less session after a 1.4 handoff (the new image runs under the same pid, a new start time is not recorded) | n/a | a 1.4 ptyd lists uuids, so adoption does not apply | n/a |
| app reads `session-ui.json` / legacy files | unbounded, follows symlinks, blocks on FIFO | bounded, refused → memory only | yes (L3) |
| app learns a spawn's uuid | first registry entry with (id, pid), main thread blocked up to 3 s | asynchronous; unique match in the session's state only | yes (L1) |

Nothing became more permissive. Fail-open audit: every new branch fails closed. A registry that cannot be trusted, a busy
lock, an unknown ptyd identity, an ambiguous registry match, or a refused file each judges, matches or writes nothing.
The registry wire stays allow-listed (the new fields are not sent to the app).

### Performance

No hot path changed. The GC runs once per process (one `read_dir` of `scrollback/`, under the link). Adoption stays
O(unnamed × entries) as before. `BoundedFile` reads at most 1 MiB + 1 in 64 KiB chunks. The earlier Low finding
(`spawnedUUID` blocking the main thread for 3-6 s) is removed by the follow-up below: no synchronous wait is left.

### Regression

| Command | Result |
|---|---|
| `cargo test -p muyad -p muya-core -p muya-ptyd -p muya-peer --features test-hooks --no-fail-fast` | all `test result: ok` (muyad `registry` 32 passed, muya-core 547 passed) |
| `cargo check -p muyad` (no test hooks) | builds |
| `bash app/build.sh test` | 448 tests, 0 failures |
| `bash app/verify-session-identity.sh` | `RESULT: PASS`, 0 FAIL (run twice; the second on the final build) |
| `bash app/verify-durable-restore.sh` | `SUMMARY: 74 PASS, 0 FAIL, 1 SKIP` (the designed AC43 keychain SKIP) |
| `SCENARIOS=main bash app/verify-update-keeps-sessions.sh` | `RESULT: PASS` |
| Operator pids 53937 / 53942 / 54230 | alive after every run |

### Follow-up: no main-thread wait for a spawn's uuid

The 3-6 s synchronous `spawnedUUID` wait is removed. `Spawned` carries no uuid; `resolveUUIDs` asks `sessions.registry`
asynchronously (up to 4 tries, 0.25-2 s backoff) and `fillUUIDs` takes only a unique `matchUUID`; `list` and
`restoreTick` stay as further sources. Until then the session's state (name, opener, split membership, order, pin,
selection) lives under its runtime key `id:pid` (phase-3-plan §2). `SessionUIState.adoptKey` flushes it onto the uuid.

| Case | Behaviour |
|---|---|
| uuid arrives | every field re-keyed onto the uuid, buffer entry removed |
| app quits first | `applicationWillTerminate` saves now; the file keeps the runtime key with the leader's start time (`pending`) |
| next start, same leader (same id, pid, start time) | flushed onto the uuid |
| next start, id and pid reused by another process, or start time unreadable | buffer dropped (fails closed) |
| session closes first | `forget` clears every field and the buffer entry |
| start time unreadable at spawn | state stays in memory only, never written under a key another process could inherit |
| GC (`collect`) | drops a buffer no live session holds |

Negative controls (one mutation each, red, restored byte-identical, green):

| Control | Red | Restored |
|---|---|---|
| `adoptKey` does not flush onto the uuid | 3 FAIL (flush, quit) | 454 tests, 0 failures |
| buffer not written by `encoded` | 2 FAIL (quit round trip) | 454 tests, 0 failures |
| no same-process check | 1 FAIL (reused id and pid inherits) | 454 tests, 0 failures |
| unreadable start time flushes | 1 FAIL (fails closed) | 454 tests, 0 failures |
| live: `refreshKey` never passes the learned uuid (app rebuilt, `verify-session-identity.sh`) | `RESULT: FAIL (14)` | `RESULT: PASS` |

The first three ran at 453 tests, before the last two unit tests were added.

| Command (follow-up, final code) | Result |
|---|---|
| `bash app/build.sh test` | 454 tests, 0 failures |
| `SCENARIOS=from-5.0.12 bash app/verify-update-keeps-sessions.sh` (`MUYA_OLD_BIN_DIR` = debug daemons built from tag v5.0.12; the path first given did not exist) | `RESULT: PASS`, 19 PASS (1.3 plan, uuid for every 1.3 session, names, pins, split kept, new session under the deferred ptyd) |
| `bash app/verify-session-identity.sh` ×2, plus the restored run inside the live control | `RESULT: PASS` each; 43 PASS, 0 FAIL in both counted runs |
| `bash app/verify-durable-restore.sh` | `SUMMARY: 74 PASS, 0 FAIL, 1 SKIP` (designed AC43 keychain SKIP) |
| `SCENARIOS=main bash app/verify-update-keeps-sessions.sh` | `RESULT: PASS`, 20 PASS |
| `bash app/verify-newterminal-split.sh` | `RESULT: PASS`, 35 PASS |
| Operator pids 53937 / 53942 / 54230 | alive after every run |

### Not done

- The from-5.0.12 run covers adoption of uuid-less 1.3 sessions end to end, but not the L1 cross-ptyd case (an exited
  session of a dead ptyd). That stays covered by the real-link tests above (`ListingPtyd` speaking 1.3).
- No live scenario holds the uuid back long enough to rename before it arrives; the buffer window is pinned by unit
  tests. The live control proves a learned uuid reaches the UI key; it does not pin `resolveUUIDs` or the buffer
  window. Order on the real paths was read instead: `adopt` sets `started` before `refreshKey`, and `spawn` calls
  `adopt` before `setName` and `select`. `restoreTick` adopts unmatched live entries before the UI GC runs.
- A session that exits before its uuid is known and before an app restart loses its buffer (no start time is read
  for an exited leader, so it fails closed).

Security-Review: done (Claude) - 5 findings, 5 fixed
Security-Review (follow-up): done (Claude) - 2 findings, 2 fixed (main-thread wait; unreadable start time flushed a buffer)
