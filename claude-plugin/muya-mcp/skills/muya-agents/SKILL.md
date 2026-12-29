---
name: muya-agents
description: Explains how to hand work to Muya's background agents and crews with muya_agent, and when to do so instead of starting a subagent of your own. Covers the ready-made roles (planner, worker, verifier, recheck), the crews (Developer, Daily jobs, Video), writing a new crew, attaching Muya tools, reading results and answering questions. Use before starting a subagent when the muya-mcp server is connected, for long or unattended work, for work on another engine (Claude or Pi), or when the user says "make me a crew", "do it in the background", "arka planda yap" or "ekip kur".
---

# Muya's agents and crews

They run in Muya, not in your session: no tab opens, they go on when your session ends, and the user sees them on Muya's Agents page.

## Which one

| The work | Use |
|---|---|
| A short lookup, a small edit, something you need in the next step | Do it yourself, or your own subagent |
| One self-contained task that is long, or needs another engine | `muya_agent(task, cwd, role?)` |
| Must be planned, done and checked without anyone watching | `muya_agent(task, cwd, crew: "Developer")`, or another crew |
| The user wants to watch or take over | `open_session` |
| "Make me a crew / team that ..." | `list_crews(guide: true)`, then `save_crew` |

Each agent uses up the user's plan, and a crew starts several: do not use one for a job you finish in a few steps.
`muya_agent` starts either kind. It is the same as `start_background_agent` and `run_crew`, and what follows holds for both.
A tool that is not in your tool list runs with `run_tool(id: "muya.<tool>", arguments)`.

## Do not wait for it

Start it and go on with your own work, or end your turn. Do not poll. When the work stops or needs someone, one line comes into this
session, whether Claude, Codex or OpenCode runs in the tab: `[Muya] Background agent "<name>" (<id>) finished. Read it with read_background_agents.`
It comes as a message of its own, or before the answer of the next Muya tool you call. It holds no result: read that.
`notify: false` on `start_background_agent` turns it off. When the answer says `notify: false` with a reason, this session is in no
Muya tab and gets no line: look now and then, or use `waitSeconds` when nothing else is left to do.

## Give it the tools it needs

An agent has file and shell tools and can inherit the operator's default MCP and skills groups. Leave `tools` out to use those defaults, use `[]` to attach no groups, or name the tools the task needs. An explicit list replaces the defaults; a `secrets` list prevents defaults. The start reply says what was attached.

| The task touches | `tools` |
|---|---|
| A connected system: tickets, mail, monitoring, a database behind an MCP server | `["mcp"]` |
| Commands on a server | `["ssh"]` |
| A stored key | `["secrets"]`, or better `secrets: ["<entry>"]` for exactly the entries it may use |
| Only files in the folder, with no Muya tool groups | `[]` |

It sees the servers connected to **Muya's gateway** (`mcp_list_servers`), not those of your own client. A server that only you have is
out of its reach: read what it needs yourself and write it into the task.

An agent that lacks a group can ask for it itself (`request_tools`, at most three times). The operator answers in Muya and the
agent goes on by itself, so give the tools you know it needs at the start: a question waits for a person.

```
muya_agent(
  task: "Find the open tickets of the project HARBOR that mention 'login' in the ticket system connected to Muya. Write number, title and state into tickets.md in this folder. Change nothing in the ticket system. If you cannot reach it, say what is missing.",
  cwd: "/path/to/project",
  role: "worker",
  tools: ["mcp"])
```

## One agent

- `start_background_agent(name, task, cwd, role?, engine?, model?, projectRules?, tools?, notify?)` starts an agent without a tab. It sees only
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
- `secrets` names the Password Store entries it may use, at most 16. It names them like you do and is not shown the values;
  it can use no other entry, also not through an SSH server or operation. It then has `http_request`, `list_secrets` and
  `model_provider_propose`; attach `run_with_secrets` by name if it needs one in a program. Not together with `all`, `secrets`,
  `sessions` or `schedules`. An agent decides where it sends an entry, so give only what it may use freely.
  `run_crew(secrets)` gives them to the members that may change files. They end with the agent or run, after a day, and
  when Muya restarts: hand them on again with `send_to_background_agent(target, text, secrets)`.
- `engine`: `claude` (default) or `pi` (the operator's ChatGPT plan, other sign-ins set up in Pi, or their model
  providers). If `pi` is refused because it is not installed or not signed in, tell the operator to set it up on Muya's
  Agents page; you cannot do it for them.
- `model`: leave it out unless the user asked for a certain model or the task clearly needs one. Then call
  `background_agent_models` and take a name from it, exactly as listed; prefer an alias, which follows new versions.
  Never take a model name from memory or from an example: names go out of date. This holds for crew members too.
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

## Crews

A crew is a saved team of background agents with steps in order. Muya itself, not a model, leads a run: it keeps the todo, starts
what can start, accepts an item only with evidence for each of its conditions, sends back what a check fails, and stops after a set number of tries.

- `list_crews()` shows them. Built in: Developer, Daily jobs, Video. `list_crews(name)` gives one whole definition.
- "Make me a crew that ...": read `list_crews(guide: true)`, write the smallest crew that does it, `save_crew(crew)`. A refusal says
  what is wrong; correct it and save again. The same name changes a crew only if this session saved it; anything else needs a new name, or the user changes it on the Agents page. Tell the user who is in it and in which order.
- `run_crew(name, goal, cwd, only?, projectRules?, tools?)`: the crew sees only `goal` and the folder. Omit `tools` for each member's saved choice or the operator's defaults when no choice is saved. An explicit list overrides the choices for the run. Write what must be true at the end, with
  paths and limits, no secrets. It changes files without asking, so leave that folder alone until it ends. `only: ["review", "test"]`
  runs just those steps, for example a check of work you did yourself.
- `read_crew_run(run, waitSeconds)`: `running`; `waiting` = a plan is used up and it goes on by itself, so do not start it again;
  `needsYou` = a question or an item without tries left; `done`; `stopped`.
- `continue_crew_run(run, item?, text)` answers the question or says what to do differently. Answer only what you know, else ask the user.
  If the same item fails again, change the goal or the crew instead of repeating.
- For one task, `start_background_agent` is cheaper than a crew.
