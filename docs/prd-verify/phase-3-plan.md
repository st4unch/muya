# Phase 3 implementation plan (stable session identity, migration, GC)

Source: planning pass over the working tree after Phase 2 (uuid in `SessionInfo.uuid` Wire.swift, `SessionModel.uuid` Model.swift, `fillUUIDs` RestoreState.swift, `session-registry.json`; `sessions.registry` returns schema/unreadable/stale, registry.rs `wire()`).

## 1. Where session UI state is keyed today
- names: `names` [String:String] keyed "id:pid" (Model.swift ~191), names.json; read in `adopt`, written in spawn/adoptStartedTerminal/rename/saveNames. Restore placeholders derive a name from cwd (RestoreLogic.swift ~99).
- order: `order` of "id:pid" (Model.swift ~190), order.json; `sessionKey`, `applySavedOrder` (called from connect), `moveSession`.
- openers: keyed "id:pid" (Model.swift ~192), `markOpened`; callers SplitControl.swift ~208, DebugUiFixes.swift ~117.
- selection: memory only (Model.swift ~145, `select`); reconnect keeps by ptyd id — wrong after a ptyd crash (ids restart at 1).
- split groups: `SplitModel.key` = "id:pid" (SplitPanes.swift ~22), pref `muya.splitGroups` (PrefsLogic.swift ~182). WARNING: `SplitLogic.dropLegacyKeys` (SplitLogic.swift ~90) drops keys without ':' — it would delete every uuid key; only the migration may run it on legacy data. Call sites: SplitPanes resolve, UI.swift ~980/1041, SplitControl.swift (many), AgentsPanel.swift ~219/277/284/349-362, SessionsRail.swift ~130.
- pins: keyed by display name in `pinnedAgents` (FrameWiring.swift ~342; reads ~66/306, AgentsPanel.swift ~172/273/302/382; DebugAC1921.swift ~76); mirrored to `muya.pinnedAgents` in ui-prefs.json.
- workspace: `apex.selectedRoot` pref — not session-keyed; P3.2 needs no code, only a check.
- transient id-keyed state left alone: userClosed, restore.idTries, attached/visibleIDs.

## 2. Design
- New pure `Sources/Logic/SessionUIStore.swift` (build.sh globs Sources/Logic) owning `MuyaNative/session-ui.json` via `SecureFile.write`: `schema:1`, `migrated` marker, `names`, `order[]` (uuids), `pins[]`, `openers`, `selected`, `groups[{id,keys:[uuid]}]`. A higher-schema file is never written (memory-only + reported) — AC35.
- Sessions without a uuid (old muyad / pre-1.4 ptyd before P3.5): keep today's legacy "id:pid" path, gated per session on `uuid == nil`.
- Changes made before the uuid is known (spawn, adoptStartedTerminal, markOpened) are buffered by "id:pid" and flushed when `fillUUIDs`/`syncWithDaemonList` learns the uuid (call `sessions.registry` right after a spawn).
- Selection persisted on `select`; on connect prefer uuid, then persisted uuid.
- Pins by uuid (a rename no longer unpins — AC33).
- Restore placeholders show the custom name from the store.

## 3. Migration (P3.3, AC30/31)
- Mapping "id:pid" -> uuid from registry entries (`wire()` has id and pid), so pending_restore entries are mapped too.
- Runs from `applyRestore` and the restoreTick registry answer, only when: registry readable and same schema (parse `unreadable`/`schema` in `RegistryEntry.parseList`), ptyd linked, adoption finished (no live session without uuid). Add `ptyd_linked` and `unadopted` to the `sessions.registry` reply; absence (old muyad) = not ready.
- Map names/order/openers by key; groups via dropLegacyKeys then by key (groups with <2 members dropped); pins: a pinned name pins every mapped session whose effective name matches. Keys matching no registry entry are dropped.
- One atomic write including `migrated:"legacy-1"`; legacy files/prefs never written (crash before write = rerun); marker present = never reruns; store writes only on change (second launch keeps shasum). Edits before migration live in a memory overlay merged at migration (overlay wins). No legacy data at all = mark migrated immediately.
- Downgrade: old app finds its legacy files unchanged (no dual-write, D9).

