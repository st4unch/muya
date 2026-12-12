<!-- Created by Claude — Classification: INTERNAL -->
# Mini-PRD: UI batch for Muya 5.0.16 — shortcut, MCP page, terminal Appearance sections + font family

- Date: 2026-12-11
- Type: mini-PRD
- Base: `origin/main` 7c36dd0 (release 5.0.15), branch `feat/5.0.16-ux`
- Scope gate: **contested.** `jev-prd-check.py size` answered `route: spec-first-feature (p=0.55, not confident enough to downsize), needs-decision p=0.04`, which the skill reads as "escalate". The escalation table itself fires on no row (see §2.1). The operator asked for a mini-PRD; this document is written as one and carries the flag for `prd-review` to rule on.
- Review: rounds 1-3 done (see review log below); round 3 APPROVE, 0 P0
- Best-practice standard: none applies; ⇧⌘B and the rail order are operator intent, not a HIG claim.

| Round | Verdict |
|---|---|
| Round 1 | CHANGES REQUESTED, score 0 (3 P0: AC14-uncheckable, AC15-nonbinary, AC17-unsatisfiable; plus DA P0 font-revert) — all fixed; architect CONDITIONAL-GO, C1-C6 adopted. |
| Round 2 | CHANGES REQUESTED, score 86 (1 P0: AC20 font-size step was a no-op via raw `key`) — fixed; 9 P1 text edits applied. |
| Round 3 | APPROVE, score 92, P0: none. P1s applied: AC16 grid off + `appearance-popover close` hook; AC21 checks the new terminal via `terminal-font`; header updated. |

## 0. Intent Lock (the only operator input — closed)

Locked: `2026-12-11` · Approved by: `operator`

| Field | Locked value |
|---|---|
| Actor — who triggers it | The person using Muya 5 on their Mac: presses a shortcut, clicks the left rail, opens the footer's terminal Appearance popover. |
| Success — observable, binary | ⇧⌘B toggles the Agents Panel and ⌘B does nothing. The MCP page is reachable from the rail directly below Schedules and works exactly like the old MCPs tab. COLORS and FONTS collapse and expand. Picking a font changes open and new terminals and survives a restart. |
| Failure — observable, binary | Any existing shortcut breaks. The MCP page is slower than the old tab or loses a function. The default terminal look changes for a user who never touches FONTS. A missing or removed font leaves the terminal unreadable (it must fall back to the default). |
| Explicit out-of-scope | MCP Gateway P2 (downstream servers, Add server). New colour themes. Ligatures or any font setting beyond the family. A new action on ⌘B. |
| User-facing naming | Rail item and page: "MCP". Menu item: "Agents Panel" (unchanged), "MCP" (new). Popover sections: "COLORS", "FONTS". All UI text in English. |

Operator priority: it must work first; tests stay light and targeted.

Anything not covered here and needed later → §8 Assumption Register. No question goes back to the operator.

## 1. Problem

Three small things in the Muya 5 window are in the wrong place or missing: the Agents Panel toggle sits on ⌘B, the MCP inventory and the MCP Gateway card are one tab among five on the Claude Resources page, and the terminal font family cannot be chosen. This batch moves the first two and adds the third, without changing how anything else looks or behaves.

## 2. Scope

- In:
  1. **Shortcut.** Agents Panel toggle moves from ⌘B to ⇧⌘B. ⌘B is left without an action. ⌥⌘B (Inspector) is unchanged.
  2. **MCP page.** The MCPs tab of Claude Resources becomes its own page "MCP", the last rail item (directly below Schedules), also reachable from the View menu and the command palette. Resources loses the tab; Marketplace stays on Resources.
  3. **Terminal Appearance popover.** COLORS becomes a collapsible section. A new collapsible FONTS section below it picks the terminal font family, applied live to every terminal and kept across restarts.
- Out: everything in the Intent Lock's out-of-scope row; the rail's behaviour in a window too short for its items (§8 AS4); restoring the saved line spacing at launch (§8 AS9).

> No effort / person-day / sprint estimate. Scope is product intent, not an engineering constraint.

### 2.1 Scope gate table

| Signal | Fires? | Evidence |
|---|---|---|
| New technology, library, service or vendor | No | AppKit and CoreText only, both already imported by `native/app/Sources/App/Renderer.swift:5-10` |
| Auth, identity, ACL or compliance boundary | No | No RPC, socket or permission path is touched |
| New table, or a schema change that migrates data | No | One additive key in the app's `prefs.json`; absent key = today's behaviour |
| New external dependency or failure domain | No | Font lookup is in-process; a failed lookup falls back (D10) |
| Public contract or cross-team interface | No | Debug-socket commands exist only under `MUYA_TEST_HOOKS`; one sentence in the plugin's skill text changes |
| More than one phase or more than ~8 deliverables | No | One phase, 6 deliverables (§2.2) |
| Unsure | **Partly** | The size script was not confident. Three unrelated items share one PRD, and item 3 edits the terminal renderer. |

### 2.2 Deliverables

1. Shortcut change (logic, menu, unit test, `verify-p3.sh`).
2. MCP page (page scope, shared inventory model, rail, menu, palette).
3. Test-hook routing and the updated `verify-resources-inventory.sh` / `verify-p7.sh` / `verify-rail.sh`.
4. Collapsible sections in the Appearance popover and a popover that can change height while shown.
5. Font family: list, renderer, preference, fallback, `verify-term-features.sh` additions.
6. Text that names the old places: `docs/native/parity.md`, the plugin skill text, `docs/SYSTEM.md` §15.8, the `CHANGELOG.md` entry at release.

