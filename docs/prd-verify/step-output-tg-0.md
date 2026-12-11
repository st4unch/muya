## Retry 0

Changed files: native/app/Sources/Logic/TerminalGroupLogic.swift (new), native/app/Sources/Logic/SessionUIStore.swift, native/app/Sources/App/Model.swift, native/app/Tests/TerminalGroupTests.swift (new), native/app/Tests/main.swift.

Decisions:
- `TerminalGroupLogic` functions take and return `[TerminalGroup]` (`create(groups,name:keys:newId:)`, `add(groups,key:to:)`, ...). `removeUnit(groups,key:splits:)` added for AC-21 (a split leaves as one unit). `units` returns `[TerminalGroupUnit]` (`.session` / `.split(id,keys)`); a split sits where its first listed pane is, panes in stored split order, only live panes shown.
- D11: `SessionUIState.unknown: [String: Data]` holds canonical (sorted-key) JSON fragments; `encoded` re-emits them.
- `saveGroups` (migrated branch) assigns, absorbs against the new splits, saves when anything changed. `saveTerminalGroups` absorbs against stored `ui.groups`. Before migration there are no groups.
- Not done (outside the Phase 0 scope list): the `ui.tgroups` comparison in the `forgetUI` / GC guards of Model.swift (they only fire `onUIGroupsChanged`, a Phase 1 reload concern).

Checks (bash app/build.sh test: 485 tests, 0 failures; bash app/build.sh app build OK):
- AC-1 create test ok; AC-2 add/remove/ungroup/rename/toggle ok; AC-3 absorb ok; AC-4 I3/I4/I5 ok; AC-5 units ok; AC-6 round trip, tolerant decode, identical bytes, unknown key x ok; AC-7 forget/rekey/uuids/collect ok.