## 4. GC (P3.4, AC32)
- Close: `Store.close` and `closePlaceholder` (on success) remove the uuid everywhere; groups with <2 members dissolve.
- Connect: after migration, only when registry readable+same schema, ptyd linked, unadopted==0, no restore pass running: remove UI uuids in neither registry nor live sessions nor placeholders. Unreadable/higher-schema registry = nothing removed, file untouched, reason reported via `ui-migration`.
- Daemon: once at start, delete scrollback `<uuid>.bin` not in a readable same-schema registry (scrollback_host.rs).

## 5. Compatibility
- New app + old muyad: `sessions.registry` unknown method -> no uuids, no migration, legacy files keep working.
- Old app + new muyad: unaffected.
- 1.3 ptyd + new muyad (AC11): needs P3.5.

## 6. P3.5 backend (Rust)
- Add additive `pid_started` to registry `Entry` (proc_pidinfo PROC_PIDTBSDINFO); schema 1 is unreleased, no bump.
- For sessions listed without uuid by ptyd < 1.4, muyad matches `(id, pid, pid_started)` or mints and records a uuid (replace `tracked.then_some(uuid)` lib.rs ~739 and the Held filter ~1659). "Not held" judgement stays gated on `ptyd_keeps_uuids` (never restore a 1.3 session twice). Reused id/pid with a different start time = new uuid.
- `wire()` gains `ptyd_linked`, `unadopted`. Tests `registry_adopts_pre_1_4_*` in tests/registry.rs.

## 7. Work split
- Part A (Rust; P3.5 + daemon GC): muyad registry.rs, lib.rs, rpc.rs, scrollback_host.rs, tests/registry.rs; muya-proto only if `Spawned` gains an optional uuid.
- Part B (Swift + script; P3.1-P3.4 app side, P3.6, AC35): SessionUIStore.swift (new), Tests/SessionUIStoreTests.swift + Tests/main.swift, Model.swift, SplitPanes.swift, SplitControl.swift, UI.swift, AgentsPanel.swift, FrameWiring.swift, SessionsRail.swift, RestoreLogic.swift, RestoreState.swift, Debug.swift, DebugIdentity.swift (new), verify-session-identity.sh (new), small edits to verify-update-keeps-sessions.sh.
- Contract: new optional `sessions.registry` fields and `list` returning a uuid for 1.3 sessions. B treats the new fields as optional; only the live AC11 run needs A.

## 8. Verification (MUYA_TEST_HOOKS)
- Debug commands (DebugIdentity.swift): `ui-sessions` (id, uuid, name, pinned, opener, order index, selected marker), `ui-file` (path, shasum, content), `ui-migration` (waiting/done + reason), `ui-gc` (force a pass, report), uuid-based `splits`, `pins`, `scope`.
- App test switch `MUYA_TEST_DISABLE_UUID=1` (uuid -> nil, legacy keys) for the AC34 negative control.
- verify-session-identity.sh scenarios: `update` (AC28: names, order, pins, selection, split group, opener, workspace scope), `crash` (AC29, AC33 two sessions same name, AC34 negative control), `migrate` (AC30/31: seed legacy files with 138 stale keys; waits for ptyd unlinked / registry unreadable / ready; shasum before-after), `gc` (AC32: close one; unknown uuid injected while app stopped; higher-schema registry byte-identical). AC11 checks stay in verify-update-keeps-sessions.sh (~476-495) plus a non-empty uuid assertion for the 1.3-ptyd case.

## 9. Rulings on PRD ambiguities (orchestrator)
1. AC30 "exactly the live sessions'" vs P3.3 "keep pending_restore keys": migrate every registry entry not exited-and-dropped; drop only keys matching nothing.
2. Selection: persist it, keyed by uuid.
3. Migration readiness signals: add `ptyd_linked` and `unadopted` to `sessions.registry`.
4. Legacy fallback: legacy files only for uuid-less sessions.
5. Pins follow the session, not the name.
6. GC cadence: once per connect / registry answer under the guards; never touch a live or placeholder uuid.
