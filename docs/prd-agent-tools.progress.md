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
