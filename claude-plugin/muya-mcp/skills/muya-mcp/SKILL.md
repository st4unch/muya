---
name: muya-mcp
description: How to use the `muya-mcp` MCP server's tools well — SSH (ssh_open/ssh_run/ssh_scp/ssh_session_*/ssh_add_server/ssh_update_server/ssh_list_psmp_profiles), cross-session messaging (list_sessions/read_session/send_to_session), opening/closing local sessions (open_session/close_session), agents that work in the background without a tab (start_background_agent/read_background_agents/send_to_background_agent/stop_background_agent), shell tabs and raw typing (list_terminals/open_terminal/send_terminal/broadcast), secrets (add_secret/get_secret/update_secret/list_secrets), operator-pinned operations (list_operations/run_operation), MCP servers in Muya's gateway (mcp_add_server/mcp_update_server/mcp_list_servers/mcp_remove_server), the live model list and model providers for background agents (background_agent_models/model_provider_propose), Kanban tracking (track_plan), and scheduled headless Claude prompts (schedules_list/schedule_create/schedule_update/schedule_set_enabled/schedule_delete/schedule_run_now/schedule_history). Use whenever the muya-mcp server is connected and the task involves SSH, another running Claude session, spinning up a parallel session, a stored credential, or an operator-approved operation — or when unsure which muya-mcp tool fits.
---

# muya-mcp — Muya's agent tool surface

Muya is a desktop control plane for parallel Claude Code agents. When its `muya-mcp` MCP
server is connected, you get 21 tools across five groups. This skill is the "which tool,
and how" reference — the tools' own JSON-schema descriptions are accurate but terse;
this fills in the workflow-level gotchas that span more than one tool.

**Always run `list_sessions` (and `ssh_list_servers` for SSH work) before anything else in
a group** — you need real names/aliases, and guessing is never allowed (see below).

## Decision table

| I want to... | Tool |
|---|---|
| See what SSH servers I'm allowed to use | `ssh_list_servers` |
| **Do anything at all on a PSMP / CyberArk server** | `ssh_session_open` → `ssh_session_exec` (repeat) → `ssh_session_close` — **see the PSMP rule below, this is the default there** |
| Run ONE remote command on a DIRECT (non-PSMP) server | `ssh_run(alias, command)` |
| Run several INDEPENDENT commands on a DIRECT server | `ssh_run(alias, commands: [...])` |
| Run commands that must share shell state (cd/env/sudo) | `ssh_session_open` → `ssh_session_exec` (repeat) → `ssh_session_close` |
| Do interactive remote work a human should watch (login, 2FA/OTP/RADIUS, a TUI) | `ssh_open` (opens a visible tab) + `ssh_send` for follow-up keystrokes |
| Register a new SSH server | `ssh_add_server` |
| Register a server behind CyberArk PSMP | `ssh_list_psmp_profiles` → `ssh_add_server(host=<target address>, username=<target account>, psmpProfile=<profile name>)` — never a `vault@target@host@psmp` string |
| Change any server (host, port, user, credential, PSMP profile, group) | `ssh_update_server(alias, …only the fields to change)` — operator entries too; `ssh_remove_server(alias)` removes one |
| Copy a file to/from a server | `ssh_scp` |
| See what other Claude sessions are running | `list_sessions` |
| Check what another session is doing, without messaging it | `read_session` |
| Tell another session something / hand off a finding | `send_to_session(deliver: "auto")` |
| Answer a permission/trust prompt another session is stuck on | `send_to_session(deliver: "keys")` |
| Spin up a NEW parallel session and message it, without asking the operator | `open_session` |
| Close a session I opened with `open_session` | `close_session` |
| Hand off a self-contained task and get the result back, no tab needed | `start_background_agent`, then `read_background_agents` |
| Shrink a long-running worker's context without closing it | `compact_session` (idle Claude sessions only) |
| Check the account's 5-hour / weekly usage limits (what `/usage` shows) | `usage` |
| Find the terminal tabs that exist (shells, codex/opencode tabs started by hand, Claude tabs) and their ids | `list_terminals` |
| Start a plain SHELL tab (build, server, log tail) | `open_terminal` |
| Type a raw command (+ Enter) into one tab, shell or agent | `send_terminal` |
| Send the same thing to every open tab at once | `broadcast` |
| Store/rename/regroup/rotate a credential (any secret) | `add_secret` / `update_secret` / `list_secrets`; `get_secret` gives the `{{muya-secret:name}}` placeholder |
| Call a REST API with a stored key (Authorization header etc.) | `http_request` — headers/body/url may hold `{{muya-secret:name}}`; Muya sends it and redacts the reply. NEVER paste the placeholder into your own curl: nothing substitutes it (401) |
| Use a secret inside a script you wrote | `run_with_secrets` (or `muyactl secret exec --env VAR=name -- cmd` in a session shell) |
| Run an operator-pinned command (aws/kubectl/git...) that uses a secret I never see | `list_operations` → `run_operation` |
| Put an MCP server in Muya's gateway (remote https or local command) so every agent can use it | `mcp_add_server` — a credential is a vault secret NAME + `sendAs` (`bearer`, `header:<Name>`, `query:<param>`), never a value; then `mcp_update_server` / `mcp_list_servers` / `mcp_remove_server` |
| Add a model server (company proxy, OpenAI/Anthropic-compatible) for Muya's background agents, or see which models exist | `model_provider_propose` (waits for the operator, never a key) / `background_agent_models` |
| Put a plan/PRD on the operator's Kanban board | `track_plan` |
| Run a Claude prompt on a timer (daily / weekdays / every N min), or check how a scheduled one went | `schedules_list` → `schedule_create` / `schedule_history` |

