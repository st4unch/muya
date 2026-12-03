# Mini-PRD — Menu bar icon in Muya 5 (Native)

## 1. Problem
Classic Muya kept running when the window was closed and showed a menu bar icon that
said so and brought it back (docs/prd-menubar-icon.md). Muya 5 has neither: the red
close button quits the app, although Settings still offers "Keep running when the
window is closed" (default on) and promises the opposite. The operator noticed the
missing icon (2026-12-03, lesson L107).

## 2. Scope
- Honour `keepRunningInBackground` (muya-core pref, default on): the red close button
  hides the window; sessions, schedules and the daemons keep running. Off = close quits.
- A menu bar icon while Muya runs, the same panda as classic (`src-tauri/icons/tray-icon.png`).
- Its menu: **Open Muya**, **Settings…**, separator, **Quit Muya** (ordinary quit, so the
  unsaved-files guard still runs).
- Clicking the Dock icon with no window open brings the window back.
- Not in scope: hiding the Dock tile (classic kept it), a setting to hide the icon,
  schedules in the menu.

## 3. Acceptance criteria
- AC1: with the pref on, the close button leaves the app running with the window hidden;
  the sessions are still there when it comes back.
- AC2: with the pref off, the close button quits.
- AC3: the icon is in the menu bar from launch, with exactly those three items.
- AC4: Open Muya shows the hidden window; Settings… shows the window with Settings open;
  Quit Muya terminates.
- AC5: the icon is legible on a light and on a dark menu bar (screenshots).
- AC6: Swift tests, `verify-menubar.sh`, and the suites 5.0.8 already runs stay green.

## 5. Integration
- Window: `MainController` becomes the main window's delegate (`UI.swift`, no other
  delegate existed) — `windowShouldClose` asks `store.keepRunningInBackground`.
- Pref: muyad owns it (`crates/muyad/src/rpc.rs` prefs.get/set); `Store` caches it on
  connect and `SettingsPalette` updates the cache when it writes, so the close button
  answers without a round trip.
- Menu bar: new `Sources/App/MenuBarItem.swift`, created in `AppDelegate`
  (`main.swift`) next to `buildMenu()`; items reuse `MainController.openSettings` and
  a new `showMainWindow()`.
- Icon file: `build.sh` already copies `src-tauri/icons/icon.icns`; it also copies
  `tray-icon.png` as `Resources/MenuBarIcon.png`.
