---
status: active
prd: prd-agent-tools.md
---
# Progress

- `muya-core/src/background/tools.rs`: groups, what each broker request belongs to, the check. `Manager::guest` finds the caller,
  `Manager::attach` adds tools. `broker.rs` checks before anything else is done with a request.
- `muya-ssh-mcp --agent` asks the broker which tools it has and lists only those. No answer means none.
- Claude gets the server through `--mcp-config` next to `--strict-mcp-config`. Pi reads `mcp.json` in Muya's own Pi folder.
- `muya-core/src/inventory/skills.rs`: the extension. YAML heads are read with `serde-saphyr` (pure Rust, no advisories).

Found on the way:
- Pi 1.11.0 drops MCP tools that `--tools` does not name, although its help says it keeps them. `mcp__muya__*` is named.
- `--no-extensions` also switches off Pi's own MCP client. It is left out only when tools are attached; `--no-approve` keeps a project's
  extensions and servers out (tested with both planted).
- Claude Code 2.1.358 holds code for the Skills extension but did not call `skills/list` in a trial with both handshakes. So the three
  tools are what works today, and the extension waits for clients that announce it.

Second review (11 findings, all fixed):
- Processes that detach from an agent are recognised by their coalition (`background/lineage.rs`). The original parent's number is not
  enough: exec after adoption resets it.
- `subscribe` is refused for background agents. Skill files named like keys are not served, and secrets of the Password Store in them are
  masked, or the file refused where a digest was given.
- Pi's folder check knows `.claude*` and folders that sign-ins are linked into.
- A message to `background:<id>` through `send_to_session` reaches the agent. Sessions it opens and answers from other Macs are not
  promised to it, and it does not take a paired Mac away from the operator's session.
- A malformed `tools` is an error; a name is resolved once per call.

## 5.0.27: agents find Muya's agents by themselves

- `inventory/own.rs`: Muya's guides (`muya:skill:muya-agents`, `muya:skill:muya-mcp`) come from the server through the same two tools and the Skills
  extension. A client with Muya's plugin does not get them twice; a background agent gets only `muya-mcp`.
- `muya_agent` is one door to `run_crew` and `start_background_agent`; the intro text of the server names it before the client's own subagents.
  The server keeps the name `muya-mcp`: permission rules and hooks of users name it.
- `background::tell`: the owner session gets a channel event when its agent finished or failed, or its crew run is done or needs an answer. Not when it is
  waiting in a read. Only Claude sessions that Muya started listen; nothing is typed into Codex or OpenCode, because that could end up in a half-written prompt.
- Restored tabs and "Create with Claude" use `agents::claude_usable()`. `bin_via_login_shell` first looks where an interactive shell would, since version
  managers set PATH in `.zshrc`.
- Asked without naming Muya, the real Claude, Codex and OpenCode each started a crew for a team task and nothing for a small question
  (`live_the_real_*_finds_muyas_agents`).