## SSH group

### First, check the connection type — it changes which tool you should use

`ssh_list_servers` returns a `connectionType` per server — either `"direct"` or `"psmp"`.
**If it is `"psmp"` (a CyberArk-proxied server), the tool choice is different from a direct
server** — read this before running anything:

- **On a PSMP server, prefer `ssh_session_open` / `ssh_session_exec` / `ssh_session_close`**,
  even for what looks like a one-off command, and especially for anything that will take
  more than one step. Reason: **PSMP binds one audited session per connection, and every new
  connection re-runs the whole authentication — including an OTP or a RADIUS push the human
  has to physically approve.** A loop of `ssh_run` calls against PSMP is not just slower; it
  spams the operator's phone with an approval prompt per command, and is the single most
  common way to make Muya's SSH feel broken.
  - Open the session **once** at the start of the work, run everything through
    `ssh_session_exec`, and `ssh_session_close` at the end — one login, one OTP/push, and
    shell state (`cd`, env vars, `sudo`) persists between commands as a bonus.
  - If you genuinely only have a fixed set of independent commands and no follow-ups,
    `ssh_run(commands: [...])` is the acceptable middle ground — it runs them over ONE
    connection (one OTP), unlike N separate `ssh_run` calls.
  - **Never** loop `ssh_run(command: ...)` per command against PSMP.
- **On a direct (non-PSMP) server**, the default is the simpler `ssh_run(alias, command)`;
  reach for a persistent session only when commands must share shell state or the
  back-and-forth is long.
- **Always `ssh_session_close` when done** — it is not automatic, and on PSMP an abandoned
  session holds an audited connection open.
- **PSMP + 2FA**: `ssh_run`/`ssh_scp` refuse (never guess) if PSMP shows a 2FA/OTP/RADIUS
  challenge — switch to `ssh_open` so a human completes it. A timeout with no prompt at
  all on a PSMP server usually means an out-of-band RADIUS push is pending approval.
- `ssh_open` is for a human-watched interactive tab (you get no output back — use
  `ssh_send` for keystrokes, `ssh_run` if you need to read the result yourself).
- Credentials are never exposed to you at any point in this group — Muya resolves and
  injects them server-side.

## Session-messaging group (list_sessions / read_session / send_to_session)

- `list_sessions` returns Muya's **authoritative names**, with each session's `id`, `cwd`,
  `kind`, `status`, `waitingFor` and `isCurrent`. Read the TOON table using its column header.
  A non-null `waitingFor` explains what blocks the session, for example a permission prompt.
