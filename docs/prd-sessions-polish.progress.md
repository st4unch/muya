---
status: active
---
# Progress — Sessions page polish

- 2026-12-17: research done (code audit + market survey). PRD written. Branch `feat/sessions-polish` from fix/gateway-runtime-sandbox 8c8e0968.
- Decision: one release (5.0.24) with the MCP redesign, uv fix and this. Tests: only the changed areas (operator rule 2026-12-17).

## Rust / daemon half (B1, B3, B4, I1, I3, I4) — done

Code: `native/crates/muya-core/src/history.rs`, `sessions.rs`; RPC in `native/crates/muyad/src/rpc.rs`.
Every change is additive: old callers (`sessions.history` with `{}`, `sessions.search` with refs) get the old shapes.

### RPC contract for the Swift side
- `sessions.history` params `{}` (or none) = Claude only, as before. `{"agents":["claude","codex","opencode"]}` (any subset) adds the
  other agents, newest first. Entry = old fields plus `agent` ("claude"|"codex"|"opencode"), `cwdKnown` (bool),
  `gitBranch` (string, absent when unknown), `resumeCommand` (string; only codex/opencode rows: `codex resume <id>`,
  opencode's own `resume_command`; Claude rows keep building `claude --resume` in the app with the user's mode flag).
  Codex/opencode rows: `path` is "" and sizes 0 (no transcript file), `name` = their title, `lastModified` = their timestamp
  (codex: creation time, it reports no update time), `sessionId` = their id. Dedupe against live sessions by id in Swift.
  They come from the CLIs' cached listings (first caller waits <= ~1 s, later calls are instant); a CLI that is not installed gives no rows, no error.
- B3: a Claude transcript with no `cwd` now has `cwd: ""` and `cwdKnown: false` (was the encoded dir name). Show "unknown folder"; path filters must skip it.
- B1: `gitBranch` = last `gitBranch` in the transcript's final 64 KB, else the first in its first 64 KB.
- `sessions.search` params `{"query", "sessions":[{id,cwd,path?}], "all": false}`. New optional `all:true` also searches every
  transcript under ~/.claude/projects (live sessions included; B4). Matches gain an optional `path` (canonical, so it can differ from the
  history path by `/private`; map by `sessionId`). Id-only refs (live sessions without `path`) now resolve by scanning the project folders when the cwd guess misses.
  Search is parallel (<= 8 threads), cached per (path, query, size, mtime), and a NEWER `sessions.search` supersedes an older running one
  (the older returns early with what it has: ignore it); `RpcCancel` still works.
- `sessions.rename` params `{"path": <history entry path>, "name": "..."}` -> `{"name": <stored, trimmed>}`. App-only. Appends exactly one
  `{"type":"custom-title","customTitle":...,"sessionId":...}` line. Errors: empty/whitespace, > 200 chars, control characters, path outside ~/.claude/projects. Claude rows only.

### Tests
- `cargo test -p muya-core --lib history:: sessions::` 42 pass (branch, unknown cwd, rename round trip + unterminated line + rejects, codex/opencode mapping,
  search cache >= 5x on 200 x 4000-line transcripts: cold ~65 ms vs warm ~3 ms, cancel flag, supersede, all-refs).
- `cargo test -p muya-core --test history_agents`: synthetic HOME + fake `codex`/`opencode` on PATH: all three agents listed with badge, resume command, branch, filter.
- `cargo test -p muyad --test rpc sessions`: new fields, `agents`, `all`, rename over the real daemon socket.
- Full `cargo test -p muya-core --tests` and `-p muyad --lib` pass (one run had `gateway::rerank::...cli_failures_are_bounded` fail under load; alone and on rerun it passes, unrelated code).
- Not done here: the "CLI not installed" integration case (a real codex on the machine could be found via the login shell; the code path returns empty by existing design).

## Swift / app half (B1-B5, I1, I2, I4-I8) — done

Code: `native/app/Sources/Logic/PageLogic.swift` (HistoryEntry fields, `SessionFilters`, `SessionsLogic.filter/filterLive/dedupe/pinnedFirst/sections/resumePlace/relativeTime/fullDate`),
`Sources/App/SessionsPage.swift`, `SessionCards.swift` (group header, branch in the meta row), `SessionsExtras.swift` (preview highlight), `Kit.swift` (`KeyOutline.onKey`), `UI.swift` (⌘R), debug hooks in `DebugFaz4.swift`.