## 3. Acceptance Criteria (binary)

Every check runs against a dev stack under a throwaway `HOME` (`native/app/run-dev.sh`); none touches the installed Muya.

**Shortcut**
- [ ] AC1: `AppShortcuts.action` returns `.toggleAgentsPanel` for ⇧⌘ + key code `VK.b`, `nil` for ⌘ + `VK.b`, `.toggleInspector` for ⌥⌘ + `VK.b`, and `nil` for ⇧⌥⌘ + `VK.b`. Asserted in `native/app/Tests/P3Tests.swift`; `bash app/build.sh test` exits 0.
- [ ] AC2: In `verify-p3.sh`, one `key cmd+shift+b` changes `sidebar` from `shown` to `hidden`, and a second one changes it back to `shown` (one press = exactly one toggle).
- [ ] AC3: In `verify-p3.sh`, with a terminal focused, `key cmd+b` leaves `sidebar` unchanged and the selected session's `bytes_in_selected` (the `metrics` hook) unchanged after 0.6 s.
- [ ] AC4: The View menu item "Agents Panel" has key equivalent `b` with modifier mask exactly `[.command, .shift]`; no other menu item has that pair. `menu-keys shift+cmd+b` in `verify-p3.sh` answers exactly `Agents Panel`, and `menu-keys cmd+b` answers an empty line.
- [ ] AC5: Every other check of `verify-p3.sh` passes with no edit to its expectation.