- Use `set_reply_format` with `format: "toon"` or `"json"` to change the saved reply format. It applies on the next call. A process environment override takes priority.
- Read Muya's schema-less tool results from the MCP text blocks. Results use TOON tables for
  lists or compact JSON. In a schedules table, `jobsJsonColumns` identifies columns whose
  cells contain compact JSON for nested schedule or run data.
- `send_to_session`/`read_session`/`close_session` resolve `target` the same way: exact id
  → exact name → unique substring. **On an ambiguous match you get candidates back — ask
  the operator which one, never guess.**
- `send_to_session` has **three delivery modes and picking the wrong one breaks things**:
  | `deliver` | What it does | Use for |
  |---|---|---|
  | `"auto"` (default) | Hands you the canonical name; YOU then call the native `SendMessage` tool yourself | Normal messages — doesn't interrupt the target's running work |
  | `"muya"` | Muya types `[message from X via Muya] <text>` into the target's terminal | Fallback when `SendMessage` isn't available to you |
  | `"keys"` | Muya types `text` into the terminal **verbatim, no wrapping** | Answering a prompt/menu the target is stuck on (`waitingFor` is set) |

  **Never use `"muya"` to answer a prompt** — the wrapping text gets typed into the menu
  itself and breaks it. For `"keys"`, pass exactly what a human would type, e.g. `"1\n"`
  or `"y\n"`.
- `read_session` is read-only and has no native equivalent — use it to check on a session
  before deciding whether messaging it is even necessary.

## compact_session / usage

- `compact_session(target, instructions?)` types `/compact [instructions]` + Enter into another
  **Claude** session. Refused (with the reason) when the target is working, stuck on a prompt
  (`waitingFor`), an opencode session, or YOU. Works on any local Claude session, not only ones you
  opened. Fire-and-forget: poll `list_sessions` until it goes working → idle before sending more work.
  `instructions` is one line, max 500 chars (newlines/control chars are stripped).
- `usage(target?)` returns the 5-hour / 7-day (and spend) limit windows: `usedPercentage` (0-100),
  `resetsAt` (unix secs), `capturedAt`/`ageSeconds`. Limits are per account, so omit `target` for the
  freshest data. It reads the status-line JSON Muya already captures — nothing is typed into any
  session. Errors out (with why) before a session's first API response or on non-subscription accounts.

## open_session / close_session

- `open_session(name, agent?, cwd?, initial_message?, split?, unattended?)` opens a brand-new local Claude session as a
  Muya terminal tab — the local analog of `ssh_open`, but no server/credentials involved.
  It runs `claude --permission-mode auto --name <name>`, the same default as Muya's own
  "+ New Agent" button: a classifier approves safe actions, risky ones still stop and ask.
  So a session you opened can sit waiting on a prompt — check `list_sessions`
  (`waitingFor`) when it seems stuck, and ask the operator before answering a risky one.
- **Unattended by default.** A Claude session you open can't ask the operator questions or
  ask for plan approval (AskUserQuestion/EnterPlanMode/ExitPlanMode are disabled), is told
  nobody is watching, and reports back to YOU with `send_to_session(deliver: "muya")`
  when it finishes or gets stuck — so expect its summary typed into your terminal. Pass
  `unattended: false` only when the operator wants to drive the new session themselves.
- **Following it is your job, not the operator's.** If no report arrives, check it with
  `read_session` / `list_sessions` (`waitingFor`), unblock it with `send_to_session`, and
  `close_session` it when its work is done.
- Pass `split: true` to open it as a split pane next to YOUR OWN terminal (side by side,
  same split group) instead of a separate tab — use it when the operator wants to watch
  both sessions at once. It falls back to a normal tab if your terminal can't be found
  or its group already has 8 panes.
- **Give it `initial_message` instead of opening-then-`send_to_session`-immediately** — a
  freshly opened session isn't reliably discoverable by name for a few seconds, but
  `initial_message` is handed to it directly on launch and always lands.
- **For any FOLLOW-UP message, use `send_to_session(target: name, deliver: "muya")`** —
  not `"auto"`. Claude Code's own `SendMessage` can hold a message to another session
  for the operator's approval — `deliver:"muya"` types it straight into the terminal and
  is the only way to guarantee unattended delivery here.
