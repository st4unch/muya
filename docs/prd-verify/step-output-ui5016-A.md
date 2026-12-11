# Step Output — Phase: ui5016-A

> This file is append-only. Each implementation/fix round adds a new `## Retry N` block. Never delete earlier retries.

---

## Retry 0

**Time:** 2026-12-11 19:35 +03
**Subagent:** prd-run-impl
**Model (probe):** claude-sonnet-5-5

### Target ACs
- [x] AC1 — unit test, `bash app/build.sh test`: 470 tests, 0 failures
- [x] AC2 — verify-p3 PASS (Cmd+Shift+B hides, again shows)
- [ ] AC3 — FAIL: `key cmd+b` hid the sidebar (see PRD Deviation)
- [x] AC4 — `menu-keys shift+cmd+b` = `Agents Panel`, `menu-keys cmd+b` = empty line (both PASS); mask `[.command,.shift]`
- [ ] AC5 — unproven (see below)

### Changed Files
- native/app/Sources/Logic/ShortcutLogic.swift (⇧⌘ branch handles VK.b; plain ⌘B returns nil)
- native/app/Sources/App/main.swift (Agents Panel item mask [.command,.shift])
- native/app/Sources/App/Shortcuts.swift (comment)
- native/app/Sources/App/DebugP3.swift (new `menu-keys` hook; `menu-items` not added, no AC uses it)
- native/app/Tests/P3Tests.swift (lines 79-83, per PRD)
- native/app/verify-p3.sh (lines 123-130, per PRD; AC3 + menu-keys checks added)
- docs/native/parity.md (uncommitted: wording says "Cmd+B does nothing"; held back until AC3 passes)

### Concrete Check Results (summary)
- `bash app/build.sh test`: PASS — 470 tests, 0 failures
- `P3_INPROCESS=1 bash app/verify-p3.sh`: 53 PASS, 3 FAIL: (1) Cmd+B leaves the agents panel alone (got hidden), (2) Cmd+B writes nothing (bytes_in 201 -> 227, most likely the resize redraw from the panel hiding, a consequence of (1)), (3) "a file handed over by Finder opens (apex://open-file)" got 0 want 1 — unattributed, no baseline run; may be a cascade of the sidebar left hidden.

### LLM Verification Results
- AC1 PASS, AC2 PASS, AC4 PASS, AC3 FAIL, AC5 not proven.

### Deviations from PRD
## PRD Deviation
D1/AC4 specify the menu item `b` with mask `[.command,.shift]` and say the key monitor alone acts, so plain ⌘B does nothing. Observed: AFTER `AppShortcuts.action` returns nil for ⌘B, the event falls through to `NSApp.sendEvent` and the sidebar still toggles (menu-keys cmd+b is empty, so not an exact match). Control: `p3-key cmd+r` from the Control page with focus none opened the Resources page, i.e. ⌘R reaches the ⇧⌘R item too, so AppKit appears to ignore the shift in the mask for these synthetic events (the same quirk may or may not hold for real keys; the real CGEvent path could not be run). Remedy proposal for the orchestrator to decide: have `ShortcutRouter.handle` swallow plain ⌘ + VK.b (return nil, no action) so no layer acts. Not implemented, as it goes beyond D1.

### Decisions Made This Round
- Commit trailer is `Claude Sonnet 5.5` (the actual model), not the Opus line in the contract.

## Environment problems
- Default CGEvent path of verify-p3.sh aborted ("dev app is not the frontmost app"); results above are from `P3_INPROCESS=1` only.
- `cargo` not on PATH; found at /opt/homebrew/opt/rustup/bin. Seeded src-tauri/binaries/muya-ssh-mcp-aarch64-apple-darwin (gitignored) into the worktree.
- Hand-started dev stack stopped with `run-dev.sh stop`.

## Retry 1

### Decisions
- AC3: per D1 ("the key monitor is the only acting layer"), the app key monitor swallows plain Cmd+B (no modifiers but Command, key code VK.b) and performs no action, so neither the menu (which ignores Shift in synthetic events) nor the terminal acts. Shift+Cmd+B (toggleAgentsPanel) and Opt+Cmd+B (Inspector) are unchanged; menu item masks are unchanged.

### Changes
- native/app/Sources/Logic/ShortcutLogic.swift: `AppShortcuts.swallowsPlainCommandB(_:)`.
- native/app/Sources/App/Shortcuts.swift: `handle` returns nil for it before the action lookup.
- native/app/Tests/P3Tests.swift: two assertions (plain Cmd+B consumed; Shift/Opt+Cmd+B not swallowed).
- docs/native/parity.md: "Cmd+B does nothing".

### Results
- `bash app/build.sh test`: 470 tests, 0 failures.
- `P3_INPROCESS=1 bash app/verify-p3.sh` (after `bash app/build.sh`): 1 failure; both Cmd+B checks now PASS.
- AC5 open-file check ("a file handed over by Finder opens (apex://open-file)", got [0] want [1]): fails identically on a baseline worktree at 2331bd8 (same procedure, 1 failure) -> pre-existing, not caused by this phase. Not fixed here.
- Temporary baseline worktree removed.
