---
status: done
---
# Progress

- Spike, 2026-12-24, real programs in throwaway folders: SIGTERM ends Claude 2.1.358 in 1.7 s, Codex 0.179.0 in 0.1 s, OpenCode 2.5.1 in 0.2 s; the shell stays usable;
  resume brings back the same conversation id with its history. Claude and OpenCode then answered from it; Codex was not asked because its own update question took the text.
- Decision: the MCP server does not replace itself (first idea: `exec` between requests). Restarting the agent renews it too, and a mistake there would cut the tools of every open session.
- Engine: `muya-core/src/cli_version.rs` (which program runs, is it old, which options go on), `muyad/src/refresh.rs` (restart, "when idle"), `refresh.*` in `rpc.rs`.
  `tests/refresh.rs` uses a stand-in with one folder per version. Live: a tab with the real Claude 2.1.353 came back as 2.1.358 in the same terminal, with its mode,
  model and memory of the conversation (`live_the_real_claude_goes_on_in_the_new_version`).
- Decision: the mode seen on the screen counts only when it allows less than the signed one, because a program can draw anything there.
- Messages for the agent are refused for the seconds in which the tab is a bare shell.
- App: `RefreshLogic.swift`, `RefreshState.swift`, the mark in `AgentsPanel.swift`; written by a Muya background agent (Sonnet) from §6, reviewed and merged.
- `native/app/verify-session-refresh.sh`: the real app and daemons with a stand-in Claude: mark, a real click, question, restart, failure, both themes.
- Not tried live: a restart of a real Codex or OpenCode tab through this feature (their end and resume were tried by hand in the spike). "When idle" exists for Claude only,
  because the others do not say whether they are working.
- Left out: a mark on grid tiles and in the collapsed sidebar; the menu entry is there.

## 5.0.28, after the operator used it with ten open tabs (2026-12-24)

- The mark took the name's place on every row and each tab needed its own click. Now: one line above the list for all (`RefreshBarView`), a small icon on the row.
- `refresh.all {now}`: three at a time; without `now` only Claude tabs, each at rest. `refresh.cancel` without a tab calls off all that wait.
- The safe choice, "When idle", is the primary button. Codex and OpenCode do not say when they are idle, so only "Restart now" includes them, and the question says so.
- Tried live now: a real Codex and a real OpenCode tab went on after their program was replaced, and remembered the conversation (`live_the_real_*_goes_on_after_an_update`).
  That trial found that OpenCode's answer "opencode v2.5.1" was not understood: in 5.0.27 its tabs are never marked.
- 2026-12-26, bug: every Muya update marked every open tab, also when no tool was new (5.0.29 -> 5.0.30: eight tabs, both `tools-a3c8a1da`).
  The mark compared the start of the tab with the time the tool server's file was put there. Now the installed copy keeps its date when
  `--version` of the old and the new file name the same tools (`app_location::install_copy`), and the mark goes by that date. A file that
  does not say what it has counts as changed. Tried with the published 5.0.27, 5.0.29 and 5.0.30 files in a throwaway home.