- `close_session(target)` — **you may only close a session you yourself opened with
  `open_session`.** Closing the operator's own main session, or one they opened by hand
  ("+ New Agent"), is refused. Always close a session you opened once you're done with it.
- A first-time-seen `cwd` would normally show claude's own "is this folder trusted?"
  prompt — `open_session` auto-accepts it (Muya's workspaces are the operator's own
  trusted directories), so you don't need to do anything about that.

## Skills, agents, hooks and plugins installed on this Mac

- `search_resources(query, kind?, provider?)` finds them, also those installed for another CLI. `read_resource(id)` shows one.
- `load_resources(skill_ids, profile_id?)` loads up to five skills and an agent profile for the task at hand. Files a skill
  refers to come with `read_resource(load_id, relative_path)`.

## Background agents (start / read / send_to / stop, native Muya app only)

- `start_background_agent(name, task, cwd, role?, engine?, model?, projectRules?, tools?)` starts an agent without a tab. It sees only
  `task` and the folder: none of this conversation, your MCP servers, skills or settings. Write the context, the paths
  and the result you expect into `task`.
- `role` picks a ready-made agent with its own instructions, engine and model; leave `engine` and `model` out unless the
  operator wants a certain one. A `note` says when it runs on its second engine.
  - `planner`: a plan in small steps, changes nothing. `worker`: does one described task.
  - `verifier`: runs the checks and answers PASS / FAIL per point. Give it the original task, not your summary of it.
  - `recheck`: an independent look for mistakes, changes nothing. Tell it where the change is, not what you think of it.
  - For work that matters: `worker`, then `verifier`, then `recheck`. Small jobs need none of this. They cannot start each
    other; you pass results on. "files changed while it was only checking" means a verifier touched tracked files: look.
- `tools` attaches Muya tools: groups `ssh`, `secrets`, `mcp` (the servers connected to Muya), `skills`, `sessions`, `operations`,
  `schedules`, `bridge`, `misc`; `all`; or single names such as `ssh_run`. Attach what the task needs, not `all`: each tool costs
  the agent tokens in every request. They run outside its sandbox. `planner` and `recheck` get only the ones that read.
  When its answer names a tool it lacks, attach it with `send_to_background_agent(target, text, tools)` while it is idle or
  closed: it goes on with its conversation.
- `engine`: `claude` (default) or `pi` (the operator's ChatGPT plan, other sign-ins set up in Pi, or their model
  providers). If `pi` is refused because it is not installed or not signed in, tell the operator to set it up on Muya's
  Agents page; you cannot do it for them.
