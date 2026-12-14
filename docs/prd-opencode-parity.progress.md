---
status: active
---
# opencode parity progress

- [x] Probed opencode 1.18.32 for real (permission env, `--agent plan`, `run --format json`, TUI busy/permission/agent footer, empty `session list` on a fresh HOME).
- [x] PRD written.
- [x] Item 1 permission modes: five real modes in Settings, New agent, restore and the running-session chip (Build/Plan via Tab). Default for a fresh install is Bypass (`--auto`) as before (operator decision; "opencode defaults" stays selectable); `open_session` (unattended), the Sessions Resume button and Split clones keep `--auto` as before.
- [x] Item 2 worktree: Muya owns it. Branch field on the opencode tab, `agents.create_worktree` (same helper and `.env` copy as Claude), cwd = worktree, clear errors, disabled with a reason outside git, restore reopens in the worktree. Checked by `verify-opencode.sh` (AC2.1-2.4) and `verify-durable-restore.sh opencode-restore` (AC2.5).
- [x] Item 3 reopen after restart: `Kind::Opencode` in the registry (allow-list `opencode --session <id>`), restore command rebuilt from the annotated mode, app-level "Resume agent sessions on launch" for opencode, id from argv or from the one new session of the folder (sticky, never guessed). Live proof: `verify-durable-restore.sh` scenario `opencode-restore` (ptyd kill, two tabs come back with their conversations and modes).
- [x] Item 4 schedules: `provider: "opencode"` (`opencode run --format json`), classifier for the real event stream, MCP schema and snapshot regenerated, Schedules page picker.
- [x] Item 5 resources: install skill and MCP into opencode's own folders, install Muya's MCP, create with opencode.
- [x] Item 6 live status: Working (footer `esc interrupt`), Needs permission (dialog), agent (Build/Plan). Codex already reports Working from its own footer text in `actor.rs`; its permission dialog is not detected and nothing was changed for Codex.
- Found on the way: the opencode resolver refused the bare name and ignored the process PATH; a fresh opencode prints nothing (not `[]`) for an empty session list, which made a first-time user's opencode look uninstalled; a TUI started by absolute path has a truncated kernel process name.
- Live checks: `verify-opencode.sh` (fixture, twice; UX screenshots; `--real` against the installed opencode with a free model).
