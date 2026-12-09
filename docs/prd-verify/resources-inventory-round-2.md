# prd-review round 2 — docs/prd-resources-inventory.md
Reviewed by: fable subagents · Decision: CHANGES REQUESTED · score 80 · round-1 P0s resolved (P0-7 partly).

## P0
- P0-A §2.2/AC2 — `projects.<p>.disabledMcpServers` applies to ANY origin (user/plugin/managed/local), plugin form `plugin:<plugin>:<server>` (per the cited mcp docs page). On this machine 0/4 entries are local. Fix: rootStates[p]=disabled for any origin; AC2 fixtures for user + plugin cases.
- P0-B §2.2/§2.3/AC10/AC26 — basename extraction leaks: `NAME=value ./a.sh` → yields NAME=value; `bash -c "<inline>"` yields inline text; one-string MCP `command` "/bin/x --token <s>" yields args. Fix: skip leading NAME=value tokens; no script for -c/-e; first whitespace token before basename; allow only [A-Za-z0-9._@+-] else empty; 3 new sentinels in AC10 and AC26. Also sentinels in settings `env` and `pluginConfigs`.
- P0-C AC31 vs §2 — verify-p7.sh:18-23,43,50 asserts skills=2 mcps=1 from a fixture whose only MCP is ~/.claude/.mcp.json (excluded) and second skill has only README.md; resources-state reads the page model (DebugP7.swift:37-39); PRD never says how the old page model coexists with the inventory. Decide: keep p.resources fed by resources.list + resources-state unchanged, or list exact verify-p7.sh changes; settle skill rule (any immediate subdir as fs.rs:1034-1044 vs SKILL.md required).
- P0-D AS8/§2.2/AC6 — `skillOverrides` is documented (values off, user-invocable-only, …); user settings here hold 18 entries all `off`. Fix: read skillOverrides on the settings ladder (off → disabled; rootStates when set at project/local); other values active.
- P0-E §2.1/§2.2/D7/AC7/AC8 — Codex CLI MCP rows carry no origin (keys: auth_status, disabled_reason, enabled, name, timeouts, transport); the 1 real server is plugin-provided, config.toml has 0 [mcp_servers.*]. Fix: origin `unknown` when not attributable by header/root diff; Codex plugin state = `installed[].enabled` (codex plugin list --json 0.144.4: top-level installed, available; entry name pluginId enabled installed version marketplaceName marketplaceSource source authPolicy installPolicy — pin these); on CLI missing/timeout keep last-good rows marked stale instead of swapping to header names.

## P1
- Name the managed-dir test redirect env var (e.g. MUYA_TEST_MANAGED_DIR); live script must set it (this machine has real managed content).
- Plugin scope→root: user|managed → all roots; project|local → the root equal to the entry's project path, else All view only.
- Plugins out of the MCP name-override ladder (never `overridden` by bare name); record assumption.
- Source-id → file-set table (all source ids).
- Exact error strings: `Disabled: resources inventory is off`; what MUYA_TEST_NO_INVENTORY=1 makes muyad answer (`unknown method 'resources.inventory'`).
- D14 (JSONC pre-pass) and D12 need ≥5 refuted options or "only N exist because …".
- URL parser: `reqwest::Url` (broker.rs:1443); unparseable → empty urlHost.
- installPath must canonicalize under ~/.claude/plugins/ else `path-escape`; missing installPath dir (3/32 here) → plugin listed with `install-missing`, 0 components; missing plugin.json → default dirs, no warning; installed_plugins.json top-level enabledPlugins: state ignore/merge; unknown file `version` (2 today) → fixed warning code.
- Plugin default state: marketplace entry `defaultEnabled` overrides manifest (plugins-reference); read it or emit `unknown` + assumption. 10/32 plugins rely on default.
- HOME as a pushed root aliases user sources → skip a root-scoped container with the same (dev,inode) as an already-scanned user container; AC case.
- `codex mcp list` likely probes servers (≈1-1.2 s vs 0.11 s plugin list); justify 4 s timeout; last-good rule.
- After muyad restart roots are [] until app pushes: no roots-driven invalidation before first set_roots of the process; 5 s floor = deferred single trailing run.
- Project identity = exact start folder; tab in a repo subfolder gets no project rows → assumption with falsifier or nearest-ancestor key match.
- State resolution is a pure post-pass over all source results, rerun when any source changed; AC case: enabledPlugins flips → component states follow.
- `installed` = `--version` exits 0 within timeout (opencode here is a wrapper on PATH whose target isn't executable); fix §10 measurement line.
- MCP servers declared inline in agent files: add as source or assumption.
- AS5: `hasTrustDialogAccepted` exists per project in ~/.claude.json — reword.
