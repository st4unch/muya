# Mini-PRD: Muya's tools for background agents, and skills over MCP

Operator, 2026-12-24: without Muya's access a background agent is half an agent; the agent that starts it must be able to attach
tools when they are needed; Muya's MCP server should serve skills.

## 1. What it does
- A background agent starts without Muya tools, because every tool costs tokens in every request.
- `tools` in `start_background_agent` and `send_to_background_agent` attaches groups (`ssh`, `secrets`, `mcp`, `skills`, `sessions`,
  `operations`, `schedules`, `bridge`, `misc`), `all`, or single tools. The New agent window has the same choice; the card shows it.
- An agent that lacks a tool names it in its answer. Whoever started it attaches it, and the conversation goes on.
- Skills: the attached tools `search_resources`, `read_resource`, `load_resources` find and load installed skills on every engine.
  A client that supports the MCP Skills extension (SEP-2640) also gets `skills/list`, `skills/get` and `resources/read`.

## 2. Rules
1. The broker decides, not the list the agent sees. It recognises a background agent by its process ancestry, on every request.
   A process that was cut loose from its parents and may stem from an agent is refused.
2. A background agent never starts or reads other background agents.
3. Roles that must not change anything (Planner, Recheck) get only tools that read; a tool of a connected server only if that
   server marks it as reading.
4. Secrets stay hidden: `get_secret` gives a placeholder, as in every session. "Agent may use" on a server still applies.
5. The tools run in Muya, so outside the sandbox of Pi. The tool descriptions and the window say so.
6. Attaching to a working agent is refused: the engines read their tools when they start. An idle one is closed and reopened.
7. The Skills extension is offered only to a client that says it supports it. It lists skills the client does not have itself, never
   those of a project, hidden files or links.

## 3. Not included
- Attaching from the card in the app; the operator picks tools at the start.
- The protocol revision `2026-07-28` (`server/discover`): no client asks for it today, and it would change every session.

- A hard wall around an agent that runs without a sandbox (Claude, or Pi with bypass). It works as the user, so it could have launchd
  or another app start something that Muya does not recognise. The limits stop what an agent does on its own, not a planned attack.

## 4. Acceptance
- [x] AC1 Without tools the engine is not told about the server, and calls that go around the list are refused.
- [x] AC2 Attached later, the agent continues its conversation and sees exactly those tools.
- [x] AC3 `all` holds no background agent tools; Planner with `sessions, secrets` gets the four that read.
- [x] AC4 Real Pi with the scripted model calls an attached tool without a question; a project's own extensions and servers do not run.
- [x] AC5 Real Claude says it lacks the skill tools, gets them, and answers from the skill.
- [x] AC6 The Skills extension lists, describes and serves files with matching digests; paths outside a skill are refused.
- [x] AC7 The window and the card, dark and light (`verify-background-agents.sh`).
