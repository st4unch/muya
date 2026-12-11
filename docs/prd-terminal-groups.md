# PRD — Terminal groups

**Status:** Draft v0.1
**Owner:** operator (product intent); agents own every technical decision
**Implementer:** Claude Code (`prd-run`)
**Drafted with:** claude-fable-5-2
**Depends on:** `docs/SYSTEM.md` §15 (as of 2026-12-06) and the code at `9b9ea44`
**Target release:** Muya 5.0.16
**Applies to:** Muya 5 ("Native") only: `native/app`. No daemon, protocol or classic change.
**Production-readiness state:** Checklist complete, awaiting Phase 2d review
**Line numbers:** every `file:line` cite is a line of commit `9b9ea44`. While this PRD was drafted, an uncommitted change in the same worktree added a `renamed` key to `SessionUIState` and shifts `Model.swift` by up to 4 lines and `SessionUIStore.swift` by up to 5; where a cited line has moved, the symbol named next to the cite is authoritative.

---

## §0 Review Log

| ID | Severity | Title | Status | Notes |
|---|---|---|---|---|
| A1 | — | Architect round 1 — CONDITIONAL-GO, C1-C6 adopted | Applied | C1 one home and both guards, C2 `absorb` on stored groups only, C3 `enabled` formula, C4 rekey/encode rules, C5 D11, C6 AC-15/AC-17 wording |
| RV1 | P0 | Round 1 — CHANGES REQUESTED, 2 P0 (AC-25 diff base, §17.5 unregistered assumptions) — fixed; 3 P1, 6 P2 applied | Fixed | AC-25 now diffs against a recorded `phase0_base`; AS15 and AS16 registered; Phase 1 split at the sheet boundary; P2 items applied in §3.5, §5, §7, §8, §11, §12, §15.5 |
| RV2 | P0 | Round 2 — CHANGES REQUESTED, 1 P0 (AC-25 commit selector) — fixed; 4 P1 applied | Fixed | AC-25 selects on the `PRD: terminal-groups` trailer; AC-17 restore check by uuid; AC-10 parenthetical moved to AC-19; `ws-select` added to §7 and Phase 1; controller create/add return `error:` when disabled; AS15 owner named |
| RV3 | P0 | Round 3 — CHANGES REQUESTED, 1 P0 (ThemeTests icon count vs AC-25 allowlist) — fixed; 3 P1 applied | Fixed | `ThemeTests.swift` added to §5 Modified components and Phase 1 scope (count 42 → 43); open question 2 reworded; AC-25 allowlist command added; AC-20 adds `split-group A B`; I1 names its three call sites |

**Rounds run:** 3
**Final P0 count:** round 1 had 2, round 2 had 1, round 3 had 1, all fixed
**Phase 2d decision:** pending (round 3)
**Stall ruling (if any):** none

---

## 1. Goal (Why)

A Muya user with many terminals can only organise them by splitting, which also changes what the terminal area shows. Terminal groups give them a second, purely organisational tool: a named, collapsible bundle of terminals in the Agents list that never changes how a terminal is displayed and survives a restart.

## 1.5 Intent Lock

**Locked on:** 2026-12-11 · **Confirmed by:** operator

| Field | Locked value |
|---|---|
| Actor — who triggers this | A Muya user with many terminals. |
| Behaviour | A group is separate from a split. Right-click a session → "Group…" opens a selection sheet (checkbox list of terminals + a name field); the selected sessions form a named group. Right-click another session → "Add to group" adds it to an existing group. Appearance: a collapsible header row like the split row (name + member count, own icon distinct from split), members listed beneath as their own rows, each still its own terminal. Groups are renamable and can be dissolved (Ungroup). A whole split may sit inside a group as one member (nesting allowed). Groups persist across restarts like splits. |
| Success — observable, binary | The user can group / ungroup / rename / add without touching splits. |
| Failure — observable, binary | Groups lost on restart, splits broken, ⌘1-9 order confused. |
| Explicitly out of scope | Group-level actions (broadcast, close-all) unless they already exist trivially. |
| User-facing naming | "Group…", "Add to group", "Ungroup"; the list section is "GROUPS". |
| Business rules / pricing policy | none |

Anything not covered here is an entry in §17.5, not a question to the operator.

## 2. Non-goals