- `model`: leave it out unless the user asked for a certain model or the task clearly needs one. Then call
  `background_agent_models` and take a name from it, exactly as listed; prefer an alias, which follows new versions.
  Never take a model name from memory or from an example: names go out of date.
  - `background_agent_models(engine?)` gives per engine the names as `model` takes them (Claude Code's aliases with the
    full id behind each; Pi's `provider/model`), the default, and the operator's providers. An engine that cannot answer
    says why. Claude Code's list is not complete: a full id it does not list is started too, with a `note`.
  - A Claude model that is refused leaves the agent `failed`; its `error` names valid ones. A Pi model whose provider has
    no sign-in or key is refused at the start.
- It works without asking: `claude` with permission checks bypassed, `pi` with a shell that writes only in `cwd` and has
  no network; a command that needs more becomes a question to the operator (`waiting`). Hand over only what you would do yourself, and name what it must not touch.
- `read_background_agents(target, waitSeconds)` waits up to 50 seconds. `idle` = the turn is over, read `lastReply`.
  `waiting` = the operator must answer a permission question. You cannot answer it: say so and go on with other work.
- `send_to_background_agent` reaches it while it works (read at its next step) and reopens a closed one with its memory.
- Check the result yourself, then `stop_background_agent(target, close: true)`. An idle agent keeps a process open.
- An error about a used-up plan does not pass by retrying. Report it with the reset time if you know it.
- Use `open_session` instead when the operator wants to watch or take over the work in a tab.

## list_terminals / open_terminal / send_terminal / broadcast (native Muya app only)

- `list_terminals()` lists EVERY terminal tab (read-only, no arguments): `id`, `name`, `kind` (`shell` | `claude` |
  `codex` | `opencode`), `cwd`, `waitingFor`, `isCurrent` (the tab you run in) and `claudeSession` (matches a
  `list_sessions` id). `list_sessions` shows Claude sessions only, so a tab where `opencode` or `codex` was started
  by hand is found here; then `send_terminal(target: <id or name>)` types into it and
  `read_session(target: "shell:<id>")` reads its screen.
- `open_terminal({name?, cwd?, command?})` opens a plain **shell** tab (not Claude) and optionally runs a first
  command. Returns `{id, name}`; names are unique, default `terminal-N`. Use `open_session` for a Claude session.
- `send_terminal({target, command, enter?=true})` pastes the text into ONE tab and presses Enter. `target` is a tab
  name or id (also a Claude session's name or id). It is raw text — not `send_to_session`'s tagged chat message.
  Ambiguous name → you get candidates back, ask, never guess. `enter:false` types without running.
- `broadcast({command|text, kind?, deliver?})` does the same to every matching tab and returns one row per tab
  (`sent` / `skipped` / `failed`). `kind` = `all` (default) | `claude` | `shell`. `deliver:"muya"` sends a chat
  message to Claude sessions only. Your own session is always skipped.
- **A tab waiting on a permission prompt is refused / skipped** — Enter there would answer the prompt. Answer one
  on purpose with `send_to_session(deliver:"keys")`; `include_waiting:true` overrides, think twice.
- Limits: 16 KiB per call, 64 tabs per broadcast. These tools type into tabs the operator may be using; prefer
  `open_terminal` for your own work and keep `broadcast` for things that really concern every tab.
- The Tauri build answers "terminal tools need the native Muya app".

## Secrets & operations group

- `list_secrets` / `add_secret` / `update_secret` — you may add, rename, change the value of, regroup
  (`group`, shown as cards in the Password Store) and re-describe **any** secret, the operator's included.
  You never see a value: `get_secret` returns the placeholder `{{muya-secret:name}}`, and Muya redacts
  values from anything that comes back to you.
- A placeholder is substituted only (a) into a terminal at a password prompt with echo off, for a
  configured SSH server, (b) into a session of a server that uses that secret (`ssh_send`,
  `ssh_session_exec`), or (c) into the `env`/`stdin` of `run_with_secrets`. Never into a shell line or a
  command line: `ssh_run` refuses placeholders.
- `run_with_secrets(command: [program, args…], cwd, env: {VAR: "{{muya-secret:name}}"}, stdin?, timeout?)`
  runs a program on this Mac with the secret in its environment only. `command` is an argv array (no shell
  string; placeholders in it are refused because `ps` shows arguments). Output comes back with every secret
  value redacted (raw, JSON, base64, hex, URL-encoded); each run is audit-logged by command and secret names.
  From a session shell use `muyactl secret exec --env VAR=name -- <cmd...>` (same path).
  Example: `command: ["sh","-c","curl -sS -H \"Authorization: Bearer $API_KEY\" https://host/path"], env: {API_KEY: "{{muya-secret:name}}"}`.
- `http_request(method?, url, headers?, body?, timeout?)` makes one HTTP call from the daemon. `url`, header values
  and `body` may contain `{{muya-secret:name}}`; the response status/headers/body come back redacted. https only
  (http for localhost), no redirects, audit-logged without values. Use it for REST APIs instead of curl.
- Servers: `ssh_add_server` / `ssh_update_server` / `ssh_remove_server` work on any entry with a `group`
  like the Servers page; any secret may be a server's credential, and credential-to-host changes are audit-logged.
- Prefer `run_operation` over `get_secret` when you just need to *use* a credential (e.g.
  an operator-pinned `aws`/`kubectl`/`git` command) — it injects the secret without ever
  exposing the value to you. `get_secret` never hands you the value, only the placeholder
  `{{muya-secret:name}}`; Muya substitutes it on its own surfaces:
  - call an API with the key: `http_request` with the placeholder in a header;
  - write a key file you must not read: `run_with_secrets` with the placeholder in `env` (or `stdin`), e.g.
    `command: ["sh","-c","umask 177; printf %s \"$KEY\" > \"$HOME/.config/<tool>/key\""], env: {KEY: "{{muya-secret:name}}"}`;
  - run a tool that needs it in its environment: `run_with_secrets`, or `muyactl secret exec` from a session shell.
  Your OWN tools (Bash, Write, a shell line you type, a curl you run yourself) never substitute a placeholder:
  the literal `{{muya-secret:name}}` text lands in the file or request. If the store is locked, ask the operator
  to unlock it in the Password Store tab; it locks itself after 15 minutes idle.
- `run_operation` arguments are policed by a fail-closed allow-list — pass flag values as
  `--flag=value`; unlisted flags/operands are rejected before the fixed program ever runs.

## MCP servers in the gateway (mcp_add_server / mcp_update_server / mcp_list_servers / mcp_remove_server)

Use these when the operator wants an MCP server (Tavily, a database, a local tool) available to every agent through
Muya's gateway (`search_tools` / `run_tool`). Check `mcp_list_servers` first.

- `mcp_add_server(name, url | program[, args, env, secret, sendAs])` — `url` is a remote https server; `program` (+
  `args`) a local one, run in Muya's sandbox (you cannot loosen it). The name becomes the tool prefix: `name.tool`.
- **You never pass a credential value.** Name an existing vault secret (`list_secrets`) in `secret` and say how to
  send it in `sendAs`: `bearer`, `header:<Name>` or `query:<param>` (`tavilyApiKey`, `apiKey`, `api_key`, `key`,
  `token`, `access_token`, `accessKey`). Example for Tavily: `url: "https://mcp.tavily.com/mcp/"`,
  `secret: "tavily"`, `sendAs: "query:tavilyApiKey"`. A local server takes `env: {VAR: "<secret name>"}`. If the
  secret is not in the vault yet, ask the operator to add it in Muya's Password Store (or `add_secret`, which asks).
- **A new server is PENDING.** Nothing connects, starts or sends a credential, and none of its tools is offered, until
  the operator approves it in Muya > Settings > MCP (one click; Reject deletes it). The operator is notified and sees
  the host or program, the vault secret name and how it is sent. Tell the operator it waits, then check
  `mcp_list_servers` (`pendingApproval`). You cannot turn a pending server on; refused for an agent: a host that is
  loopback, private or link-local, and a name that exists in any letter case.
- `mcp_update_server(name, …)` changes only what you give: `url` / `program` / `args` / `env` / the credential /
  `enabled`. Changing `url` / `program` / `args` / `env` / the credential switches the server off and back to
  pending: the operator approves it again. You may set `enabled: false`, never `true` on a pending server.
  No rename: remove and add again.
- `mcp_remove_server(name)` removes servers **you or another agent added**. Servers the operator added are refused for
  update and remove, and `mcp_list_servers` shows them by name only: the operator manages those in Settings > MCP.
- All four need a verified Muya agent session or tab (Claude, Codex, opencode); every add, edit and removal is audited.

## Model providers for background agents (model_provider_propose / background_agent_models)

Use these when the operator wants Muya's background agents to use a model server, for example "add our proxy to
Muya" or "use the model you are using for Muya's agents too". Check `background_agent_models` first.

- `model_provider_propose(name, api, url, models, auth?, headerNames?, note?)` — `api` is `openai-completions`,
  `openai-responses` or `anthropic-messages`; `url` is the base address; `models` is `[{id, contextWindow?,
  maxTokens?}]`; `auth` is `bearer` (default), `x-api-key` or `none`; `headerNames` are names only.
- **Never send a key, token or header value**, in any argument. A proposal that holds one is refused and not kept.
  Do not read a key from a config file to pass it on: the operator types it in Muya.
- **It only waits.** Tell the operator to approve it in Muya › Agents › Configuration and enter the key there. Until then
  no agent can be started with it, and Muya contacts nothing. You cannot edit, approve, enable or remove a provider.
- Proposing the same name again replaces your waiting proposal. A name another provider has is refused. At most 3 of
  your proposals and 8 in all wait at once; one that is not reviewed is dropped after 7 days.
- Under `providers`, `background_agent_models` gives the model names as `start_background_agent` takes them
  (`engine: "pi"`, `model`) and each provider's state: `ready` can be used; `pending` waits for approval; `disabled`, `needs_key`, `changed_outside` and
  `locked` need the operator.
- Both need a verified agent in a Muya tab. Background agents cannot use them.

## track_plan

Publishes/updates a PRD card on Muya's Kanban board (writes `docs/prd-<slug>.md` +
progress file in **your current project directory**). Call once with `status: "active"`
when you start a plan, again with the same `title` and `status: "done"` when finished.

## Schedules group

Muya's Schedules page: Claude prompts that run headless (`claude -p`) in a folder on a
timer, with the user's settings, MCP servers and skills — while Muya runs (closing its
window keeps it running), or always when the user turned on "Run when Muya is closed" (a
background service). `schedules_list` says who fires the timers in `runner`: `here`,
`service` (the background service), `other` (another Muya window) or `none`.

