---
status: done
prd: docs/prd-resources-inventory.md
started: 2026-12-09
prd_hash: "2a3ff0a5a7cc86d7451ece9c3905b8dfe0d6dd8ed59f05acceb40367eed848ea"
tier_acknowledged: config
tier_warning_at_runtime: false
worktree: feat/resources-inventory
phases:
  P1-core-scanner:
    acs: [AC1-AC13, AC33-AC37, AC41, AC42, AC44, AC45]
    status: done
    checkpoint: "1c3856f"
    final_commit: "c383569"
    retries: 1
    previous_strategy_hashes: []
  P2-daemon-rpc:
    acs: [AC14-AC21, AC38, AC40, AC43]
    status: in_progress
    checkpoint: "c383569"
    retries: 0
    previous_strategy_hashes: []
    depends_on: [P1-core-scanner]
  P3-app-live:
    acs: [AC22-AC32, AC39]
    status: done
    checkpoint: "61aacad"
    retries: 0
    previous_strategy_hashes: []
    depends_on: [P2-daemon-rpc]
---

## Phase Outputs

### P1-core-scanner ✅ — 2026-12-09
**Changed files:** native/crates/muya-core/src/lib.rs (+mod), native/crates/muya-core/src/inventory/* (new)
**Concrete checks:** 22/22 AC filters ≥1 test 0 failed; muya-core 590 passed 0 failed. Retry 1 strengthened 5 tests (AC2, AC35, AC37, AC44, AC45) that asserted less than the AC text; no impl change.
**Decisions:** D12 resources.list reduction + list_mcps rewire deferred to P2 (owned by AC19/AC40). Resolver has no bare-name candidate (absolute PATH entries cover it; avoids host-tool leak in unit tests).
PRD drafted 2026-12-09 (mini-prd, scope gate: operator override). Next: prd-review, then prd-run.

### P2-daemon-rpc ✅ — 2026-12-09
**Changed files:** muyad/src/inventory_host.rs (new), muyad/src/rpc.rs, muya-core/src/codex.rs (list_mcps only), muya-core/src/fs.rs (D12 command reduction + sanctioned test update), muya-core/src/inventory/tools.rs (run_command split), muyad/tests/inventory_{rpc,proc,legacy,cli_limits}.rs
**Concrete checks:** 11/11 AC filters 1 test 0 failed; workspace 987 passed 0 failed (with CARGO_HOME/RUSTUP_HOME exported — handoff/park/restore test helpers rebuild under a temp HOME and need them).
**Decisions:** inventory host hangs off Rpc via with_inventory; app-only gate in call_as; Muyad::state_dir() for the cache; list_mcps uses Resolver::shared() (separate memo from the scanner's — a Refresh does not clear the legacy list's absent memo; clears after 60 s).

### P3-app-live ✅ — 2026-12-10
**Changed files:** native/app/Sources/Logic/InventoryLogic.swift, native/app/Tests/InventoryTests.swift, native/app/Sources/Resources/{ResourcesPage,ResourcesService,DebugInventory}.swift, native/app/make-inventory-fixtures.py, native/app/verify-resources-inventory.sh
**Concrete checks:** Swift 469 tests 0 failures; verify-resources-inventory.sh 91 PASS exit 0 (rows, workspace, responsive, secrets, revalidate, fallback, status, legacy); workspace cargo 987 passed 0 failed; verify-pages.sh + verify-workspace-scope.sh exit 0; protected files unchanged vs 1c3856f.
**AC31 note:** verify-p7.sh exits 2 on 2 "create" assertions (fake claude logs `--permission-mode` as $1). Identical failure on an app built from BASE 1c3856f with the same daemons → pre-existing, not a regression; script is protected so not edited. Follow-up in tasks/todo.md.
**Verification:** P3 not re-verified by a separate agent (operator asked to limit test token spend); negative control run by the implementer (workspace filter forced true → 6 assertions fail).

## Run summary
All 3 phases done (P1 retry 1, P2 retry 0, P3 retry 0). 45 AC: 44 PASS, AC31 PASS-except-pre-existing verify-p7 failure. Nothing pushed.

## Changes
| Date | File | What changed | AC |
|---|---|---|---|
| 2026-12-09 | docs/prd-resources-inventory.md | PRD written | all |

## Decisions
- Scope gate: operator override 2026-12-09 (mini-prd chosen although jev-prd-check routed spec-first-feature).
- 2026-12-09, prd-review round 1 (CHANGES REQUESTED, 58, P0-1..P0-7) — binding `software-architect` ruling:
  - Scope split: the PRD stays a mini-PRD, narrowed to the read-only inventory. Workspace auto-tracking moved to a
    `spec-first-feature` follow-up (tasks/todo.md) because it decides what enters the ssh_scp / git allowlist and
    needs a persisted store. Intent Lock unchanged apart from a dated note; PRD AS1. Old D5 kept as superseded.
  - D1 scan location: dedicated scan thread in muyad, cache-only replies. Rejected: app main thread (UI freeze),
    app background queue (secret handling in the UI process, no shared cache), inline in the Rpc worker (N callers =
    N scans), helper process (new executable = cross-version argv contract and code-identity entry during in-place
    updates; isolation reached with catch_unwind + bounds), muya-ptyd (blast radius), classic sidecar (second lifecycle).
  - D4 triggers: no watcher. Per-source stat fingerprint on app start / page open / focus / roots change while
    visible, manual Refresh; single-flight, one coalesced follow-up, 5 s floor. Rejected: always-on notify watcher
    (`~/.claude.json` rewritten every few seconds; FSEvents drops), periodic timer (work while nobody looks),
    synchronous scan per call (breaks the 50 ms reply), manual only (silent staleness), kqueue per file (dies on
    atomic rename), rescan on `workspace.set_roots` (couples to the guard call).
  - D7 Codex: `codex mcp list --json` + `codex plugin list --json` (global; MCP per root with `.codex/`), no TOML
    dependency, no value parsing; a header-only scan of `config.toml` gives names for agents / inline hooks and for
    MCP when the CLI is missing; that source is always `partial`. Rejected: `toml` crate (scope gate, not merit),
    hand-written full TOML parser (10-year liability, reads values), single global CLI call (misses trusted project
    servers), CLI per every root (1.2 s × 64 for nothing), `codex app-server` (experimental, long-lived child),
    `mcp get` per server (N+1 spawns).
  - D2 both new methods are app-only. D3 value-free item type, warnings = fixed code + path. D6 two precedence
    ladders, `pending` / `overridden` / `unreferenced`, plugin absent from `enabledPlugins` = manifest default (true).
    D8 `installed_plugins.json` installPath is the only plugin authority. D9 workspaces = pushed roots, read-only.
    D10 cache in the muyad state directory (0600, temp + rename, version). D11 prefs off switch
    `resourcesInventory`. D12 `resources.list` reduces url-type `command` to scheme + host (the fallback path leaked).
  - Numbers: CLI 4 s + group kill, 2 concurrent, 20 s CLI budget, 30 s scan budget, 64 roots, 16 Codex roots,
    walk depth 4 / 2000 entries, 8 MiB file cap, 20 000 items, reply under 50 ms.
  - GO/NO-GO: CONDITIONAL-GO — condition: round 2 reports P0 = 0.
  - State is per (item, root): `state` + `rootStates`; `managed-mcp.json` present = exclusive control (`blocked`);
    allow / deny MCP policy not evaluated, source marked `partial`. D14 string-aware JSONC pre-pass for opencode.
    D15 plugins get a "Plugins" tab, commands share the Skills tab. Tool binaries resolve through the `usable()`
    candidate chain without its process-lifetime cache.
  - ACs renumbered: 32 (13 unit, 8 daemon, 1 app, 7 live, 3 regression). Before the first code change, record
    the base commit id and its `cargo test --workspace` baseline failure list here (AC30, AC32).
- New Rpc methods are additive; `resources.list` reply shape stays untouched (D2); only D12 narrows one value.
- 2026-12-09, prd-review round 2 (CHANGES REQUESTED, 80, P0-A..P0-E) — binding `software-architect` ruling:
  - D16 (P0-C) page models: two models side by side. The legacy model (`ResourcesPage.resources`) stays fed by
    `resources.list` through unchanged code and stays what `resources-state` reports; the inventory is a second
    model. Inventory mode renders inventory rows only, fallback mode the legacy model only. `verify-p7.sh` and
    `DebugP7.swift` are not edited (AC31 now includes an empty diff of both). Rejected: replace the model and
    rewrite the p7 fixture (guard and guarded change together; fallback rots), project the inventory into the legacy
    shape (forces non-vendor rows into the inventory; two feeders of one variable), fold legacy rows into the
    inventory as an extra origin (shows rows no tool loads), run p7 with the inventory off (script edit; default
    mode untested), rebuild `resources.list` on the inventory (empty list during first scan; common-mode failure;
    `tests/p7.rs:312-318` asserts the opposite), retire `resources.list` (breaks old apps and the off switch).
  - D17 skill rule: inventory lists a folder only with a skill file (`SKILL.md`, ASCII case ignored, other spelling
    flagged `skill-file-case`); the any-subfolder rule stays in `resources.list` only. The inventory never lists
    `~/.claude/.mcp.json` / `claude-config/mcp.json`. The live "legacy" step (AC39) asserts both differences.
  - P0-A: `projects.<p>.disabledMcpServers` applies to user, local, plugin (`plugin:<plugin name>:<server>`) and
    managed servers, not to `<root>/.mcp.json` servers (AS23). Plugin servers are outside the by-name ladder.
  - P0-B / D20: a name taken from a command line is the token in program position (MCP, exec-form hook) or, for a
    shell-form hook, the first token naming an existing file; then a character allow-list (`A-Z a-z 0-9 . _ @ + -`,
    1-128, else empty). D12 widened: `resources.list` `command` = first whitespace token.
  - D21: `codex::list_mcps` inside `resources.list` gets the 4 s timeout + group kill (the legacy load runs on
    every page show under D16). D10 cache holds the served snapshot plus per-source raw rows, facts, fingerprints
    and last good rows, so a restart rescans only changed sources.
  - P0-D: `skillOverrides` read on the settings ladder (`off` -> `disabled`, other values `active`, plugin skills
    exempt). AS8 superseded.
  - P0-E / D18: Codex origin by header presence, else `unknown`; plugin state = `installed[].enabled`; a CLI call
    that cannot be completed keeps the last good rows marked `stale` (cached); header names only with no last good.
  - D19: plugin default state = marketplace catalog `defaultEnabled`, then manifest, then true; default false or
    unreadable catalog -> `unknown`. `installPath` and catalog paths must canonicalize under `~/.claude/plugins/`.
  - Other: states resolved in one pure post-pass over all sources; HOME pushed as a root is deduplicated by
    (device, inode); roots are "not yet known" until the first `workspace.set_roots` of the process (observer in
    `call_as`, arm untouched); the 5 s floor defers one trailing run; `installed` = `--version` exits 0;
    `MUYA_TEST_MANAGED_DIR` (test-hooks builds); exact error strings `Disabled: resources inventory is off` and
    `unknown method 'resources.inventory'`; source-id table (PRD §2.1.1); D12 and D14 option tables added.
  - New assumptions AS17-AS23 (agent inline MCP flagged not listed, plugin endpoint duplicates, exact project
    folder identity, `installed_plugins.json` top-level `enabledPlugins` ignored, skill file case, `projectPath`
    field name, `.mcp.json` servers outside `disabledMcpServers`). AS5 reworded.
  - ACs: 40 (18 unit, 10 daemon, 1 app, 8 live, 3 regression); AC33-AC40 appended, none renumbered.
  - Option tables in PRD §6.1 for D12, D14, D16, D17, D18, D19, D20.
  - GO/NO-GO: CONDITIONAL-GO — condition: round 3 reports P0 = 0.
- 2026-12-09, prd-review round 3 (CHANGES REQUESTED, 88, R3-1, R3-2, R3-DA1, R3-DA2) — binding `software-architect` ruling:
  - D22 (R3-1): the shared `codex::usable()` and `agents::bin_via_login_shell` are NOT edited. The scanner and
    `list_mcps` use a new bounded resolver (same candidates, `--version` probe, one 4 s budget per tool, group kill;
    outcomes found / absent / timed-out; a timeout is never remembered). Reason: `usable()` keeps its first outcome
    in a process-lifetime `OnceLock` shared with Codex requests, `install_mcp`, schedules and session restore; a
    limit inside it would store one slow start as "no Codex" until muyad restarts. Rejected: pin the test shim only,
    limit inside `usable()` with the `OnceLock`, three-outcome memory inside `usable()` (right end state, but a
    separate reviewed fix: PRD AS31), path from the inventory snapshot, drop Codex rows, cached rows.
    Both functions join the Protection List; AC32 proves them unchanged by an extraction diff.
  - D23 (R3-DA2): synced plugins and skills are INCLUDED as sources `claude:plugins:synced` (`<name>@synced`) and
    `claude:skills:synced` (`anthropic-skills:<name>`), new origin `synced`. Per bucket `manifest.json` names the
    plugins and skills; a plugin's live folder is `<name>~g<generation>` when `generation` is set, else `<name>`
    (inferred from one observed case, AS26); no other folder is read; an unrecognized layout = status `partial`,
    code `synced-layout-unknown`, rows `unknown`. State: `syncClaudeAiPlugins` / `syncClaudeAiSkills`,
    `enabledPlugins` ladder, required mark, `overridden` by a same-name active installed plugin. Rejected: declare
    out, free walk (stale copies), `claude plugin list`, plugins without skills, newest-folder guess.
  - D24: skills, commands and agents of a root's parent folders are read up to the nearest `.git` entry (32 levels),
    one row per (file, root), diagnostic `from-parent-folder`. Settings, `.mcp.json`, `projects` keys stay
    exact-folder (AS19 narrowed).
  - D25 (R3-2): inventory row key = item `id`; the detail pane opens only the item's `file`, set by the scanner for
    skill, agent, command-with-file and unreferenced hook script rows; handler / MCP / plugin rows show fields.
    New debug command `inv-detail`.
  - D26 (R3-DA1): `skillOverrides` matches skills and command files by exact item name and synced skills by full
    name; unmatched keys ignored; a command with a same-name skill is `overridden`. AC34 fixture = 6 commands + 12
    namespaced keys.
  - D27: `generation` rises on content change, manual Refresh and first scan only; stored in the cache; the event
    is sent exactly when it changes.
  - Also: one state order (blocked, disabled, overridden, pending, unknown, unreferenced, active); D12 skips
    `NAME=value` before taking the token and gives an empty value for an unparseable URL; CLI sources have a
    fingerprint (config files, binary stat, `.codex` presence); incomplete sources (timeout, budget, cli-failed,
    panic, unreadable) are retried by the next revalidation; `catalog-unreadable` only when an unnamed plugin needs
    the default; install records are arrays (one row per record); plugin shapes (root skill file, `skills` ".",
    `commands` object map); command names `<dir>:<stem>`; fixture and expected counts in PRD section 3.1.
  - New assumptions AS24-AS31; AS19 narrowed; AS10 and AS22 updated. New warning codes `synced-layout-unknown`,
    `skills-dir-plugin-not-scanned`; new diagnostics `from-parent-folder`, `marketplace-entry-components`.
  - ACs: 45 (22 unit, 11 daemon, 1 app, 8 live, 3 regression); AC41-AC45 appended, none renumbered.
  - Follow-up outside this PRD (needs an entry in the open-task list): bound `codex::usable()` for its other
    callers as a reviewed fix of its own (PRD AS31, R19).
  - GO/NO-GO: CONDITIONAL-GO — condition: round 4 reports P0 = 0.
- 2026-12-09, prd-review round 4 (main APPROVE 93; devil's advocate P0 = 1, D22 PATH prepend) — binding `software-architect` ruling:
  - P0 fixed (D22 amended): every child started for a tool binary given by absolute path (`--version`, `mcp list`,
    `plugin list`, the claude and opencode probes, the call inside `list_mcps`) gets the binary's folder in front of
    its PATH, the rule of the private `command()` helper (`native/crates/muya-core/src/codex.rs:11-25`). The helper is
    not edited; the new module restates the rule; AC32 diffs the helper too. Verified by measurement: `codex` is a
    `#!/usr/bin/env node` script in a version-manager folder; `--version` exits 127 with the system PATH and 0 with
    its own folder in front.
  - D28 (new, found while verifying the P0): the resolver gets one step that `usable()` lacks, tried last: `command -v`
    in an interactive login shell, bounded and group-killed. Evidence: the running muyad's PATH has 0 version-manager
    entries, the login-shell lookup finds no `codex` (0.04 s, exit 1), the fixed paths do not exist, the interactive
    lookup finds it in 1.3 to 1.5 s. Without it the page would read "Tool not installed" on the measured machine.
    Rejected: assumption only, fixed version-manager list, PATH sent by the app, prefs path key as the answer,
    reading shell start-up files, giving the step to `usable()` in this PRD (belongs to the AS31 fix). Accepted
    difference until that fix: the page can show Codex while Sessions does not (R23, AS32).
  - Resolver bounds: 4 s per tool chain; login-shell lookup and each `--version` cut off after 2 s, later candidates
    still tried; a cut-off step never gives a remembered `absent`; `absent` is remembered 60 s (as
    `native/crates/muya-core/src/opencode.rs:32`), which also lets the legacy list find a tool installed later.
  - D29: a project row is read only when its container lies below its owning folder and its file below the container
    (canonical paths; this also stops a link to `.env` inside the root). Otherwise the row is listed by name only
    (empty `file`, no front matter read, diagnostic `symlink-escape`); user and managed containers unchanged.
    Rejected: follow links, drop linked entries, root-only containment, allow HOME tool folders, refuse all links,
    look into the target first.
  - A cut-off interactive lookup is not repeated for 60 s, so a missing tool costs one full budget per minute at
    most. Unit and daemon criteria run with an injected shell that finds no tool. Status-only codes are never
    entries of `warnings[]`.
  - D23 amended: with several synced buckets the live one is named by exactly one `.bucket-<name>` marker (name only,
    never opened), else `synced-layout-unknown`; observed: 1 zero-byte marker beside the 1 bucket in both folders.
  - D27 amended: the app reloads on every `resources.inventory_changed` event and on every reconnect; comparing
    `generation` is only a saving inside one connection. Options table added.
  - Fixture: base fixture (all counts) and variant S (sentinels, 2 bad files = exactly 2 warnings, a linked agent);
    step table in PRD section 3.1; "revalidate" runs on its own copy, so the manifest check of AC32 holds per step.
    The live `codex` shim sits off PATH with its interpreter beside it and is named by the new test-hooks variable
    `MUYA_TEST_TOOL_CANDIDATES`.
  - Per-root filter is one rule; new item field `pluginScope`; a project- or local-scope plugin carries its project
    path as `root`.
  - Protection list: two more callers of `usable()` named (`agents.rs:481`, `rpc_agents.rs:113`); AS31 reworded
    (page-show paths no longer call it; Codex MCP install from the page still does).
  - AS24 stays an assumption (not observed this round). New AS32, R21 to R23. ACs: 45, none added or renumbered;
    cases appended to AC6, AC8, AC22, AC23, AC24, AC26, AC27, AC29, AC32, AC36, AC41, AC42, AC45.
  - GO/NO-GO: CONDITIONAL-GO — condition: the reviewer's re-check of the round-4 fix reports P0 = 0.

## Lessons
- None yet.
