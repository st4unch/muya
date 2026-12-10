<!-- Created by Claude — Classification: INTERNAL -->
# PRD — MCP Gateway card on the Claude Resources page (Muya 5.0.15)

**Status:** Final v1.0 — `prd-review` APPROVE (2 rounds), implemented 2026-12-10 (phase-1 done, 8/8 AC; OQ-2 passed → c3)
**Owner:** operator (product intent, §1.5) · `software-architect` (technical decisions)
**Implementer:** Claude Code via `prd-run` (domain builders: `prd-run-impl` for Swift and Rust)
**Drafted with:** claude-sonnet-5-5
**Depends on:** `docs/SYSTEM.md` §15.8 (rows added 2026-12-10 for this PRD) and the closed gateway PRD `docs/prd-mcp-gateway.md` (status done)
**Target release:** Muya 5.0.15
**Production-readiness state:** Checklist complete (§16); `prd-review` round 1 APPROVE (P0 = 0)

---

## §0 Review Log

| ID | Severity | Title | Status | Notes |
|---|---|---|---|---|
| R0-1 | — | Round 0: drafting self-check (2c checklist, cite check, lint) | applied | Drafter pass only; no independent review yet. `prd-review` is mandatory before `prd-run` |
| R2c-1 | P0 | Launch rule c4 was a no-op for `run_tool` and left the only regressing job class uncovered; replaced by c6 (D8) | applied | `software-architect`, Phase 2c gate |
| R2c-2 | P0 | AC-12 could never pass (`main...HEAD` already differs on the protected paths: the parent feature is not on `main`) | applied | D11 |
| R2c-3 | P1 | Test weight cut from 12 to 8 acceptance criteria; open question 1 closed; wrong cites fixed | applied | D9, D10, D12, D13 |
| R1 | P1 | Round 1 — APPROVE (P0=0), score 82; P1 fixes applied post-review: F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, DA-D8, DA-guard, DA-list-state, DA-card-height, DA-prefs-bak, DA-classic-prefs, DA-evidence | applied | `software-architect`; decisions D16 to D22 in §15.5. No P0 was raised; no fix changes §1.5 |
| R2 | P1 | Round 2 — APPROVE (P0=0), score 86; P1 F1–F3 and P2 F4–F6 applied as wording; F7 accepted (R10/AS9) | applied | `software-architect`; wording only, no fix changes §1.5 |

**Rounds run:** `1` (after the drafter pass and the Phase 2c gate)
**Reviewer tier:** round 1: structure reviewer (A) and devil's advocate · **drafting model:** claude-sonnet-5-5
**Final P0 count:** 0 (round 1)
**Phase 2d decision:** APPROVE (round 1, score 82); P1 fixes applied after the review, see row R1
**Stall ruling (if any):** none

---

## 1. Goal (Why)

The gateway shipped in 5.0.15 has a Compact tool mode that can only be switched by hand-editing `~/.claude/muya-app.json`, and the audit file it writes has no reader. The operator wants to see and control the gateway from the app they already use: a "MCP Gateway" card on Resources → MCPs that switches the mode and lists the recent calls that went through the gateway. The card must not make the page slow again and must not endanger scheduled runs.

## 1.5 Intent Lock

**Locked on:** 2026-12-10 · **Confirmed by:** operator

| Field | Locked value |
|---|---|
| Actor — who triggers this | The Muya operator, on Claude Resources → MCPs tab |
| Success — observable, binary | A card titled "MCP Gateway" is pinned at the top of the MCPs tab, above the server rows. It holds a Full/Compact switch (Full first and default) that sets `mcpToolMode` for sessions started after the change, with a line saying so. Under it, a read-only list "Calls through the gateway" (columns: time, session, meta-tool, real tool, outcome): the newest N records of the gateway audit JSONL, loaded on tab open and on Refresh, no polling. When Compact is selected a non-blocking helper text says Compact lists 7 tools, the rest run through `run_tool`, permission rules and hooks naming a single muya-mcp tool will not match those calls, and an allow rule for `run_tool` allows every tool. The empty state explains that in Full mode agents call tools directly and those calls are not recorded |
| Failure — observable, binary | A scheduled/headless session in Compact stalls on a permission prompt; saving the mode corrupts or resets other prefs; the Resources page becomes slow again |
| Explicitly out of scope | Argument values (or reconstructing them); clearing, exporting or deleting the audit log; per-tool enable/disable or deny lists; usage stats and error rate; framing Compact as recommended or safer; absolute home paths in UI text ("Reveal in Finder" at most) |
| User-facing naming | "MCP Gateway", "Full", "Compact", "Calls through the gateway"; UI text in English |
| Business rules / pricing policy | none. Priority: operational quality over security; security must never block or degrade function. Tests stay light |

This feature reverses four statements of the closed gateway PRD: G11 ("no UI toggle", `docs/prd-mcp-gateway.md:34`), D36 (compact is test scaffolding, `:857`), the §UI line ("operator sees nothing new in the UI", `:544`) and the out-of-scope line (`:811`), and re-answers its R6 and R25 (§12 here), whose own triggers (`:709`, `:728`) say "before any release that adds a toggle".

## 2. Non-goals

- Does not change the sidecar's tool list, the version hash `9b1dc852`, `COMPACT_TOOLS`, or `tools/call` dispatch. The one sidecar change is one condition inside `compact_mode()` (D16): a run the scheduler started keeps the Full list.
- Does not change the audit record format, file naming, retention or the broker op `gw.record`.
- Does not make Compact the default, and does not describe Compact as recommended or safer.
- Does not audit direct tool calls (they were never recorded).
- Does not add a polling timer, a live tail or a push event for the audit list.
- Does not write `~/.claude/muya-app.json` from the app: the daemon stays the only writer (D1).

## 3. Background and context

The sidecar reads `mcpToolMode` from `~/.claude/muya-app.json` at each `tools/list` and lists 7 tools when it is `"compact"`, anything else meaning Full (`native/crates/muya-mcp/src/gateway.rs:14`, `:71-95`). The prefs struct already carries the key and reads it leniently (`native/crates/muya-core/src/app_prefs.rs:14-39`) and `prefs.get` returns it, but `prefs.set` copies only two keys and ignores the rest while still answering success (`native/crates/muyad/src/rpc.rs:518-527`; SYSTEM.md §15.8). Every meta-tool call already leaves a record in `~/.claude/muya-audit/YYYY-MM-DD.jsonl` (`native/crates/muya-core/src/gateway/audit.rs:24-26`, `native/crates/muya-core/src/gateway/mod.rs:75-97`); no code reads those files.

The Resources page keeps its list views when the rows are unchanged, a fix that took a rebuild of a few hundred rows from hundreds of milliseconds to none (commit `7aef7cf`, `native/app/Sources/Resources/ResourcesPage.swift:125`, `:423-449`; `perf` step at `native/app/verify-resources-inventory.sh:341-362`). The marketplace tab already pins a card at the top of its list (`ResourcesPage.swift:512-514`, `:537`); the MCPs tab has none.

Scheduled Claude jobs run headless with `claude -p` and either `--dangerously-skip-permissions` or `--permission-mode acceptEdits`, never `--allowedTools` (`native/crates/muya-core/src/schedules.rs:355-372`). In `-p` a call that needs approval and is not covered by the user's rules is denied, not waited on [headless docs, §18]. In Compact a scheduled job that relied on a rule for `mcp__muya-mcp__ssh_run` therefore loses that tool (it now goes through `run_tool`, an unlisted name), which is R25's headless failure. Every run the scheduler launches already carries the marker `MUYA_SCHEDULE=1` in its environment, on both spawn paths (`native/crates/muya-core/src/schedules.rs:668`, `:752`).

## 3.5 Industry context & benchmark

### How production systems solve this today

| Approach | Used by | Pros | Cons | Source |
|---|---|---|---|---|
| Lazy tool discovery: a small search tool in front of a large tool set, on by default | Claude Code "MCP tool search"; Docker MCP Gateway "Dynamic MCP" (`mcp-find`, `mcp-add`), on by default and switchable off | Cuts context; agent still reaches every tool | Names clients key rules on are hidden behind a generic tool | §18 [1], [3] |
| A single on/off or mode switch in the settings surface, applied to new sessions | Docker `docker mcp feature disable dynamic-tools`; Claude Code `ENABLE_TOOL_SEARCH` | One decision, easy to explain | Docker's is a CLI flag, Claude Code's an env var: neither has an in-app view | §18 [1], [3] |
| Per-tool allow/deny filtering | Claude Code permission rules; MCP gateways | Precise | Explicitly out of scope here (§1.5) | §18 [1] |
| In-app audit view of tool calls | No gateway documentation found that ships one | — | Cannot benchmark; the view here is deliberately minimal | §18 [3] (searched, nothing found) |

### Option matrix — decision (a): where and how the mode is written

| # | Approach | ① resilience | ② security | ③ operability | ④ 100x scale | ⑤ 10-year | Refutation |
|---|---|---|---|---|---|---|---|
| a1 | App edits `muya-app.json` directly | one app bug resets neighbours | any bad write breaks sidecar mode | two writers of one file | n/a | schema drift between Swift and Rust | **Rejected**: the app does not own the file, and a save rewrites it whole (`native/crates/muya-core/src/app_prefs.rs:73-81`). Pre-mortem: a Swift JSON round trip drops `claudeStatusInFooter`, footer silently turns on (year 1) |
| a2 | `prefs.set` gains the key, validated, daemon writes | the daemon already owns the file, atomic tmp+rename | exact-value validation | one writer; existing RPC; rpc test pattern exists (`native/crates/muyad/tests/rpc.rs:638`) | n/a | one place to evolve | **Survivor**. Pre-mortem: an older daemon during an update ignores the key and answers success (`native/crates/muyad/src/rpc.rs:518-527`) — answered by the app comparing the reply's `mcpToolMode` with what it asked (AC-8); 10-year: key stays a plain string, lenient read tolerates future values |
| a3 | New dedicated RPC `gateway.set_mode` | same | same | a second path to one file; unknown op on old daemon is at least an error | n/a | two RPCs for prefs forever | **Rejected**: wins only the old-daemon error, which a2 covers with a reply check; adds a permanent second entry point |
| a4 | A `gw.config` broker op the sidecar asks | n/a | n/a | puts the broker on the connect path | n/a | n/a | **Rejected** already by D8 of the gateway PRD |

