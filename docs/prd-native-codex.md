# Codex support in Muya Native

Codex should be selectable anywhere Muya chooses a provider for a new agent or a scheduled prompt. Existing settings, schedules and callers continue to use Claude unless they select Codex.

| Surface | Expected behavior |
| --- | --- |
| New agent | Discover the installed CLI, open its terminal, accept an initial prompt and file mentions, offer its approval modes, managed worktree and agent command center when available. |
| Control and Sessions | Identify a Codex terminal, send prompts, present Codex slash commands, list resumable Codex conversations, resume and fork an explicitly known conversation, and allow MCP callers to open Codex terminals. |
| Schedules | Run the selected provider headlessly and report its response, its failure, or its timeout. Keep Claude's browser option on Claude jobs. |
| Resources | Make Codex's own MCP registration available through Muya's resource installation workflow. |

Use Codex's documented interactive, resume, fork, app-server, MCP and exec interfaces. A Claude permission setting must never silently change a Codex sandbox or approval policy. Claude-specific extensions such as Channels and statusLine require their own provider's capabilities.

Live checks use the desktop app and private test services. Verify launching, the recorded provider, safe command construction, scheduled execution and stable file selection without touching the installed Muya.
