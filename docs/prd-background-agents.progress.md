---
status: active
prd: docs/prd-background-agents.md
started: 2026-12-23
---

## Probe (2026-12-23, throwaway folders, Sonnet)

| Check | Claude Code 2.1.357 | Pi 1.11.0 |
|---|---|---|
| Existing login used | yes (`claude.ai`) | needs its own sign-in |
| Slim vs normal | 4 tools / 0 MCP / 0 skills vs 30 / 22 / 108. Input tokens incl. cache on one small two-step task: about 8.4k vs 116k | not measured |
| Message while working | read at the next step (replied MANGO, skipped the rest) | documented (`steer`), not run |
| Reopen | `--resume` remembered the answer | documented, not run |
| Allow / deny / answer after 8 s | file created / not created / created | question and answer over RPC worked through an extension command. Blocking a real tool call not run (needs a model) |
| Stop | `interrupt` ended a `sleep 40` at once, the next message was answered | documented (`abort`), not run |
| Without the permission channel | the tool call is denied, nothing runs | Pi does not ask at all |

Work quality is not measured (P5).

## Decisions

- `--bare` is not usable: it ignores the subscription login.
- npm audit for Pi 1.11.0: 2 moderate entries, one cause (`semver`, ReDoS in range parsing). Recheck at P4.

## Changes

| Date | File | What | AC |
|---|---|---|---|
| 2026-12-23 | `native/crates/muya-core/src/background/` | Claude engine: start, send, stop, answer, close, reopen | AC1-AC4 |
| 2026-12-23 | `native/crates/muya-core/src/agents.rs` | `claude_bin_with_flags`: picks a `claude` by the flags its help lists | rule 11 |

## P1 evidence (2026-12-23)

