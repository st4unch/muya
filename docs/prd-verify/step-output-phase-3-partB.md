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