### Option matrix — decision (b): how the audit list is read

| # | Approach | ① | ② | ③ | ④ | ⑤ | Refutation |
|---|---|---|---|---|---|---|---|
| b1 | App reads `~/.claude/muya-audit` files itself | main-thread risk; second parser of the format | needs file access to a 0700 dir (same user, fine) | format knowledge in Swift and Rust | slow on large files unless bounded by hand | a format change must be made twice | **Rejected**. Pre-mortem: the audit gains a field or a second file family in year 3, the Swift parser keeps showing stale columns |
| b2 | New read-only muyad RPC `gateway.audit_tail`, parser beside the writer in `muya-core::gateway` | runs on the daemon's per-call thread, bounded bytes | no caller guard (D17): agents do not reach the RPC socket (`native/crates/muyad/src/rpc_bridge.rs:124-125`) and any same-user process can read the files anyway | one owner of the format | bounded by a byte budget regardless of file size | writer and reader change in one commit | **Survivor**. Pre-mortem: old daemon answers `unknown method` (`native/crates/muyad/src/rpc.rs:900`) — the card shows the one line "Call list unavailable." and the switch stays usable (§8); 10-year: the reply is a small stable shape (§7) |
| b3 | The sidecar serves the list (a tool such as `audit_tail`) | extra tool in a frozen list | n/a | changes the sidecar list and hash | n/a | n/a | **Rejected**: adds a tool to the frozen list and changes its hash (protection list, `docs/prd-mcp-gateway.md:380-394`) |

### Option matrix — decision (c): R25, scheduled/headless sessions in Compact

