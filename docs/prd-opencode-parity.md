# opencode parity with Claude Code and Codex in Muya 5

README 5.0.16 lists six opencode gaps. Codex (docs/prd-native-codex.md) is the template: same surfaces, provider-specific flags.
opencode 1.18.32 was probed for real (throwaway HOME, free `opencode/big-pickle` model, pty + terminal emulator); everything
below that says "observed" was seen, not read from docs.

## What opencode really has (observed)

| Fact | Evidence |
| --- | --- |
| Permissions come from config. `OPENCODE_PERMISSION` (JSON env) overrides it; `{"bash":"ask"}` shows "Permission required / Allow once / Allow always / Reject" in the TUI. The default `build` agent allows everything. | probe: `OPENCODE_PERMISSION='{"bash":"ask","edit":"ask"}' opencode` |
| `--auto` auto-approves what is not explicitly denied. `--agent plan` starts the read-only Plan agent; Tab in the TUI cycles Build / Plan. | `opencode --help`, `opencode agent list` |
| No `--worktree`, no sandbox flag, no mode that "asks only outside the workspace". | `opencode --help`, `opencode run --help` |
| `opencode run --format json` prints one JSON event per line: `text` parts, `step_finish` (`reason`, `cost`), `error`. A permission that is "ask" is auto-rejected in `run`. Exit 1 on error. | probe |
| Busy TUI shows `esc interrupt` in its footer; idle does not. A permission dialog shows `Permission required` and `Allow once`. The footer line `Build · <model>` / `Plan · <model>` names the agent. | probe, pyte screen dumps |
| A running TUI is not given a session id on its command line unless started with `--session`. `opencode session list --format json` has `id`, `directory`, `created`, `updated`. | probe |

## Items and binary acceptance criteria

1. **Permission mode.** Modes: `default` (opencode's own config, no flag), `ask` (`OPENCODE_PERMISSION={"edit":"ask","bash":"ask"}`),
   `acceptEdits` (`{"edit":"allow","bash":"ask"}`), `plan` (`--agent plan`), `bypass` (`--auto`). Nothing else is offered.
   - AC1.5 Default: a fresh install (nothing stored) and an unknown stored value start opencode with `--auto`, as every release before this setting did. "opencode defaults" stays selectable; no default changes silently.
   - AC1.1 Settings has "opencode > Default permission mode" listing exactly these five; the stored value is used by New agent.
   - AC1.2 New agent, opencode tab, shows the five modes and the typed command carries the matching flag/env (fake-binary argv log).
   - AC1.3 While running, the mode chip offers Build and Plan only (Tab), and shows the agent read from the footer; ask/accept/bypass are "fixed at launch" and say so.
   - AC1.4 A Claude or Codex mode value never changes an opencode command and the reverse.
2. **Worktree.** opencode has no worktree option, so Muya owns it: on launch it runs `git worktree add` through the same helper as Claude's (`muya_core::fs::create_worktree`, over the new `agents.create_worktree` RPC) and starts opencode with its working directory in the worktree.
   - AC2.1 The opencode tab shows the Branch field. With a git folder it is enabled ("Muya creates an isolated git worktree and starts opencode in it").
   - AC2.2 Launch with a branch: the worktree `<repo>-worktrees/<branch>` exists on that branch, gitignored `.env` and `.env.local` are copied (as for Claude), and opencode starts with its cwd there (a subfolder of the repo opens in the same subfolder). The command line is unchanged.
   - AC2.3 A branch that is checked out, or a worktree that already exists, is refused with a message in the sheet; nothing is created and no tab opens.
   - AC2.4 A folder that is not a git repository disables the field and says why ("Branch needs a git repository. This folder is not one.").
   - AC2.5 The tab's folder is the worktree, so a restart reopens opencode (with its conversation) in the same worktree (`verify-durable-restore.sh opencode-restore`).
3. **Reopen after restart.**
   - AC3.1 muyad `sessions.annotate` accepts `kind:"opencode"` with `opencode --session <id>`; any other argv is refused.
   - AC3.2 After a daemon-side restore, the tab runs `opencode --session '<id>'` plus the annotated mode flag/env, in the saved folder.
   - AC3.3 A fresh opencode TUI gets its id only when exactly one opencode session in its folder was created after it started and no other opencode tab in that folder is unresolved; otherwise no id (no guessing).
   - AC3.4 "Resume agent sessions on launch" reopens known opencode tabs like Codex ones.
4. **Schedules.** AC4.1 `provider:"opencode"` runs `opencode run --format json [--auto|permission env] -- <prompt>` in the folder; reply text, failure and timeout are reported. AC4.2 `schedule_create`/`schedule_update` schemas list `opencode`; the tools/list snapshot is regenerated. AC4.3 Schedules page can pick opencode; Chrome stays Claude-only.
5. **Resources.** AC5.1 Resources shows opencode MCP servers and can install one into `~/.config/opencode/opencode.json`. AC5.2 "Create skill/command/agent" starts an opencode terminal with the prompt.
6. **Live status.** AC6.1 busy opencode TUI reports Working in the rail, idle does not. AC6.2 the permission dialog reports "Needs permission" (informational: no auto-allow for opencode). Codex already reports Working (`actor.rs` busy check); its permission dialog is not detected and stays out of scope.

## Integration (evidence)

- Command builder: `native/app/Sources/Logic/NewAgentCommand.swift:54-80` (kind 1 = opencode, hard-coded `--auto` today); Codex modes `:20-33`.
- Settings row template: `PageLogic.swift:466` (`codexPermissionMode`), `SettingsPalette.swift:360,445`.
- New agent sheet: `NewAgentSheet.swift:17,178,233` (tabs, build call, binary check).
- Restore: Swift `RestoreLogic.swift:82,243,299`; app resume `Services.swift:73-82`, `UI.swift:584`; muyad `registry.rs:34-37,263,297,318`, `restore.rs:75-115,375`.
- Screen state / id: `muyad/src/actor.rs:234-243`, `muya-core/src/codex.rs:286` (process scan by tty session), `terminals.rs:38`.
- Schedules: `muya-core/src/schedules.rs:89,376,393,1405`; MCP schema `muya-tool-catalog/src/muya_tools.rs:510-551`; Swift `SchedulesPage.swift`.
- Resources: `muya-core/src/inventory/codex_src.rs`, `ResourcesPage.swift:758`, `ResourcesWiring.swift:18`.
- opencode CLI wrapper: `muya-core/src/opencode.rs` (`--auto` const, session parser).

## Protection list

Claude and Codex launch strings, modes, restore argv, schedule args, screen states and existing verify scripts do not change
(`verify-codex.sh`, `verify-permission-mode.sh`, `verify-4e.sh`, `verify-pages.sh`, Swift and Rust suites stay green).
A registry written by the previous release still loads (Kind gains a variant only). The MCP `open_session` opencode path keeps working.

## Not decided here

Auto-allow (timed approve) for opencode dialogs; Codex permission-dialog detection.
