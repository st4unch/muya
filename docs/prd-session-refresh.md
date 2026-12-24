# Mini-PRD: open sessions get the new version

Target: Muya 5.0.27. Native only.

## 1. Why

Muya keeps sessions running when its window is closed or the app is updated. Claude Code, Codex and OpenCode update themselves on disk, but a program
that already runs stays the old one, for days. The same is true of Muya's own MCP server inside such a session: new tools do not show up.

## 2. Goal

A tab whose agent runs an older version than the installed one says so, and one click brings it to the new version **in the same tab and the same conversation**.
For Claude the person can also choose "when idle". Nothing restarts without the person having chosen it for that tab.

## 3. Not in this version

Restarting all tabs at once; restarting by default; replacing the MCP server without restarting the agent (restarting the agent does both);
shared Codex or OpenCode servers; tabs over SSH.

## 4. Must not change

Restore after a reboot and its signed facts; the tab's id, name, place and scrollback; who owns crews and background agents; delivery of messages;
a tab whose agent ended keeps a usable shell.

## 5. How it fits in

- What a restart types comes from `restore.rs::resume_command_with` with the facts signed by `sessions.annotate`. No signed facts, no restart.
- The program to compare with is the one restore uses: `agents::claude_usable`, `codex::usable`, `opencode::opencode_usable`.
- Methods sit next to `restore.*` in `rpc.rs` and are for the app only, like them.
- The app shows it where it shows restore state (`RestoreState.swift`, session rows). Parts from the existing kit; text in English.

## 6. Contract

`refresh.status {}` -> `{"tabs": [{"uuid", "kind": "claude|codex|opencode", "from": "2.1.353", "to": "2.1.358", "reason": "cli|tools", "lost": ["--foo"],
"state": "ready|waiting|working|failed", "note": "", "canWait": true}]}`. Only tabs with something to do, or whose restart failed. `from` can be "".
`reason: "tools"`: only Muya's own server in the session is old. `lost`: options of the running program that will not be passed on.
`note`: while waiting, why it does not start yet; after a failure, what happened.
`refresh.now {"uuid", "whenIdle": false}` -> `{"ok": true}`; the work goes on in the background. `refresh.cancel {"uuid"}` ends waiting or clears a failure.
Event `refresh-changed` (null) after each change of state.

## 7. Restart

1. One at a time per tab. Check: tab live, facts signed, the running program is of the stored kind.
2. SIGTERM to the agent; up to 10 s for it to end and the shell to own the terminal again. Never SIGKILL. If it stays: failed, nothing typed.
3. Wait for the shell's prompt, type the resume command, press Enter.
4. Up to 20 s for the new program. Otherwise: failed, the note says that the tab is at its shell.
What the person types in the tab between 2 and 4 is not passed on.
Options the program was started with are kept if known (model, settings, MCP and channel options, ...); a prompt is never repeated; permission flags come from
the signed facts, and a stricter mode now on screen wins.

## 8. When idle (Claude only)

All of these, twice in a row at least 8 s apart: Claude itself reports `idle` (an unknown word is not idle); no question, no subagent and no background shell; the input box is
found and is empty. Anything unclear means: do not restart, and say why.

## 9. Acceptance

1. An old Claude, Codex or OpenCode is listed with both versions; a current one and an unknown layout are not.
2. After `refresh.now` the tab has the same uuid and terminal id, and a new process with the same conversation id.
3. A program that ignores SIGTERM is left running, nothing is typed, and the state is `failed` with a note.
4. A prompt given at the start is not sent again; `--model` is kept; a tab now in plan mode does not come back in bypass.
5. Two calls at once restart once.
6. "When idle" does not start while text is in the input box, while Claude works, asks, or runs something in the background.
7. An agent cannot call `refresh.*`.
8. The app shows the mark in both themes, asks before restarting, names lost options, and shows a failure with its note.

## 10. Risks

| Risk | Answer |
|---|---|
| Work is cut off that Muya does not see | "Now" asks first and says what happens; "when idle" needs every sign of rest |
| The wrong conversation comes back | Only the signed conversation id is used |
| The command lands in another program | Typed only when the shell owns the terminal |