- Address a schedule by its `id` or exact name (`schedule_ref`); duplicate names need the id.
- `schedule_create` needs `name`, `prompt`, `folder` (absolute, existing) and `schedule`:
  `{"kind":"interval","minutes":30}` (≥5), `{"kind":"daily","time":"09:00"}`, or
  `{"kind":"weekly","days":[0,1,2,3,4],"time":"09:00"}` (0 = Monday). Daily/weekly can run several times a
  day: add `"extraTimes":["13:00","19:00"]` (at most 6 times in total) instead of cloning the schedule. Defaults: on,
  30 min timeout, `bypass: false` (set `bypass: true` to skip permission prompts; either value is yours to choose), `model` / `effort` (e.g. `opus`, `high`; empty = Claude's default), `chrome: true` (Claude in
  Chrome loaded, so a browser task works like in the user's own sessions).
- **Only create or turn on a schedule when the user asked for it.** With bypass on it runs
  any command, unattended, until turned off. Say what you created (name, timing, folder).
- `schedule_update` takes only the fields to change. `schedule_run_now` returns at once
  (when the background service runs the timers it starts within ~15 s); read the result
  with `schedule_history` (newest first, output capped at 8000 chars).
- `schedule_delete` also deletes the run history and cannot be undone — confirm first.

## search_tools / describe_tool / run_tool (the gateway)

Besides the tools above, the server lists three meta-tools. `search_tools(query, limit?)` finds Muya tools by what they do and
returns ids like `muya.ssh_run` (the first three hits carry their input schema); `describe_tool(id)` returns one tool's description and
schema; `run_tool(id, arguments?)` runs a tool by id and returns exactly what the tool itself returns.

- **A tool that is in your tool list is called directly by its name**, never through `run_tool`. A client's permission rules and hooks
  are keyed on the tool name it sees: a rule for `mcp__muya-mcp__get_secret` does not fire for a call made through
  `mcp__muya-mcp__run_tool`, and an allow rule for `mcp__muya-mcp__run_tool` allows every Muya tool. Operators who write permission rules
  should cover `mcp__muya-mcp__run_tool` too. Use `run_tool` only for a tool that is not listed (the operator can switch to Compact on the MCP Gateway card on Muya's MCP page (the MCP item in the rail), which lists only 7 tools).
- `run_tool` argument mistakes are the tool's own: `arguments` (not `args`) holds the tool's arguments; a missing required key gives the
  tool's own error text.
- Calls of the three meta-tools are recorded (tool name, outcome, duration, argument names and sizes, never values) in `~/.claude/muya-audit/`; direct calls are not.

## General principles across all of this

- **Never guess an ambiguous target** — every fuzzy-resolution tool here (`send_to_session`,
  `read_session`, `close_session`) returns candidates instead of picking one; ask the
  operator.
- **Secrets are never exposed to you** — `get_secret` returns only a placeholder, and every
  tool in this surface (SSH, operations, `http_request`, `run_with_secrets`) injects the real value
  without revealing it. Use the placeholder through those tools; your own Bash/Write cannot resolve it.
- **Ownership is checked, not assumed** — you can `ssh_send`/`close_session` only sessions
  you yourself opened; the operator's own sessions and manually-opened tabs are off-limits.