**MCP page**
- [ ] AC6: `RailItem.allCases.last == .mcp`, its raw value is `MCP`, and the case before it is `.schedules`. Asserted in a unit test. `ThemeIcon.allCases.count` is 42 (`native/app/Tests/ThemeTests.swift:47`, 41 today).
- [ ] AC7: `verify-rail.sh` passes with `MCP` added to its item list: every transition into MCP reports `pages=mcp filesScreen=false rail=MCP`, and every transition into Resources still reports `pages=resources filesScreen=false rail=Resources`.
- [ ] AC7b: dropped (narrow tests). The short-rail case is out of scope by AS4.
- [ ] AC8: The palette item list contains an item with id `view:mcp` and title `MCP`; running it shows the MCP page (`screens` reports `pages=mcp`). `menu-items View` (one `title|key|mask` line per item) lists `MCP` directly after `Schedules`, and the `MCP` line has an empty key and mask 0.
- [ ] AC9: On the Resources page the tab bar's titles are exactly Skills, Agents, Hooks, Plugins, Marketplace in inventory mode and Skills, Agents, Hooks, Marketplace in fallback mode (`resources-state` reports `tabs=` as bare titles, comma-separated, without counts). `resources-open mcps` answers a line starting with `error:`.
- [ ] AC10: `native/app/verify-resources-inventory.sh` passes with every step (`base`, `responsive`, `secrets_status`, `fallback`, `revalidate`, `perf`, `gateway`). In its diff no numeric limit, no expected count and no expected row is changed; the only edits are added `mcp-open` calls where a step needs the MCP page on screen (screenshots, the card's position) and the assertions added by AC11-AC13.
- [ ] AC11: With the MCP page shown, `gw-card` reports `position=first`. In the `perf` step, after `inv-rows mcps`, a card update leaves `listBuilds` unchanged, and `inv-click 3` on the MCP page takes less than 50 ms (the limit at `native/app/verify-resources-inventory.sh:395`).
- [ ] AC12: Both pages read one model: `inv-perf` reports `sameModel=yes`. With the MCP page shown, three `inv-focus` calls raise the model's `loads` counter by exactly 3.
- [ ] AC13: First open is not empty: in a stack whose inventory is `state=ready` and where the MCP page has not been shown since app start, `mcp-open` followed at once by `inv-rows mcps` (no sleep between them) returns the same `count=` as the `base` step expects for `mcps`.
- [ ] AC14: `verify-p7.sh` passes; its MCP check opens the MCP page (`mcp-open`) and finds the seeded server there (`resources-state` reports `mcps=1`).
- [ ] AC15: With the MCP page addressed, the assertions of `native/app/verify-resources-inventory.sh` at `:133`, `:157-159`, `:162`, `:192`, `:336-339`, `:362`, `:379` pass with their right-hand values unedited; plus two added assertions: `resources-query <one seeded mcp name>` then `inv-rows mcps` reports `count=1`, and `inv-click 0` then `inv-detail` contains that row's `name=`.

**Appearance popover**
- [ ] AC16: `appearance-popover` followed by `appearance-sections` reports `colors=open fonts=closed` on a fresh `HOME`. `appearance-toggle colors` flips `colors`; `appearance-toggle fonts` flips `fonts`. Each state is reported again after closing and reopening the popover, and after an app restart. Runs with grid off. The close path is `appearance-popover close` (calls the popover's `close()`); calling `appearance-popover` twice stacks a second overlay, so tests close before reopening.
- [ ] AC17: After each toggle, `appearance-sections` reports `cardInWindow=yes` and `cardH=` ≤ the window's content height − 16 pt, at window size 1120 x 732 and at 760 x 420. At 760 x 420 with COLORS and FONTS both open, the last FONTS row can be scrolled into view (`appearance-sections` after `appearance-sections end` (scrolls the card and the FONTS list to the end, then reports) reports `lastRowVisible=yes`).
- [ ] AC18: With FONTS open, `appearance-sections` reports `fontRows` ≥ 2, the first row is `Default (JetBrains Mono)`, and the list's visible height is at most 240 pt.

**Font family**
- [ ] AC19: On a fresh `HOME`, `terminal-font` reports `family= resolved=JetBrainsMono-Regular bold=JetBrainsMono-Bold fallback=no` plus `scale=` and `cell=WxH` in device pixels; call the cell value C0. When `scale=2`, C0 is `15x54` (the 5.0.15 metrics recorded at `native/app/Sources/App/Renderer.swift:40-44`: 15 px advance, 27 px rows). `prefs.json` holds no `terminalFontFamily` key.
- [ ] AC20: `terminal-font Menlo` reports `family=Menlo fallback=no` and a `resolved=` name beginning with `Menlo`. With two terminals open in the grid view, `terminal-font` reports `tiles=2 tileCells=<one value>` equal to its `cell=` value (every tile draws from the new atlas). After `terminal-font Menlo`, `p3-focus-terminal` and `p3-key cmd+=`, `terminal-font` reports a `cell=` different from the value before the step and `resolved=` still begins with `Menlo`; then `p3-key cmd+0`.
- [ ] AC20b: `terminal-font-list` prints one line per row of the FONTS list, each ending `ok=yes` (every offered family passes the same check that decides the fallback).
- [ ] AC21: After AC20 and an app restart, `terminal-font` reports `family=Menlo` and the same `resolved=` and `cell=` values as before the restart. After `new`, `terminal-font` reports the same `cell=` and `tileCells=` for the new terminal.
- [ ] AC22: With `"terminalFontFamily":"No Such Font 5016"` written into the throwaway `HOME`'s `prefs.json` before start, `terminal-font` reports `resolved=JetBrainsMono-Regular bold=JetBrainsMono-Bold fallback=yes cell=C0`, and `text` shows the shell prompt.
- [ ] AC23: `terminal-font default` reports `family= fallback=no cell=C0`, and the next restart reports the same.
- [ ] AC24: dropped (narrow tests). AC19 measures the default result (same fonts, same cell).
- [ ] AC25: `TerminalFontLogic` unit tests pass: the list puts `Default (JetBrains Mono)` first, drops the bundled `JetBrains Mono` family, sorts the rest case-insensitively without duplicates; `accepts` is false when the resolved family differs from the requested one or the font lacks the monospace trait, true otherwise; `accepts` also requires a glyph for `M` and a floored advance ≥ 1, otherwise it is false (a zero cell width would crash at launch in a loop). Case: a font reporting advance 0 is not accepted.

**Whole batch**
- [ ] AC26: `bash app/build.sh test` exits 0 and `verify-p3.sh`, `verify-p7.sh`, `verify-rail.sh`, `verify-resources-inventory.sh`, `verify-term-features.sh` each exit 0.

## 4. Protection List (do not touch)

- ⌥⌘B (Inspector) and every other key in `AppShortcuts.action` and `TerminalKeys.action` (`native/app/Sources/Logic/ShortcutLogic.swift:66-83`, `native/app/Sources/Logic/ShortcutLogic.swift:113-128`), including the ⌘ + letter control bytes at `native/app/Sources/Logic/ShortcutLogic.swift:50-52`.
- The 5.0.15 render-skip: the `specs == shownRows` comparison and the `listBuilds` counter (`native/app/Sources/Resources/ResourcesPage.swift:450-460`), and the card's place outside the rebuilt rows (`native/app/Sources/Resources/ResourcesPage.swift:150-154`, `native/app/Sources/Resources/ResourcesPage.swift:203-205`).
- The scrolling detail and status panels of the inventory, and every numeric limit in `verify-resources-inventory.sh`.
- `GatewayCard.swift`, `GatewayCardLogic.swift`, `ResourcesService.swift` and every `resources.*` RPC: no change to their behaviour or text.
- The Skills, Agents, Hooks, Plugins and Marketplace tabs of the Resources page, including Marketplace's own "MCPs" section and its installer, and when the page loads and renders: at construction, on a daemon event, on connect, in `didShow`, and on window focus while shown (`native/app/Sources/Resources/ResourcesPage.swift:163-173`, `native/app/Sources/Resources/ResourcesPage.swift:224`, `native/app/Sources/Resources/ResourcesPage.swift:278-286`); timing preserved; the observers move to the model per D4.
- The default terminal font branch (`native/app/Sources/App/Renderer.swift:30-34`) and the cell-size arithmetic below it (`native/app/Sources/App/Renderer.swift:35-48`).
- Font size, line spacing and colour scheme: their controls, preference keys, shortcuts (⌘+ ⌘− ⌘0) and the legacy mirror (`native/app/Sources/Logic/PrefsLogic.swift:254-266`).
- `ThemeFont.mono` and `ThemeFont.sans` (`native/app/Sources/Theme/Tokens.swift:525-534`): the terminal font choice never changes the app's own UI fonts.
- The rail's other eight items, their order, their 54 pt pitch and the Settings cell (`native/app/Sources/App/Frame.swift:84-85`, `native/app/Sources/App/Frame.swift:125-126`).
- `muyad`, `muya-ptyd`, `muya-proto` and everything under `native/crates`: no Rust change.
- Classic Muya 4 (`src/`, `src-tauri/`): no change.
- `docs/prd-folder-access.md` and its progress file belong to another PRD.

## 5. Integration / Harmony (do not leave blank)

Grounded in `docs/SYSTEM.md` §15 and targeted grep at 7c36dd0. Paths are repo-relative.

- **Auth:** none. No RPC is added or changed; the pages keep using `ResourcesService` over the app ↔ `muyad` socket, whose peer check is described in `docs/SYSTEM.md` §15.2.

- **Shortcut — where it lives today:**
  - Key routing: `native/app/Sources/Logic/ShortcutLogic.swift:113-119`. The ⇧⌘ branch (`:116`) knows only `d` and `t` and returns `nil` otherwise; plain ⌘ + `VK.b` returns `.toggleAgentsPanel` at `:119`.
  - The local key monitor runs that table before the menu and swallows a key it used (`native/app/Sources/App/Shortcuts.swift:22-28`, `native/app/Sources/App/Shortcuts.swift:57`), then performs it at `native/app/Sources/App/Shortcuts.swift:76`. This is what makes one press one toggle.
  - Menu item: `native/app/Sources/App/main.swift:205`; the ⇧⌘ mask pattern to copy is `native/app/Sources/App/main.swift:209-210`. Its selector is at `native/app/Sources/App/Shortcuts.swift:239-240`.
  - Conflict check: no other menu item uses ⇧⌘B (the ⇧⌘ items are T, Z, S, E, H, R, K at `native/app/Sources/App/main.swift:178-218`); `VK.b` has one non-test user (`native/app/Sources/Logic/ShortcutLogic.swift:119`); a grep of `native/app/Sources` for `keyEquivalent: "B"`, `chars == "b"` and a `b` case in any `performKeyEquivalent` (editor, dialogs, settings, terminal) finds nothing.
  - Why ⌘B then does nothing in a terminal: `b` is not in `cmdLetters` (`native/app/Sources/Logic/ShortcutLogic.swift:50-52`) and `TerminalView.keyDown` returns on any ⌘ key (`native/app/Sources/App/TerminalView.swift:251`).
  - Tests asserting the old behaviour: `native/app/Tests/P3Tests.swift:79-81`, `native/app/verify-p3.sh:123-124`. The hook's key parser already accepts `shift` (`native/app/Sources/App/DebugP3.swift:48-61`).
  - Text naming ⌘B for this action: the comments at `native/app/Sources/Logic/ShortcutLogic.swift:99` and `native/app/Sources/App/Shortcuts.swift:239`, and `docs/native/parity.md:222`. No help window, tooltip or palette entry names it. `CHANGELOG.md:761` is history and stays.

- **MCP page — where it lives today:**
  - The page: `native/app/Sources/Resources/ResourcesPage.swift:82`, title at `:165`; tabs come from `ResourceTab` (`native/app/Sources/Resources/ResourcesLogic.swift:62-64`) through `visibleTabs` (`native/app/Sources/Resources/ResourcesPage.swift:142`).
  - What is MCP-specific in it: the card (`:154`, shown by tab at `:437`, loaded at `:224`, `:267`, `:283`, `:321`), the row key rule (`:508`), the fallback list (`:519-521`) and its detail (`:589`, `:718`). Inventory rows are filtered by tab in `native/app/Sources/Logic/InventoryLogic.swift:107-137`. Everything else (Workspace, List/Compare, status line, detail, render-skip) is shared by all tabs.
  - Loads: the constructor loads twice and registers three observers (`native/app/Sources/Resources/ResourcesPage.swift:163-173`); a daemon event reloads whether or not the page is shown (`:278-283`); `didShow` reloads anyway (`:224`); only window focus is gated on `shown` (`:286`).
  - Construction and wiring: `native/app/Sources/Resources/ResourcesWiring.swift:5-32`, held at `native/app/Sources/App/UI.swift:301`, forced at launch by the page lists at `native/app/Sources/App/UI.swift:399` and `native/app/Sources/App/UI.swift:845`.
  - Rail: `native/app/Sources/App/Frame.swift:84-91` (items and icons), drawn and hit-tested by index (`:142`, `:148`, `:153`); icons are defined in `native/app/Sources/Theme/IconData.swift:32` and `native/app/Sources/Theme/IconData.swift:76`. Click handler: `native/app/Sources/App/FrameWiring.swift:117-128`. Highlight: `native/app/Sources/App/FrameWiring.swift:183-184`, which finds Resources by a type name containing "Resources".
  - Compact rail: with the Agents column closed the rail has a Sessions page and a Menu page (`native/app/Sources/Logic/SessionsRailLogic.swift:10-22`); the Menu page draws `RailItem.allCases`, so a new case appears there with no further change.
  - Other ways in: View menu (`native/app/Sources/App/main.swift:208-216`), menu actions (`native/app/Sources/App/UI.swift:595-596`), palette items (`native/app/Sources/App/UI.swift:649-657`) and their handler (`native/app/Sources/App/UI.swift:688-697`).
  - Test hooks bound to the one page: `native/app/Sources/Resources/DebugInventory.swift:14`, `native/app/Sources/Resources/DebugP7.swift:15-20`, `native/app/Sources/App/DebugTheme.swift:220-222`; page list of `screens` at `native/app/Sources/App/DebugP4.swift:36`; `rail <item>` by raw value at `native/app/Sources/App/DebugTheme.swift:85-87`. `inv-rows` reads the rendered rows at once, without showing the page (`native/app/Sources/Resources/DebugInventory.swift:28-33`).
  - Tests that count or list rail items and icons: `native/app/Tests/ThemeTests.swift:47` (icon count 41) and `native/app/verify-rail.sh:21-30` (every rail-to-rail transition).
  - Scripts that drive the tab: `native/app/verify-resources-inventory.sh:60` (opens Resources at stack start) and its `mcps` calls (for example `:147`, `:192`, `:336`, `:362`, `:407`, `:424`); `native/app/verify-p7.sh:50`.
  - Text sending users to the old place: `claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md:238` ("Muya's Resources → MCPs"); `docs/SYSTEM.md` §15.8.

- **Appearance popover and font — where it lives today:**
  - **The font does not pass through libghostty.** libghostty-vt holds the terminal state; glyphs are drawn by the app's own Metal renderer from a CoreText atlas (`native/app/Sources/App/Renderer.swift:1-3`). The family is fixed in `Atlas.init` (`native/app/Sources/App/Renderer.swift:27-34`): JetBrains Mono, or Menlo when the bundled font did not register (`native/app/Sources/Theme/Fonts.swift:7-25`).
  - Path a setting takes today (font size): popover callback (`native/app/Sources/App/FrameWiring.swift:373-375`) → `applyFont` (`native/app/Sources/App/Shortcuts.swift:187-193`: store the preference, `setPointSize`, relayout and redraw every tile) → `RenderShared.setPointSize` (`native/app/Sources/App/Renderer.swift:237-242`), which builds a new atlas that every terminal view shares (`native/app/Sources/App/Renderer.swift:195-198`). A changed cell size reaches the session through each view's layout (`native/app/Sources/App/TerminalView.swift:162`).
  - Launch: `native/app/Sources/App/Shortcuts.swift:34-35` applies the stored size and scheme.
  - Preferences: `UIPrefs` (`native/app/Sources/Logic/PageLogic.swift:478-497`); `string` answers `""` and `bool` answers `false` for an absent key. Size and scheme are mirrored into classic's `muya.terminalPrefs` (`native/app/Sources/Logic/PrefsLogic.swift:254-266`), whose shape has no family field (`src/lib/terminalPrefs.ts:14-30`).
  - Popover: `native/app/Sources/App/Appearance.swift:34-56`; scheme rows at `native/app/Sources/App/Appearance.swift:59-99`. Its container sets the card's frame once in `show` (`native/app/Sources/App/Popovers.swift:40-58`), so it cannot follow a height change today.
  - Hooks and script to extend: `terminal-scheme` and `appearance-popover` (`native/app/Sources/App/DebugTheme.swift:120-121`), `metrics` (`native/app/Sources/App/Debug.swift:171-177`), `native/app/verify-term-features.sh:45-49` (set, restart, read back).

- **Service/Table:** no table. One preference file, `prefs.json` (`docs/SYSTEM.md` §15.4), gains three additive keys: `terminalFontFamily` (string), `appearanceColorsCollapsed` (bool), `appearanceFontsOpen` (bool).

- **Convention:**
  - Pure rules go in `native/app/Sources/Logic` with unit tests in `native/app/Tests`; AppKit code stays in `Sources/App` and `Sources/Resources`.
  - A surface is done when its `native/app/verify-*.sh` passes (repo `CLAUDE.md`, "Build and test"); hooks are compiled only under `MUYA_TEST_HOOKS` and never wait for an RPC (`native/app/Sources/Resources/DebugInventory.swift:1-3`).
  - Colours through `Theme.dynamic(...)`, fonts through `ThemeFont`, controls from `ThemedButton` / `ThemedSegmented` / `ThemedText`, as the two touched files already do.

- **Risk of breakage:**

| # | What could break | Prevented by |
|---|---|---|
| R1 | ⇧⌘B toggles twice (monitor and menu both act) | The monitor keeps owning the key and swallows it (`native/app/Sources/App/Shortcuts.swift:22-28`); AC2 |
| R2 | ⌘B starts writing a byte into the terminal | AC3 |
| R3 | A second inventory page doubles RPCs and parses, or opens empty the first time | D4 (one shared model loads once and feeds both pages); AC12, AC13 |
| R4 | The rail highlights Resources while the MCP page is shown | D5 (identity, not type name); AC7 |
| R5 | A stale script still asks Resources for `mcps` and passes on old rows | D6: that call answers `error:`; AC9 |
| R6 | The move rebuilds rows where the tab did not | Render-skip untouched (§4); AC10, AC11 |
| R7 | An unknown family is silently replaced by a proportional font | D10 (check the resolved font before using it); AC22, AC25 |
| R8 | The default look shifts by a pixel | D9 (absent key runs today's statements); AC19 |
| R9 | The popover grows past the window when FONTS opens | D12 (capped card + capped list, relayout); AC17, AC18 |
| R11 | A font-size step, line-spacing change or display-scale change rebuilds the atlas without the family and reverts the font | D9 (`RenderShared` stores the family, all four `Atlas(` sites pass it); AC20 |
| R10 | Hundreds of installed families make the popover slow to open | D11 (list built when FONTS is first opened, not at `show`) |

## 6. Decisions (with agent attribution)

| # | Decision | Why | Decided by |
|---|---|---|---|
| D1 | ⇧⌘B is matched by key code `VK.b` in the ⇧⌘ branch of `AppShortcuts.action`; plain ⌘ + `VK.b` returns `nil`. The menu item shows ⇧⌘B (key `b`, mask `[.command, .shift]`); the key monitor stays the layer that acts. | Same rule the panel toggles already use (key code, because ⌥B types "∫"). One acting layer = one toggle. | drafter |
| D2 | The MCP page is a second instance of `ResourcesPage` built with a scope: `.resources` (tabs without MCPs) or `.mcp` (fixed to the MCPs tab, tab row hidden, title "MCP"). Rejected: (a) one instance shown under two rail items — the page would have to forget and restore its tab, selection and scroll on every switch, and `showPage` treats "same page" as no change (`native/app/Sources/App/UI.swift:618`); (b) a new page class with the list, detail and compare code extracted — it moves the 5.0.15 render-skip code for no user-visible gain and is the likeliest way to break it. | "A move, not a redesign": the rows, filter, compare, detail and card code run unmodified. | drafter |
| D3 | `RailItem` gains `case mcp = "MCP"` declared after `schedules`, with a new `ThemeIcon.mcpRail`. View menu: "MCP" directly after "Schedules", no key equivalent. Palette: `view:mcp`, title "MCP", after `view:schedules`. | Declaration order is rail order (`allCases`). No new shortcut means no new conflict. | drafter |
| D4 | The loaded data moves out of the page into one shared model object that both pages hold: the `resources.list` result, the inventory snapshot, its mode, loading and error state, the load sequence number, the three load functions (`native/app/Sources/Resources/ResourcesPage.swift:229-276`) and the daemon-event and connect observers (`:170-171`, `:278-283`). The model is created once, loads at construction as the page does today, and tells each page when it changed; each page then runs its own `render()` exactly as today. Per-page state stays in the page: tab, query, compare, selection, marketplace state, the render-skip fields. The Workspace selection lives in the shared model; query, compare and selection stay per page. The model emits a separate connect signal; on it the `.mcp` page calls `gatewayCard.load()`. The page's change handler keeps `gatewayCard.load()` on refresh and the plugins→skills tab fallback reset (`native/app/Sources/Resources/ResourcesPage.swift` ~:260-267, ~:283). The `.resources` instance keeps the card constructed, hidden and never loaded. A `loads` counter on the model is exposed by `inv-perf`. Rejected: (a) two independent pages — every daemon event would cost two RPCs and two parses; (b) the hidden page loading nothing until shown — the first open of MCP would start empty and wait for a reply, where the old tab already had rows, and the hidden Resources page would behave differently from 5.0.15; (c) one page handing its reply to its sibling — two owners of one piece of state; (d) coalesce/cache the reply inside `ResourcesService` and leave both pages untouched — each page instance still keeps its own load and observers and render state, so two RPCs per event and two parses remain, and the protection list forbids touching `ResourcesService`. | The first show draws from data already in memory, one event costs one RPC and one parse, and the Resources page keeps its load and render moments. | drafter |
| D5 | The rail highlight compares page identity (`page === mcpPage`, `page === resourcesPage`) instead of a type name. `RailTarget` (`native/app/Sources/Logic/ScreenRoute.swift:8`), the parallel rail enum used by `native/app/Tests/SidebarTests.swift:53-70`, gains `case mcp = "MCP"` too, and that test's `pages` list gains `"mcp"` (one narrow test). | Both pages have the same type; the two rail enums must not drift. | drafter |
| D6 | Hook routing. The hooks keep an *addressed page*, Resources at start. `mcp-open` shows the MCP page and addresses it; `resources-open` and `resources-tab` show or select on Resources and address it. `inv-rows <tab>` and `inv-compare <tab>` address the page that owns the tab (`mcps` → MCP page) and, as today, do not show it. Hooks without a tab (`inv-click`, `inv-detail`, `inv-detail-scroll`, `inv-workspace`, `inv-view`, `inv-refresh`, `inv-focus` (calls `windowFocused()` on both pages, as the real focus notification does, so revalidate's focus checks are not vacuous when the hidden MCP page is addressed), `inv-perf`, `resources-state`, `resources-query`, `resources-select`, `resources-create`) act on the addressed page; `inv-state` reads the model, with `tab=` and `view=` from the addressed page; `inv-dump` and `inv-raw` read the shared model. `gw-card` and `gw-mode` always act on the MCP page. `resources-open mcps` and `resources-tab mcps` answer `error: mcps moved, use mcp-open`. `resources-state` gains `tabs=<titles, comma-separated>`; `inv-perf` gains `loads=` and `sameModel=`; `screens` lists `mcp`. | One deterministic rule under which the existing script's call sequences keep their meaning; an un-updated call to the old tab fails loudly. | drafter |
| D7 | Search, Refresh and "Create with agent" stay in the header of both pages, unchanged. The old tab label's count is kept as a muted label "MCPs N" at the start of the MCP page's tools row. | They are part of what the tab offered; nothing is lost. | drafter |
| D8 | Offered fonts: "Default (JetBrains Mono)" first, then every installed family that AppKit reports and that passes the D10 check, sorted by name. The bundled JetBrains Mono family is not listed a second time. | Only fixed-pitch faces fit a cell grid. The system list is the one source that follows what the user installs. Listing by the same check that decides the fallback means no offered row can fall back. | drafter |
| D9 | Preference `terminalFontFamily` holds the family name; absent or empty = default. `Atlas.init` takes an optional family: `nil` runs today's statements as they are; a name takes a second branch. `RenderShared.setFontFamily` and `TerminalRenderer.setFontFamily` mirror `setPointSize`; `applyFontFamily` sits beside `applyFont`; launch applies it where size and scheme are applied. `RenderShared` stores the font family and all four `Atlas(` sites pass it (`native/app/Sources/App/Renderer.swift:217`, `:234`, `:241`, `:247`), so a font-size step, line-spacing change or display-scale change keeps the family. Rejected: passing the family through libghostty config — the font is not in libghostty (`native/app/Sources/App/Renderer.swift:1-3`, `:27-34`). | Follows the existing size path end to end, so live update and new terminals come for free (one shared atlas). | drafter |
| D10 | One check, used both to build the list and to accept a stored name: create the family's regular face through one helper, then require that the returned font's family name equals the requested name and that it carries CoreText's monospace trait (`TerminalFontLogic.accepts`), a glyph exists for `M` and the floored advance is ≥ 1. If it fails, the default branch runs. The stored preference is left as it is (the font comes back if it is reinstalled); the popover then ticks Default. Bold and italic are derived by symbolic trait, falling back to the regular face. | CoreText substitutes silently for an unknown name (Apple's `CTFontCreateWithName` reference: it "returns a best match"; a local probe returned Helvetica for an unknown name); an unchecked result is the "unreadable terminal" failure. | drafter |
| D11 | The font list is built when FONTS is first opened in a popover, not when the popover opens. Each row shows a tick and the family name drawn in that family. | Opening the popover must cost what it costs today. | drafter |
| D12 | Sections: a header row per section (chevron + "COLORS" / "FONTS", button role, expanded state exposed to accessibility) that shows or hides its list. `OverlayPopover` remembers its anchor and edge and gains a relayout that recomputes the card's height, keeps the anchored edge and clamps to the window. Other `OverlayPopover` users (Notifications etc.) keep today's frame; the cap and scroll apply only when content exceeds the cap. The card is capped at the window's content height minus 16 pt and its content scrolls inside the card (whole-card scroll); the 240 pt cap on the FONTS list stays (8 rows of 30 pt, the scheme row height at `native/app/Sources/App/Appearance.swift:69`). Rejected: accordion with one section open — still about 400 pt with COLORS open and contradicts AC16's independent toggles; dropping 760 x 420 from AC17 — conflicts with R9. Decided by prd-review round 1 + software-architect review. | The card's frame is set once today; a window-capped scrolling card is satisfiable at the smallest window. | prd-review round 1 + software-architect review |
| D13 | Section state is stored: `appearanceColorsCollapsed`, `appearanceFontsOpen`. First run: COLORS open, FONTS closed. | First look = today's popover plus one closed header. Both keys read `false` when absent. | drafter |
| D14 | `terminalFontFamily` is not mirrored into classic's `muya.terminalPrefs`. | Classic has no family field and would not read it. | drafter |
| D15 | New hooks, all under `MUYA_TEST_HOOKS`: `appearance-popover close` (calls the open popover's `close()`); `terminal-font [<family>|default]` → `family= resolved= bold= scale= cell=WxH fallback=yes|no tiles= tileCells=`; `terminal-font-list` → one `family=<name> ok=yes|no` line per offered row; `appearance-sections [end]` → `colors= fonts= fontRows= listH= cardH= cardInWindow= lastRowVisible=` (`end` scrolls the card and the FONTS list to the end first); `menu-items <menu>` → one `title|key|mask` line per item of that main-menu; `appearance-toggle colors|fonts`; `menu-keys <combo>` → titles of the main-menu items with that key equivalent. | The ACs need to read these states without screenshots. | drafter |

> No decision above introduces a technology. D2, D4 and D9 are the three with real alternatives, and D4 moves state between two types inside one folder. Every decision is the drafter's. If `prd-review` judges D2 or D4 to need a full option trail, that is the escalation trigger.

### 6.1 Files expected to change

| Item | Files |
|---|---|
| Shortcut | `native/app/Sources/Logic/ShortcutLogic.swift`, `native/app/Sources/App/main.swift`, `native/app/Sources/App/Shortcuts.swift` (comment), `native/app/Tests/P3Tests.swift`, `native/app/verify-p3.sh`, `native/app/Sources/App/DebugP3.swift` (`menu-keys`, `menu-items`), `docs/native/parity.md` |
| MCP page | `native/app/Sources/Resources/ResourcesPage.swift`, new `ResourcesModel.swift`, `ResourcesWiring.swift`, `DebugInventory.swift`, `DebugP7.swift` (same folder); `native/app/Sources/App/Frame.swift`, `FrameWiring.swift`, `UI.swift`, `main.swift`, `DebugTheme.swift`, `DebugP4.swift` (same folder); `native/app/Sources/Theme/IconData.swift`; `native/app/Sources/Logic/ScreenRoute.swift` and `native/app/Tests/SidebarTests.swift`; one unit test file under `native/app/Tests` and the icon count in `native/app/Tests/ThemeTests.swift`; `native/app/verify-resources-inventory.sh`, `native/app/verify-p7.sh`, `native/app/verify-rail.sh`; `claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md` and the version in `claude-plugin/muya-mcp/.claude-plugin/plugin.json`; `docs/SYSTEM.md` §15.8 |
| Appearance + font | `native/app/Sources/App/Appearance.swift`, `Popovers.swift`, `Renderer.swift`, `Shortcuts.swift`, `FrameWiring.swift`, `DebugTheme.swift` (same folder); new `native/app/Sources/Logic/TerminalFontLogic.swift` and its test file; `native/app/verify-term-features.sh` |
| Release text | `CHANGELOG.md` entry for 5.0.16, written at release: the shortcut change is stated first, because a user's habit breaks |

## 7. 10-Year Operation (short but not empty)

| Topic | This feature's answer |
|---|---|
| Dependency lifespan / EOL | No new dependency. AppKit font enumeration and CoreText are system frameworks the renderer already depends on. |
| Schema / data evolution | `prefs.json` gains three optional keys. Absent = default. An older build ignores them and, because the file is rewritten as a whole dictionary, a downgrade is expected to keep them (§8 AS8). No migration. |
| Key / cert rotation | No new secret. |
| Backward compatibility | A user who never opens FONTS runs the same font statements as 5.0.15 (AC19). A font that disappears (uninstalled, new Mac, restored backup) falls back at the next atlas build (D10). Fonts follow the OS: a family renamed by a macOS release is an unknown family and takes the same fallback. ⌘B is the one deliberate break; it is announced in the changelog. |
| Handover / runbook | The maintainer of `native/app`. Shortcut table: `ShortcutLogic.swift`. Rail order: the `RailItem` declaration. Font rule: `TerminalFontLogic.swift` and the two branches of `Atlas.init`. Each has a unit test or a verify step named in §3, so a later change that breaks a rule fails a script rather than a user. |

## 8. Assumption Register

Every decision made after the Intent Lock closed, without an authoritative answer, is logged here.

| # | Assumption | Why it's the most defensible choice | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | "Directly below Schedules" means the last rail item, since Schedules is last today. | It is the literal reading of the rail order at `native/app/Sources/App/Frame.swift:85`. | The operator wanted MCP grouped next to Resources. | LOW — one line to move |
| AS2 | The View menu item "MCP" gets no keyboard shortcut. | The lock names none; a new chord risks a new conflict in a batch whose failure condition is "any existing shortcut breaks". | The operator asks for one. | LOW |
| AS3 | Search, Refresh, "Create with agent" and a count ("MCPs N") belong on the MCP page. | "Works exactly like the old tab": all four were visible there. | The operator wants a barer page. | LOW |
| AS4 | In a window too short for nine rail items the last items slide under the Settings cell, as the last items already do today at the minimum height (8 items need a 490 pt rail, 9 need 544 pt, 576 pt with the Agents column closed; the window minimum is 420 pt, `native/app/Sources/App/UI.swift:366`). The MCP page stays reachable from the View menu and the palette. Not fixed here. | The condition exists in 5.0.15; a rail that scrolls or compresses is a redesign of the rail, outside "a move". | A user on a small display cannot reach MCP by any route, or the operator wants the rail fixed in this batch. | MED — worth its own small PRD |
| AS5 | Resources keeps its `⇧⌘R` shortcut and title "Claude Resources". | Unchanged things stay unchanged. | — | LOW |
| AS6 | Marketplace's "MCPs" section stays on Resources; a server installed there appears on the MCP page the next time that page is shown. | The lock says Marketplace stays. `didShow` reloads. | The operator expects Muya to jump to the MCP page after an install. | LOW |
| AS7 | Menlo is present on the supported macOS, so the verify script can use it as its second font. | It is already the renderer's own fallback (`native/app/Sources/App/Renderer.swift:31`). | A macOS release drops Menlo; the script then needs another system fixed-pitch family. | LOW |
| AS8 | `UIPrefs` keeps keys it does not know when it writes the file. | It holds the file as one dictionary (`native/app/Sources/Logic/PageLogic.swift:479-483`). | A write path that rebuilds the dictionary from known keys. The implementer confirms by reading `set`; if false, a downgrade loses the font choice, which is acceptable. | LOW |
| AS9 | The line-spacing value is written (`native/app/Sources/App/FrameWiring.swift:378`) but no code reads `terminalLineSpacing` at launch. This looks like an existing defect and is left alone. | Fixing it would change what users see at start, outside this batch. | The operator wants it fixed here. | LOW — reported, not touched |
| AS10 | Section open/closed state is worth storing (D13). | A user who closes COLORS to reach FONTS should not do it again each time. | The operator prefers a fixed starting state. | LOW |
| AS11 | A family whose regular face is fixed-pitch but which lacks bold or italic is still offered; those styles then draw in the regular face. | Refusing such fonts would hide many usable ones. | Users report bold text looking wrong and want those fonts hidden. | LOW |
| AS12 | Each page rendering on every model change, shown or hidden, costs no more than a user can notice: the hidden page's rows are compared first and rebuilt only when they changed (`native/app/Sources/Resources/ResourcesPage.swift:450-460`). | This is what the single page does today for whichever tab it is on; the MCP list is the short one. | The `perf` step's 300-item stack shows a slower click or a longer build than 5.0.15 with both pages alive. | LOW — AC10, AC11 measure it |
| AS13 | Closed: no `tasks/lessons.md` exists in the main checkout or the worktree; nothing to consult. | Nothing to read. | A recorded lesson about the rail, shortcuts or the glyph atlas contradicts a decision here; `prd-review` should check the main checkout's lessons. | MED |
| AS14 | The Workspace filter is shared across the Resources and MCP pages (D4, C1). | The old tab followed the one filter and the unedited inventory script requires it. | Independent filters per page are wanted. | LOW |

## 9. Open Questions

The owner must be an **agent** — not the operator.

1. Is the batch a mini-PRD or does the size script's `spec-first-feature` route stand? — Owner: `prd-review` (main session) — Status: resolved — mini-PRD stands (main session ruling): no scope-gate row fires; D2/D4/D9 carry rejected options and an architect review.
2. Does `CTFontCreateWithFontDescriptor` with only a family attribute return the family's regular face for every listed family, or must the member list be walked? — Owner: `prd-run-impl` (probe under a throwaway `HOME`, before writing the branch) — Status: open
3. Can the load functions move into the shared model (D4) with `render()` left textually unchanged, reading the model through forwarding properties of the same names? — Owner: `prd-run-impl` — Status: open