- `cargo test -p muya-core --test background_claude`: 10 passed, three runs in a row (fake `claude`, no network).
- Same with `-- --ignored`: 1 passed in 6.84 s against the real Claude Code 2.1.357 and its existing plan sign-in: question, allow, stop during `sleep 60`, close, reopen with memory. Deny is covered by the fake and by the probe above.
- `cargo test -p muya-core --lib agents::`: 14 passed, 2 ignored (existing).
- Not run: the full gate (operator's rule: changed areas only).

## P2 evidence (2026-12-23)

New: `muya-core/src/background/manager.rs` (records, owner, limit, idle close, reopen), `background.*` calls for the app, event `background-changed`, four MCP tools: `start_background_agent`, `read_background_agents`, `send_to_background_agent`, `stop_background_agent`. Tool list 54 -> 58.

| Check | Result |
|---|---|
| `muya-core` `background_manager` / `background_claude` | 9 / 10 passed |
| `muya-core` `broker::` unit tests | 106 passed |
| `muya-tool-catalog`, `muya-mcp` | 16 (1 existing ignored), 43 (3 existing ignored) passed |
| `muyad` `background`, `rpc`, `broker`, `agent_mcp`, `term_tools` | 31 passed (1 existing ignored) |
| Live: real daemon, broker and sidecar, real Claude Code 2.1.357 (Sonnet), throwaway daemon HOME | passed: Write asked, the operator call allowed it, right total, closed, reopened with memory, no terminal |

- The worker needs `USER` in its environment to find the plan sign-in. launchd sets it; the running Muya service has it.
- A signed-out Claude ends `idle` with the error "Not logged in · Please run /login". P3 must show that as a sign-in problem.
- The seventh-start rule is tested with a limit of 2; the default of 6 is a constant.
- Not run: the full gate.

## P3 evidence (2026-12-23)

New: rail item **Agents** with the page (`app/Sources/App/BackgroundAgentsPage.swift`), the shared list (`BackgroundCenter.swift`), the question card and the Control bar (`BackgroundAskViews.swift`), texts and rules (`Logic/BackgroundAgentsLogic.swift`), daemon call `background.connections`, a system notification when an agent asks and Muya is not in front.

Decisions:
- The Pi row under Connections arrives with P4; a row that cannot do anything yet would only confuse.
- Allow is in the Control bar only when the whole request fits in one line. Otherwise Review opens the page, where the full text is shown. Hidden and text-reordering characters are written out.
- The sign-in status passes on plan and method only, never the account.
- Agents that wait for an answer are on top. Nothing moves while a message is being typed.

| Check | Result |
|---|---|
| `verify-background-agents.sh` (real app and daemon, stand-in `claude`, dark and light screenshots looked at) | 28 passed |
| Swift unit tests | 575 passed |
| `verify-rail.sh` (10 x 10 transitions) / `verify-mcp-pending-approval.sh` | passed / 29 passed |
| `muya-core` `background_claude`, `muyad` `background` | 11, 3 passed |
| Password store: `vault_idle` unit, `rpc` `vault_*`, `muya-mcp` `gateway` | 2, 4, 26 passed |

Not run: the full gate; the notification banner itself; the page against the real Claude (P2 did that below the page).

## Separate fix on this branch: password store auto-lock

Operator, 2026-12-23: the store locked while Muya was in the background and the Mac in use. The idle clock only counted input inside Muya. It now also reads the idle time of the whole Mac (`HIDIdleTime`), only while this user owns the screen, and a sleep of 15 minutes or more locks too. `muyad/src/vault_idle.rs`; own commit, can be released alone.

## P4 evidence (2026-12-23)

New: `background/worker.rs` (the process part both engines share, moved out of `claude.rs`), `background/pi.rs` (Pi's RPC protocol), `background/pi/gate.js` (the permission gate), `background/pi_setup.rs` (install, sign-in, models), `background.pi.*` calls, event `background-pi-changed`, `engine` in `start_background_agent`, the Pi row under Connections, and Claude/Pi plus the model list in the form.

Decisions:
- Everything of Pi (program, settings, sign-in, conversations) is in Muya's state folder under `pi/`, mode 0700. The user's `~/.pi` and `~/.codex` are neither read nor written.
- The install is `npm ci --ignore-scripts` from a lock file inside Muya, so every package is checked against its hash. `semver` is raised to 7.8.6: npm audit now reports 0.
- No task is sent before the gate has reported in. A silent, broken or missing gate ends the agent.
- The gate lets `read`, `ls`, `grep`, `find` pass inside the agent's folder (links followed). Everything else asks, so Pi asks more often than Claude does: also for read-only shell commands.
- `grep` and `find` are offered only when `rg` and `fd` are installed: Pi would download them by itself.
- Sign-in is `pi auth login openai`, the official "Sign in with ChatGPT". It insists on a terminal, so muyad gives it one.
- Claude sign-in tokens are taken out of Pi's environment. API keys in the login environment stay usable, but without a model Pi only starts with the ChatGPT sign-in, so nothing is billed to a key by surprise.
- Stop also drops messages Pi has not read yet; Pi would otherwise go on with them.
- Pi renames its process, so a restarted daemon cannot recognise a lost one. It does not need to: Pi and its commands end when the daemon's pipe closes (seen with the real Pi).

| Check | Result |
|---|---|
| `muya-core` `background_pi` (stand-in Pi) / `background_claude` / `background_manager` | 9 / 11 / 9 passed |
| Real Pi 1.11.0 with a model server on this Mac (by hand) | passed: reads inside free, link and `..` ask, refused command did not run, stop, reopen with memory |
| Real download from npm and the real sign-in page at auth.openai.com, up to the browser (by hand) | passed, 168 MB |
| `muya-tool-catalog`, `muya-mcp` unit, `muyad` `background` | 16 (1 ignored), 12, 3 passed |
| Swift unit tests | 577 passed |
| `verify-background-agents.sh` (stand-in Claude, Pi, node and npm; dark and light looked at) | 46 passed |

Not run: AC10 (a real ChatGPT sign-in and a real OpenAI model; needs the operator once) and the full gate.

## AC10 evidence (2026-12-23)

The operator signed in with ChatGPT in the browser (`the_operator_signs_in_with_chatgpt`). Then `live_an_agent_hands_work_to_a_real_pi` passed in 23 s with a real OpenAI model (Pi's default): an agent started it through the MCP tools, Pi asked once, for the write, the file held 42, and after closing and reopening it still knew the largest number. The Codex CLI is still signed in and its `auth.json` is unchanged.

Found: OpenAI gives every app that uses a ChatGPT plan its own weekly share, shown in ChatGPT under Settings > Usage > App limits. Ours was refused after five short model runs. Which limit it was (plan or app) is only visible there; users of other apps also report refusals with usage left (openai/codex #51043). OpenAI's error text suggests an API key; Muya now says where to look instead. The reported way around it (Pi's older Codex login) is not used: it signs in as the Codex app.

## P5 (2026-12-23)

Three tasks (fix a bug, count in a 3000-line log, extend a small command), each checked by a hidden test. Claude Sonnet, two rounds, mean per task. "Normal" is Claude Code as installed here, with the operator's settings and MCP servers.

| | Right | Seconds | Tokens read | of those not cached | Tokens written |
|---|---|---|---|---|---|
| Normal Claude | 6 of 6 | 26 | 199,000 | 43,000 | 1,830 |
| Slim Claude | 6 of 6 | 10 | 21,000 | 2,900 | 1,010 |
| Pi (OpenAI default model) | 6 of 6 | 25 | 8,400 | 3,900 | 770 |

Five of Pi's runs were first refused by the ChatGPT plan's 5-hour limit and were repeated after its reset; the six together moved that limit by about 1% on a Plus plan. Tokens of Claude and OpenAI models are counted differently, so compare Pi's only roughly. The three tasks are small: they show the overhead, not how the engines do on large work.

## Plan usage on the Agents page (2026-12-23)

Asked by the operator after the ChatGPT plan ran out during P5. `background.usage` gives the 5-hour and weekly limits of both plans; the page shows them under Claude and Pi, and the form warns from 90% on. It never blocks a start.
- Claude: the newest status-line report of a Claude session in Muya, at most an hour old. No session, no line.
- ChatGPT: `account/rateLimits/read` of the installed Codex, through the existing `codex::request`, at most once a minute and only when Pi is signed in. Pi's sign-in holds no account number, so it cannot be shown that both use the same account: the line says "as Codex reports it".
- Checks: `background_usage` 2 passed plus the real Codex by hand; Swift 578 passed; `verify-background-agents.sh` 51 passed, dark and light looked at.

## Claude: install, update and sign in from the page (2026-12-23)

Asked by the operator: Pi had buttons for the next step, Claude only a sentence. The Claude row now offers "Install Claude Code" (Anthropic's own installer), "Update Claude Code" (that copy's own `update`) or "Sign in to Claude" (`claude auth login`). Each runs in a visible terminal tab: the official programs may ask something, and Muya never handles the sign-in. The row checks again when the page is shown. The verify script presses the sign-in; install and update are covered by unit tests only, because this Mac has a Claude that the search always finds.

## Who started it, the task and the tokens (2026-12-23)

Asked by the operator. Each card now names the session that started the agent, shows the task, and counts tokens (read, from cache, written) over all processes of the agent.
- The name is taken when the agent starts, from the session list; without one the card shows the start of the session id.
- The task stays in memory only, because a task may hold a secret: after a restart of the daemon the card has none. The existing test for this rule caught a first version that wrote it.
- Claude's tokens: a turn's own total from `result`, and during the turn the sum of its messages (checked against the real Claude: read tokens agree, written ones are only right at the end). Pi's: the usage of every answer.
- The agents' own tools do not repeat the task or the name back to the caller.
- Checks: manager 11, claude 11, pi 11, muyad `background` 3 passed; Swift 579; `verify-background-agents.sh` 57.

## Agents work without asking (2026-12-23, operator)

The operator on a card waiting for Allow: "this is impossible". Then: Claude runs with bypass, a question that still comes shows on Control and Muya's auto-allow answers it; Pi must also be able to work outside the sandbox.
- `permission`: `auto` (default: Claude `bypassPermissions`; Pi in a macOS sandbox, `background/sandbox.rs`), `bypass` (Pi without a sandbox; an agent that asks for it gets `auto`), `ask` (as before).
- Pi has no checks of its own, so its shell runs in `sandbox-exec`: writes only in the folder and `$TMPDIR`, no network, no secrets, no git hooks or git config. What the sandbox stops goes through `bash_outside`, which is a question.
- Auto-allow (`evaluateAutoAllow`) now covers the background questions, 2 s after they show. Like for sessions, it works while the app runs.
- Checked: sandbox 4 (16 ways out, all closed), manager 12, claude 11, pi 11; the real Pi with a scripted model (auto, outside, bypass, ask) and with an OpenAI model that tried to get out; the real Claude finished without a question; Swift 580; `verify-background-agents.sh` 60.
- Not checked: large builds inside the sandbox (npm, cargo, Xcode). They fall back to `bash_outside`.