- Does not change what the terminal area shows: a group never tiles, zooms or hides a terminal.
- Does not change the split model, its persistence, its drag gestures or its panes (`native/app/Sources/Logic/SplitLogic.swift:12`, `native/app/Sources/App/SplitPanes.swift:9`).
- Does not add group-level actions (broadcast to a group, close a group's terminals, a grid of a group).
- Does not touch `muyad`, `muya-ptyd`, `muya-proto` or the MCP tool list.
- Does not port the feature to classic Muya 4.

## 3. Background and context

The Agents list (`native/app/Sources/App/AgentsPanel.swift:163`) shows the sessions of the current workspace scope (`native/app/Sources/App/FrameWiring.swift:81`) in sections: RESTORING, SPLITS, PINNED, WAITING FOR YOU, WORKING, IDLE (`native/app/Sources/App/AgentsPanel.swift:345-386`). The only way to bundle sessions is a split: 2 to 8 panes shown side by side, one collapsible `SplitGroupRow` in the list (`native/app/Sources/App/AgentsPanel.swift:508`), dissolved when fewer than two panes remain (`native/app/Sources/Logic/SplitLogic.swift:61-63`). The words "group" and "ungroup" already mean split operations in the code (`SplitGroup`, `onGroup`, `split-group`, `verify-split-groups.sh`), so this PRD fixes distinct names in §5.

UI state is keyed by the daemon's session uuid and lives in `session-ui.json` (`native/app/Sources/Logic/SessionUIStore.swift:6-20`), split groups included (`native/app/Sources/App/Model.swift:994-1001`). `docs/SYSTEM.md` §15.4 still lists `muya.splitGroups` in `ui-prefs.json` as the home of split groups and §15.6 lists the uuid-keyed file as "planned"; both lag the code, which is the source of truth here (the legacy pref is only the downgrade copy, `native/app/Sources/App/Model.swift:890`). `docs/SYSTEM.md` §15.7 states why: a ptyd id restarts at 1, so `id:pid` is not an identity across runs.

## 3.5 Industry context & benchmark

### How production systems solve this today

| Approach | Used by | Pros | Cons | Source |
|---|---|---|---|---|
| Group = the split itself; the list decorates members of one split | VS Code integrated terminal | One concept | Cannot bundle terminals without tiling them; this is Muya's state today | https://code.visualstudio.com/docs/terminal/basics |
| Named, collapsible, exclusive group in a flat strip; context menu "Add tab to group" / "Add tab to new group"; ungroup keeps the tabs open | Chrome tab groups | Organisation independent of layout; one item is in at most one group | Early versions lost groups on restart because groups belonged to the session, not to durable storage | https://support.google.com/chrome/answer/2391819 , https://chromeunboxed.com/psa-dont-make-the-same-mistake-i-did-of-fully-relying-on-chromes-tab-groups-just-yet/ |
| Hierarchical list with expandable parents | W3C APG tree view | Full keyboard model | APG's navigation-treeview example cautions that few sites need the tree role's extra keyboard model (seen in a search summary only, not on a fetched page: `[NEEDS-WEB-VERIFY]`, see §18); a collapsible section is a disclosure | https://www.w3.org/WAI/ARIA/apg/patterns/treeview/ , https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/ |
| Session tree owned by a server process (sessions → windows → panes) | tmux `[NEEDS-WEB-VERIFY]` (not fetched; not load-bearing) | Survives the client | Grouping is the layout hierarchy; no free-form named bundle | — |

### Option matrix — where groups persist

| # | Approach | ① resilience | ② security | ③ operability | ④ 100x scale | ⑤ 10-year operation | Refutation |
|---|---|---|---|---|---|---|---|
| 1 | `muyad` owns groups (registry field or RPC) | Survives app loss | Same trust boundary | Needs a protocol minor above 1.4 and `needs_minor` handling for an older daemon kept alive during an update (`docs/SYSTEM.md` §15.2, §15.6) | Fine | Splits and list order stay app-side, so the split/group invariant (§5 I1) spans two stores with no atomic write | A torn write puts half a split in a group: the locked failure "splits broken". Rejected. |
| 2 | `ui-prefs.json` key through `LegacyStore` (how splits were stored up to 5.0.12) | Merge-on-write | Plain file | The file has no uuid lifecycle: forget, re-key and GC would be written a second time | Fine | The file is the downgrade copy, written only without uuids (`native/app/Sources/App/Model.swift:890`) | Members keyed `id:pid` match the next run's terminals or none (`native/app/Sources/Logic/SplitLogic.swift:85-92`): "groups lost on restart". Rejected. |
| 3 | New file `terminal-groups.json`, own schema | Independent of other state | Needs its own bounded, no-symlink read and 0600 write | Two files to reason about | Fine | Independent schema evolution | Re-keying a member from `id:pid` to its uuid then touches two files; a crash between the writes leaves a member key nothing will ever match. Rejected. |
| 4 | `session-ui.json`, schema raised to 2 | Atomic with names, order, splits | Existing guards | One file | Fine | Explicit version | An older build treats a newer schema as read-only for every key (`native/app/Sources/Logic/SessionUIStore.swift:112`, `native/app/Sources/Logic/SessionUIStore.swift:220-221`): a downgrade freezes names, order, pins and splits to punish an ignorable field. Rejected. |
| 5 | Groups derived from a property (folder, name prefix), nothing stored | Nothing to lose | — | — | — | — | Contradicts the lock: the user picks the members and the name. Rejected. |
| 6 | `session-ui.json`, schema stays 1, one additive key `tgroups` | Atomic with names, order and splits: one write, one rename | Inherits `BoundedFile` and `SecureFile` | One file, one lifecycle (`forget`, `rekey`, `collect`) | Bounded by the session count (§14) | Tolerant-reader evolution; an older build ignores the key | **Survivor — D1.** Its one loss (an older build drops the key when it rewrites the file) is R3 / AS9. |

### Option matrix — how a split sits inside a group

| # | Approach | Refutation |
|---|---|---|
| A | The group stores a reference to the split's id | Split ids are minted ad hoc at every formation (`native/app/Sources/App/SplitControl.swift:108`, `native/app/Sources/App/SplitControl.swift:133`) and the split vanishes below two panes; the reference dangles and the last pane silently leaves the group. Needs a hook in every split mutation. Rejected. |
| B | The group owns the split (split definitions move into the group record) | Every split reader (`SplitModel.load`, `live`, `refreshTiles`) would need two homes; violates "without touching splits". Rejected. |
| C | Sessions may be in several groups (tags) | A terminal is listed once per group; ⌘1-9, the rail and "next session" count it twice: the locked failure "⌘1-9 order confused". Rejected. |
| D | The group stores session keys only; a split is a member when its panes are members, kept whole by one invariant applied at the single split write funnel | **Survivor — D2.** Survives a split dissolving, re-forming and changing id with no reference to repair. |

### Longevity evidence per candidate

| Candidate | Project age | Release cadence | EOL / LTS policy | Breaking-change history | Named production users |
|---|---|---|---|---|---|
| `session-ui.json` + Foundation `JSONSerialization` (survivor) | In the product since 5.0.13; Foundation ships with macOS | Follows Muya releases | No third-party dependency; schema field with a newer-schema guard | One schema so far | Muya 5 itself |
| `muyad` protocol field | Protocol 1.x | Follows Muya releases | `MINOR_FLOOR` rules (`docs/SYSTEM.md` §15.2) | 1.3 → 1.4 added uuids | Muya 5 |

### Chosen approach + rationale

Groups are a new field of `SessionUIState`, written in the same atomic file write as names, order and split groups (option 6), with members stored as session keys and splits kept whole by an invariant (option D). The same additive pattern (a new key inside schema 1, taken into `uuids`, `forget`, `rekey`, `encoded` and `decode`) is being applied by that in-flight `renamed` change, so this is the file's established way to grow, and the two changes edit the same five functions (R13). It fits the system because the uuid lifecycle that already protects split groups (buffering in the `id:pid` gap, re-key, explicit-close forget, registry GC) then protects groups for free, and because no daemon or protocol change is needed (axes ①, ③, ⑤).

### Literature & standards

- W3C WAI-ARIA Authoring Practices, Disclosure pattern — a control that shows and hides content is a button with an expanded state, toggled by Enter or Space — https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/
- W3C WAI-ARIA Authoring Practices, Tree View pattern — the heavier alternative; expanded state on parent nodes — https://www.w3.org/WAI/ARIA/apg/patterns/treeview/
- Protocol Buffers language guide, unknown fields — the reference description of additive schema evolution and of the exact loss this PRD accepts (a reader that re-serialises without preserving unknown fields drops them) — https://protobuf.dev/programming-guides/proto3/
- M. Fowler, "Tolerant Reader" — a consumer reads what it needs and ignores the rest so the provider can add fields — https://martinfowler.com/bliki/TolerantReader.html
- Best-practice standard for grouping terminals: none exists. The accessibility side is covered by the APG patterns above.

### Adoption evidence

Named, collapsible, exclusive groups with "add to group" in a context menu are documented on Google's Chrome help page for tab groups (the Android variant of the page was the one fetched, §18); the desktop claim rests on the same help center and is not separately verified. VS Code documents terminal "groups" as splits only (§18), which is the gap this feature closes. Additive-field evolution is the documented compatibility model of Protocol Buffers.

### Compliance constraints

| Regime | Applies? | What it requires here | Source |
|---|---|---|---|
| KVKK / GDPR | n | A group name is free text the user types on their own Mac; it is stored in a 0600 file under the user's Library and is sent nowhere | `native/app/Sources/Logic/SessionUIStore.swift:220-227` |
| SOC2 / PCI / HIPAA | n | No service, no network path, no credential | — |

## 4. User flow

1. User right-clicks a session card (or opens the session header's "…" menu) and picks **Group…**.
2. System shows the Group sheet: a name field (pre-filled "Group N", selected) and a scrolling checkbox list of the terminals in the Agents list, the clicked one ticked. A split is one row.
3. User ticks more terminals, types a name, presses Return (or the "Group" button). Escape or Cancel changes nothing.
4. System adds a GROUPS section at the top of the list with a header row (chevron, state dot, group icon, name, "N members") and the members beneath it, indented. The members leave the SPLITS / PINNED / status sections. Nothing changes in the terminal area.
5. User right-clicks another session → **Add to group** → picks the group in the submenu. The session moves under that header.
6. User clicks the header to collapse or expand it; right-clicks it for **Rename group…** and **Ungroup**; right-clicks a member for **Remove from group**.
7. User quits and reopens Muya: the groups, their names, members and collapsed state are as they were.

There is no approval gate: no step is destructive (Ungroup and Remove close no terminal).

## 4.5 Use cases — concrete scenarios

### Use case 1: bundle one project's terminals

- **Persona:** engineer running 14 terminals across three projects.
- **Trigger:** "I want the four api terminals together and out of the way."
- **Pre-conditions:** UI state is uuid-keyed (the normal state with a current daemon).
- **Happy path:** right-click `api-server` → Group… → tick three more → name "api" → Return → collapse the header.
- **Success outcome:** one row "api · 4 members"; ⌘1 now picks the first card below it; the four terminals keep running.
- **Failure path & recovery:** a ticked terminal was closed while the sheet was open: it is skipped; if none is left the sheet closes without making a group.

### Use case 2: a group that contains a split

- **Persona:** the same engineer; `api-server` and `api-logs` are a split.
- **Trigger:** "Put the split and the worker in one group."
- **Happy path:** Group… lists "api-server · 2 panes" as one row; tick it and `worker`.
- **Success outcome:** the group shows 2 members: the split row with its two panes beneath it, and `worker`. Selecting a pane still shows both panes side by side.
- **Failure path & recovery:** the user later drags `worker` onto `api-server` (the existing make-a-split gesture): `worker` becomes a third pane and the group shows 1 member. Closing a pane's × takes it out of the split; it stays in the group as a member of its own.

### Use case 3: a permission prompt inside a collapsed group

- **Persona:** operator supervising agents; the group "batch" is collapsed.
- **Trigger:** a member asks for permission.
- **Success outcome:** the header's dot turns to the warning colour and its tail reads "5 members · 1 waiting"; the Waiting filter shows the group.
- **Failure path & recovery:** none needed; expanding shows the waiting card.

### Use case 4: restart, update, exit

- **Persona:** any user.
- **Happy path:** quit and reopen; or update Muya (sessions kept); or a member's shell exits.
- **Success outcome:** groups are intact after the restart; an exited member stays listed until its tab is closed; closing the last member's tab removes the group.

### Use case 5: an old daemon

- **Persona:** user whose `muyad` predates session uuids.
- **Success outcome:** "Group…" and "Add to group" are shown disabled, because a group could not survive a restart. Splits behave as before.

## 5. Architecture

**Names (fixed, to stay clear of the split vocabulary):** type `TerminalGroup`, logic `TerminalGroupLogic`, persisted key `tgroups`, list view `TerminalGroupRow`, icon `ThemeIcon.terminalGroup`, debug commands `tgroup-*`, script `native/app/verify-groups.sh`, screenshots `screenshots/tgroups-*.png` (`groups-*.png` belongs to `native/app/verify-split-groups.sh:35`).

**New components**

| Component | Path | Purpose |
|---|---|---|
| `TerminalGroup`, `TerminalGroupLogic` | `native/app/Sources/Logic/TerminalGroupLogic.swift` | Pure functions over `[TerminalGroup]`: create, add, remove, rename, ungroup, toggle, absorb, units, encode, decode, `tailText(units:waiting:)` (the header tail: "N members" / "1 member", plus " · W waiting" when W is above 0) and `defaultName(existing:)` ("Group N", N the smallest unused positive integer among the names "Group k" in `existing`). No AppKit. |
| Unit tests | `native/app/Tests/TerminalGroupTests.swift` (`runTerminalGroupTests`, called from `native/app/Tests/main.swift:436` neighbourhood) | Pin the logic and the persistence round trip. |
| Controller actions | `native/app/Sources/App/TerminalGroups.swift` (extension of `MainController`) | Wiring, menu items, the Group sheet, rename, ungroup. |
| `TerminalGroupRow` | `native/app/Sources/App/AgentsPanel.swift` beside `SplitGroupRow` | The header row. |
| Debug hooks | `native/app/Sources/App/DebugGroups.swift` (`runGroups`, chained in `native/app/Sources/App/Debug.swift:428`) | §7. |
| Live check | `native/app/verify-groups.sh` | Throwaway stack, own `HOME`, own sockets. |

**Modified components**

| Component | Change | Stays |
|---|---|---|
| `SessionUIState` (`native/app/Sources/Logic/SessionUIStore.swift:6-20`) | New field `tgroups`; taken into `uuids` (`:22-24`), `forget` (`:28-36`), `rekey` (`:39-48`), `encoded` (`:92-106`), `decode` (`:110-126`) | `schema` stays 1; every existing key and rule |
| `Store` (`native/app/Sources/App/Model.swift:994-1001`) | `loadTerminalGroups` / `saveTerminalGroups`; `saveGroups` applies `absorb` after it stores the split groups | Split storage, legacy writes |
| `AgentsPanel.reloadNow` (`native/app/Sources/App/AgentsPanel.swift:261-392`) | GROUPS section; group data in `signature` (`:275-276`); header selection on the no-rebuild path (`:277-286`); grouped keys excluded from SPLITS and from `items` (`:346-348`) | Card building, sections, filters, `onScreenSessions` contract |
| `sessionMenu` (`native/app/Sources/App/FrameWiring.swift:300-316`) | Three items after "Schedule…" | Existing items and their order |
| `Dialogs` (`native/app/Sources/App/Dialogs.swift:18`) | `group(...)` sheet built with `present` (`:28-49`) | Rename, confirm, command |
| `ThemeIcon` (`native/app/Sources/Theme/IconData.swift:97`) | New case `terminalGroup` (a folder outline; native only, like `mcpRail` at `:78`) | All existing icons |
| `ThemeTests` (`native/app/Tests/ThemeTests.swift:47`) | Icon count assertion 42 → 43; its message names `terminalGroup` as native only, beside `stop`, `agentOpened`, `command`, `Codex` and `mcpRail` | Every other icon test and its check |

**Invariants (the contract the logic enforces and the tests pin)**

- **I1 — a split is whole.** After every write of split groups or terminal groups, each split is either entirely inside one terminal group or entirely outside all of them. `absorb(groups, splits)`: for each split, the first pane (in the split's key order) that is a member of a terminal group names the target; every pane of that split becomes a member of the target and leaves any other terminal group. `absorb` is called only in `Store.saveGroups`, `Store.saveTerminalGroups` and at the end of `SessionUIState.decode`, always against stored `ui.groups`, never `SplitModel.live` (which drops keys not live: `native/app/Sources/App/SplitPanes.swift:39`, `native/app/Sources/App/SplitControl.swift:30`). In `saveGroups` it runs on the migrated branch after the assignment and before its `return` (`native/app/Sources/App/Model.swift:997`).
- **I2 — exclusive.** A session key is in at most one terminal group.
- **I3 — membership is by session, not by split.** Leaving or dissolving a split never changes terminal-group membership.
- **I4 — removal is event-driven.** A member key leaves a group only by a user action (Remove from group, Ungroup, a move to another group, absorb), by an explicit Close (`native/app/Sources/App/Model.swift:967-972`) or by the registry GC (`native/app/Sources/App/Model.swift:1044-1046`). The one existing fail-closed `forget` in `adoptKey` (`native/app/Sources/Logic/SessionUIStore.swift:55-57`: a reused id and pid, or an unreadable start time, drops the buffered key) is a fourth, inherited path and removes a member key the same way; it is not a liveness check. Never because the session is absent from the live list: at launch and during a restore the members are placeholders (`native/app/Sources/Logic/RestoreLogic.swift:64-70`).
- **I5 — minimum size.** A group exists while it has at least one stored member key and is deleted when it has none. The split rule "under two dissolves" (`native/app/Sources/Logic/SplitLogic.swift:73-83`) is not reused.

**What each existing split action does to groups** (all persist through `Store.saveGroups`, where `absorb` runs)

| Split action | Outcome for terminal groups |
|---|---|
| Split (⌘⇧D), `splitAdoptPending` (`native/app/Sources/App/SplitControl.swift:105-112`) | The clone joins the split; if the source is in a group the clone becomes a member of it (I1). |
| `open_session` with `splitWith` (`native/app/Sources/App/SplitControl.swift:195-229`) | Same as Split. |
| Drag onto a row's middle, `groupSessions` (`:131-137`); drop on a split header, `groupSessionInto` (`:140-143`) | The dragged session joins the target's split. Target in a group: the dragged one joins that group (leaving its own). Only the dragged one in a group: the target joins the dragged one's group. Neither: no group change. |
| Pane ×, `closeSplitPane` (`:115-122`); drop on empty space, `ungroupSession` (`:146-152`) | The session leaves the split and stays a member of its terminal group as a unit of its own (I3). |
| Reorder drag, `reorderSessions` (`:155-159`) | Membership unchanged. The list order changes, and members are shown in list order, so a reorder inside a group works with no new code. |

**Data flow.** A menu action or the sheet calls a `MainController` method → `TerminalGroupLogic` returns the next `[TerminalGroup]` → `store.saveTerminalGroups` (sets `ui.tgroups`, `saveUISoon`, `native/app/Sources/App/Model.swift:1006-1010`) → `agentsPanel.reload()`. `absorb` runs inside `Store` (`saveGroups`, `saveTerminalGroups`) and at the end of `SessionUIState.decode`, always against stored `ui.groups`. The panel asks the controller for `units`: per group, the members present in the panel's session list, in list order, each a loose session or a whole split (placed at its first pane, panes in split order). Terminal groups have one home, `store.ui.tgroups`. Controller and panel keep no copy and call `store.loadTerminalGroups()` at every action and reload. `Store.forgetUI` and the GC branch of `uiRegistryAnswer` compare `ui.tgroups` as well as `ui.groups` and fire `onUIGroupsChanged` when either changed (both guards fire only on a split change today: `native/app/Sources/App/Model.swift:969-971` and `:1045-1050`).

**Integration points:** `SessionUIStore.swift` (field + five functions), `Model.swift` (two accessors + one line in `saveGroups` + the `ui.tgroups` comparison in the guards of `forgetUI` (`:969-971`) and of the GC branch of `uiRegistryAnswer` (`:1045-1050`)), `AgentsPanel.swift` (section, signature, selection, row class), `FrameWiring.swift` (menu), `Dialogs.swift` (sheet), `IconData.swift` (icon), `Debug.swift` (dispatch), `SplitControl.swift:10-14` (reload hook only). No other file of the split feature is edited.

## 6. Data model

`session-ui.json`, schema 1, new top-level key:

```json
"tgroups": [ { "id": "3f2a…", "name": "api", "collapsed": false, "keys": ["uuid-1", "uuid-2"] } ]
```

| Field | Type | Rule |
|---|---|---|
| `id` | string | Minted by the app (lowercase UUID). Never reused. Logic functions take it as a parameter so tests are deterministic. |
| `name` | string | Trimmed, 1 to 64 characters; longer input is cut to 64. Duplicates allowed (identity is `id`). |
| `collapsed` | bool | Missing reads as `false`. |
| `keys` | [string] | Session keys under the same rules as every other key in the file: a uuid, or a buffered runtime key listed in `pending` (`native/app/Sources/Logic/SessionUIStore.swift:71`, `:118`). Order is not significant; display order is the list order. |

- **Encode:** keys filtered by the file's existing `keep` rule; a group with no kept key is not written (it stays in memory and is written once a member's uuid is learned). **Decode:** entries without `id`, `name` or `keys` are skipped; keys failing the file's `ok` rule are dropped; a group left with no key is dropped; a later duplicate of a key is dropped (I2); a missing `tgroups` reads as empty.
- **Lifecycle:** `uuids` includes group keys (so the `pending` buffer and GC see them); `forget(key)` removes the key and deletes a group left empty; `rekey(old, new)` rewrites the key in place; if `new` is already in any group, `old` is dropped (I2). The `tgroups` key is omitted when no group has a kept key; groups are written in creation order, keys in stored order. `tgroup-state` reports groups in creation order and members in list order.
- **Unknown keys (D11):** `decode` retains unknown top-level keys verbatim (canonical JSON fragments, never interpreted) and `encoded` re-emits them.
- **Migration:** additive. A 5.0.15 file has no `tgroups` and loads as "no groups". Legacy state (`names.json`, `ui-prefs.json`) has no groups and `SessionUIMigration.migrate` is unchanged.
- **Collapsed state of splits** stays where it is (`native/app/Sources/App/SplitPanes.swift:27-36`).
- **Retention:** indefinite while a member exists; removed with its last member. Owner: the app.

## 7. API contracts

No network, RPC or MCP surface. The only contract is the debug socket (compiled only with `MUYA_TEST_HOOKS`), which drives the same methods the menu and the sheet call:

| Command | Reply |
|---|---|
| `tgroup-state` | `groups=[GID\|c0 or c1\|live member session ids, comma separated\|percent-encoded name;…] enabled=0 or 1`; groups in creation order, member ids in list order (`enabled` = `store.uiMigrated && !Store.disableUUID && !store.uiFile.readOnly`) |
| `tgroup-rows` | One line per list row, top to bottom: `section TITLE` · `group GID count=N waiting=W expanded or collapsed sel=0 or 1 icon=terminalGroup` · `split SPLITID depth=D` · `card SESSIONID depth=D` |
| `tgroup-menu SESSIONID` | The three items of the real menu: `Group…:on or off\|Add to group:on or off[names in order]\|Remove from group:present or absent` |
| `tgroup-header-menu GID` | Titles of the header's menu, `\|`-separated |
| `tgroup-sheet open SESSIONID` · `state` · `tick UNIT` · `name TEXT` · `confirm` · `cancel` | Drives the real sheet; `state` → `open=0 or 1 name=… rows=[UNIT:0 or 1:label;…] confirm=on or off scroll=0 or 1`. `UNIT` is a session id, or `s:` + the split id |
| `tgroup-create NAME SESSIONID…` · `tgroup-add SESSIONID GID` · `tgroup-remove SESSIONID` · `tgroup-rename GID TEXT` · `tgroup-ungroup GID` · `tgroup-toggle GID` | `ok` or `error: …`; the controller's create and add methods return `error:` when `enabled` is false, so `tgroup-create` and `tgroup-add` do too; each calls the method the menu item, the sheet's confirm or the header press calls (`tgroup-create` takes the same path as the sheet's `confirm`, so Phase 1 can run before the sheet exists) |
| `tgroup-ax GID` | `role=… label=… expanded=0 or 1` read from the header view |

Existing commands the script reuses: `sessions`, `new`, `select`, `ws-select`, `close`, `type`, `agents-order`, `agents-rebuilds`, `agents-filter`, `split-state`, `split-add`, `split-group`, `split-close`, `session-menu`, `ui-file`, `ax-tree`.

## 8. Frontend

**GROUPS section** — directly after RESTORING, before SPLITS. Shown when at least one group has a member in the panel's session list (the workspace scope) that passes the active filter; a group then lists all its in-scope members, the rule splits use (`native/app/Sources/App/AgentsPanel.swift:349-353`).

**Header row (`TerminalGroupRow`)** — same height and geometry as `SplitGroupRow` (34 pt): chevron, state dot (warning if a member waits, success if one works, else faint: `native/app/Sources/App/AgentsPanel.swift:521-523`), the `terminalGroup` icon, the name (semibold, truncating), tail "N members" (singular "1 member"), plus " · W waiting" when W is above 0. N counts units: a split is one. Selected look when the selected session is a member. A click anywhere on the row toggles collapse (a group has no view of its own to select, unlike a split). Right-click: "Rename group…", "Ungroup" (titled "Ungroup (N terminals)", N the stored member total, when some members are outside the active workspace scope).

**Members** — the existing `AgentCard`, indented like split members (x 24) with the vertical rule; a split member is the existing `SplitGroupRow` at x 24 with its panes at x 38, honouring the split's own collapsed state. A pinned member keeps its pin mark and is not repeated under PINNED.

**Order and ⌘1-9** — `onScreenSessions` (`native/app/Sources/App/AgentsPanel.swift:191-192`) stays "the session cards visible top to bottom": members of expanded groups (panes of an expanded nested split included), then SPLITS, PINNED, WAITING, WORKING, IDLE. A collapsed group contributes none, the rule collapsed splits already follow (`:367-375`). ⌘1-9 (`native/app/Sources/App/Shortcuts.swift:71`), the rail (`native/app/Sources/App/SessionsRail.swift:125`) and ⌃⌥↑/↓ (`native/app/Sources/App/SessionsRail.swift:151`) read that list and need no change.

**Session menu** — after "Schedule…": "Group…"; "Add to group" with a submenu of the other groups by name in creation order (disabled when there is none); "Remove from group" only for a member. All three act on the clicked session's unit: a pane stands for every key of its stored split, including a pane being restored. "Group…" and "Add to group" are disabled unless `enabled`, where enabled = `store.uiMigrated && !Store.disableUUID && !store.uiFile.readOnly` (`native/app/Sources/App/Model.swift:254-255`, `native/app/Sources/Logic/SessionUIStore.swift:197`, `:221`). The menu also feeds the header "…" button and the tile menu (`native/app/Sources/App/FrameWiring.swift:67`, `native/app/Sources/App/FrameWiring.swift:98-101`).

**Group sheet** — `Dialogs.present` look (ModalFrame over ModalScrim), title "Group terminals"; "Name" field (precedent `native/app/Sources/App/Dialogs.swift:81-98`); "Terminals" list of `ThemedCheckbox` rows in a rows box (precedent `native/app/Sources/App/Dialogs.swift:148-159`) inside a scroll view; the sheet is 420 pt wide and the list at most 320 pt high, scrolling beyond that, so any number of terminals fits; the pre-filled name is "Group N", N the smallest unused positive integer (`defaultName`); one row per unit of the panel's session list (exited sessions included, restore placeholders not); a unit already in a group carries the helper "in NAME" and ticking it moves it; the "Group" button is disabled until the trimmed name is non-empty and at least one row is ticked; Return confirms, Escape cancels. Colours through `Theme.dynamic` tokens only; text in English; checked in dark and light.

**States:** no groups → no GROUPS section (no empty state). **Accessibility:** header role button, label "Group NAME, N members, W waiting, collapsed" (or "expanded"), `isAccessibilityExpanded` set, press toggles (APG disclosure); sheet checkboxes labelled "Add NAME to the group", field labelled "Group name"; `ax-tree` stays clean.

## 9. Auth, secrets, security

- **Authentication / authorization:** none added; the feature is local UI of the signed app. The debug socket exists only in test-hook builds.
- **Secrets:** none.
- **Audit logging:** none; no action reaches a terminal or the daemon.
- **PII:** a group name is user-typed text stored in `session-ui.json` (0600, atomic write through `SecureFile`), never logged and never sent.
- **Prompt injection:** not applicable; no agent can create or read a group (no MCP tool, no broker op).
- **Threat model:** (1) a hostile `session-ui.json` — read through `BoundedFile` (no symlink, regular file, at most 1 MiB, `native/app/Sources/Logic/SessionUIStore.swift:146-170`) and decoded defensively (§6): wrong types are skipped, keys that are not uuids are dropped, names are cut to 64 characters. (2) a name with control characters or path text — it is only drawn and JSON-encoded, never used as a path, a command or a format string. (3) a group used to hide a waiting permission prompt — the header surfaces it (dot, tail, Waiting filter).

## 10. Phases

Four phases, in order; each is a separate commit series and ends with its own checks green. Scope is defined by the acceptance criteria, not by size. Every commit of this feature carries the trailer `PRD: terminal-groups` (AC-25 selects on it).

## Phase 0 — Logic and persistence

Precondition: `native/app/Sources/Logic/SessionUIStore.swift` and `native/app/Sources/App/Model.swift` are clean in `git status` and the `renamed` key is in `HEAD`; otherwise stop (AS15). `prd-run` records the starting commit in `docs/prd-terminal-groups.progress.md` as `phase0_base` (AC-25).

Scope:
- `TerminalGroup` and `TerminalGroupLogic` (create, add, remove, rename, ungroup, toggle, absorb, units, tail text, default name, encode, decode).
- `tgroups` in `SessionUIState`: `uuids`, `forget`, `rekey`, `encoded`, `decode`.
- `Store.loadTerminalGroups` / `saveTerminalGroups`, and `absorb` in `saveGroups`.
- `native/app/Tests/TerminalGroupTests.swift`, registered in `Tests/main.swift`.

Out of phase: any view, menu, sheet or debug hook.

Acceptance criteria for this phase (binary), by stable ID: AC-1, AC-2, AC-3, AC-4, AC-5, AC-6, AC-7

## Phase 1 — List, menu, debug hooks

Scope:
- `ThemeIcon.terminalGroup`, `TerminalGroupRow`, the GROUPS section, signature and no-rebuild selection.
- `native/app/Tests/ThemeTests.swift`: the icon count assertion moves from 42 to 43 with the new case.
- Session-menu items ("Group…" present, its action wired in Phase 2), "Add to group", "Remove from group", header menu, rename, ungroup, remove.
- `DebugGroups.swift` with every `tgroup-*` command of §7 except the `tgroup-sheet` ones.
- `native/app/verify-groups.sh`, steps create (through `tgroup-create`) / add / remove / rename / ungroup (with `ws-select` putting a member outside the active workspace scope, for AC-13's `Ungroup (N terminals)` branch) / collapse / order / restart.

Out of phase: the Group sheet, split nesting on screen, exit and close lifecycle, accessibility, regression runs.

Acceptance criteria for this phase (binary), by stable ID: AC-8, AC-9, AC-12, AC-13, AC-14, AC-15, AC-16, AC-17

## Phase 2 — Group sheet and the old-daemon guard

Scope:
- `Dialogs.group(...)` sheet, the "Group…" action, default name, confirm and cancel.
- The `tgroup-sheet` debug commands.
- `verify-groups.sh` steps sheet / old-daemon control.

Out of phase: split nesting on screen, exit and close lifecycle, accessibility, regression runs.

Acceptance criteria for this phase (binary), by stable ID: AC-10, AC-11, AC-18

## Phase 3 — Splits inside groups, lifecycle, accessibility, regression guard

Scope:
- Nested split rendering and unit-level menu and sheet behaviour.
- `verify-groups.sh` steps split / exit-close / filter / accessibility.
- Regression runs of the existing split and switch scripts.
- `docs/SYSTEM.md` §15.4 gains the `session-ui.json` row with `tgroups`; a `CHANGELOG.md` line.

Out of phase: drag-and-drop onto a group header, group-level actions (§15).

Acceptance criteria for this phase (binary), by stable ID: AC-19, AC-20, AC-21, AC-22, AC-23, AC-24, AC-25

## 11. Acceptance criteria

"Unit" = `bash native/app/build.sh test` prints the named test as passed and exits 0. "Live" = `bash native/app/verify-groups.sh` prints PASS for the named check and exits 0. Replies are those of §7. Until the sheet exists (Phase 2) the Live steps create groups with `tgroup-create`, which takes the sheet's confirm path.

1. **AC-1:** Unit: `create(name:keys:newId:)` returns one group holding exactly the given keys; each key is removed from any group it was in; a group emptied by that is deleted; an empty key list or a name that trims to empty returns nil; a 70-character name is stored as its first 64 characters.
2. **AC-2:** Unit: `add` puts a key into the named group and removes it from every other group; adding a key already in that group returns nil; `remove` of the last key deletes the group; `ungroup` deletes only the named group; `rename` changes only the name; `toggle` flips only `collapsed`.
3. **AC-3:** Unit (I1): for splits `[a,b]` and groups `G1=[a]`, `absorb` yields `G1=[a,b]`; for `G1=[a]`, `G2=[b]` and split `[b,a]` it yields `G2=[b,a]` and no `G1`; for a split with no pane in any group it returns the input unchanged; with stored split `[a,b,c]`, `c` not live, removing `a`'s unit removes a, b and c; decoding split `[a,b]` + `G1=[a]` yields `G1=[a,b]`.
4. **AC-4:** Unit (I3, I4, I5): removing `b` from split `[a,b]` (the split dissolves) leaves `G1=[a,b]` unchanged; `units` computed against a live set that lacks a stored key omits it from the result while the stored group still holds it; a group whose stored keys are all absent from the live set is still returned by `decode(encoded())`.
5. **AC-5:** Unit: `units` returns, per group, loose sessions and whole splits in list order, a split placed at its first pane with its panes in split order, and a count equal to the number of units.
6. **AC-6:** Unit: `SessionUIState` with `tgroups` round-trips through `encoded()` / `decode()` unchanged; a 5.0.15-shaped file without `tgroups` decodes to no groups and `schema` 1; entries with a wrong type, a key that is not a uuid or a duplicate key are dropped without failing the decode; `encoded()` of a state without groups is byte-identical to the output before this change; a file with an unknown top-level key `x` round-trips with `x` byte-equal.
7. **AC-7:** Unit: `forget(uuid)` removes the uuid from its group and deletes a group left empty; `rekey(old, new)` replaces the key inside the group; `uuids` contains group keys; `SessionUIMigration.collect` removes a group member that `keep` does not name and keeps one it names.
8. **AC-8:** Unit: `ThemeIcon.terminalGroup` has a definition whose shapes differ from `ThemeIcon.splitPane`'s. Live: every `group` line of `tgroup-rows` reports `icon=terminalGroup`.
9. **AC-9:** Live: `tgroup-menu` for a session in no group, with no group existing, is `Group…:on|Add to group:off[]|Remove from group:absent`; `session-menu` still starts with the pre-existing items in their pre-existing order.
10. **AC-10:** Live: `tgroup-sheet open A` reports `open=1`, A's row ticked, every other row unticked, one row per unit of the `agents-order` output under the All filter with every group expanded, `confirm=on` with the default name; clearing the name gives `confirm=off`; unticking every row gives `confirm=off`; `cancel` leaves `tgroup-state` unchanged.
11. **AC-11:** Live: ticking B and C, naming "api" and `confirm` gives one group with members A,B,C and name "api"; `tgroup-rows` shows `section GROUPS` first, then that group `count=3 expanded`, then cards A, B, C at depth 1; none of A, B, C appears as a depth-0 card.
12. **AC-12:** Live: `tgroup-menu D` then lists `Add to group:on[api]`; `tgroup-add D GID` makes the members A,B,C,D; `tgroup-menu D` then reports `Remove from group:present`; `tgroup-remove D` restores A,B,C and D is a depth-0 card again.
13. **AC-13:** Live: `tgroup-header-menu GID` is `Rename group…|Ungroup` (and `Rename group…|Ungroup (N terminals)` with N the stored total when a member is outside the active workspace scope); `tgroup-rename GID "api 2"` changes the name in `tgroup-state` and nothing else; `tgroup-ungroup GID` removes the group, and `sessions` lists the same ids as before the ungroup.
14. **AC-14:** Live (success state): across the create, add, remove, rename and ungroup steps, the `groups=` and `collapsed=` fields of `split-state` are byte-identical before and after each step, and the session count never changes.
15. **AC-15:** Live (⌘1-9): with the group expanded, `agents-order` equals the ids of the `card` lines of `tgroup-rows` in order, each id once; after `tgroup-toggle GID` the group line reads `collapsed`, no member id is in `agents-order`, and the first id of `agents-order` is the first `card` line after the group line in `tgroup-rows`.
16. **AC-16:** Live: `agents-rebuilds` is unchanged by `select` between two members of one expanded group, and by `select` from a member of a collapsed group to a loose session; after that second select the group line reads `sel=0`, before it `sel=1`.
17. **AC-17:** Live (failure state "lost on restart"): after two groups are made, one collapsed and one renamed, the app is killed and started again on the same throwaway `HOME`; `tgroup-state` is byte-identical to its value before the kill, and `ui-file` shows the `tgroups` key; after a daemon-side restore (the `verify-session-identity.sh` path) the restored member's uuid is still in its group's `keys` in `ui-file` (checked by uuid, because ptyd ids renumber after a restore).
18. **AC-18:** Live (old-daemon control): in a stack started with `MUYA_TEST_DISABLE_UUID=1`, `tgroup-state` reports `enabled=0`, `tgroup-menu` reports `Group…:off` and `Add to group:off[]`, and `tgroup-sheet open` answers `error:` and opens nothing; started on a `session-ui.json` of `{"schema":2}`, `tgroup-state` reports `enabled=0`.
19. **AC-19:** Live: with A and B in a split (a loose session is one unit; a split is one unit), `tgroup-sheet open A` lists one row for the split (unit `s:` + its id) and no separate rows for A and B; confirming with that row and C ticked gives a group whose line reads `count=2`, followed by a `split` line at depth 1, cards A and B at depth 2, card C at depth 1; `split-state` still lists the split with both panes and `panes=` still shows two panes when A is selected.
20. **AC-20:** Live (I1): `split-add` on member C puts the clone into C's group (`tgroup-state` lists it); `split-group X A` with loose X and member A makes X a member of A's group; `split-group A Y` with member A and loose Y makes Y a member of A's group; `split-group A B` with A in G1 and B in G2 leaves both in G2.
21. **AC-21:** Live (I3): `split-close B` on a nested split takes B out of the split in `split-state` and leaves B in the group as a depth-1 card; `tgroup-remove A` on a pane of a nested split removes every pane of that split from the group and leaves the split unchanged in `split-state`.
22. **AC-22:** Live (lifecycle): a member whose shell exits (the script types `exit`) is still a member and still a `card` line; `close` on a member removes it from the group; `close` on the last member removes the group from `tgroup-state` and from `ui-file`; after `close` of a member that is in no split, then `tgroup-rename`, `ui-file` does not contain the closed uuid.
23. **AC-23:** Live (filters and attention): with a group collapsed and the Waiting tab selected through `agents-filter`, a group with no waiting member has no `group` line; the header of a group reports `waiting=0` when no member waits. Unit: `tailText(units:waiting:)` returns "5 members · 1 waiting" for 5 units with 1 waiting and "1 member" for 1 unit with none; `defaultName(existing:)` returns "Group 1" for none, "Group 3" for ["Group 1", "Group 2"] and "Group 2" for ["Group 1", "Group 3"].
24. **AC-24:** Live (accessibility): `tgroup-ax GID` reports a button role, a label containing the name, "2 members" and "expanded", and `expanded=1`; after `tgroup-toggle` it reports "collapsed" and `expanded=0`; `ax-tree` reports no new finding with the sheet open and with the GROUPS section shown.
25. **AC-25:** Regression: `bash native/app/verify-split-groups.sh`, `bash native/app/verify-split.sh` and `bash native/app/verify-switch-guard.sh` exit 0; `bash native/app/build.sh test` exits 0; no commit of this feature after `phase0_base` (recorded in `docs/prd-terminal-groups.progress.md` at Phase 0 start) touches `native/crates`, `src` or `src-tauri`: `git log --grep='^PRD: terminal-groups$' --format= --name-only <phase0_base>..HEAD -- native/crates src src-tauri` prints nothing. The same `--grep` log with `--name-only` (no path filter) lists only paths named in §5 plus `docs/` and `CHANGELOG.md`. `git log --invert-grep --grep='^PRD: terminal-groups$' --format= --name-only <phase0_base>..HEAD -- native/app/Sources/Logic/TerminalGroupLogic.swift native/app/Sources/App/TerminalGroups.swift native/app/Sources/App/DebugGroups.swift native/app/Tests/TerminalGroupTests.swift native/app/verify-groups.sh` prints nothing.

## 12. Risk register

| # | Risk | Severity | Likelihood | Mitigation | Owner | Trigger to revisit |
|---|---|---|---|---|---|---|
| R1 | A cleanup rule drops members that are not live at launch or during a restore: groups lost on restart | HIGH | MED | I4; AC-4, AC-7, AC-17; no call to `SplitLogic.resolve` on terminal groups. Residual: the daemon-restore path is covered by unit AC-4/AC-7 plus the AC-17 restore step only | `prd-run-impl` | Any change to restore placeholders or the GC |
| R2 | A split ends half inside a group | HIGH | MED | I1 at the single split write funnel; AC-3, AC-20, AC-21 | `prd-run-impl` | A split write path that bypasses `Store.saveGroups` |
| R3 | A build older than this feature rewrites `session-ui.json` and drops `tgroups` (downgrade) | MED | LOW | Accepted and documented (AS9); every other key survives; the alternative freezes all state (§3.5 option 4) | `software-architect` | A supported downgrade path is introduced |
| R4 | ⌘1-9 changes meaning for existing users because GROUPS sits first | MED | MED | The rule itself is unchanged ("visible cards top to bottom"); AC-15; CHANGELOG line | `prd-run-impl` | Operator feedback on ordering |
| R5 | A waiting member is overlooked inside a collapsed group; it also disappears from the Sessions rail, which lists visible cards only (`native/app/Sources/App/SessionsRail.swift:125`) | MED | MED | Group header dot and tail show waiting, Waiting filter (AC-23); notifications are untouched | `prd-run-impl` | A missed permission prompt is reported |
| R6 | The no-rebuild selection path regresses (`verify-switch-guard.sh`) | MED | MED | AC-16, AC-25 | `prd-run-impl` | Any edit to `reloadNow` |
| R7 | Vocabulary collision ("group" = split in code) causes a wrong call | MED | MED | Fixed names in §5; `tgroup-*` hooks; separate screenshots | `prd-run-impl` | A new split feature |
| R8 | The file exceeds the 1 MiB read cap and is refused | LOW | LOW | Names capped at 64 characters; groups cannot outnumber sessions (I2, I5); §14 | `prd-run-impl` | Session counts in the tens of thousands |
| R9 | Groups unavailable with a pre-uuid daemon surprises a user | LOW | LOW | Items shown disabled, not hidden (AS8, AC-18) | `software-architect` | Reports from users on old daemons |
| R10 | "Remove from group" and one-member groups are beyond the literal lock | LOW | MED | AS1, AS3; both removable without a data change | `software-architect` | Operator rejects either |
| R11 | Absorb moves a session between groups as a side effect of a split gesture | LOW | MED | Deterministic rule (target's group wins), AC-20, documented in §5 | `software-architect` | Operator feedback |
| R12 | A user expects a group to scope to the workspace filter; Ungroup from one workspace scope dissolves members that scope does not show | LOW | LOW | AS6: storage is global, display follows scope; the Ungroup title names the total stored member count when some are out of scope (§8, AC-13) | `software-architect` | Operator feedback |
| R13 | The in-flight `renamed` change and this feature edit the same five functions of `SessionUIState`; a careless merge drops one key from `uuids`, `forget` or `rekey` | MED | MED | Phase 0 starts from the tree that already holds `renamed`; AC-6 and AC-7 run with the existing `SessionUIStoreTests`, which must stay green | `prd-run-impl` | Either change is rebased onto the other |
| R14 | A restored session does not return under its placeholder's uuid, so its member key goes stale (AS11) | MED | LOW | AC-17 restore step | `prd-run-impl` | The AC-17 restore step fails |
| R15 | An in-memory runtime key that is not persistable, whose session vanished without Close, leaves an empty group until quit (AS12) | LOW | LOW | Cosmetic; ends at quit | `software-architect` | A ghost group shows in "Add to group" |
| R16 | "Resume on launch" sessions get new uuids and are not members (AS13) | LOW | MED | Same as splits and names | `software-architect` | The operator expects groups to follow resumed conversations |
| R17 | The absorb rule surprises a user (AS14; see R11) | LOW | MED | R11 mitigation, AC-20 | `software-architect` | Operator feedback |
| R18 | Phase 0 starts on a tree where `renamed` is not in `HEAD` or the two state files are dirty; the feature's edits to the five shared functions are then mixed with foreign ones (AS15) | MED | MED | Phase 0 precondition: both files clean and `renamed` in `HEAD`, else stop; R13 | `prd-run` | The precondition fails |

## 12.5 Failure modes & recovery playbook

| Component | Failure type | Symptom | Detection | Recovery | Customer impact |
|---|---|---|---|---|---|
| `session-ui.json` | Unparsable | No groups, names or order from file | `ui-migration` status | Existing path: the state is rebuilt in memory and written again (`native/app/Sources/Logic/SessionUIStore.swift:203-216`); groups are gone | Degraded: groups lost once |
| `session-ui.json` | Newer schema, symlink, too large | File is read-only | `readOnlyReason` | Existing behaviour: state in memory only; group items disabled (`enabled=0`) | Degraded: groups unavailable |
| `session-ui.json` | `tgroups` has a wrong shape | Those entries are skipped | AC-6 | None needed; the rest of the file loads | Silent for the bad entries |
| `muyad` | Gives no uuids (old daemon) | Group items disabled | `tgroup-state enabled=0` | Update the daemon | Feature unavailable, splits unaffected |
| `muyad` registry | Unreadable or restore running | GC skipped | `ui-gc` report | Existing rule (`native/app/Sources/App/Model.swift:1043`); members are kept | None |
| App | Crash between a group action and the scheduled save | The last action is missing after restart | — | `saveUISoon` writes on the next run-loop turn; `flushPrefs` at quit (`native/app/Sources/App/Model.swift:823`) | At most the last action |
| Sessions rail | A waiting member of a collapsed group is not a visible card, so the rail (`native/app/Sources/App/SessionsRail.swift:125`) omits it | Rail lacks the waiting session | AC-23 | The group header dot and tail show waiting; expand or use the Waiting filter | Degraded: attention moves to the header |
| Sheet | A ticked session closes while the sheet is open | Its key is not in the session list at confirm | — | The key is skipped; with none left no group is made | None |

## 13. Edge cases and error handling

- **Validation:** empty or whitespace name, nothing ticked → the button is disabled and `create` returns nil. Over-long name → cut to 64 characters. Duplicate name → allowed.
- **Session in the `id:pid` gap** (uuid not learned yet): the member is stored under its buffered runtime key and re-keyed when the uuid arrives (`native/app/Sources/App/Model.swift:936-956`); a group whose only member is not yet persistable exists in memory and reaches the file after the re-key.
- **Stale target:** `tgroup-add` or the submenu item for a group that no longer exists does nothing; rename or ungroup of an unknown id does nothing.
- **Idempotency:** adding a member already in the group, removing a non-member, ungrouping twice: no change, no write (`saveUISoon` writes only changed bytes, `native/app/Sources/Logic/SessionUIStore.swift:220-227`).
- **Concurrency:** all mutations run on the main thread; a daemon event that closes a session while a menu is open is handled by the stale-target rule.
- **Selection inside a collapsed group:** the selection is kept; the header shows the selected look; ⌃⌥↑/↓ step through visible cards only.
- **Workspace scope:** a group with no member in scope is hidden, not deleted; Ungroup always dissolves the whole stored group.
- **Over 20 sessions:** member cards follow the existing one-line rule (`native/app/Sources/App/AgentsPanel.swift:298`).
- **Grid mode and zoom:** unaffected; neither reads groups.
- **Rollback of a partial multi-step action:** none exists; every action is one pure function and one state assignment.

## 14. Performance & cost budget

| Metric | Target | Hard cap | Measurement source |
|---|---|---|---|
| List rebuilds on a selection change | 0 | 0 | `agents-rebuilds` (AC-16) |
| `units` + `absorb` per reload | O(sessions + split panes), no I/O, no timer | 1 ms at 200 sessions | unit test timing in `TerminalGroupTests` |
| File writes per group action | 1 | 1 | `SessionUIFile.save` (changed bytes only) |
| Added bytes in `session-ui.json` | about 50 per member + about 120 per group | far below the 1 MiB read cap (200 sessions in 200 groups is about 34 KiB) | `ui-file` |
| Tokens, network, infra cost | 0 | 0 | — |

## 15. Out of scope

- Dragging a session onto a group header, or out of a group — a follow-up PRD; the menu covers the locked intent.
- Group-level actions: broadcast or command to a group, close all, a grid of a group, a "group" target in the Command dialog.
- Group colours, reordering groups, nesting a group in a group.
- Groups on the Sessions rail beyond what `onScreenSessions` already gives it.
- MCP tools or broker ops for groups; classic Muya 4.

## 15.5 Decision log

| # | Decision | Options refuted | Why the survivor won | Decided by | Related AC |
|---|---|---|---|---|---|
| D1 | Persist in `session-ui.json`, schema 1, additive key `tgroups` | `muyad` state — invariant spans two stores, protocol bump / `ui-prefs.json` — no uuid lifecycle / own file — torn re-key / schema 2 — freezes all state on downgrade / derived groups — contradicts the lock (§3.5) | One atomic write with splits and order; inherits buffer, re-key, forget, GC (①③⑤) | drafter as `software-architect` lens | AC-6, AC-7, AC-17 |
| D2 | Members are session keys; a split is a derived unit kept whole by `absorb` at `Store.saveGroups` | Split-id reference — ids are ad hoc and die below two panes / group owns the split — two homes for splits / multi-membership — duplicate rows (§3.5) | No reference to repair; split code untouched (①③) | drafter as `software-architect` lens | AC-3, AC-19, AC-20, AC-21 |
| D3 | Removal is event-driven only; a group lives with one or more stored keys | Prune against the live list — deletes groups at launch and during restore / split rule "under two dissolves" — a named bucket of one is legitimate and "Add to group" needs a target | Directly prevents the locked failure (①) | drafter | AC-4, AC-7, AC-22 |
| D4 | ⌘1-9 keeps one rule: visible cards top to bottom; collapsed groups contribute none; GROUPS is the first section | Fixed slots per group — numbers jump when a group grows / collapsed members still numbered — a key selects a row the user cannot see / GROUPS after the status sections — a split inside a group would sit below loose sessions, unlike SPLITS today | Same rule as collapsed splits; three consumers need no change | drafter | AC-15 |
| D5 | Grouped sessions leave SPLITS, PINNED and the status sections; the header carries the urgent state | Show members in both places — duplicate rows, ⌘1-9 confusion / keep waiting members in WAITING — a member jumps out of its group whenever it asks | One row per terminal; attention through dot, tail and filter | drafter | AC-11, AC-23 |
| D6 | A header click toggles collapse; rename and ungroup live in the header's context menu | Select-first-member on click (split row behaviour) — a group has no view, so a click would change the terminal area unasked / buttons on the row — no room at 34 pt beside name and count | Disclosure pattern (APG) | drafter | AC-13, AC-24 |
| D7 | Group items disabled unless `enabled` = `store.uiMigrated && !Store.disableUUID && !store.uiFile.readOnly` | Allow with `id:pid` keys — guaranteed loss or mismatch on restart / hide the items — undiscoverable | Fail closed, visibly | drafter | AC-18 |
| D8 | Member display order is the list order; stored key order is not significant | Own order per group — a second stored order can disagree with the list order that ⌘1-9, the rail and ⌃⌥↑/↓ read, so a number would select a different row than the one shown | One order, the list order, read by every consumer; the existing reorder drag works inside a group unchanged | drafter | AC-5 |
| D9 | Names: trimmed, 1 to 64 characters, duplicates allowed | Unique names — a refusal path for no safety gain since identity is the id / unbounded — file cap risk | Simplest rule that bounds the file | drafter | AC-1 |
| D10 | The sheet extends `Dialogs` and reuses the Command dialog's checkbox rows, inside a scroll view | `NewAgentSheet`-style custom panel — a second modal system / `NSAlert` accessory — off-theme | Project rule: one modal kit | drafter | AC-10 |
| D11 | `decode` keeps unknown top-level keys verbatim and `encoded` re-emits them | Drop unknown keys (today's behaviour) — every future key is lost by the next build that rewrites the file / interpret them — a second schema to maintain | Forward compatibility without a schema bump; R3 then only concerns 5.0.15 and older. Protocol Buffers preserves unknown fields on re-serialisation (https://protobuf.dev/programming-guides/proto3/#unknowns) | software-architect | AC-6 |

**Review record:** software-architect CONDITIONAL-GO round 1, C1-C6 adopted (C1 one home and both guards, C2 `absorb` only on stored groups, C3 `enabled` formula, C4 rekey/encode rules, C5 D11, C6 AC-15/AC-17 wording).

## 16. Production-readiness checklist

- [x] §1.5 Intent Lock present, dated, not contradicted
- [x] Risk Register lists the design-changing risks with mitigation and an agent owner
- [x] Failure Modes & Recovery has a row per dependency and critical component
- [x] Use cases cover the edge cases with concrete personas
- [x] All `docs/SYSTEM.md` references checked (§15.1, §15.2, §15.4, §15.6, §15.7 exist; the lag of §15.4 and §15.6 is stated in §3)
- [x] Industry claims carry a URL or the `[NEEDS-WEB-VERIFY]` tag (one tagged row, not load-bearing)
- [x] Compliance rows present
- [x] Threat model has three scenarios
- [x] Performance budget has numbers
- [x] No effort, person-day or sprint estimate anywhere
- [x] Breaking changes: none; the additive key's downgrade behaviour is R3 / AS9
- [x] Decision Log records every autonomous decision with refuted options
- [x] §16.5 filled
- [x] §16.7 filled
- [x] §17.5 complete, each entry with a trigger and a risk row
- [x] Open questions owned by agents
- [x] No P0/P1 risk without an owner
- [x] Rollback semantics: no destructive operation exists (Ungroup and Remove close nothing)

## 16.5 Longevity & 10-year operations

| Concern | Requirement | This PRD's answer |
|---|---|---|
| Dependency lifecycle | Health of every load-bearing dependency | None added. Foundation JSON and AppKit only, both shipped with macOS. |
| Upgrade path | Major upgrades without downtime | The key is additive within schema 1. A future schema 2 must carry `tgroups` forward in its reader; the newer-schema guard already protects an old build. |
| Schema & data evolution | Old rows stay readable | A file without `tgroups` reads as no groups; unknown fields inside a group entry are ignored; new optional fields (colour, order) can be added the same way. |
| Key & certificate rotation | No unrotatable credential | Not applicable: no secret or certificate. |
| Backward compatibility | Contract-change policy | The `tgroup-*` debug replies are the only contract and change together with `verify-groups.sh`. An older app ignores `tgroups` (and drops it on rewrite: AS9). |
| Vendor lock-in exit | Exit path | No vendor. The file is plain JSON in the user's Library. |
| Capacity headroom | 10-year growth | Bounded by session count; 200 sessions use about 3% of the read cap (§14). The first thing to break is the 1 MiB cap, far beyond any terminal count the list can show. |
| Operator handover | What an engineer needs in year 7 | This PRD, the invariants I1 to I5 in the header comment of `TerminalGroupLogic.swift`, `TerminalGroupTests.swift`, `verify-groups.sh`, and the `docs/SYSTEM.md` §15.4 row. |
| Observability durability | Signals survive vendor changes | `tgroup-state`, `tgroup-rows` and `ui-file` are in-repo debug hooks with no external dependency. |

## 16.7 Golden Path

A user with five terminals, two of them a split, right-clicks the split's first pane and picks "Group…"; the sheet shows the split as one row, ticked; the user ticks one more terminal, types "api", presses Return. The Agents list (`docs/SYSTEM.md` §15.1: the app owns UI state) now starts with GROUPS and the header "api · 2 members", the split row and its two panes beneath it, then the third terminal; the terminal area still shows the two panes side by side. The user adds a fourth terminal through "Add to group", collapses the header, presses ⌘1 and lands on the first card below the group. The user quits and reopens Muya on the same `HOME`: the header "api · 3 members" is there, collapsed, and expanding it shows the same members; `split-state` reports the same split as before the group was made. `native/app/verify-groups.sh` executes exactly this path on a throwaway stack.

## 17. Open questions

1. **Does the dev stack of `run-dev.sh` reach the uuid-keyed state before the script's first action?** — Owner: `prd-run-impl`. Status: open. Resolution: the script polls `tgroup-state` for `enabled=1` before step 1; `verify-session-identity.sh` shows the stack does migrate.
2. **Exact folder-outline path for `ThemeIcon.terminalGroup`.** — Owner: `prd-run-impl`. Status: open. Resolution: any outline whose shapes differ from `splitPane` and that passes the icon tests after their Phase 1 update (count 42 → 43 in `ThemeTests.swift`) satisfies AC-8.

## 17.5 Assumption register

| # | Assumption | Why this was the most defensible choice | What would invalidate it | Risk row |
|---|---|---|---|---|
| AS1 | A member has "Remove from group" | "Add" without a per-member way out forces Ungroup-and-rebuild; it is one pure function | The operator says only Ungroup may remove | R10 |
| AS2 | A session is in at most one group; "Add to group" on a member moves it | The lock's "members listed beneath" plus the ⌘1-9 failure state exclude duplicate rows | The operator asks for tag-like groups | R11 |
| AS3 | A group may have one member; the sheet needs one or more ticks | A named bucket that "Add to group" then fills; nothing in the lock sets a minimum | The operator wants a two-member minimum | R10 |
| AS4 | Names: 1 to 64 characters, duplicates allowed; default "Group N" | Bounded file, no refusal path | The operator wants unique names | R8 |
| AS5 | The sheet lists exited sessions and not restore placeholders; a split is one row | The list shows exited sessions as terminals; a placeholder is not yet a terminal; the lock says a whole split is one member | The operator wants panes ticked separately | R2 |
| AS6 | Groups are global; the list shows the members in the current workspace scope | The panel already receives scoped sessions; storing per scope would lose groups when the scope changes | The operator wants per-workspace groups | R12 |
| AS7 | The header's Rename and Ungroup live in its right-click menu; a click toggles | `SplitGroupRow` has no menu to copy; a disclosure is the standard pattern | The operator wants visible buttons | R4 |
| AS8 | With a daemon that gives no uuids the items are disabled | A group that cannot survive a restart contradicts the lock | Old daemons turn out to be common in the field | R9 |
| AS9 | Losing groups on a downgrade to a build without this feature is acceptable | The alternative freezes every other piece of UI state for that build | A supported downgrade path appears | R3 |
| AS10 | GROUPS is the first section and a filter shows a group when any member matches, listing all its members | Mirrors SPLITS, so the count always equals the rows beneath | The operator wants filtered member lists | R4 |
| AS11 | A restored session returns under its placeholder's uuid (`native/app/Sources/Logic/RestoreLogic.swift:64-70`, `native/app/Sources/App/Model.swift:1044`) | Restore keys sessions by the placeholder uuid, so members stay members | The AC-17 restore step fails | R14 |
| AS12 | An in-memory runtime key that is not persistable and whose session vanished without Close is cosmetic: an empty group until quit (`native/app/Sources/Logic/SessionUIStore.swift:283`, `:57`) | The key never reaches the file; nothing to repair | A ghost group shows in "Add to group" | R15 |
| AS13 | "Resume on launch" sessions are new uuids and not members, as with splits and names | Groups follow terminals, not conversations | The operator expects groups to follow resumed conversations | R16 |
| AS14 | The absorb rule (the first member pane names the group; a grouped session dropped on an ungrouped split pulls the whole split in) stays as R11 | Deterministic and keeps I1 | Operator feedback | R17 |
| AS15 | The concurrent `renamed` key of `SessionUIState` (the Claude `/rename` fix) lands in `HEAD` before Phase 0 (owner: the prd-run orchestrator lands that fix; prd-run does not start Phase 0 until it is in `HEAD`), and `SessionUIStore.swift` and `Model.swift` are clean in `git status` when Phase 0 starts; otherwise Phase 0 stops | The two changes edit the same five functions (R13); starting from a tree that holds `renamed` keeps one author per hunk and keeps the cites meaningful | `renamed` is still uncommitted or either file is dirty at Phase 0 start | R18 |
| AS16 | D5 stands: grouped sessions leave PINNED, WAITING FOR YOU and the status sections, and the header dot, tail and Waiting filter carry the urgent state | One row per terminal keeps ⌘1-9 unambiguous (§15.5 D5) | A missed permission prompt is reported, or the operator wants waiting members shown twice | R5 |

## 18. Appendix — Research log

All accessed 2026-12-11.

- https://code.visualstudio.com/docs/terminal/basics — "Place multiple terminals side-by-side and create a group by splitting a terminal"; "Each terminal has an entry with its name, icon, color, and group decoration (if any)"; "Dragging a tab into the main terminal area allows moving a terminal from one group to another." A group there is a split; there is no layout-independent bundle.
- https://code.visualstudio.com/docs/terminal/advanced — "When restarting VS Code, a terminal's content is restored and the process is relaunched using its original environment." Persistence there is tied to the terminal process, as Muya's is to the session uuid.
- https://support.google.com/chrome/answer/2391819 (the Android variant of the page was served) — "Add tab to group" / "Add tab to new group"; "To rename, select the title."; "When you ungroup tabs, it leaves the tabs open on your device."; "A closed group isn't deleted and is saved in the bookmarks bar or in the menu."
- https://chromeunboxed.com/psa-dont-make-the-same-mistake-i-did-of-fully-relying-on-chromes-tab-groups-just-yet/ (2023-01-28) — the author lost every tab group on a restart for an update: "Tab Groups are not synced to the browser – only to the active session!" The failure this PRD's I4 and AC-17 exist to prevent.
- https://www.w3.org/WAI/ARIA/apg/patterns/disclosure/ — "The element that shows and hides the content has role button."; "Enter: activates the disclosure control and toggles the visibility of the disclosure content."
- https://www.w3.org/WAI/ARIA/apg/patterns/treeview/ — "A tree view widget presents a hierarchical list."; expanded state "set to false when the node is in a closed state and set to true when the node is in an open state." The APG navigation-treeview example's caution that few sites need the tree role's extra keyboard model was seen in a search summary only, not on a fetched page.
- https://protobuf.dev/programming-guides/proto3/ — "old binaries simply ignore the new field when parsing"; "Some actions can cause unknown fields to be lost." The second quote is AS9 exactly.
- https://martinfowler.com/bliki/TolerantReader.html — "be liberal in what you accept from others" (Postel's law as the basis of the pattern).
- Not fetched (pages failed to load): Mozilla's tab-groups help page and Apple's `isAccessibilityExpanded` reference. No decision rests on either; the property is already part of the AppKit SDK the app builds against.

Related past incidents in this repository:

- `native/app/Sources/Logic/SplitLogic.swift:85-92` — split groups saved under a ptyd id matched the next run's terminals. Reason for uuid keys and for D7.
- `docs/SYSTEM.md` §15.7 — "ptyd ids restart at 1 and pids are reused".
