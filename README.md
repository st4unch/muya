# Muya

A native macOS control plane for running, watching and steering **several coding agents at once** — [Claude Code](https://claude.com/claude-code), [Codex](https://github.com/openai/codex) and [opencode](https://opencode.ai) — from a single window. It adds scheduled prompts that keep running in the background, an encrypted credential vault, SSH/CyberArk access, and an MCP server that lets those agents drive Muya itself.

Muya 5 is a native Mac app: Swift/AppKit for the window, a Rust background service for the terminals and schedules, and an embedded terminal engine ([libghostty](https://github.com/ghostty-org/ghostty)). Apple Silicon only, signed and notarized.

> Muya 4 ("classic", Tauri/React) is retired. Classic 4.1.x installs update to Muya 5 through a bridge release, and Settings has a **Return to Muya Classic** button if you need to go back. All new work happens in Muya 5.

---

## Why

Running several agents in parallel usually means juggling terminal tabs, `tmux` and each CLI's own session list. You can't see at a glance:

- which agent is **working** and which is **waiting for you**,
- which agent has a permission question open,
- what a session said an hour ago, or which one touched a file,
- what is still running in the background when you close the window.

Muya puts all of it in one place, and lets you launch, attach to, message, schedule and stop agents without leaving the window.

---

## Getting started

### 1. Add a workspace

Muya works against folders you choose. Use the workspace menu in the title bar to add a project folder. Lists, the grid, ⌘K and notifications follow the workspace you pick; nothing is scanned without you asking.

On first launch Muya shows one **folder-access card** that explains which folders macOS is about to ask about (Documents, Desktop and Downloads) and asks for all three at once, instead of interrupting your work later. **Settings → Folder Access** shows each folder's state with *Allow access*, *Ask again* and *Open Settings*.

### 2. Launch an agent

Press **+** (or **New agent**), pick a folder, and choose a tab:

| Tab | What it starts |
|---|---|
| **Claude Code** | `claude` with the permission mode you pick, optionally in its own git worktree (Branch field), with an initial prompt and attached files |
| **opencode** | `opencode` with the permission mode you pick, optionally in its own git worktree (Branch field), with an initial prompt |
| **Terminal** | a plain shell |
| **Codex** | `codex` with its own permission choices, optionally in an isolated worktree, or Codex's agent command center |

The tab is the session: every agent tab keeps its own conversation. Each terminal is a real PTY owned by a background service, so sessions survive switching screens, closing the window and updating Muya.

### 3. Work with several agents at once

| You want to… | Do this |
|---|---|
| See which agents need you | The agents list groups them as *waiting*, *working* and *idle*; a bell tells you when one finishes or asks something |
| Switch quickly | ⌘1–9 jumps to an agent, ⌥⌘1–9 to a workspace (⌥⌘0 = all), ⌘K searches everything |
| Hide or show the Agents panel | **⇧⌘B** (plain ⌘B does nothing, so it cannot reach a terminal by accident) |
| Group related terminals | Right-click a terminal → **Group…**. Groups appear as folder rows under a GROUPS heading, collapse with one click, show when a member is waiting, and are remembered across restarts and updates |
| Split a terminal | **⌘⇧D**, up to 8 panes. A running Claude or Codex session is forked into the new pane; an opencode pane starts fresh |
| Put two sessions side by side | Drag one session onto the middle of another in the agents list |
| Filter the list | The filter tabs above the agents list (they fit the column) |
| Change terminal colours, font and size | The **Aa** popover: size, colour scheme, font family, line and letter spacing |
| Resume a session later | **Sessions** → Resume (or reopen Muya: sessions come back in their folders) |
| Move an open session to a newly installed Claude, Codex or OpenCode | Click **Update all** above the agents list, or the arrow on one session: the agents restart in their tabs with the same conversations. **When idle** (Claude) waits until a session has nothing to do |
| Run a prompt on a timer | **Schedules** — pick a folder, a prompt and a time |

### 4. Close the window, keep working

The red close button only hides the window; sessions and schedules keep running. Muya stays in the menu bar, clicking it in the Dock brings the window back, and ⌘Q quits (Settings → *Keep running when the window is closed* turns this off). After a reboot or a crash, Muya reopens your sessions in their folders with their earlier output (stored encrypted, key in your Keychain) and resumes agent conversations that have a known id.

---

## Multi-agent support: Claude Code, Codex and opencode

Muya treats all three CLIs as first-class tabs, and every agent is reachable by the MCP tools below. What each agent can do today is not identical, so this table lists exactly what is wired in the app. "Not yet" means the capability does not exist for that agent in this release.

| Capability | Claude Code | Codex | opencode |
|---|---|---|---|
| Launch from **New agent** (with initial prompt and files) | Yes | Yes | Yes |
| Own permission mode at launch | Manual, Accept edits, Plan, Auto, Bypass | Codex defaults, Read only, Workspace write, Automatic review, Bypass | opencode defaults, Ask first, Accept edits, Plan (the read-only Plan agent), Bypass (`--auto`) |
| Default permission mode in Settings | Yes | Yes (separate *Codex permission mode*) | Yes (separate *opencode permission mode*; a fresh install starts with Bypass, `--auto`; *opencode defaults* is one click away) |
| Change the mode of a running session | Yes (composer mode chip steps Claude's Shift+Tab cycle) | Yes (chip opens Codex's own `/permissions`) | Build / Plan only (the chip presses Tab). Ask, Accept edits and Bypass are read once at launch by opencode, so they are fixed for the session |
| Git worktree | Yes (Branch field → `--worktree`) | Yes (*Create an isolated worktree*) | Yes (Branch field; Muya creates the worktree, since opencode has no option for it) |
| Sessions page: list and Resume | Yes (plus Attach, Stop, transcript search, `.md` export) | Yes (plus View and `.md` export) | List and Resume |
| Split (⌘⇧D) | Forks the conversation | Forks the conversation | Fresh pane, no fork |
| Reopen after restart | Yes, conversation resumed | Yes, conversation resumed | Yes, conversation resumed with its mode, once Muya can tell which conversation the tab holds (started with `--session`, or the one new session of its folder) |
| Live status (Working / waiting for you) | Yes | Not yet (shown as "Codex") | Working while opencode shows `esc interrupt`; "Needs permission" while its permission dialog is open (no auto-allow) |
| Schedules (headless runs) | Yes (`claude -p`, Chrome and MCP options) | Yes (`codex exec`, with your Codex settings, MCP servers and skills) | Yes (`opencode run --format json`; edits allowed and other actions refused, or `--auto` with *Skip permission prompts*) |
| Resources page (skills, agents, hooks, MCP servers, plugins) | Read, install, create | Read, install (*Install in Codex*), create | Read, install (*Install in opencode*), create |
| Slash commands (**/ Commands** picker) | Built-ins plus your own | Built-ins | Built-ins |
| MCP control (`open_session`, `read_session`, `send_to_session`, …) | Yes, including unattended sessions | Yes (`open_session` with `agent: "codex"`) | Yes (`open_session` with `agent: "opencode"`) |

Notes:

- A Claude tab's title follows `/rename`, and a Claude session stays **Working** while its background shells or agents run.
- The unattended-session options of `open_session` (the session cannot ask you questions and reports back to its opener) apply to Claude only; Codex uses its own approval and sandbox settings.
- Resources scans Claude Code, Codex and opencode config files together, shows where each item comes from (global, project, plugin) and whether it is active, disabled, overridden or blocked, and never shows secret values.

---

## Features

The left rail has eight pages: **Control, Files, Sessions, Queue, Resources, SSH, Schedules and MCP**. Queue holds three tabs: Queue, Branches and Kanban. Light and dark themes.

### Control — agents and terminals

| | |
|---|---|
| **Agents list** | Waiting / working / idle, pinned agents on top, GROUPS and SPLITS sections. Double-click a name to rename. Filter tabs above it. |
| **Real terminals** | A native terminal engine, 24-bit colour, scrollback you can read while the agent keeps working, clickable file paths (Open in Muya, Reveal in Finder, Copy Path, New Terminal Here). |
| **Session header + message box** | See what the agent is doing, send it a message, pick a slash command or file. |
| **Status line** | The footer shows any Claude status-line field (model, cost, context…). |
| **Notifications** | A bell when an agent finishes or asks something; an approval card with Allow/Deny for permission questions Claude shows. |
| **Terminal look** | The **Aa** popover: font size (⌘+ / ⌘− / ⌘0), colour scheme, font family, spacing. |

### Files — editor and viewers

A full file editor built into the app: syntax highlighting, side-by-side diff against git HEAD, code folding, bracket matching and colours, multi-cursor, Tab/Shift-Tab block indent, automatic indentation, Format Document (⌥⇧F) for JSON, XML, HTML, SVG and CSS, and large-file handling. Markdown files render for reading. PDFs and images open in their own viewers. Open files stay where you put them; Finder, "Open With → Muya" and Dock drops open files here. Local version history and optional auto-save are in Settings.

### Sessions — every session, live and past

Live and past sessions of all three agents in one list. Full-text search over the actual conversations, with filters like `branch=`, `path=` and `id=`. Resume, attach, stop, view and export to Markdown where the agent supports it (see the table above). Choosing a workspace in the title bar limits the list to its sessions.

### Queue, Branches and Kanban — ship the work

**Queue** shows per-project git status (ahead/behind/dirty), trial-merges before push/merge and flags the same file being edited in two worktrees. **Branches** draws the lineage across your worktrees. **Kanban** turns PRDs written as `docs/prd-<name>.md` into cards; agents publish their own plans with `track_plan`.

### Schedules — prompts on a timer

Run a prompt in a folder every few minutes, hourly, daily, on weekdays or **once**, with **Claude Code or Codex** as the headless agent. Each run's result and report are kept in History. Timers are kept by Muya's background service, so they run with the window closed. Agents manage schedules through the `schedule_*` tools.

### Agents — background agents and your own model providers

The **Agents** page starts Claude Code or Pi agents that work in the background. **Agents › Configuration** holds what they need: the Claude and Pi sign-ins, and **model providers** of your own (OpenAI, Anthropic or a gateway) for Pi.

- **Add provider** takes an address, a key and model names. The key is kept in the Password Store and is never shown again. **Test** runs four checks and offers a setting when the server needs one.
- **Default model for Pi** makes one of your models the one that automatic agents use.
- A provider that was changed outside Muya, or has no key, is listed under **Waiting for you** until you review where it sends your work.
- **Keep usable while the Password Store is locked** is per provider. **End all model access now** cuts every agent off at once and works while the store is locked.

### Resources — everything your agents can use

One list of every MCP server, skill, agent, hook and plugin that Claude Code, Codex and opencode find in their config, with a Workspace picker and a Compare view. Install community skills and MCP servers for Claude Code, Codex or opencode, install Muya's own plugin, or let an agent scaffold a new resource. The scan runs in the background, so the window never freezes.

### MCP — Muya as a gateway

The **MCP** page in the rail shows the MCP servers your agents use and the **MCP Gateway** card: switch the tool list between *Full* and *Compact* for sessions you start afterwards, and see the newest calls that went through the gateway. Each gateway call is recorded locally (argument names and sizes only, never values) for 30 days.

### SSH — servers and secrets

| | |
|---|---|
| **Credential vault** | AES-256-GCM + Argon2id on disk; unlock with **Touch ID**; locks after 15 idle minutes and wipes secrets from memory. |
| **Direct + CyberArk PSMP** | The password is injected inside the Rust daemon — it never reaches the UI or an agent. |
| **File transfer** | `scp` to and from a server, confined to your workspace roots. |
| **Connect** | Opens the server in a new terminal and takes you to it. |

### Bridge — Claude ↔ Claude across Macs

Sessions on two Macs can message each other through the `bridge_*` tools. Pairing uses a one-time PIN (SPAKE2) and a confirm code, then mutual TLS with pinned certificates. Messages are text only and the receiver treats them as untrusted. On the same Mac, sessions talk with `send_to_session`.

### Settings

Theme, terminal look, open at login, keep running when the window is closed, resume sessions on start, default permission modes for Claude and Codex, auto-allow of permission prompts (off by default), Folder Access, Full Disk Access, Password Store, updates, optional debug log. Muya updates itself from signed releases.

---

## For agents — the `muya-mcp` server

Muya ships an MCP server so a Claude Code, Codex or opencode agent can drive it: **68 tools**. The ones used most:

| Group | Tools |
|---|---|
| **Sessions and terminals** | `list_sessions`, `read_session`, `send_to_session`, `open_session`, `close_session`, `open_terminal`, `send_terminal`, `broadcast`, `compact_session`, `usage`, `search_history`, `read_history` |
| **Remote exec (SSH)** | `ssh_list_servers`, `ssh_run`, `ssh_open`, `ssh_send`, `ssh_session_open`, `ssh_session_exec`, `ssh_session_close`, `ssh_scp`, `ssh_add_server`, `ssh_update_server`, `ssh_remove_server`, `ssh_list_psmp_profiles` |
| **Secrets** | `list_secrets`, `add_secret`, `get_secret`, `update_secret`, `run_with_secrets`, `http_request` |
| **Operations** | `list_operations`, `run_operation` — operator-pinned commands that use a secret the agent never sees |
| **Schedules** | `schedules_list`, `schedule_create`, `schedule_update`, `schedule_set_enabled`, `schedule_delete`, `schedule_run_now`, `schedule_history` |
| **Bridge** | `bridge_listen`, `bridge_invite`, `bridge_connect`, `bridge_confirm`, `bridge_peers`, `bridge_send`, `bridge_revoke` |
| **Agents and crews** | `muya_agent` — hand a task to a background agent or a crew; `start_background_agent`, `read_background_agents`, `send_to_background_agent`, `stop_background_agent`, `list_crews`, `save_crew`, `run_crew`, `read_crew_run`, `continue_crew_run`, `stop_crew_run` |
| **Guides, skills and agents** | `search_resources`, `read_resource`, `load_resources` — also hold Muya's own guides, so an agent can look up how to use these tools |
| **Planning** | `track_plan` |
| **Discovery** | `search_tools`, `describe_tool`, `run_tool` — find a tool by what it does, read its schema, run it by id |

`"mcpToolMode": "compact"` in `~/.claude/muya-app.json` (or the MCP Gateway card) lists only nine tools (`search_tools`, `describe_tool`, `run_tool`, `muya_agent`, `list_sessions`, `list_terminals`, `send_to_session`, `usage`, `set_reply_format`) and leaves the rest to search. The default is the full list. If you keep permission rules for Muya tools, add one for `mcp__muya-mcp__run_tool` too, because a rule for one tool does not cover it when called through `run_tool`.

An agent can open a parallel session (`agent: "claude" | "codex" | "opencode"`), hand it a task, read what another session is doing, answer a permission prompt it is stuck on, and close it when done. Credentials are resolved inside Rust; agents reference secrets **by name only**. An agent may close only sessions **it** opened.

**Transport:** a stdio sidecar the MCP client spawns, talking to Muya's background service over an owner-only (`0600`) Unix socket that checks the peer's uid. No network port is opened.

### Setting it up

Nothing to do: Muya ships the `muya-mcp` sidecar inside the app bundle and adds it once to the configuration of Claude Code, Codex and OpenCode, whichever you have. One you install later gets it when you open a tab with it. Muya never changes an entry that is already there, and an entry you remove stays removed; the **Muya plugin** card on Resources adds it again. If tools are missing:

| Symptom | Cause | Fix |
|---|---|---|
| Tools missing in a session that was already open | An MCP client reads the tool list once, when it connects | Restart that session |
| `Muya app not running` | The sidecar needs the app's background service | Launch Muya |

### Install the companion skill (recommended)

The tools work without it, but agents use them far better with it. Open **Resources** and press **Install** on the *Muya plugin* card, or by hand:

```
/plugin marketplace add st4unch/muya
/plugin install muya-mcp
```

### Letting an agent use your servers and secrets

Nothing is exposed by default:

1. **Unlock the vault.** Agents cannot reach a locked store.
2. **Tick "Agent may use this server"** on each server you are willing to expose.
3. Secrets are referenced **by name**; `ssh_run`, `run_operation` and `http_request` inject the value inside Rust. Only an explicit `get_secret` returns a value.

---

## Download and update

Download `Muya-<version>-arm64.zip` from [Releases](https://github.com/st4unch/muya/releases/latest), unzip it, and **drag `Muya.app` into `Applications` before opening it**. Opening it from Downloads makes macOS run a temporary copy and file every permission against a path that disappears, so you would be asked again on every launch. Requires macOS on Apple Silicon.

Muya updates itself from signed releases (**Muya → Check for Updates**, or the banner). An update comes up out of sight and takes over from the running copy: your sessions keep running through it.

---

## Build from source

**Prerequisites:** macOS on Apple Silicon, Xcode and its Command Line Tools, [Rust](https://rustup.rs), and [Zig 0.15](https://ziglang.org) (`brew install zig@0.15`) for the terminal engine.

```bash
git clone https://github.com/st4unch/muya.git
cd muya/native

# every shell that builds Muya 5 needs these, or linking fails
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash scripts/ghostty-env.sh)"   # builds libghostty-vt once, in a fixed path

cargo build --workspace                 # muyad, muya-ptyd, muya-mcp, muyactl, ...
bash app/build.sh                       # the Swift/AppKit app
```

### Testing

```bash
bash app/build.sh test                           # Swift unit tests
cargo test --workspace --no-fail-fast            # Rust tests
bash app/verify-codex.sh                         # an end-to-end check
```

`native/app/verify-*.sh` start their own throwaway stack (own `HOME`, own sockets) and drive the real views through a debug socket; they never touch an installed Muya. A change to a screen is not done until the script that covers it passes.

### Project structure

```
native/app/Sources/
  App/             AppKit views: window, rail, terminals, Sessions, Schedules, Settings, New agent
  Logic/           pure, unit-tested decisions (commands, permission modes, restore, folder access…)
  Resources/       the Resources page and its scanner client
  Queue/ Theme/    Queue, Branches and Kanban; design tokens
native/app/Tests/  unit tests
native/app/verify-*.sh   end-to-end checks
native/crates/
  muyad            broker + scheduler; hosts the MCP tool handlers
  muya-ptyd        owns the PTYs, so sessions outlive the window
  muya-core        shared logic: broker, schedules, agents (Claude/Codex/opencode), inventory, ssh, vault
  muya-mcp         the MCP stdio sidecar
  muya-tool-catalog  the tool list, per-tool metadata and the search index
  muya-proto, muya-peer, muya-load, muya-switchover, muyactl
claude-plugin/     the muya-mcp plugin
docs/              PRDs, research
CHANGELOG.md       what changed in each release
```

---

## Design notes

- **Native, not a web view** — AppKit and a native terminal engine; memory and CPU are measured at every step.
- **A daemon owns the terminals** — `muya-ptyd` keeps PTYs alive across window close, crashes and updates.
- **Secrets never cross into the UI** — the vault decrypts and injects inside Rust; the UI and agents only see names.
- **No network listener for MCP** — a Unix socket with a peer-uid check.
- **Fail closed** — agent-facing surfaces (SSH servers, operation arguments, file paths) use allow-lists.

---

## Status

Muya 5.0.16 — actively developed. macOS / Apple Silicon only. See [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## License

MIT — see [LICENSE](LICENSE).
