# prd-review round 3 — docs/prd-resources-inventory.md
fable subagents · CHANGES REQUESTED · 88 · all round-2 items resolved.

## P0
- R3-1 D21/AC40 — `list_mcps` (codex.rs:215) first calls `usable()`, which probes `codex app-server --help` with an unbounded `.output()` (codex.rs:52-57) behind a process-lifetime OnceLock; a hanging shim hangs before D21's timeout. usable() is shared with request, install_mcp, schedules, restore. Fix: bound the probe (4 s + kill_group) and re-derive the 6 s, or define the shim precisely; run each AC40 half in its own muyad; pin shim per-subcommand behaviour for AC25/AC29.
- R3-2 §5 Page models/§2.3/AC26 — "file-backed row loads file text through existing detail path" = select(key:)→openFile(key) (ResourcesPage.swift:264-274), app-side read up to 512 KiB; a hook-handler row's only path is settings.json/hooks.json → shows the env block. Fix: file-backed = skill file, agent .md, command .md, unreferenced hook script only; handler/MCP/plugin rows show fields with no file read; define key→path mapping; extend AC22; AC26 "selecting every row leaves `file=` free of sentinels".
- R3-DA1 skillOverrides — of 18 real `off` entries, 6 name files only in ~/.claude/commands (rule covers kind skill only), 12 are `anthropic-skills:<name>` keys matching no row → 0 disabled. Fix: apply ladder to command rows by name (same-name skill wins), match namespaced keys to namespaced rows, ignore unmatched; rebuild AC34 fixture as 6 commands + 12 namespaced.
- R3-DA2 unreached sources — ~/.claude/plugins/synced/ (4 manifests, 9 SKILL.md; 2 names absent from installed_plugins.json; vendor plugins/loading page: synced plugins load as `<name>@synced` with no install record, disabled by `"<name>@synced": false`); ~/.claude/skills/synced/<bucket>/<name>/SKILL.md ×13 loaded as `anthropic-skills:*` (observed, undocumented) → 0 rows. Fix: sources `claude:plugins:synced` (id <name>@synced, default on, enabledPlugins ladder) + synced-skills source, or declare Out with AS + visible source status row.

## P1
- D12 legacy reduction must apply D20 rule 1 (skip NAME=value) before taking the token; unparseable URL → empty; AC19 + MCP `K=<sentinel>` case in AC10/AC26.
- State precedence when several apply: one ordered line (e.g. blocked > disabled > overridden > pending > unknown > active) + combined case in AC5.
- Define `generation`: bump rule (Refresh with unchanged content bumps; zero-source revalidation doesn't), persisted in cache.
- Login-shell lookup (agents.rs:151-153) unbounded .output() on scan thread → put under CLI timeout + group kill; CLI-source fingerprint = config.toml stats + binary stat + .codex presence; retry rule for non-ok source with unchanged fingerprint.
- catalog-unreadable fires every scan here: 3 plugins from a marketplace only in known_marketplaces_claudeai.json (no installLocation) → warn only when an unnamed plugin needs the default; add that file to §10.
- AS19 stale: skills docs say project skills/commands load from every parent dir up to repo root; pushed roots are raw tab cwds → walk ancestors' .claude/{skills,commands} to git root, or per-root status code when root isn't a git root.
- installed_plugins.json plugins.<id> is an array: one row per (id, scope, project path); AC36 case.
- plugins-reference rules not modelled (marketplace entry as manifest when plugin.json absent / appends components; root SKILL.md plugin; commands object map; skills "."; project-scope plugin MCP per-server approval) → read entry or one AS + diagnostic.
- Command in subfolder name = `<dir>:<stem>`, assert in AC6.
- §10 measurement lines: skillOverrides composition; claude.ai marketplace file.
## P2
- AS10 read list add transport.command (codex.rs:237). §2 Out: fs.rs:1434 supports only ~/.claude/.mcp.json — reword/cite. D21 options table or "only N exist because". AC32 give extraction+diff command. AC23/AC24 put a fixture→expected-count table in the PRD.