| # | Approach | ① | ② | ③ | Refutation |
|---|---|---|---|---|---|
| c1 | Do not touch scheduled launch, document it (the gateway PRD's answer) | a non-bypass job whose rules name single tools loses them in Compact | none | — | **Rejected**: a launched `claude -p` run cannot literally wait on a prompt (the call is denied, §3), but an unattended job that worked in Full and silently loses its tools is the same failure for the operator, and the toggle makes it one click away. On the operator's machine nothing would fail today (the only schedule is bypass, no muya-mcp allow entry exists); c3 removes the whole class for one condition in one function, so "nothing fails today" does not win |
| c2 | Unconditionally add `--allowedTools` for the three meta-tools to every non-bypass Claude run in Compact | works | widens a job with no muya-mcp rule at all to all 45 tools | one rule, no settings read | **Rejected**: a job with no muya-mcp allow rule is denied those tools in Full as well, so allowing them in Compact preserves no function that existed; it only adds authority. c3 leaves every job exactly as it was without that |
| c3 | Scheduled runs keep the Full list: the sidecar's `compact_mode()` answers Full when its environment carries the scheduler's existing run marker `MUYA_SCHEDULE=1` (`native/crates/muya-core/src/schedules.rs:668`, `:752`) | every launched job behaves exactly as before the switch existed: bypass or not, Claude rules in any scope (managed settings, `--settings`, `CLAUDE_CONFIG_DIR`, any folder), hooks and prompts that name single tools | no widening: per-tool rules keep their meaning; the marker can only select Full (the default), never Compact | no scheduler change, no settings reader, no extra flag; one condition, one sidecar test | **Survivor (D16)**. Both ends are Muya's (scheduler sets, sidecar reads); the one outside dependency is that Claude Code hands its environment to a stdio server under `-p`. Pre-mortem near-term: it does not (the MCP docs are silent on what a stdio server inherits, §18 [2]; arrival was observed for interactive sessions only) → the probe OQ-2 runs before any code and, if it fails, the fallback c6 is built instead. 10-year: a Claude Code release starts filtering the server environment → scheduled jobs list Compact again and c1's failure returns; seen as a `run_tool` record in the call list at a scheduled time (R4). Price: Compact's context saving does not reach scheduled runs (AS4). Needs one named exemption in the frozen sidecar (AC-12); `compact_mode()` is frozen only by this PRD, not by the parent protection list (`docs/prd-mcp-gateway.md:380-394`) |
| c4 | (drafter's survivor) In Compact, for a non-bypass Claude job, always allow the two read-only meta-tools; allow `run_tool` only when the user's settings already allow the whole muya-mcp server | changes nothing | adds nothing | one function | **Rejected by `software-architect` at the Phase 2c gate (D8)**: a whole-server rule (`mcp__muya-mcp` or `mcp__muya-mcp__*`) already matches `mcp__muya-mcp__run_tool` (permissions docs, "MCP" rule forms, §18 [4]) and `claude -p` loads `permissions.allow` from the settings files (headless docs, §18 [1]), so the `run_tool` half is a no-op; the read-only pair alone cannot run anything. The one class that regresses when Compact is switched on, a job whose rules name single tools, stayed denied: the locked Failure was not prevented |
| c5 | Refuse to save Compact while any enabled schedule exists | prevents it | n/a | blocks function | **Rejected**: the lock forbids blocking; scheduled jobs are routine here |
| c6 | Launch rule: in Compact, for a non-bypass Claude job, when any `permissions.allow` entry of the user's settings names the muya-mcp server (the entry is `mcp__muya-mcp` or starts with `mcp__muya-mcp__`), add `--allowedTools` with the three meta-tool names as one comma-joined value; otherwise add nothing | a launched job that reached a muya-mcp tool in Full still reaches it in Compact, when its rule sits in a file the reader reads | widens a per-tool-rule job to all 45 tools through `run_tool`, in Compact only (R8); deny rules naming `run_tool` still win | a settings reader that copies part of Claude Code's rule resolution, one pure function, one table test | **Fallback only (D16), built if OQ-2 fails.** Was the Phase 2c survivor (D8). Demoted in round 1: it misses hooks, managed settings, `--settings`, `CLAUDE_CONFIG_DIR` and a job folder below the project root (AS6); it adds authority (R8); and on the operator's machine it would fire for nothing today. It stays specified (§5, AC-13) because it needs no environment path. Its basis is documentation only, not a live run (§18 [1], [4]): `--allowedTools` adds approvals, does not restrict the tool set and combines with `--permission-mode acceptEdits`. A missed rule leaves the job denied as in c1; the run's saved result text may mention it while its status can still be Success (`classify`, `native/crates/muya-core/src/schedules.rs:417-453`, keeps only the result text) |

### Longevity evidence per candidate

| Candidate | Project age | Release cadence | EOL / LTS | Breaking-change history | Named users |
|---|---|---|---|---|---|
| `prefs.get`/`prefs.set` RPC (a2) | in tree since 4.1.2 (`native/crates/muya-core/src/app_prefs.rs:1-4`) | ships with the app | in-tree, no external dependency | none in this surface | the Settings palette (`native/app/Sources/App/SettingsPalette.swift:445`) |
| `MUYA_SCHEDULE` run marker read by the sidecar (c3) | marker in tree on both spawn paths (`native/crates/muya-core/src/schedules.rs:668`, `:752`) | ships with the app | in-tree | none | the scheduler itself (it strips an inherited marker, `:748`) |
| Claude Code handing its environment to stdio MCP servers (c3's one outside dependency) | unknown: not documented (§18 [2]) | unknown | no stated guarantee | unknown | none found; settled for the current release by OQ-2 |
| Claude Code `--allowedTools` and permission rule syntax (c6, fallback only) | unknown: not established in this research | frequent releases; cadence not measured | no LTS found | unknown | none verified |

### Chosen approach + rationale

(a) `prefs.set` with a validated `mcpToolMode`; (b) a read-only `gateway.audit_tail` RPC with a byte-bounded reader next to the audit writer; (c) scheduled runs keep the Full list through the run marker the scheduler already sets (c3, D16), with the launch rule c6 as the specified fallback if the probe OQ-2 fails. All three keep one owner per file (daemon), keep the app a pure renderer, touch the frozen sidecar in one function only, and need only Rust tests and a narrow extension of the existing verify script. They fit the page's existing "persistent view, update in place" discipline (§5).

### Literature & standards

- Claude Code headless guide: unapproved calls in `-p` are denied; `--allowedTools` / `--permission-mode` semantics — https://code.claude.com/docs/en/headless
- Claude Code MCP docs: tool search on by default; `--env` and the `env` key are the documented way to give a stdio server a variable; `CLAUDE_PROJECT_DIR` is set in the server's environment; `--strict-mcp-config` loads only the servers passed with `--mcp-config`; the page does not say whether a stdio server inherits the parent environment (the drafter's "limited environment" wording is not on the page) — https://code.claude.com/docs/en/mcp
- Docker Dynamic MCP: lazy discovery via `mcp-find`/`mcp-add`, on by default, can be disabled — https://docs.docker.com/ai/mcp-catalog-and-toolkit/dynamic-mcp/
- No applicable standard exists for an in-app audit/mode panel of a local MCP server; the nearest norm is the MCP specification's tool-name rules the audit already honours (gateway PRD §6.1). `[NEEDS-WEB-VERIFY]` for Anthropic's published guidance on tool-count thresholds for lazy loading (the gateway PRD cites it as a count, not a selection, `docs/prd-mcp-gateway.md:936`).

### Adoption evidence

Lazy tool discovery is on by default in Claude Code and in Docker's gateway (links above), so Compact mode is a mainstream shape, not a Muya invention. Evidence that users want an in-app audit view: none found; the card is justified by the operator's lock, not by adoption data.

### Compliance constraints

| Regime | Applies? | What it requires here | Source |
|---|---|---|---|
| KVKK / GDPR | y, minor | The audit holds session ids and tool names, never argument values (gateway PRD §6.1). The card shows no more than the file holds; it adds no export | `native/crates/muya-core/src/gateway/mod.rs:75-97` |
| SOC2 / PCI / HIPAA | n | n/a — local single-user app | — |

## 4. User flow

1. The operator opens Resources → MCPs. The card "MCP Gateway" is the first item above the server rows. The page asks the daemon for the mode (`prefs.get`) and the newest records (`gateway.audit_tail`); the rows below do not move or rebuild.
2. **Gate-1:** the operator picks Compact. The switch is disabled until the daemon answers. The card shows "Applies to sessions started after the change." and the Compact helper text. Sessions already running keep their list.
3. If the reply does not carry the requested mode, the switch returns to the previous value and the card shows "Could not save the tool mode."
4. Refresh, selecting the MCPs tab, or showing the page while that tab is selected reloads mode and list (the one trigger list in §5). There is no timer.
5. With no records the list area shows the empty-state text. If the list call fails for any reason the list area shows "Call list unavailable." and the switch keeps working.

## 4.5 Use cases

### Use case 1: Operator turns on Compact to save context

- **Persona:** operator running several Claude sessions with a large MCP set.
- **Trigger:** "my muya-mcp tools take up too much of the tool list."
- **Pre-conditions:** default Full, no pref file.
- **Happy path:** MCPs tab → card → Compact → helper text appears → start a new session → it lists 7 tools → calls via `run_tool` appear in the list after Refresh.
- **Success outcome:** `~/.claude/muya-app.json` holds `"mcpToolMode":"compact"` and the other keys are unchanged.
- **Failure path:** the daemon is an older build and ignores the key; the switch reverts with an error line; restart of the background service fixes it.

### Use case 2: Operator with a nightly scheduled job

- **Persona:** operator whose non-bypass schedule calls `ssh_run`; settings allow `mcp__muya-mcp__ssh_run` only.
- **Trigger:** switches to Compact.
- **Happy path:** the next run is launched exactly as before; the scheduler's run marker makes the sidecar list all tools, the agent calls `ssh_run` directly under the job's own rule and it succeeds. Nothing changes for the job, and because the call is direct it leaves no record in the list.
- **Failure path:** a later Claude Code release stops passing the marker to the sidecar: the job lists 7 tools and its `run_tool` call is denied. The run's saved result text may say so, but its status can still be Success; the operator sees a `run_tool` row at the scheduled time, or a job that did less than usual, and switches back to Full. A schedule that types into a running session follows that session's own mode and prompts (AS9).

### Use case 3: Operator checking what an agent did

- **Persona:** operator reviewing a session after the fact.
- **Trigger:** opens the card, reads the newest rows: time, session (short id), meta-tool, real tool, outcome.
- **Edge:** Full mode only, nothing recorded: the empty state says so and why.

## 5. Architecture

- **Modified, daemon:** `prefs.set` in `native/crates/muyad/src/rpc.rs:518-527` accepts `mcpToolMode`, exact `"full"|"compact"`, validated before anything is written and merged into the current prefs like the other keys (neighbours untouched); the write condition (`native/crates/muyad/src/rpc.rs:520`, today gated on the two old keys) includes `mcpToolMode`, so a request carrying only that key writes; error `BadRequest: mcpToolMode must be "full" or "compact"` otherwise with nothing written (the other keys of that request are not applied either). New arm `gateway.audit_tail` beside the prefs arms, with no caller guard (D17); `prefs.set` gets no caller check for the new key (D14).
- **Modified, core prefs (D20):** before `app_prefs_set` (`native/crates/muya-core/src/app_prefs.rs:106`) rewrites a file that exists but does not parse as `AppPrefs`, it copies the file to `muya-app.json.bak` beside it (overwriting an older copy). The copy is best effort: when it fails the save still runs. Existing fields, defaults and the file path are untouched.
- **New, core:** `muya-core::gateway::audit::tail(dir, limit, max_bytes)`: lists dated files newest first (`day_of`, `native/crates/muya-core/src/gateway/audit.rs:29-39`), seeks to the end of each and reads backwards within one shared byte budget (256 KiB in production), drops a leading partial line, parses each line as JSON, keeps `ts, session, sessionVerified, via, tool, outcome`, skips lines that do not parse or are longer than 8 KiB, and stops at `limit` or when the budget is spent. A missing directory yields an empty list. No reader abstraction: the budget is a plain parameter, so a test passes a small one.
- **Modified, sidecar (c3, D16):** `compact_mode()` (`native/crates/muya-mcp/src/gateway.rs:73`) first looks at its environment: `MUYA_SCHEDULE` equal to `1` means Full, whatever the prefs file says; any other value or no variable leaves the prefs file in charge. Nothing else in the sidecar changes (list, hash, `COMPACT_TOOLS`, dispatch, `initialize`). The scheduler is not changed: both spawn paths already set the marker (`native/crates/muya-core/src/schedules.rs:668`, `:752`) and drop an inherited one (`:748`), for Claude and Codex jobs, bypass or not. A schedule with a `target` starts no process and is outside (AS9).
- **Fallback, scheduler launch (c6; built only if OQ-2 fails, and then the sidecar stays untouched):** `muya-core::schedules` gains a pure `gateway_allow_args(mode, bypass, provider, allow_entries) -> Vec<String>`, a pure `claude_launch_args(job, extra) -> Vec<String>` that returns `claude_args(...)` with `extra` placed before the `--` that precedes the prompt, and a small reader of `permissions.allow` from `~/.claude/settings.json`, `<job folder>/.claude/settings.json` and `.../settings.local.json` (each bounded to 1 MiB, unreadable or unparsable means empty). `gateway_allow_args` returns `--allowedTools` and ONE comma-joined value (the flag is variadic) built by putting the prefix `mcp__muya-mcp__` before each name of `VIA` (`native/crates/muya-core/src/gateway/mod.rs:11`, made `pub(crate)`: the one permitted change to that file), when mode is `compact`, the job is not `bypass`, the provider is Claude and some entry is `mcp__muya-mcp` or starts with `mcp__muya-mcp__`; otherwise nothing. The mode is read with `app_prefs_get()` at launch; the launch at `native/crates/muya-core/src/schedules.rs:1405-1409` calls `claude_launch_args`. `claude_args` and its tests (`native/crates/muya-core/src/schedules.rs:2051-2063`) are untouched.
- **New, app:** `native/app/Sources/Resources/GatewayCard.swift` holds a persistent `GatewayCardView` (one instance owned by `ResourcesPage`) and a pure `GatewayCardLogic`. `ResourcesService.swift` gains `gatewayMode`, `setGatewayMode`, `gatewayAudit` over the existing `SSHRpc`.
- **Placement and the render-skip (D18):** the card is not one of `listStack`'s children. The card host and `listStack` are both arranged subviews of one outer vertical `NSStackView` inside the scrolling document view (`ResourcesPage.swift:195`), so the card scrolls with the rows and sits above the first of them. A hidden arranged subview collapses, so no blank block appears on other tabs: `render()` (`:423`) hides the host unless the tab is MCPs, in inventory mode and in the legacy fallback alike. The rebuild path (`listStack.arrangedSubviews.forEach`, after `:437`) never sees the card, so the skip comparison `specs == shownRows` (`:437`) needs no tab identity: two tabs with equal rows (both empty, for one) still show and hide the card correctly, and a card update can never force or suppress a row rebuild. Card updates mutate the instance in place and never call `render()`, so `shownRows` and `listBuilds` (`:121`) are unaffected.
- **When the card loads (the one list):** mode and call list are requested (1) in `select(tab:)` (`:304`) when the new tab is MCPs, (2) in `didShow` (`:213`) when the current tab is MCPs, (3) at the top of `refreshInventory()` (`:255`), above its fallback-mode guard, when the current tab is MCPs: this one call serves the Refresh button (`:174`) and the `inv-refresh` debug hook, (4) in `daemonConnected` (`native/app/Sources/Resources/ResourcesPage.swift:271`) when the MCPs tab is shown. Nowhere else: not from `windowFocused` (`:274`), not from daemon events, not on a timer.
- **Layout:** the list column is 288 pt wide (`ResourcesPage.swift:206`), so each record is two compact lines (time and outcome; session, meta-tool, real tool); the five fields are separate labels so the live check can read them. The card shows at most 8 records (D19), so the server rows stay within one scroll of the top. Styling copies `pluginCard()` (`:537`).
- **Debug hook:** `gw-card` in `native/app/Sources/Resources/DebugInventory.swift` (beside `inv-perf`, `:44`) reports position (`first` when the card is visible and above the first row), mode, helper visibility, error text, row count and the five fields of each row; `gw-mode <full|compact>` drives the switch the way a click does.

Data flow: card → `prefs.get` / `prefs.set` / `gateway.audit_tail` → muyad → `muya-core` → `~/.claude/muya-app.json` and `~/.claude/muya-audit/`. The sidecar reads the same prefs file at its next `tools/list`.

## 6. Data model

No new tables or files. `muya-app.json` keeps its shape (`mcpToolMode` already exists, `native/crates/muya-core/src/app_prefs.rs:25-27`). The audit family is read-only here. Retention is the writer's (30 days, 50 MB, `native/crates/muya-core/src/gateway/audit.rs:17-18`). The card keeps in memory only the last reply.

## 7. API contracts

| Method | Auth | Request | Reply | Errors |
|---|---|---|---|---|
| `prefs.set` (extended) | operator (agents never reach the RPC socket, `rpc_bridge.rs:124-125`) | `{"mcpToolMode":"full"\|"compact"}` alone or with the existing keys | the full prefs object as today, `mcpToolMode` included | `BadRequest: mcpToolMode must be "full" or "compact"` for any other value or type; nothing written |
| `gateway.audit_tail` (new, read-only) | none beyond reaching the RPC socket (D17) | `{"limit": n}`, default 20, clamped to 1..100; the card asks for 8 | `{"records":[{"ts","session","sessionVerified","via","tool","outcome"}...]}` newest first | none for a missing directory (`records: []`); `unknown method` on an older daemon. The card treats every failure the same way (§8) |

Timeouts: the app's RPC default. Rate limit: none (a user click). The reply has no `truncated` flag: the card never showed it (D9); a later addition would be additive.

Seam summary (architect format):

```
muyad.prefs.set(args: {mcpToolMode?: "full"|"compact", keepRunningInBackground?: bool, claudeStatusInFooter?: bool, claudeCleanupDays?: u32}) → AppPrefs
  errors: [BadRequest]
  idempotency: natural (last value wins)
  auth: as today (no per-key caller check, D14)
muyad.gateway.audit_tail(args: {limit?: 1..100}) → {records: [AuditRow]}
  errors: [unknown method (older daemon)]
  idempotency: none (read-only)
  auth: any caller that reaches the RPC socket (D17)
scheduler → sidecar, environment seam: MUYA_SCHEDULE=1 ⇒ muya-mcp.compact_mode() → false (Full list)
  errors: [] (no marker, or another value: the prefs file decides)
  idempotency: pure
  auth: the environment of a process the scheduler spawned; the marker can only select the default
fallback only (OQ-2 failed): muya-core.schedules.gateway_allow_args(mode, bypass, provider, allow_entries) → Vec<String>
  errors: []
  idempotency: pure
  auth: in-process, scheduler launch only
```

## 8. Frontend

- **Where:** first item of the list column on Resources → MCPs; absent on other tabs.
- **Components:** title "MCP Gateway" (12 pt semibold like `pluginCard`); segmented control Full | Compact (existing `ThemedSegmented`, `ModalParts.swift:123` family) with accessibility label "Tool mode"; line "Applies to sessions started after the change."; helper text (Compact only, muted, non-blocking): "Compact lists 7 tools; the rest run through run_tool. Permission rules and hooks that name a single muya-mcp tool will not match those calls, and an allow rule for run_tool allows every tool."; heading "Calls through the gateway"; up to 8 compact two-line rows (D19); an error line.
- **States:** loading (switch disabled, list shows "Loading…"), mode unreadable, meaning `prefs.get` failed (switch disabled, "Tool mode unavailable"); any stored value other than exactly `compact` shows as Full, which is what the sidecar does with it (`native/crates/muya-mcp/src/gateway.rs:73-80`), empty ("No calls recorded yet. In Full mode agents call tools directly, and those calls are not recorded."), list, list unavailable: any failure of `gateway.audit_tail` (older daemon, timeout, refused, a reply that does not decode) shows the one line "Call list unavailable." in the list area while the switch, the helper text and a later Refresh keep working; save error.
- **Row format:** time as `HH:mm:ss` of `ts` in the time zone handed to the formatter (the card passes the system zone, the unit test passes UTC; date shown when not today); session as the first 8 characters of `session`, or "unverified" when `sessionVerified` is false; meta-tool = `via`; real tool = `tool` or "-" when empty; outcome shown as the record's word with underscores replaced by spaces, any value outside the known six shown raw.
- **Accessibility:** every control carries an accessibility label; colour is never the only outcome signal (the word is shown).
- No absolute home path appears in any text.

## 9. Auth, secrets, security

- **Authentication/authorization:** both calls come from the app over the RPC socket. Neither has a caller guard: `prefs.set` keeps today's rule for every key (D14) and `gateway.audit_tail` has none (D17), so the card works whenever the page itself can talk to the daemon, the legacy fallback included.
- **Secrets:** none. The reader returns six fields only; `argsSummary` and `schemaMismatch` are not forwarded, so even type/length hints do not reach the UI.
- **Audit logging:** unchanged; the card's own actions are not audited.
- **Threat model (operator priority applies; none of these blocks function):**
  1. A corrupt or hostile line in an audit file: lines are parsed individually, unparsable ones skipped, over-long ones (over 8 KiB) skipped, no panic path.
  2. A symlink or odd file under `muya-audit`: the reader opens only names that pass `day_of`, regular files, with `O_NOFOLLOW`, as the writer does (`native/crates/muya-core/src/gateway/audit.rs:111-118`).
  3. An agent flipping Compact: agents do not reach the RPC socket (`native/crates/muyad/src/rpc_bridge.rs:124-125`); no extra refusal is added (D14). The mode is a listing hint for sessions; runs the scheduler launches ignore it (c3).
  4. A process reading the call list over the RPC socket: accepted (D17). The same user can read the files directly, and the reply holds six fields with no argument values.
  5. A process setting `MUYA_SCHEDULE=1` for its own sidecar: it gets the Full list, which is the default; `tools/call` dispatches every tool in both modes, so the marker grants nothing.
  6. Fallback only (c6, R8): in Compact a non-bypass scheduled Claude job with a muya-mcp allow rule can reach every muya-mcp tool through `run_tool`, not only the tools its rules name. A deny rule for `mcp__muya-mcp__run_tool` still wins over the flag (permissions docs, §18 [4]), the call list shows every such call with the real tool name, and Full restores the per-tool behaviour. Under c3 this widening does not exist.

## 10. Phases

One implementation phase, because the card, its two daemon calls and the scheduled-run answer are only testable together.

## Phase 1 — Card, mode write, audit tail, scheduled-job rule

Scope: eight deliverables. Step 0, before any code: `prd-run-impl` runs the probe OQ-2 (§17) and writes its result into the progress file; the result selects deliverable 3 and exactly one of AC-6 / AC-13.

1. `prefs.set` accepts and validates `mcpToolMode` (§5, §7); the `.bak` copy before an unparsable prefs file is rewritten (D20).
2. `muya-core::gateway::audit::tail` and the RPC `gateway.audit_tail` (no guard).
3. OQ-2 passed: the marker condition in the sidecar's `compact_mode()` (c3). OQ-2 failed: `gateway_allow_args`, `claude_launch_args` and the settings reader wired into the scheduled launch (c6), sidecar untouched.
4. `ResourcesService` calls and `GatewayCardLogic`.
5. `GatewayCardView` in its host above `listStack` (inventory and fallback), the four load triggers of §5, and the debug hooks `gw-card` and `gw-mode`.
6. Four Rust tests (two rpc tests: AC-1, AC-5; one audit-tail unit test: AC-3; one scheduled-run test: AC-6, or AC-13 in the fallback) and one Swift unit test (AC-8).
7. One new `gateway` step (AC-9) and three added assertions in the existing verify script: one `position=first` in the `fallback` step (AC-9), one `listBuilds` equality and one click time in the `perf` step (AC-11).
8. Docs: CHANGELOG 5.0.15 entry with one sentence on schedules: "Scheduled Claude jobs that Muya starts keep the full tool list in Compact; a schedule that types into a running session follows that session." (fallback wording: "In Compact, a scheduled Claude job whose settings allow any Muya tool is started with the three gateway tools allowed; a schedule that types into a running session follows that session."); the plugin skill wording that says the mode is set by hand; SYSTEM.md §15.8 rows (already added; under c3 the row on the sidecar's mode source gains the `MUYA_SCHEDULE` override, in the fallback the scheduled-launch row gains the flag).

Out of phase: everything in §2 and §15.

Acceptance criteria for this phase (binary), by stable ID: AC-1, AC-3, AC-5, AC-6, AC-8, AC-9, AC-11, AC-12, AC-13 (exactly one of AC-6 and AC-13 applies, chosen by the recorded OQ-2 result, the other is recorded as not applicable; AC-2, AC-4, AC-7, AC-10 withdrawn at the Phase 2c gate, D10; IDs are not reused)

## 11. Acceptance criteria

1. **AC-1:** Rust test (`native/crates/muyad/tests/rpc.rs`, beside `prefs_keep_the_mcp_tool_mode` at `:639`): with a prefs file holding `{"keepRunningInBackground":false,"claudeStatusInFooter":false}`, `prefs.set {"mcpToolMode":"compact"}` returns a reply whose `mcpToolMode` is `"compact"`, and the file afterwards parses with `mcpToolMode == "compact"`, `keepRunningInBackground == false` and `claudeStatusInFooter == false`; then for each of `"COMPACT"` and `5`, `prefs.set {"mcpToolMode": v, "keepRunningInBackground": true}` returns an error containing `mcpToolMode must be` and the prefs file bytes are identical before and after. Last case: with the prefs file holding the bytes `not json {`, `prefs.set {"mcpToolMode":"compact"}` succeeds, the file parses with `mcpToolMode == "compact"`, and `muya-app.json.bak` beside it holds exactly `not json {` (D20). The existing test `prefs_keep_the_mcp_tool_mode` passes unmodified.
2. **AC-2:** Withdrawn (D10): its rejection cases are in AC-1.
3. **AC-3:** Rust unit test in `native/crates/muya-core/src/gateway/audit.rs`: a temp directory holds `2026-12-08.jsonl` with 3 valid lines (`ts` `2026-12-08T01:00:00.000Z`, `T02:00:00.000Z`, `T03:00:00.000Z`) and `2026-12-09.jsonl` with, in file order: a valid line (`ts` `2026-12-09T08:00:00.000Z`), a corrupt line, a valid line (`T09:00:00.000Z`), a line over 8 KiB, and a final line with no trailing newline that is complete, valid JSON (`T10:00:00.000Z`, under 200 bytes). `tail(dir, 4, 256 KiB)` returns exactly 4 records whose `ts` values are, in order, `2026-12-09T10:00:00.000Z` (the unterminated final line is `records[0]`), `2026-12-09T09:00:00.000Z`, `2026-12-09T08:00:00.000Z`, `2026-12-08T03:00:00.000Z`, each an object with exactly the keys `ts, session, sessionVerified, via, tool, outcome`; `tail(dir, 4, 300)` (a budget of 300 bytes) returns exactly one record, the `T10:00:00.000Z` one, and no partial one; a missing directory returns an empty list without error.
4. **AC-4:** Withdrawn (D9, D10): the byte bound is the small-budget case of AC-3; no 10 MiB fixture and no byte-counting reader.
5. **AC-5:** Rust test in `native/crates/muyad/tests/rpc.rs` (one test): with two records seeded in a day file under the test HOME, `gateway.audit_tail {}` returns `{"records":[...]}` holding both, newest first, each with exactly the six keys; `{"limit":1}` returns only the newer one; with no `muya-audit` directory the reply is `{"records":[]}`. No caller-class case: the method has no guard (D17), so `restore_rpcs_answer_only_an_operator_connection` (`native/crates/muyad/tests/restore.rs:299-310`) is not extended.
6. **AC-6:** Applies when OQ-2 passed (c3); otherwise recorded as not applicable. Rust test in `native/crates/muya-mcp/tests/gateway.rs` (one test, beside `compact_mode_lists_seven_and_dispatches_everything`, `:500`), driving the real sidecar binary: with the prefs file holding `{"mcpToolMode":"compact"}`, `tools/list` returns 48 tools, the same names in the same order as in Full, when the sidecar's environment has `MUYA_SCHEDULE=1`; 7 tools when the variable is absent; 7 tools when it is `0`. With the prefs file holding `{"mcpToolMode":"full"}` and `MUYA_SCHEDULE=1` it returns 48. The test uses a new test helper that takes extra environment variables; the existing `session()` helper stays unchanged. Every existing test of that file passes unmodified, the hash pin (`:18`) included.
7. **AC-7:** Withdrawn (D10): one formatting case moved into AC-8; the row fields are read back live by AC-9.
8. **AC-8:** Swift unit test (`bash native/app/build.sh test`) for `GatewayCardLogic`, one test: the mode-apply decision returns `.saved` only when the reply's `mcpToolMode` equals the requested value, and `.notSaved` (card reverts the switch and shows "Could not save the tool mode.") for a reply without the key, with another value, or a failure; and one record (`ts` `2026-12-10T08:05:09.123Z`, 36-character session, `sessionVerified` false, `via` `run_tool`, empty `tool`, `outcome` `tool_error`) formats, with the formatter given the UTC time zone, to `08:05:09`, `unverified`, `run_tool`, `-`, `tool error`; of 12 records the logic keeps the newest 8; a failed list call maps to the text `Call list unavailable.` with the switch state left as it was.
9. **AC-9:** Live check, new step `gateway` in `native/app/verify-resources-inventory.sh` (throwaway HOME, no pref file): after opening the MCPs tab `gw-card` reports `position=first mode=full helper=hidden rows=0` and the empty-state text contains `not recorded`; `gw-mode compact` then makes `~/.claude/muya-app.json` (in that HOME) parse with `mcpToolMode == "compact"` and no other key changed from its default, and `gw-card` reports `mode=compact helper=visible` with helper text containing `7 tools` and `run_tool`; with three seeded audit lines (two `run_tool`, one `search_tools`, distinct `ts`) `gw-card` after `inv-refresh` (which reloads the card, §5) reports `rows=3`, newest first, each row printing non-empty `time`, `session`, `via`, `tool` (or `-`), `outcome`. In the existing `fallback` step (`native/app/verify-resources-inventory.sh:296`), one added assertion: on the MCPs tab `gw-card` reports `position=first`.
10. **AC-10:** Withdrawn (D10): merged into AC-9.
11. **AC-11:** Render-skip guard, `perf` step additions (bulk 300 stack, `native/app/verify-resources-inventory.sh:341-362`), in this order: `inv-rows mcps` (selecting the tab rebuilds the rows once, as it should); read `listBuilds` from `inv-perf`; `gw-mode compact`; seed audit lines and call `inv-refresh`; wait until `gw-card` reports the seeded rows; `listBuilds` from `inv-perf` equals the value read. Then `inv-rows skills` and `inv-click 3` takes under the step's existing 50 ms threshold.
12. **AC-12:** Protection. `git diff --stat 7aef7cf -- native/crates/muya-mcp native/crates/muya-tool-catalog native/crates/muya-core/src/gateway/mod.rs` (working tree included, so it holds before the commit too; `7aef7cf` is the branch head this PRD starts from; `main` does not hold the parent feature, so a diff against `main` would list all of it) lists, when OQ-2 passed, exactly two files: `native/crates/muya-mcp/src/gateway.rs`, whose diff has no changed line outside `compact_mode()` and its doc comment, and `native/crates/muya-mcp/tests/gateway.rs`, whose `git diff --numstat` shows 0 deleted lines and whose diff has no changed line outside the new test and the new helper. When OQ-2 failed it lists exactly one file, `native/crates/muya-core/src/gateway/mod.rs`, with one changed line (`VIA` made `pub(crate)`). In both cases `cargo test -p muya-mcp`, run as its own invocation (SYSTEM.md §15.8: never built together with `muya-core`), then `cargo test -p muya-tool-catalog -p muya-core -p muyad` pass, the sidecar list test that pins hash `9b1dc852` (`native/crates/muya-mcp/tests/gateway.rs:18`) included.
13. **AC-13:** Applies when OQ-2 failed (fallback c6); otherwise recorded as not applicable. Rust unit test in `native/crates/muya-core/src/schedules.rs` for `gateway_allow_args`, one table: (compact, not bypass, claude) with allow entries `["mcp__muya-mcp__ssh_run"]`, with `["mcp__muya-mcp__*"]` and with `["mcp__muya-mcp"]` → exactly the two items `--allowedTools` and `mcp__muya-mcp__search_tools,mcp__muya-mcp__describe_tool,mcp__muya-mcp__run_tool`; with `[]`, with `["Bash(git status)"]` and with `["mcp__muya-mcpx__a"]` → empty; (full, same entries) → empty; (compact, bypass) → empty; (compact, codex provider) → empty. One assertion on the pure helper `claude_launch_args`: the two items sit before the `--` and the prompt is still last. The existing `claude_args` tests (`native/crates/muya-core/src/schedules.rs:2051-2063`) pass unchanged.

## 12. Risk register

| # | Risk | Severity | Likelihood | Mitigation | Owner | Trigger to revisit |
|---|---|---|---|---|---|---|
| R1 | Card reintroduces full list rebuilds or main-thread I/O, slowing the page again | HIGH | MED | Persistent instance in its own host outside the rebuilt rows (D18), updated in place, no `render()` from card updates, no timer, reader runs in the daemon with a byte budget; AC-11 | `prd-run-impl` (Swift) | `listBuilds` rises in the `perf` step, or a click exceeds 50 ms |
| R2 | A mode save corrupts or resets other prefs | HIGH | LOW | Daemon-only write through the existing merge-then-save path; exact-value validation before any write; a `.bak` copy before an unparsable file is rewritten (D20); AC-1 | `prd-run-impl` (Rust) | any report of footer or keep-running flipping after a mode change |
| R3 | Old daemon ignores the key yet answers success | MED | MED (update window) | App compares reply to request (AC-8); the list shows "Call list unavailable." on any failure, `unknown method` included, and the switch stays usable | `prd-run-impl` | the daemon starts rejecting unknown keys (then the reply check is redundant) |
| R4 | (re-answers R25) A scheduled Claude job loses its muya-mcp tools in Compact: the call is denied, the run does not hang | MED | LOW | c3 (D16, AC-6): a run the scheduler starts carries `MUYA_SCHEDULE=1` and its sidecar lists Full, so the job is exactly what it was before the switch existed. Depends on Claude Code passing its environment to the sidecar under `-p`: checked by OQ-2 before code, fallback c6 (AC-13) if it does not. Not covered: targeted schedules (R10). There is no automatic detection of a later break: a denied call can end in a run saved as Success (`classify`, `native/crates/muya-core/src/schedules.rs:417-453`, keeps only the result text), so the signal is a `run_tool` row in the call list at a scheduled time, or a job that did less than usual | `software-architect` | a `run_tool` record made by a scheduled run; a Claude Code release note about the environment of MCP servers; a user report of a scheduled job that works in Full and not in Compact |
| R5 | (re-answers R6) Compact hides tools that rules and hooks name; now reachable by one click | MED | MED | Helper text says exactly this (locked wording); default stays Full; no "recommended" framing; no stats | `software-architect` | a user report of a hook or deny rule bypassed through `run_tool`; any proposal to default to Compact |
| R6 | Audit reader mishandles a hostile or oversized file | LOW | LOW | Per-line parse, 8 KiB line cap, `O_NOFOLLOW`, byte budget; AC-3 | `prd-run-impl` | the audit gains a second file family or a binary line type |
| R7 | The two-line row cannot show five columns legibly in 288 pt | LOW | MED | Five separate labels, session shortened, mono-width time; AC-9 reads them back | `prd-run-impl` | the list column width changes |
| R8 | (fallback c6 only; dissent recorded at D8) c6 widens a per-tool-rule scheduled job to all 45 tools through `run_tool` while Compact is on | MED | MED if the fallback is built, none under c3 | Under c3 the widening does not exist. In the fallback it is accepted under the operator priority and bounded: Compact only, non-bypass Claude jobs only, only jobs that already trust a muya-mcp tool; a deny rule for `mcp__muya-mcp__run_tool` wins; every such call is in the call list with the real tool name; CHANGELOG states it | `software-architect` | OQ-2 fails (the row becomes live); a report of an unexpected tool reached by a scheduled job |
| R10 | A schedule with a `target` types its prompt into an existing interactive session (`native/crates/muya-core/src/schedules.rs:1368-1372`); it starts no process, so neither c3 nor c6 reaches it. If that session was started in Compact with per-tool rules, a `run_tool` call waits on the session's own prompt. Muya cannot see it: a targeted run is saved as Success the moment the text is sent (`:1375`) | MED | LOW | AS9 (binding); this is the interactive-session case the locked helper text describes; the session keeps the tool list it started with, and the operator answers the prompt once ("don't ask again") or uses Full; the CHANGELOG sentence names targeted schedules | `software-architect` | a report of a targeted schedule waiting in Compact |
| R9 | (fallback c6 only) The launch rule keys on the server key `muya-mcp`; a user who registered the sidecar under another key, or a future plugin-provided registration (`mcp__plugin_<plugin>_<server>__`), is not matched. c3 does not depend on the key | LOW | LOW | AS8; the miss equals today's behaviour (the call is denied); the plugin ships skills only (`claude-plugin/muya-mcp/.claude-plugin/plugin.json`) | `software-architect` | the plugin gains an `.mcp.json`, or the install path registers another key |
| R11 | A save from classic Muya 4's Settings resets `mcpToolMode` to Full: it sends only two keys (`src/components/SettingsModal.tsx:169`, `:175`) through the Tauri command, which hands a whole `AppPrefs` to `app_prefs_set` (`src-tauri/src/app_prefs.rs:11-13`), and a missing `mcpToolMode` deserializes to `full`. The daemon's `prefs.set` merges and does not have this fault (`native/crates/muyad/src/rpc.rs:518-527`) | LOW | LOW | Accepted and recorded (D21, AS11): classic `src/` and `src-tauri/src/` are on the parent protection list; the reset goes to the default, harms no neighbour pref, and the card shows Full at its next load | `software-architect` | the operator reports Compact switching itself off; classic gains a reason to be edited |

## 12.5 Failure modes & recovery playbook

| Component | Failure type | Symptom | Detection | Recovery | Customer impact |
|---|---|---|---|---|---|
| `muyad` RPC `prefs.set` | write error (disk, permissions) | switch reverts, "Could not save the tool mode." | reply is an error | fix permissions, retry the click | none beyond the message |
| `muyad` older build | `unknown method` for `gateway.audit_tail`; key ignored for `prefs.set` | "Call list unavailable."; switch reverts with "Could not save the tool mode." | error reply / reply mismatch | restart the background service (update path) | degraded card, sessions unaffected |
| `gateway.audit_tail` | any other failure (timeout, refused, undecodable reply) | "Call list unavailable."; the switch works | error result in the card | Refresh | list missing until the next successful load |
| `gateway.audit_tail` | directory missing, unreadable, or empty | empty list | `records: []` | none needed; Full mode produces no records | empty-state text |
| Audit file | corrupt lines, partial last line | rows missing | skipped silently | none | fewer rows |
| `~/.claude/muya-app.json` | unparsable | `prefs.get` reads defaults (Full); a save rewrites the file | existing behaviour (`native/crates/muya-core/src/app_prefs.rs:66-72`) | the old bytes are kept in `muya-app.json.bak` before the rewrite (D20); the operator copies values back by hand | the two neighbouring prefs read as defaults, as for any pref save today; nothing is lost from disk |
| Classic Muya 4 Settings save | sends two keys, whole-struct write | `mcpToolMode` back to Full | the card shows Full at its next load (R11) | select Compact again | Compact off until re-selected |
| Scheduled run marker (c3) | `MUYA_SCHEDULE` no longer reaches the sidecar | scheduled job lists 7 tools, `run_tool` denied; run may still be saved as Success | a `run_tool` row at a scheduled time (R4) | switch to Full; reopen D16 | one job class degraded while Compact is on |
| Scheduled launch settings reader (fallback c6 only) | unreadable or oversized settings file | treated as no allow entries | unit table (AC-13) | none | behaviour equals today |
| Resources page | card load slow | none visible: card updates in place, rows untouched | AC-11 | — | none |

## 13. Edge cases and error handling

- **Validation:** values other than the exact strings never reach the file (AC-1).
- **Concurrency:** two quick clicks — the switch is disabled while a save is in flight; the last reply wins. Another process editing the file between merge and save is the pre-existing last-writer-wins of `app_prefs`.
- **Tab churn:** each selection of MCPs reloads once; a reply arriving after the tab changed updates the (hidden) instance only. Two tabs with identical rows still show and hide the card correctly, because the card is not part of the rebuilt rows (D18).
- **Stale replies:** each load carries a sequence number like `inventorySeq` (`ResourcesPage.swift:130`) so an old reply cannot overwrite a newer one.
- **Time:** `ts` is UTC; the card shows local time (the formatter takes the zone as a parameter); an unparsable `ts` shows as-is.
- **Many records:** the reader stops at `limit` and the byte budget; the card asks for and shows at most 8.
- **Day rollover and retention:** the writer prunes at first write of a day (`native/crates/muya-core/src/gateway/audit.rs:95-107`); a vanished file during a read is skipped.
- **Mode applies later:** running sessions keep their list (gateway PRD E16); the "applies to sessions started after the change" line says so.

## 14. Performance & cost budget

| Metric | Target | Hard cap | Measurement source |
|---|---|---|---|
| List rebuilds caused by the card | 0 | 0 | `inv-perf` `listBuilds` (AC-11) |
| Row click on MCPs/other tabs | unchanged | < 50 ms | `inv-click` (existing step) |
| `gateway.audit_tail` bytes read | ≤ 256 KiB | 256 KiB + one line | design (§5); the small-budget case of AC-3 |
| Card reload | no rebuild of the rows | 0 `listBuilds` | `inv-perf` (AC-11) |
| Card height | at most 8 record rows | 8 | `GatewayCardLogic` cap (AC-8) |
| Main-thread work added | one in-place update per reply | no file or RPC wait on main | design (§5) |
| Storage growth | none new | none | §6 |

No LLM cost involved.

## 15. Out of scope

- Argument values, per-record detail view, search or filter of the list.
- Clearing, exporting, deleting or revealing the audit log beyond, at most, "Reveal in Finder".
- Per-tool enable/disable, deny lists, usage statistics, error rates.
- Making Compact the default or marking it recommended.
- The Compact list for runs the scheduler starts: they keep Full (D16, AS4). In the fallback only: per-tool permission fidelity for scheduled jobs in Compact (R8) and allow rules outside the three files read (AS6).
- Applying the mode to already-running sessions.
- Any Codex-specific handling of scheduled jobs: the marker is set for them too; whether Codex passes it on is not probed (AS5; approval model at `native/crates/muya-core/src/schedules.rs:376-391`).

## 15.5 Decision log

| # | Decision | Options refuted | Why the survivor won | Decided by | Related AC |
|---|---|---|---|---|---|
| D1 | Mode written through `prefs.set` | a1 app writes file; a3 new RPC; a4 `gw.config` (§3.5) | One writer, existing path; the file is rewritten whole on save (`native/crates/muya-core/src/app_prefs.rs:73-81`), so a second writer would lose keys | `software-architect` | AC-1, AC-8 |
| D2 | Audit read by new muyad RPC with a parser beside the writer | b1 app reads files; b3 sidecar tool | One owner of the format, bounded, off the main thread (the operator-only guard was dropped in round 1, D17) | `software-architect` | AC-3, AC-5 |
| D3 | SUPERSEDED by D8 (kept for the record): R25 answered by the "equivalence-preserving" rule c4 | c1 nothing; c2 unconditional allow; c3 env override; c5 block saving | Drafted as: fixes the locked failure with no added authority and no sidecar change | drafter | — |
| D4 | Card is one persistent instance updated in place; loads on tab open and Refresh only | rebuilding the card in `render()`; polling; reload on window focus | Keeps the `7aef7cf` behaviour; matches "no polling" | drafter | AC-11 |
| D5 | Two-line rows in the 288 pt list column | a wide table in the detail pane (violates "pinned at the top of the MCPs tab above the rows") | Honours the lock | drafter | AC-9 |
| D6 | (shown count changed to 8 by D19; the RPC numbers stand) Limit 20 records shown, RPC default 20, max 100, byte budget 256 KiB | larger or paged lists | "newest N", bounded cost | drafter | AC-3 |
| D7 | SUPERSEDED by D10: tests stay light | a new harness | Operator priority | drafter | — |
| D8 | SUPERSEDED by D16 as the primary answer (kept for the record; it is now the fallback). R25: launch rule c6 replaces c4. In Compact a non-bypass Claude scheduled job gets `--allowedTools` with the three meta-tool names (one comma-joined value) when any `permissions.allow` entry is `mcp__muya-mcp` or starts with `mcp__muya-mcp__`; otherwise nothing | c4 (no-op: a whole-server rule already matches `run_tool`, and it left per-tool-rule jobs denied, which is the locked Failure); c2 (allows tools for jobs that had none in Full: authority without preserved function); c1; c3 (needs the frozen sidecar and an environment path Claude Code does not guarantee); c5; "always allow search/describe" (cannot run anything without `run_tool`) | The only rule under which every job that worked in Full works in Compact. `--allowedTools` adds approvals only and combines with `acceptEdits` (headless docs). The widening to all 45 tools for per-tool-rule jobs is accepted under the operator priority; dissent and bounds in R8 | `software-architect` (Phase 2c gate, 2026-12-10) | AC-6 |
| D9 | `gateway.audit_tail` kept (D2 stands: same shape as the bounded tail read of `sessions.transcript`, `native/crates/muyad/src/rpc.rs:624-642`, guard was one name in the existing app-only list, dropped in round 1 by D17); simplified: reply has no `truncated`, the reader takes the budget as a plain parameter, AC-4's 10 MiB fixture and byte-counting reader are dropped | app reads the files (second parser, main-thread risk); extending `prefs.get` with the records (mixes two owners in one reply); keeping `truncated` (no consumer) | Smallest surface that keeps one format owner and an old-daemon answer the card can show | `software-architect` (Phase 2c gate) | AC-3, AC-5 |
| D10 | Test weight: 8 acceptance criteria (still 8 after round 1: AC-6 and AC-13 are alternatives), 4 Rust tests + 1 Swift test + 1 verify step + 3 added assertions. AC-2 folded into AC-1, AC-4 into AC-3, AC-7 into AC-8, AC-10 into AC-9; the 20 MiB reload and its timing removed from AC-11; the fallback repetition reduced to one `position=first` assertion | keeping 12; dropping the perf guard (R1 is the locked Failure "page becomes slow again"); dropping AC-8 (the older-daemon window is real: the daemon answers success for a key it ignores, `native/crates/muyad/src/rpc.rs:518-527`) | Each kept AC guards a locked Failure or a contract edge; nothing kept twice | `software-architect` (Phase 2c gate) | AC-1..AC-12 |
| D11 | AC-12 diffs against `7aef7cf`, not `main` | `main...HEAD` (prints 21 files today: the parent feature is on this branch only, so the AC could never pass) | A protection check must be able to pass | `software-architect` (Phase 2c gate) | AC-12 |
| D12 | Open question 1 closed: the plugin form is not claimed. The plugin ships skills only (no `.mcp.json`), the sidecar is registered as a `mcpServers` key in `~/.claude.json`, and the product's texts use `mcp__muya-mcp__` (CHANGELOG, SKILL.md `:236-238`, `SERVER_NAME` at `native/crates/muya-mcp/src/main.rs:26`). The key is assumed to be `muya-mcp` (AS8, R9) | deriving names from the matched entry incl. the plugin form (untestable claim about a registration that does not exist) | Resolved from the tree, with a labelled assumption for the one fact the tree does not pin | `software-architect` (Phase 2c gate) | AC-6 |
| D14 | (its `gateway.audit_tail` half is SUPERSEDED by D17; the `prefs.set` half stands) No caller check for `mcpToolMode` on `prefs.set`; `gateway.audit_tail` stays app-only | refusing the key for `Caller::Agent` (an app peer verified only by kernel cdhash is classed `Agent`, `native/crates/muyad/src/lib.rs:1700-1706`; the switch would fail while the other two prefs still save: security degrading function, against the operator priority) | (The first half of this reasoning, that the list's guard adds no degraded state, was overturned by D17: the card has its own calls and would lose its list while the switch still saves.) The list sits on a page whose `resources.inventory` is already app-only, so its guard adds no new degraded state; the switch must behave like every other pref | `software-architect` (Phase 2c gate) | AC-5 |
| D15 | The scheduled-run answer (c3, and c6 in the fallback) is scoped to schedules that launch a process; targeted schedules recorded as AS9 / R10 | passing flags to running sessions (not possible) | Honest scope | `software-architect` (Phase 2c gate) | AC-6 |
| D13 | Corrections: §3.5 a2 cites AC-8 (was AC-9); AC-1 cites the test at `native/crates/muyad/tests/rpc.rs:639` (AC-2 cited `src/rpc.rs:638-648`, which is transcript code); a rejected `mcpToolMode` applies none of the request's keys; the card shows Full for any stored value other than exactly `compact`; guards sit in the existing app-only check at `native/crates/muyad/src/rpc.rs:446-448` | — | Accuracy | `software-architect` (Phase 2c gate) | AC-1, AC-5 |
| D16 | R25: scheduled runs keep the Full list (c3). The sidecar's `compact_mode()` answers Full when its environment has `MUYA_SCHEDULE=1`, the marker both scheduler spawn paths already set (`native/crates/muya-core/src/schedules.rs:668`, `:752`). The scheduler is not changed. A probe (OQ-2) runs before code; if the marker does not reach the sidecar under `claude -p`, the launch rule c6 is built instead (AC-13) and the sidecar stays untouched | c6 as primary (a settings reader that copies part of Claude Code's rule resolution; misses hooks, managed settings, `--settings`, `CLAUDE_CONFIG_DIR` and sub-folder jobs; widens a per-tool job to all 45 tools; fires for nothing on the operator's machine today); c1 / not touching the launch (leaves the one regressing job class denied, one click away); a new variable set only for non-bypass Claude jobs (needs a scheduler change and a prefs read at launch, and still lets a bypass job's hooks and tool-naming prompt change under it); c2; c4; c5 | It prevents the locked Failure for every launched job with the least machinery: one condition in one function, both ends owned by Muya, no added authority, nothing derived from Claude Code's settings. This partly reverses the parent's D8 (`docs/prd-mcp-gateway.md:829`), which refuted an environment variable as the source of the mode because "the agent client, not Muya, sets the sidecar's environment": the prefs file stays the source, and the variable is an override only for runs whose environment Muya itself sets at spawn; whether the client hands it on is exactly what OQ-2 checks. Dissent kept: Compact's context saving does not reach scheduled runs (AS4), and the answer rests on an undocumented environment path (AS10), which is why the probe and the fallback exist | `software-architect` (prd-review round 1, 2026-12-10) | AC-6, AC-12, AC-13 |
| D17 | `gateway.audit_tail` has no operator-only guard | keeping the app-only guard (an app peer verified only by kernel cdhash is classed `Agent`, `native/crates/muyad/src/lib.rs:1700-1706`; in that state the guard would refuse the list while the switch on the same card still saves: security degrading function, against the operator priority. It also protects nothing: agents do not reach the RPC socket, `native/crates/muyad/src/rpc_bridge.rs:124-125`, and a same-user process reads the files directly) | Function first; one less state to explain; AC-5 keeps one caller class and F1's extra table line in `restore.rs` is not needed | `software-architect` (prd-review round 1, 2026-12-10) | AC-5 |
| D18 | The card lives in its own host above `listStack` in the same scrolling view and is shown or hidden by tab; it is never a child of the rebuilt rows. One trigger list: `select(tab:)` to MCPs, `didShow` on MCPs, top of `refreshInventory()` | adding the tab to the `specs == shownRows` comparison (keeps the card inside the rebuild path, so every future change to the skip has to remember it); re-adding the instance in the rebuild path (the Phase 2c text: with equal rows on two tabs the rebuild is skipped and the card is neither added nor removed); loading only from the Refresh button's closure (the `inv-refresh` hook and fallback mode would not reload it) | Removes the interaction with the render-skip instead of patching it; the perf fix of `7aef7cf` cannot be touched by the card | `software-architect` (prd-review round 1, 2026-12-10) | AC-9, AC-11 |
| D19 | The card shows at most 8 records (the RPC keeps default 20, max 100); every failure of the list call shows the one line "Call list unavailable." and leaves the switch usable (replaces the old-daemon-only text) | 20 two-line rows (pushes the server rows more than a window down in a 288 pt column); an inner scroll area (a scroll view nested in a scroll view); separate texts per error kind (no action differs for the operator) | The lock says "newest N" and leaves N open; the rows the tab exists for stay reachable | `software-architect` (prd-review round 1, 2026-12-10) | AC-8, AC-9 |
| D20 | Before a prefs save rewrites a file that does not parse, the old bytes are copied to `muya-app.json.bak` (best effort) | recording it as an assumption only (the save would then make a typing slip in one key permanent for the other two) | The locked Failure names "resets other prefs"; a copy keeps them recoverable at no cost to the save path | `software-architect` (prd-review round 1, 2026-12-10) | AC-1 |
| D21 | Checked as asked: the daemon's `prefs.set` merges, so the native Settings palette never resets `mcpToolMode` (existing test `prefs_keep_the_mcp_tool_mode`). Classic Muya 4's Settings does reset it to Full on save (R11); accepted and recorded, not fixed | editing classic `src/` or `src-tauri/src/` (parent protection list); changing the serde default of the key in `muya-core` (breaks the existing lenient-read test and the meaning of a missing key) | The reset goes to the default and harms no other pref; classic is not where new work goes | `software-architect` (prd-review round 1, 2026-12-10) | — |
| D22 | Round 1 corrections: AC-3 fixture and expected `ts` order written out (F7); "the run record shows the denial" removed everywhere, since `classify` keeps only the result text and the status can be Success (F8); AS9 confirmed binding, CHANGELOG sentence names targeted schedules, R10 notes the Success-at-send record (F9); pure helper `claude_launch_args` named for the fallback's argv assertion (F10); the time formatter takes a time zone and the test uses UTC (F11); N6/D38 no longer cited for the single-writer rule (F12); width cite is `ResourcesPage.swift:206`, test counts agree in §10 and D10, threat scenarios counted (F13); AC-11 reordered (F4); AC-13 added as the fallback's own ID | — | Accuracy | `software-architect` (prd-review round 1, 2026-12-10) | AC-3, AC-8, AC-11, AC-13 |

## 16. Production-readiness checklist

- [x] §1.5 Intent Lock present, dated, not contradicted
- [x] Risk Register with design-changing risks, mitigations and agent owners
- [x] Failure Modes & Recovery rows per dependency and component
- [x] Use cases with concrete personas
- [x] All `SYSTEM.md` references verified (cite check run; see §0)
- [x] Industry claims have URLs; `[NEEDS-WEB-VERIFY]` kept only for the tool-count guidance, which is not load-bearing here
- [x] Compliance rows present
- [x] Security threat model with six scenarios (§9)
- [x] Performance budget with numbers
- [x] No effort, person-day or sprint estimate appears
- [x] Migration story: no breaking change; old daemon handled (R3)
- [x] Decision log complete
- [x] §16.5 filled
- [x] §16.7 filled
- [x] §17.5 complete
- [x] Open questions numbered and agent-owned (OQ-2 resolved 2026-12-10: PASS → c3, recorded in the progress file)
- [x] No P0/P1 risk without owner
- [x] Rollback semantics: nothing destructive; setting Full returns to today's behaviour

## 16.5 Longevity & 10-year operations

| Concern | Requirement | This PRD's answer |
|---|---|---|
| Dependency lifecycle | EOL/LTS and health of load-bearing dependencies | No new dependency. Uses in-tree RPC, `serde_json`, `chrono` already in `muya-core`, AppKit controls already in use. The one external contract is that Claude Code passes its environment to a stdio MCP server (c3): undocumented, checked by OQ-2, watched through R4. The fallback's contract is Claude Code's permission-rule syntax and `--allowedTools` (c6) |
| Upgrade path | Major upgrades without downtime | The card tolerates an older or newer daemon: unknown method and key-ignored cases are handled (R3). Daemon restarts on update (SYSTEM.md §15.5) |
| Schema & data evolution | Old rows stay readable | The reader keeps six fields and skips lines it cannot parse; new audit fields are ignored, removed ones show as "-". `mcpToolMode` stays a lenient plain string (`native/crates/muya-core/src/app_prefs.rs:34-39`), so a future third mode degrades to Full |
| Key & certificate rotation | No unrotatable credential | No secret added |
| Backward compatibility | Contract-change policy | `prefs.set` and `prefs.get` stay additive; `gateway.audit_tail` has a fixed small reply; additions only |
| Vendor lock-in exit | Exit if a vendor changes terms | c3 reads nothing of Claude Code's; if the environment path closes, scheduled runs behave as with no rule at all and D16 is reopened. Only the fallback reads Claude Code's settings file shape |
| Capacity headroom | 10-year growth | Reader cost is bounded by the byte budget, independent of audit size (cap 50 MB by the writer) |
| Operator handover | Runbook | SYSTEM.md §15.8, this PRD, the verify step `gateway`; a new engineer reads those three |
| Observability durability | Signals survive changes | The card is itself the view over the audit; the debug hook `gw-card` and verify step keep it testable without the UI |

## 16.7 Golden Path

The operator opens Resources → MCPs in a fresh throwaway HOME: the "MCP Gateway" card is first, shows Full and the empty-state text. The operator selects Compact: `~/.claude/muya-app.json` now holds `"mcpToolMode":"compact"` with the other keys untouched, the helper text appears, and a new sidecar `tools/list` returns 7 tools. A seeded `run_tool` audit line appears as a row after Refresh with time, session, meta-tool, real tool and outcome, `listBuilds` unchanged throughout. A sidecar started the way a scheduled run starts it (`MUYA_SCHEDULE=1`) still lists all 48 tools while the pref says compact. This is the `gateway` step plus the `perf` additions of `native/app/verify-resources-inventory.sh` and AC-6 (AC-13 in the fallback).

## 17. Open questions

1. **Does Claude Code deliver `--allowedTools` entries for MCP names in the plugin server form exactly as the settings entry reads?** — Status: **closed** by `software-architect` at the Phase 2c gate (D12). The question does not arise: the plugin provides no MCP server, so no `mcp__plugin_...` name exists for the sidecar. What remains is the server key, recorded as AS8 with R9.
2. **Does a variable in the environment of `claude -p` reach the stdio MCP server it starts?** — Status: **closed** 2026-12-10 by `prd-run-impl` (step 0): PASS — the stub read `MUYA_SCHEDULE=1` under `claude -p` (Claude Code 2.1.341), so c3 was built and AC-13 does not apply. Original plan: Probe: run `claude -p --output-format json --permission-mode acceptEdits --strict-mcp-config --mcp-config <file> -- "Reply OK"` with `MUYA_SCHEDULE=1` set on the `claude` process, where `<file>` names one throwaway stdio script (kept outside the repository) that, at process start and always, writes a scratch file holding either the value of `MUYA_SCHEDULE` it sees or the literal `unset`, and answers `initialize` and `tools/list` with an empty list. The probe starts no Muya process and loads no other server, and runs with the binary that `claude_bin()` resolves (`native/crates/muya-core/src/agents.rs:48`). **Pass:** the file holds `1` → build c3 (AC-6 applies, AC-13 not applicable). **Fail:** the file holds `unset` → build the fallback c6 (AC-13 applies, AC-6 not applicable). **No file at all** is inconclusive (the server never started, no usable `claude` login, the flags are refused): rerun the probe, and do not pick c6 on that outcome. The result, the `claude --version` and the branch taken are written into the progress file's Decisions section; nothing goes to the operator. Why it is open: the MCP docs do not say what a stdio server inherits (§18 [2]); arrival of `MUYA_*` variables was observed for interactive sessions only.

## 17.5 Assumption register

| # | Assumption | Why this was the most defensible choice | What would invalidate it | Risk row |
|---|---|---|---|---|
| AS1 | The card shows N = 8 records (RPC default 20, max 100), byte budget 256 KiB | Eight two-line rows keep the server rows within one scroll in a 288 pt column; one audit line is under 1 KiB so the budget is ample | The operator asks for more history | R6 |
| AS2 | Five columns as two-line rows in the 288 pt list column | The lock pins the card above the server rows, which live in that column | The list column is widened or the card moves | R7 |
| AS3 | `ASSUMPTION: (fallback c6 only, not in force under c3) the operator accepts that c6 lets a per-tool-rule scheduled job reach every muya-mcp tool through run_tool while Compact is on / the locked priority is operational quality over security and the locked Failure is a scheduled session denied in Compact; no rule keeps both the job working and the per-tool limit without reopening the frozen sidecar / the operator states that per-tool limits must hold for scheduled jobs in Compact` | See D8 | The operator's statement, or a report of an unexpected tool reached by a scheduled job | R8 |
| AS4 | `ASSUMPTION: the locked line "Applies to sessions started after the change" and the lock's "sets mcpToolMode for sessions started after the change" hold as written (the pref is set and every session the operator or an agent starts follows it), while runs the scheduler itself starts keep the Full list / the lock's Failure names a scheduled session in Compact as the thing that must not break, the goal says the card must not endanger scheduled runs, and a run that never enters Compact cannot break in it; no card text is added or changed, the CHANGELOG states it / the operator says scheduled runs should get the Compact list too (then: a per-schedule opt-in, a new PRD)` | Keeps §1.5 unchanged and the scheduled jobs exactly as they were | See left; in the fallback branch scheduled launches do follow the mode | R4 |
| AS5 | Codex scheduled jobs get no handling of their own: the marker is set for them as for Claude jobs, and whether Codex passes it to the sidecar is not probed | Codex approvals are `--ask-for-approval never` with a sandbox (`native/crates/muya-core/src/schedules.rs:376-391`), a different model; no evidence of the same denial | A report of Codex scheduled jobs failing on `run_tool` | R4 |
| AS6 | `ASSUMPTION: (fallback c6 only) what decides a scheduled job's muya-mcp access is a permissions.allow entry in the user, project or project-local settings file of the job folder / those are the three files an operator edits on his own machine and the only ones the reader opens; it does not see hooks that approve or block a tool, managed settings, a file passed with --settings, a settings directory moved by CLAUDE_CONFIG_DIR, or the project settings of a parent folder when the job folder is below the project root / a report of a job that works in Full and is denied in Compact with its rule in one of those places` | A miss equals c1: the call is denied, nothing else changes | See left | R4 |
| AS7 | An unknown `via`/`outcome` value is shown raw, not hidden | The audit sanitizer maps unknowns to `unknown` today; showing raw is honest | The writer starts emitting values the card cannot show | R6 |
| AS9 | `ASSUMPTION: the locked Failure "a scheduled/headless session in Compact stalls on a permission prompt" is answered for schedules that launch claude -p; a schedule that targets a running interactive session is governed by that session's own permission prompts / Muya passes no flags to a session that already runs, and the lock gives interactive sessions the helper text, not a launch rule / the operator reports a targeted schedule waiting in Compact and wants it handled` | Binding (confirmed in round 1): c3 and c6 both act only where the scheduler starts a process | See left | R10 |
| AS8 | `ASSUMPTION: (fallback c6 only) Claude Code knows the sidecar under the server key muya-mcp, so its tools are named mcp__muya-mcp__<tool> / the sidecar advertises that name (native/crates/muya-mcp/src/main.rs:26), the changelog and the skill text tell users to write rules with it, and the plugin registers no server; the app-side registration takes the name from the caller (native/crates/muyad/src/rpc_resources.rs:131), so the tree does not pin it / a registration under another key or through a plugin .mcp.json` | Fallback: no match, behaviour as today; the builder confirms the key at the registration call site and reports a different one to `software-architect` instead of widening the match | A different key at the registration call site | R9 |
| AS10 | `ASSUMPTION: under claude -p a stdio MCP server inherits the environment of the claude process, so MUYA_SCHEDULE=1 reaches the sidecar / it was observed for interactive sessions on the operator's machine, and nothing in the docs says a server gets less; the docs do not say it gets everything either / the probe OQ-2 fails, or a later release filters the server environment` | Tested before code (OQ-2) with a specified fallback | See left | R4 |
| AS11 | `ASSUMPTION: a reset of mcpToolMode to Full by a classic Muya 4 Settings save is acceptable / classic is frozen by the parent protection list, the reset lands on the default and touches no other pref, and the card shows the true value at its next load / the operator reports Compact switching itself off and wants it kept` | Recorded instead of fixed (D21) | See left | R11 |

## 18. Appendix — Research log

- [1] https://code.claude.com/docs/en/headless — accessed 2026-12-10 — in `-p` an unapproved call is denied; `--allowedTools`, `--permission-mode acceptEdits`, `--permission-prompts none`; `--bare`. Evidence grade for `--allowedTools`: read from the documentation only. No `claude -p` run with the flag and an MCP tool name was made in this research, so "adds approvals, does not restrict, combines with `acceptEdits`" is the documented meaning, not an observed one. It carries only the fallback c6.
- [2] https://code.claude.com/docs/en/mcp — accessed 2026-12-10 (re-read in full in round 1) — `--env` / the `env` key give a stdio server a variable; Claude Code sets `CLAUDE_PROJECT_DIR` "in the spawned server's environment"; `--strict-mcp-config` loads only the servers passed with `--mcp-config`. The page does not say whether a stdio server inherits the parent environment. The earlier note "user reports of limited or missing environment" came from a web search and stays unverified. Observed, not documented: sidecars of interactive sessions on the operator's machine carry the parent's `MUYA_*` variables (devil's advocate, round 1); `-p` not observed → OQ-2.
- [3] https://docs.docker.com/ai/mcp-catalog-and-toolkit/dynamic-mcp/ — accessed 2026-12-10 — Docker's Dynamic MCP: `mcp-find`/`mcp-add`, on by default, switchable; no call-log view found.
- [4] https://code.claude.com/docs/en/permissions — accessed 2026-12-10 (Phase 2c gate) — MCP rule forms: `mcp__<server>` and `mcp__<server>__*` match every tool of the server, `mcp__<server>__<tool>` one tool; allow globs only after a literal `mcp__<server>__` prefix; plugin-provided servers are named `mcp__plugin_<plugin>_<server>__`; a deny at any level cannot be overridden by `--allowedTools`. Headless page, same date: tools not listed in `--allowedTools` "run if they need no approval"; under `acceptEdits` other calls "still need an `--allowedTools` entry or a `permissions.allow` rule"; in `-p` a call that needs approval is denied.
- `[NEEDS-WEB-VERIFY]` — Anthropic's published guidance on tool-count thresholds for lazy loading (not load-bearing).
- Internal: `docs/prd-mcp-gateway.md` (G11, D8, D36, D38 for the lenient read, R6, R25, E16, protection list `:380-394`), commit `7aef7cf`.
