# PRD: Background agents (slim Claude Code + Pi)

- Date 2026-12-23. Base: Muya 5.0.25 (`53f46681`). Target: `native/` only.
- Operator decision 2026-12-23: Claude through a slimmed Claude Code, other models through Pi. New **Agents** page. Existing logins are reused where that is allowed.

## 1. Problem

An agent that hands work to another agent opens a terminal tab today. The operator wants the worker to run in the background, take messages while it works, and be stopped, closed and reopened, without a terminal and without a second login.

## 2. Goals

1. Start a worker without a terminal, from the Agents page or from another agent over MCP.
2. Send a message while it works, stop the current work, close it, reopen the same conversation.
3. A permission question becomes a card in Muya. The worker waits for the answer.
4. Slim Claude: own system prompt, chosen tools, chosen MCP servers, no personal settings.

**Out of scope:** opening terminals (`open_session` stays as it is), Codex app-server and OpenCode as background engines, moving a running terminal session to the background, skill/profile delivery (that is `prd-agent-profile-delegation.md`; its delegate phase should use this engine).

## 3. Engines and login

| Engine | Process | Login |
|---|---|---|
| Claude | the installed, unmodified `claude`, `-p` with stream-json both ways | the login Claude Code already has. Muya never reads or stores it |
| Pi | `pi --mode rpc` | Pi's own "Sign in with ChatGPT", once. API keys for other providers |

Hard rules:
- **No Claude credential proxy, and no Claude subscription through Pi.** Anthropic does not permit third-party apps to store or intermediate Claude sign-in tokens (code.claude.com/docs/en/legal-and-compliance). Pi with an Anthropic API key is fine.
- **No copying of `~/.codex/auth.json`.** The refresh token is replaced on use, so two holders can sign each other out.
- Pi is not bundled (169 MB, needs Node 22.19+). The Agents page offers to install a pinned version, after the operator agrees.

## 4. Behaviour

1. States: `starting`, `working`, `waiting` (permission), `idle`, `closed`, `failed`. `failed` carries a readable reason.
2. **Send** while working: read at the worker's next step. While idle: starts a new turn. While closed: reopens the conversation, then sends.
3. **Stop** ends the current turn. The worker stays open and `idle`.
4. **Close** ends the process group. The conversation stays on disk.
5. An idle worker is closed after 10 minutes to free memory. The next message reopens it.
6. Permission (changed by the operator on 2026-12-23; it was "ask"): an agent works without asking. Claude runs with `bypassPermissions`; Pi, which has no checks of its own, runs its shell commands in a macOS sandbox (writes only in the folder, no network, no secrets) and its file tools only in the folder. A command that needs more goes through the tool `bash_outside`, which is a question. The form also offers "Bypass permissions" for Pi (no sandbox, no questions; only the operator can choose it) and "Ask before each change" for both. A question that still comes is shown on Agents and Control, and Muya's auto-allow setting answers it after 2 seconds like any other prompt. Without that setting it keeps waiting. Closing the worker denies it. A card is answered with the ID of the request that was shown.
7. A caller agent may read, message, stop and close only the workers it started. The operator can do all of it for every worker. A caller can never answer a permission question.
8. A worker cannot start workers. At most 6 run at once.
9. When muyad restarts or updates, a worker's process ends. Its record stays, and shows `closed` with "Interrupted by a Muya restart" if it was working. Nothing restarts by itself.
10. Task text goes over stdin, never on the command line. Records are 0600.
11. If the engine is missing, too old or signed out, starting fails with that reason.

## 5. Integration

| What | Where |
|---|---|
| Finding a capable `claude` | `muya-core/src/agents.rs` `claude_bin_with_flags` (new; the exit code of `--help` proves nothing) |
| Starting a process without leaking descriptors, killing its group | `muya-core/src/schedules.rs:776` `spawn_run_cloexec`, `muya-core/src/spawn.rs` |
| Hosting in muyad, change events to the app | pattern of `muyad/src/scheduler_host.rs` |
| App RPC | `muyad/src/rpc.rs`, new `background.*` next to `schedules.*` |
| MCP operations for agents | `muya-core/src/broker.rs:1669` dispatch, `muya-tool-catalog/src/muya_tools.rs` |
| Permission cards | `app/Sources/Resources/PendingApprovalsView.swift`, shown on Control as well |
| Page | `app/Sources/App/Frame.swift:84` `RailItem`, `Logic/ScreenRoute.swift:8`, `App/FrameWiring.swift:127` |

Protected: `open_session` and its defaults, schedules, gateway approvals, Sessions history, the global configuration of Claude, Codex and Pi (never written).

## 6. Phases and acceptance

**P1 · Claude engine (Rust)**
- [x] AC1. The Claude argument list holds the slim flags and the permission channel, and holds neither the task text nor a bypass flag. *unit*
- [x] AC2. With a fake `claude`: start, message while working, allow, deny, stop, close, reopen with the same conversation ID. *integration*
- [x] AC3. The process dying mid-turn gives `failed` with its last error line. Close leaves no child process. *integration*
- [x] AC4. The same flow passes once with the real `claude`. *live, run by hand*

**P2 · muyad + MCP tools**
- [x] AC5. Records survive a muyad restart, a working one shows as interrupted, and a message reopens it. *muyad/tests/background.rs*
- [x] AC6. Another agent gets `FORBIDDEN` for a worker it did not start. A worker cannot start a worker. A seventh start is refused. *background_manager.rs*
- [x] AC7. An agent starts a worker, reads its result and sends a follow-up. No terminal tab opens. *muyad/tests/background.rs, ignored live test*

**P3 · Agents page (Swift)**
- [x] AC8. Connections, New agent, and running workers with Send, Stop, Close and a permission card. Checked in dark and light. *verify-background-agents.sh*

**P4 · Pi**
- [x] AC9. A Pi extension owned by Muya asks before `bash`, `write` and `edit`. If the extension does not load, the worker does not start. *background_pi.rs, also with the real Pi*
- [x] AC10. After "Sign in with ChatGPT", AC7 passes with a Codex model, and the Codex CLI is still signed in. *live, needs the operator once*

**P5 · Quality check**
- [x] AC11. The same three tasks on normal Claude, slim Claude and Pi: result, time and tokens in one table.

## 7. Risks

| Risk | Answer |
|---|---|
| Message formats change with versions | one adapter per engine, unknown messages ignored, clear failure if start-up does not match |
| `--permission-prompt-tool stdio` is not in `claude --help` | AC4 checks it before each release. Without it Claude denies by default, so the failure is safe |
| Slim setup hides a CLAUDE.md the task needs | the start form offers "Use this project's rules" |