### Decisions
- **I8**: no daemon event fires when a transcript changes, so there is no watcher to hang on. The 10 s timer is gone; the list is read when the page is shown, by Refresh and after the page's own actions (rename, archive, undo, clean-up).
- **B2**: a gone or unknown folder shows a toast ("Folder no longer exists" / "Folder unknown") with Cancel and "Resume in home folder"; nothing starts until that is pressed. Applies to Claude, Codex and opencode past rows. The live-row Resume buttons are unchanged.
- **Dedupe (I1)**: a Codex/opencode past row is dropped when a live row has the same id. Observation: `agents.codex_list` and the history's Codex rows are the same `codex::list_sessions`, so every Codex thread already shows under "Running now" and its past row is the one that is dropped. opencode has no live list, so its rows stay as past rows. Left as the PRD says (the live list is protected).
- opencode rows have no View / .md buttons (no transcript Muya can read); their menu items are greyed. Codex rows View / Export through `agents.codex_transcript`.
- Resume of Codex/opencode types the daemon's `resumeCommand` in the row's folder (only after the id passed `AgentsLogic.isSafeId`); no permission-mode flag is added.
- **I7**: Reveal in Finder shows the session's folder (its transcript file when the folder is gone); Copy path = the folder; Copy resume command = `cd '<folder>' && <command>` when the folder exists.
- **I5**: ⌘F is the Edit menu's Find… (the page answers `performTextFinderAction`); ⌘R is the Resources menu item, which now asks the Sessions page first (`MainController.showResources` -> `renameShortcut()`). Enter in the search box resumes the selected row (not while a search runs); ↑/↓ work from the search box too. Archive (⌫ / menu) now shows an "Undo" toast (`sessions.archived` -> `sessions.restore`).
- Pins and filters live in the app's `prefs.json` (`sessionsPinned`, `sessionsAgent`, `sessionsDate`, `sessionsGroup`); the legacy `ui-prefs.json` bridge ignores them.
- Pins in grouped mode: a "Pinned" block first, the session is not repeated in its project. `branch=` is a case-insensitive exact match; sessions without a recorded branch do not match.
- Live rows follow the agent filter and the text/`include=` search (a running session is found through the `all:true` transcript search); the date filter and grouping are for past rows.

### Tests
- `bash native/app/build.sh test`: 538 tests, 0 failures, 10 of them new in `Tests/PageTests.swift` (history fields, branch/path/query, agent and date filters, dedupe, pin order, grouping, date format, resume place, live filtering, prefs round trip).
- `bash native/app/verify-pages.sh`: 183 PASS, 6 FAIL (final run after the last code change). The 6 FAIL are all `AXUIElement audit ...: no windows visible to the Accessibility API` (Sessions, Schedules x3, Settings, palette): the Mac's screen was locked during the run, so the AX server shows no windows; the in-app accessibility audit of every page passes. Everything else passes, including the new "Sessions polish" section: PRD §3 items 1-8 and 10 (agent badges and filter, branch=, gone folder, unknown folder, dates, rename writes one custom-title, pin on disk, keys, group + persistence), B4, I6, I7, I8.
- `bash native/app/verify-rail.sh`: 7 PASS, FAILS=0.
- New files: `native/app/make-sessions-polish-fixtures.py` (fake codex/opencode, switched on by a marker so earlier counts keep their numbers; Claude transcripts with a branch / without a cwd / 20 days old; a fake `claude` that logs `agents` calls).
- Not covered by `verify-pages`: §3 item 9 (search cache speed), covered by the Rust tests above.

### Screenshots (`native/app/screenshots/`)
`pages-sessions-polish-{dark,light}.png` (flat list, filter bar, badges, pinned, opencode row), `pages-sessions-grouped-{dark,light}.png` (group by project, pinned block),
`pages-sessions-preview-{dark,light}.png` (preview with the search word marked), `pages-sessions-folder-gone-light.png` (the "folder no longer exists" toast), `pages-sessions-{search,}-{dark,light}.png`.

- Fix: Codex `thread/list` threads were all shown as live IDLE rows; now only threads a terminal runs (`screen.agentKind == "codex"` + `agentSessionId`) are live (`SessionsLogic.liveCodex`), the rest are past rows with View/.md/Resume. Test: PageTests "only a codex thread a terminal runs is live".
- verify-pages.sh not changed (I1 still finds the codex session once, now as a past row); not run (screen locked).
