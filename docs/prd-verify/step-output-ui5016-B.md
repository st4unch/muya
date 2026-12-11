
## Retry 0

Phase ui5016-B (MCP page, AC6-AC15). Model: claude-sonnet-5-5.

Changed files: `native/app/Sources/Resources/ResourcesModel.swift` (new: shared model, loads counter, observers), `ResourcesPage.swift` (scope `.resources|.mcp`, forwarding properties, model observer), `ResourcesWiring.swift`, `DebugInventory.swift`, `DebugP7.swift`; `App/Frame.swift`, `FrameWiring.swift`, `UI.swift`, `main.swift`, `DebugP3.swift` (`menu-items`), `DebugP4.swift`, `DebugTheme.swift`; `Theme/IconData.swift` (`mcpRail`); `Logic/ScreenRoute.swift`; `build.sh` (model file); tests `SidebarTests.swift`, `ThemeTests.swift` (42); `verify-rail.sh`, `verify-p7.sh`, `verify-resources-inventory.sh`; `docs/SYSTEM.md` 15.8, SKILL.md text, plugin.json 1.0.15.

Decisions: model is @MainActor and owns list/inventory/mode/loading/error/workspace/seq/rawReplies/loads; pages render on model change; `.resources` page keeps the card hidden and never loads it; `.mcp` page loads the card in didShow, Refresh, connect signal and select(tab:). Rail highlight uses page identity. Addressed page is `DebugServer.addressedMCP` (D6). AC6 unit test asserts the parallel `RailTarget` (RailItem lives in the App target, not linked into the unit-test binary); the live rail check covers RailItem.

Checks: `bash app/build.sh test` 471 tests, 0 failures. verify-rail.sh fails=0 (9 x 9, MCP -> `pages=mcp rail=MCP`). verify-resources-inventory.sh all steps fails=0 (128 PASS; first open count 10, sameModel=yes, loads +3, MCP click 14.6 ms). verify-p7.sh fails=0. AC8 live: palette `view:mcp` shows `pages=mcp`; `menu-items View` line `MCP||0` after Schedules. AC9: `tabs=` inventory and fallback asserted; `resources-open mcps` / `resources-tab mcps` answer `error: mcps moved, use mcp-open`.

Deviations: (1) `menu-items` hook was missing at the checkpoint (only `menu-keys`); added in DebugP3. (2) verify-p7.sh failed at the checkpoint for a stale harness reason (fake `claude` logged `$1`, which is `--permission-mode` since 5.0.10, and a `--version` probe overwrote the log); the fake now answers `--version` and logs the last argument. No expectation changed.
