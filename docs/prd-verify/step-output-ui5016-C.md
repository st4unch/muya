## Retry 0

Phase ui5016-C (AC16-AC23, AC25, AC26; AC24 dropped).

### Changed files
- `native/app/Sources/Logic/TerminalFontLogic.swift` (new): FONTS list rules, `accepts` (D10), CoreText `font(family:size:)`.
- `native/app/Tests/TerminalFontTests.swift` (new), `Tests/main.swift`: AC25 unit tests.
- `native/app/Sources/App/Renderer.swift`: `Atlas.init(family:)` (nil = today's statements), `fellBack`; `RenderShared.fontFamily` + `setFontFamily`; all four `Atlas(` sites pass the family; `TerminalRenderer.setFontFamily`.
- `native/app/Sources/App/Shortcuts.swift`: `applyFontFamily`, applied at launch without writing the pref.
- `native/app/Sources/App/Popovers.swift`: `OverlayPopover(scrolls:)` opt-in (card capped at window height - 16, whole-card scroll), `relayout()`, re-clamp on window resize; other users keep today's frame.
- `native/app/Sources/App/Appearance.swift`: `SectionHeader`, `FontRow`, `AppearanceSections` (COLORS open / FONTS closed, FONTS list capped at 240 pt).
- `native/app/Sources/App/FrameWiring.swift`: prefs `terminalFontFamily`, `appearanceColorsClosed`, `appearanceFontsOpen`.
- `native/app/Sources/App/Debug.swift`, `DebugTheme.swift`: hooks `appearance-popover [close]`, `appearance-sections [end]`, `appearance-toggle`, `terminal-font`, `terminal-font-list`.
- `native/app/verify-appearance.sh` (new): AC16-AC23 live checks.

### Decisions
- Default / unset family = empty string pref; `terminal-font default` writes "" (empty = default, D9).
- `terminal-font` field order: family fallback resolved... see deviations: `family= resolved= bold= fallback= scale= cell= tiles= tileCells=`.
- No change to check-no-test-hooks.sh (PRD did not ask).

### Per-AC
AC16-AC23 pass in verify-appearance.sh (all passed, after one fix: card re-clamps when the window shrinks while open). AC25 pass (474 tests, 0 failures). AC26: build.sh test 0; verify-p3 1 failure = the known Finder open-file baseline failure only; verify-p7, verify-rail, verify-resources-inventory, verify-term-features exit 0.
