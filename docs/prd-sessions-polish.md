# PRD — Sessions page polish (Muya 5.0.24)

Operator, 2026-12-17: "session alanında iyileştirme yapalım … ucuza kaçma kaliteli yapalım."
Research: code audit (synthetic 2000-transcript HOME: list 1.42 s cold / 54 ms warm, daemon side) and a
survey of Claude Code `/resume`, Codex `resume`, opencode, Atuin, Conductor.

## 1. Goal

The Sessions page is where a user finds an old conversation and continues it. Today it only lists past
**Claude** sessions as one flat list, has few keys, and a few small bugs. After this work a user can find
any past Claude, Codex or opencode session fast, by keyboard, and resume it in the right folder.

## 2. Scope

### Bugs
| # | Problem | Evidence | Fix |
|---|---|---|---|
| B1 | `branch=` filter is parsed but ignored for past sessions | `PageLogic.swift:67`, no use in `filter()` | Carry `gitBranch` from the transcript into the history entry; apply the filter |
| B2 | Resume silently falls back to HOME when the folder is gone | `SessionsPage.swift:180` | Do not start in the wrong place: show a clear message (toast) "folder … no longer exists" and offer "Resume in home folder" as an explicit choice |
| B3 | Missing `cwd` becomes the encoded dir name (`-Users-x-proj`) | `history.rs:320` | Mark cwd unknown; card shows "unknown folder"; path filter does not match it |
| B4 | `include=` hides live sessions even when the term is in them | `SessionsPage.swift` liveShown | Search live Claude transcripts too |
| B5 | Relative time jumps days → months (flat 30 d) | `PageLogic.swift:133` | Relative up to 7 days, then an absolute date; full date+time in the tooltip |

### Improvements
| # | What | Notes |
|---|---|---|
| I1 | **Past Codex and opencode sessions** in the list, with an agent badge | Reuse `codex::list_sessions` / `opencode::list_sessions` (muya-core); Resume uses each agent's own resume command (`opencode::resume_command`, codex resume); View shows their transcript where available (`codex::transcript`) |
| I2 | **Filter bar**: agent (All / Claude / Codex / opencode) and date (Any / Today / 7 days / 30 days); **group by project** toggle (collapsible headers, count) | Choices persist in UI prefs |
| I3 | **Faster content search**: parallel scan + per-file cache keyed by (path, mtime, size); cancel the previous search when the query changes | `sessions.rs:336` is serial and rereads every file |
| I4 | **Rename** a past Claude session: appends a `custom-title` record (the same one Claude Code's `/rename` writes) so the CLI and Muya show the same name. **Pin**: pinned sessions on top (Muya-only pref) | Title precedence already custom-title > agent-name, never ai-title (`history.rs:29-40`) — keep it |
| I5 | **Keyboard**: ⌘F focuses search, ↑/↓ move, Enter resumes, Space toggles the preview, ⌘R rename, ⌫ archive (with the existing undo/Restore path), Esc clears search | |
| I6 | **Preview follows the selection** when the preview panel is open; search hit is highlighted | Reuse `TranscriptPanel` |
| I7 | Row context menu: Reveal in Finder, Copy path, Copy resume command | |
| I8 | No periodic `claude` process spawn while the page is open: refresh from the daemon's watcher / on show only | `didShow` 10 s timer |

### Out of scope
SQLite full-text index; fork/branch a session; keeping sessions past Claude Code's 30-day cleanup.

## 3. Acceptance criteria (binary)
1. A synthetic HOME with Claude, Codex and opencode past sessions lists all three with the right badge; the agent filter shows only the chosen kind.
2. `branch=main` keeps only sessions whose transcript branch is `main`.
3. Resume of a session whose folder was deleted does not start a terminal silently in HOME; the message is shown.
4. A transcript without any `cwd` shows "unknown folder".
5. Dates older than 7 days show as an absolute date.
6. Rename writes one `custom-title` line; the list and a fresh `list_session_history` show the new name.
7. Pin moves the row to the top and survives a restart of the app.
8. ⌘F, ↑/↓, Enter, Space, ⌘R, ⌫ and Esc each do what §I5 says (debug-socket driven).
9. Content search over 2000 synthetic transcripts: second identical search is ≥5× faster than the first (cache), and typing a new query cancels the old one.
10. Group-by-project shows one header per project with counts; filters persist after reopening the page.
11. Swift unit tests for the new logic (filters, date format, grouping, pin order) and `cargo test` for the Rust parts pass; `verify-pages.sh` extended for 1–10 and passes; screenshots of the page in dark and light.

## 4. Protect (must not break)
Live sessions list and their actions; Archive / Trash / Restore; Export; View transcript; rail; `list_session_history` MCP consumers; title precedence; verify-pages, verify-rail, verify-codex, verify-opencode.

## 5. Integration
- Rust: `native/crates/muya-core/src/history.rs` (entries, titles, archive), `sessions.rs` (content search),
  `codex.rs`, `opencode.rs` (session lists, resume commands); daemon RPC in `native/crates/muyad`.
- Swift: `native/app/Sources/App/SessionsPage.swift`, `SessionCards.swift`, `Logic/PageLogic.swift`
  (`SessionsLogic`, query parser, `relativeTime`), tests in `native/app/Tests/`.
- UI rules: existing Muya 5 page components and tokens; English UI text.
