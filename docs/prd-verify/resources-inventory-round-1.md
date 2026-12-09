# prd-review round 1 — docs/prd-resources-inventory.md

Reviewed by: fable subagents (structure/discipline/vibe + 2 devil's-advocate) · session model: Opus 5.5
Decision: CHANGES REQUESTED · AI-readiness 58/100

## P0 (fingerprint)
- P0-1 §6/§7/AC6 — "existing TOML reader" does not exist (no `toml` in native/Cargo.lock; codex.rs only shells out). New dependency contradicts the gate.
- P0-2 §5/D5/AS7/AC13 — workspace roots are NOT persisted: muya-core workspace_roots.rs is an in-memory static (deliberately de-persisted 2026-09-30); WorkspaceRootsLogic.roots is a pure function of live tabs.
- P0-3 security — feeding auto-tracked roots into workspace.set_roots permanently widens the ssh_scp guard (broker.rs:4308) and git guard (rpc_git.rs:179); classic App.tsx:645-648 refuses this on purpose.
- P0-4 §2/AC3/AC4/AC5 — managed sources missed: /Library/Application Support/ClaudeCode/managed-settings.json (enabledPlugins), managed-settings.d/*.json (hooks), installed_plugins.json scope `managed`; managed-mcp.json absent here.
- P0-5 AC3/§1/AS10 — plugin cache holds multiple stale version dirs (64 dirs / 32 installed; 41 .mcp.json in 11 plugins); only installed_plugins.json installPath is authoritative; 5-6 plugin.json declare mcpServers inline; hooks can be inline.
- P0-6 rescan storm — ~/.claude.json (~344 KB) is rewritten by atomic rename every few seconds; rescan-per-write spawning `codex mcp list` (~1-1.2 s node launcher) per workspace = permanent loop. watcher.rs is recursive, single-instance, unused by muyad.
- P0-7 secrets — D3 lacks rules for `url` (8/11 real servers are url-type; current code copies full URL into `command`), headersHelper, oauth, Codex http_headers/env_http_headers/bearer_token_env_var, hook command strings, parser warning text echoing input; cache file + muyad log not grepped.

## P1 (key)
- MCP state ignores projects.<p>.disabledMcpServers, enabledMcpjsonServers, disabledMcpjsonServers, enableAllProjectMcpServers (unapproved .mcp.json = pending); enabledPlugins has explicit false; precedence managed > local > project > user.
- codex `mcp list --json` honors cwd only for TRUSTED projects (0.144.4); ~1.2 s each; cap concurrency, single-flight, total budget, process-group kill (node grandchild).
- Numbers missing: CLI timeout (codex.rs:96 uses 4 s + kill_group), debounce, min rescan interval, roots cap, scan budget; first-run snapshot needs state never|scanning|ready.
- rpc_resources::call (:83) is a free fn without Muyad handle → dispatch like switchover_host::call(..., &self.muyad) (rpc.rs:873); completion via Muyad::emit_event (lib.rs:849); app uses Store.eventNotification pattern (SchedulesPage) — no polling.
- AC16/AC17 unobservable: app has no `ping` / `ws-roots` debug commands → add as deliverables.
- Hooks: shape hooks.<Event>[].{matcher,hooks[].{type,command,timeout,...}}; non-command types http/mcp_tool/prompt/agent; script extraction rule needed; "unregistered" → "not referenced by any scanned settings/plugin hook", exclude subdirs, .bak/.example.
- Per tool × kind table missing (opencode skills/hooks/plugins, codex agents ~/.codex/agents, skills ~/.agents/skills & .agents/skills, project .codex/hooks.json, config.toml [plugins.*] [hooks.state.*]); opencode: no local config, docs show agents/ plural, opencode.jsonc, .opencode/, `disabled` → fixtures for both generations + "config not found" warning; ~/.claude/commands (22) omitted.
- Format drift: `container-missing` warning when a file parses but expected key absent; stamp tool versions; per-tool installed flag.
- Bounds on directory walks (depth, entries, file size, symlink loop).
- Cache: atomic tmp+rename, single writer during update handoff, path ~/Library/Application Support/MuyaNative/resources-inventory.json mode 0600.
- Off switch (prefs flag) for scanner/watcher.
- AC20 add verify-p7.sh, verify-pages.sh, verify-workspace-scope.sh; new AC for fallback to resources.list; `cargo test <filter>` must show ≥1 test passed; tag ACs into buckets.
- Decisions D1/D4/D7 lack ≥5 refuted options (strongest missed: D4 stat-fingerprint on page open + Refresh, no always-on watcher; D1 short-lived helper process; D7 single global CLI call).
- Evidence: zero external sources; cite code.claude.com/docs/en/{mcp,settings,managed-settings,plugins-reference,hooks}, Codex config docs, opencode.ai/docs/config.
- Auto-track: startCwd only misses `cd repo && claude`; junk roots (/private/var/folders, /tmp, HOME as dotfiles git root, worktrees, missing paths); git-root resolution must be off-main via injected resolver; opencode kind is app-side only.

## Devil's advocate — existential fit
Build it, but not as scoped: split workspace auto-tracking away from ssh_scp/git roots, and re-gate given the new dependency and guard-boundary change.
