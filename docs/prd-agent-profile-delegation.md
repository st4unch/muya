# PRD — Use installed agent profiles and skills from any agent

- Date 2026-12-18 (v2, rewritten after independent review 62/100; v1 is in git history at `110775a5`)
- Scope: a calling agent (Claude Code, Codex or OpenCode) uses an installed skill and an optional agent profile, either in its own session or by starting a worker session that uses them
- Baseline: Muya 5.0.24 plus local resource discovery at `3c9ce351`
- Target: Muya 5 only (`native/`). Classic `src/` and `src-tauri/` are retired and must not change.

## 1. Problem

Muya can already find installed agents, skills, hooks and plugins (`search_resources`, `read_resource`, commit `3c9ce351`). The search ends at a document. The operator builds skill chains, `spec-first-feature` and `mini-prd` among them, and wants every agent to be able to use them. Claude Code, Codex and OpenCode should all be able to run them, in two ways:

1. **Load:** apply the skill in the calling session.
2. **Delegate:** start a separate worker session that applies the skill, then get its result back.

The operator also wants usage metrics: which skills and agents are used, how often and when last.

`spec-first-feature` is one acceptance example. Nothing in the design may be PRD-specific.

## 2. Key design decision: one provider-neutral delivery path

Both paths deliver a skill the same way: **the agent fetches it from Muya over MCP**. Muya does not rewrite each provider's native profile or skill configuration.

Evidence, probed 2026-12-18 on the operator's machine:

| Provider | Version | `muya-mcp` connected | Native profile flag | Native skill folder |
|---|---|---|---|---|
| Claude Code | (record in P0) | yes | `--agent <name>` | `~/.claude/skills` |
| Codex | 0.177.4 | yes (`[mcp_servers.muya-mcp]` in config.toml) | `-p` = a config-file layer, **not** a role plus skills | `~/.agents/skills` |
| OpenCode | 2.5.1 | yes (`mcp.muya-mcp` in opencode.json) | `run --agent <name>` | `~/.config/opencode/skills` |

The native flags differ and none of them takes "this role plus these skills". The MCP connection is common to all three. Therefore:

- **Load path:** the caller calls `load_resources` and gets back an instruction bundle.
- **Delegate path:** Muya opens a worker through the existing `open_session` and sends it a short bootstrap task. The first thing the worker does is call `load_resources` with its `launch_id`. That call is also the worker's **acknowledgment**, and it works the same for every provider. When the work is done, the worker calls `report_session_result`.

Native profile mapping (for example `claude --agent`) is an optional later improvement and is **out of scope** here.

## 3. Phases

Each phase is committed and its gate passes before the next phase starts.

| Phase | Deliverables (max 8) | Gate |
|---|---|---|
| **P0 · Probe** | Measured, not assumed. For each of Claude, Codex and OpenCode: (1) a worker started with `open_session` calls a muya-mcp tool in its first turn without operator input; (2) how its permission prompt is detected today; (3) its exact CLI version; (4) whether it records skill and agent use locally, and in which field. Results go into the probe table in `.progress.md`. | A provider that fails (1), even with the two tools of rule 13 pre-allowed, is marked **unsupported** for delegation. It does not block P1, and a P3 AC for it becomes an expected `INCOMPATIBLE_RESOURCE`. |
| **P1 · Load** | `load_resources` tool, scoped reference reads via `read_resource({load_id, relative_path})`, caller binding, untrusted-content labelling, error codes | AC1–AC5 |
| **P2 · Delegate (Claude worker)** | `open_session` + `profile_id`/`skill_ids`/`request_key`, launch record, bootstrap task, acknowledgment through `load_resources`, `report_session_result`, `read_session(target=launch_id)`, folder rejection in Swift | AC6–AC11 |
| **P3 · Delegate (Codex + OpenCode workers)** | Same flow for the providers that passed P0 | AC12–AC13 |
| **P4 · Usage metrics** | Muya event log, Claude usage reader, `resource_usage` tool, Resources page display. Depends on P1 only for Muya's own events | AC14–AC17 |

**Deferred to a separate PRD** (not needed for the operator's two use paths):
- the `muya.dependencies.json` manifest and legacy compatibility records
- automatic resolution of nested dependencies and workflow-wide limits (depth, node count, worker count)
- native profile mapping per provider

A skill chain still works without them: a skill's own text tells the agent to call `load_resources` or `open_session` again for the next skill, with explicit IDs.

## 4. Rules

### 4.1 Caller identity and folder

1. The caller is identified by the existing process-ancestry resolution (`muya-core/src/broker.rs:473` `resolve_by_ancestry`), never by a session ID the caller supplies.
2. An MCP client that cannot be resolved to a Muya session keeps today's `search_resources`/`read_resource` behaviour. `load_resources`, the new `open_session` fields and `report_session_result` return `UNVERIFIED_CALLER`.
3. **New work, not reuse:** a session-to-folder binding. The caller's folder is its session cwd, canonicalized (symlinks resolved). It must lie inside one of the operator-pushed roots (`muya-core/src/workspace_roots.rs:23` `load_workspace_roots`). This check is repeated on every load, reference read and launch, and returns `FORBIDDEN` when it fails. Today that file only holds a list of roots.
4. A worker's `cwd` must be the caller's folder or a folder inside it. It must already exist. Anything else returns `FORBIDDEN` and opens nothing.
5. **Swift change:** `SplitControl.swift:199` today silently falls back to the selected session's or the home folder when the requested `cwd` is missing. For launches that carry a `launch_id`, the app must refuse instead and report failure to the daemon. Launches without selected resources keep today's fallback.

### 4.2 Resource admission

6. Resources are resolved by exact inventory ID through the existing discovery code (`muya-core/src/inventory/discovery.rs:149`). Names are never guessed.
7. One load: at most 1 profile (kind `agent`) and 1–5 skills (kind `skill`). A wrong kind, unknown ID or disabled resource fails the whole load with `RESOURCE_NOT_FOUND` or `INCOMPATIBLE_RESOURCE`. No partial bundle is returned.
8. Reference reads accept only a relative path to a `.md` or `.txt` file inside the loaded skill's own folder. Rejected:
   - absolute paths
   - `..`
   - symlinks or hardlinks whose target is outside the folder (checked after canonicalization, and by link count for hardlinks)
   - credential-looking files (`.env`, `*.pem`, `*.key`, `credentials*`)
   - script files

   A rejected read returns `INVALID_REFERENCE`.
9. Size caps: 64 KiB per file, 128 KiB for the instruction bundle. Larger returns `INVALID_REFERENCE` with the size.
10. A load handle (`load_id`) is held in daemon memory only. It is bound to the calling session and to a SHA-256 of each file it covers. It expires after 60 minutes, when the caller closes, when the daemon restarts, or when a covered file's hash changes (`RESOURCE_CHANGED`). At most 16 live handles per caller; the oldest is dropped.
11. Reading a hook or plugin never runs it and never changes its install state.

### 4.3 Untrusted content

12. Every bundle and every reference read is returned inside a labelled envelope. The envelope has `source` (inventory ID, scope, path, sha256) and `trust: "installed-resource"`. It also carries a fixed notice: the text is instructions for the task the caller already chose, it grants no permission, and it does not override the operator's or the caller's rules. Skill text never becomes a command-line argument, environment variable or config value of a launched process.

### 4.4 Permissions of a worker

13. `open_session` has no permission-mode parameter today, only `unattended` (default `true`: no permission prompts). For a selected-resource launch `unattended` defaults to **`false`**, and an explicit `true` returns `FORBIDDEN`. The worker is never started with a bypass mode, whatever the operator's global preset is: not Claude `bypassPermissions`, not Codex `--dangerously-bypass-approvals-and-sandbox` or `--approve-for-me`, not OpenCode `--auto`. Only `load_resources` and `report_session_result` may be pre-allowed, for that session only, so the worker can acknowledge and report without a prompt.
14. The worker otherwise uses the operator's normal preset for its provider; a bypass preset is replaced by the provider default. When Muya knows the caller is read-only (Claude `plan`, Codex `read-only`), the worker is started read-only too. If the target provider has no read-only launch, return `FORBIDDEN`.
15. The operator's Vault and MCP approval rules apply unchanged to the worker's own MCP calls.

### 4.5 Launch, acknowledgment and result

16. `open_session` keeps every existing parameter and default. The new optional fields are `profile_id`, `skill_ids`, `request_key`. Using either of the first two makes `request_key` (1–128 chars) required.
17. The pair (caller, `request_key`) maps to exactly one `launch_id`. The same key with identical inputs returns the same `launch_id` and opens no second worker; this survives a daemon restart. The same key with different inputs returns `REQUEST_CONFLICT`.
18. Before asking the app to open a terminal, the daemon persists the launch record: owner, inputs fingerprint, `launch_id`, `task_id`, deadline. The record is a file in Muya's state folder, written atomically with the existing `fsutil.rs` helpers; there are no new package dependencies. The app must claim the record before opening a terminal. A claim after the deadline returns `LAUNCH_EXPIRED` and opens nothing.
19. The worker's first message is a fixed bootstrap text that contains `launch_id`, `task_id`, the caller's task and the instruction to call `load_resources({launch_id})` first. The caller's task text is placed inside the message only, never in the command line.
20. The worker's `load_resources({launch_id})` call is accepted only from the session registered for that launch. This call is the acknowledgment: the state moves from `starting` to `running`.
21. States:
    - `starting` → `running` → `completed` | `failed` | `cancelled`
    - `waiting` while a permission prompt is detected (Claude today; others as P0 found)

    The three final states never change again.
22. Deadlines and their failure codes:
    - no acknowledgment within 60 s → `failed` / `LAUNCH_TIMEOUT`, and only that launch's terminal is closed
    - the terminal exits without a result → `failed` / `RESULT_MISSING`

    The synchronous `open_session` call waits at most 30 s and then returns `launch_id` with the current state.
23. `report_session_result({launch_id, task_id, status, summary, artifacts[]})` is accepted only from the registered worker session and only for its own `task_id`. From another session it returns `FORBIDDEN`. Limits:
    - `summary` ≤ 16 KiB
    - `artifacts` are paths relative to the worker cwd, checked to exist inside it
24. `read_session(target=launch_id)` returns state, summary and artifacts. Only the owner can read it. Records are kept 7 days, at most 500, the oldest dropped first.
25. `send_to_session`, `read_session` and `close_session` on a selected-resource worker are allowed only to its owner (and the operator's own app UI). The exact `launch_id` is resolved before any name match.

### 4.6 Usage metrics

26. Muya appends one event for each successful `load_resources`, each delegated launch and each final state. Fields: time, resource ID, kind, name, provider, session ID, `load` | `launch` | `completed` | `failed` | `cancelled`. Never record task text, skill text, summaries, artifact paths or prompts. A bootstrap load by a worker belongs to its launch and is not counted as a second use.
27. Claude Code skills: read `skillUsage` in `~/.claude.json` (`usageCount`, `lastUsedAt` in ms, keyed by skill name). Verified present on 2026-12-19. It is an undocumented file format, so a missing or changed field means "not measured", never an error. Muya never writes this file.
28. Claude Code agents: no ready counter was found in `~/.claude.json` (`agentUsage` is absent). Count agent-tool calls in the session transcripts by `subagent_type`, deduplicated by tool-use ID. Scan incrementally off the main thread, remembering size and offset per file. Keep only agent name, time and session ID. P4 confirms the exact field names with synthetic transcripts.
29. Codex and OpenCode: use only what P0 item 4 proves. Otherwise the value is `null` and the UI says "Not measured". Never show 0 for something Muya cannot see.
30. Each number carries its `source` (`muya`, `claude-counter`, `claude-transcript`). Muya loads and Claude's counter are different events and may be added. `skillUsage` and transcript counts of the same skill must never be added.
31. A name that matches no installed resource, or matches more than one, is reported as unmatched. It is not assigned by guess.
32. Storage is a local file in Muya's state folder, readable by the user only (0600), at most 90 days or 10,000 events. Nothing leaves the Mac.
33. New read-only tool `resource_usage({kind?, provider?, limit?})` returns per resource: `uses`, `last_used`, `by_source`, plus delegated `completed`/`failed` counts. The **Resources** page shows "Used N times · last used <relative time>" on agent and skill rows and offers sorting by most used and never used. "Never used" lists only resources whose use is measured.

### 4.7 Error shape

Every error is `{code, message, id?}`. The codes are:
- `UNVERIFIED_CALLER`, `FORBIDDEN`
- `RESOURCE_NOT_FOUND`, `RESOURCE_CHANGED`, `INCOMPATIBLE_RESOURCE`, `INVALID_REFERENCE`
- `REQUEST_CONFLICT`, `LAUNCH_EXPIRED`, `LAUNCH_TIMEOUT`, `RESULT_MISSING`

## 5. Acceptance criteria

Each AC is pass/fail and names the check that proves it.
- Rust tests: `native/crates/muya-core/tests/resource_load.rs`, `resource_usage.rs` and `native/crates/muyad/tests/rpc.rs`.
- Live checks: `native/app/verify-resource-load.sh` and `native/app/verify-resource-delegate.sh`, modelled on `verify-caller-binding.sh`, with a throwaway HOME holding fixture skills.

Never use the operator's real skills, keys or transcripts in tests.

**P1 · Load**
- [ ] AC1. From a live Claude, Codex and OpenCode session each, `load_resources` with a fixture skill and profile returns the envelope with the right `source` sha256 values. The agent then writes a file containing the marker `role-marker-7f3` (only in the profile) and `template-marker-91c` (only in the skill reference, read via `load_id`). The caller's session ID and PID are the same before and after, and no new terminal opened. *verify-resource-load.sh*
- [ ] AC2. The following reads each return `INVALID_REFERENCE` and no content. One Rust test per case:
  - an absolute path
  - `../x.md`
  - a symlink to outside the folder
  - a hardlink to outside the folder
  - a `.env` file
  - a 65 KiB file

  *resource_load.rs*
- [ ] AC3. A second session using the first session's `load_id` gets `FORBIDDEN`. After editing the skill file, the old handle gets `RESOURCE_CHANGED`. After a daemon restart, the old handle gets `RESOURCE_NOT_FOUND`. *resource_load.rs + verify-resource-load.sh*
- [ ] AC4. A load with a wrong-kind ID, an unknown ID, or 6 skills fails as a whole with the listed code. An MCP client outside any Muya session gets `UNVERIFIED_CALLER` for `load_resources`, while its `search_resources` still works. *rpc.rs*
- [ ] AC5. `read_resource` on a hook and on a plugin returns metadata. A sentinel file that the hook would create does not appear. *resource_load.rs*

**P2 · Delegate, Claude worker**
- [ ] AC6. A Codex caller delegates a fixture skill to a Claude worker. The test observes all of the following, in order:
  1. exactly one new terminal
  2. state `starting`, then `running` when the worker's `load_resources({launch_id})` arrives
  3. `completed` after `report_session_result`
  4. the worker writes `docs/prd-fixture.md` and `docs/prd-fixture.progress.md`, containing both markers
  5. a before/after file manifest of the workspace shows only those two files added
  6. `read_session(launch_id)` returns the two paths, also after the worker is closed and the daemon restarted

  *verify-resource-delegate.sh*
- [ ] AC7. Concurrency and replay:
  - two concurrent calls with the same `request_key` → one launch ID, one terminal
  - a repeat after a daemon restart → same launch ID, no new terminal
  - same key with a different task → `REQUEST_CONFLICT`

  *rpc.rs + verify-resource-delegate.sh*
- [ ] AC8. Refusals:
  - `report_session_result` from an unrelated session → `FORBIDDEN`
  - from the worker but with a wrong `task_id` → `FORBIDDEN`, and the launch stays `running`
  - `send_to_session` / `close_session` on the worker from a non-owner session → `FORBIDDEN`

  *rpc.rs*
- [ ] AC9. A worker that never acknowledges ends `failed` / `LAUNCH_TIMEOUT` and its terminal is closed. A worker whose terminal is closed before reporting ends `failed` / `RESULT_MISSING`. A late claim returns `LAUNCH_EXPIRED` and opens no terminal. *rpc.rs + verify-resource-delegate.sh*
- [ ] AC10. Folder and permission refusals:
  - `cwd` outside the caller's folder → `FORBIDDEN`
  - a non-existent `cwd` → `FORBIDDEN`, and the app opens no terminal anywhere (no fallback)
  - `unattended: true` with a selected resource → `FORBIDDEN`
  - a caller known to be read-only → the worker's launch is read-only, or `FORBIDDEN`
  - with the operator preset set to bypass, the worker command line contains no bypass flag

  *verify-resource-delegate.sh*
- [ ] AC11. Protected behaviour stays the same:
  - `open_session({name:"existing", agent:"codex"})` with no new fields opens the same kind of session and returns the same response shape as 5.0.24
  - `read_session`, `send_to_session` and `close_session` on ordinary sessions behave as before
  - `search_resources` / `read_resource` from `3c9ce351` pass their existing tests

  *existing rpc.rs tests + verify-mcp-gateway.sh*

**P3 · Codex and OpenCode workers**
- [ ] AC12. AC6 repeated with a Codex worker (Claude caller) and with an OpenCode worker (Codex caller). Both reach `completed` with the two files and markers. *verify-resource-delegate.sh*
- [ ] AC13. A provider marked unsupported in P0 returns `INCOMPATIBLE_RESOURCE` before any terminal opens. *rpc.rs*

**P4 · Usage metrics**
- [ ] AC14. After 2 loads of a fixture skill and 1 completed delegation of it, `resource_usage` returns `uses: 3` from source `muya`, with `completed: 1`. The worker's bootstrap load adds nothing. The event file has mode 0600 and contains none of the task, skill or summary marker strings. *rpc.rs*
- [ ] AC15. With a synthetic `~/.claude.json` holding `usageCount: 7`, the skill shows 7 from `claude-counter`. With the key missing, malformed JSON or a wrong type, it shows `null` and no call fails. The file's bytes are unchanged. *resource_usage.rs (new, muya-core/tests)*
- [ ] AC16. Synthetic transcripts with 3 agent-call records, two of them sharing one tool-use ID, count 2 unique uses. Appending one call and rescanning gives 3 and reads only the appended bytes. An unknown name is reported as unmatched. *resource_usage.rs*
- [ ] AC17. The Resources page shows the count and last use for a measured skill, "Not measured" for an unmeasured provider, and sorts by most used. Screenshots in dark and light. *verify-resources-inventory.sh*

## 6. Protected behaviour (must not break)

- `open_session` without the new fields: same defaults, same response, same permission presets.
- `read_session`, `send_to_session`, `close_session` for every existing session, and `close_session`'s "only sessions Muya opened" rule (`muya-core/src/broker.rs:3623`).
- `search_resources` and `read_resource` from `3c9ce351`.
- Global Claude, Codex and OpenCode configuration is never written. Nothing is installed into `~/.claude/skills`, `~/.agents/skills` or `~/.config/opencode/skills`.
- Terminal close, recovery, Sessions history and the menu bar keep their current behaviour.
- The operator's running Muya is never killed or restarted by tests.

## 7. Integration (verified 2026-12-18 against this worktree)

| What | Where | Note |
|---|---|---|
| Caller by process ancestry | `muya-core/src/broker.rs:473` | reuse |
| `open_session` handler | `muya-core/src/broker.rs:2372` | extend with the new fields |
| Readiness only for Claude; others return `requested` | `muya-core/src/broker.rs:2414` | replaced by the MCP acknowledgment for selected-resource launches |
| Close only Muya-opened sessions | `muya-core/src/broker.rs:3623` | keep, add owner check |
| Operator-pushed roots | `muya-core/src/workspace_roots.rs:23` (`load_workspace_roots`), `:32` (`set_…`) | reuse the list; the session binding is new |
| Resource snapshot | `muyad/src/inventory_host.rs:275` | reuse |
| Rank / resolve by ID | `muya-core/src/inventory/discovery.rs:82` / `:149` | reuse |
| App opens the terminal | `app/Sources/App/SplitControl.swift:198-219` (`openAgentSession`) | add the launch claim and the no-fallback rule (line 199) |
| Opener payload, `unattended` default | `app/Sources/Logic/SplitLogic.swift:188-201` | extend for rule 13 |
| Tool definitions | `muya-tool-catalog/src/muya_tools.rs:92`, `muya-mcp/src/main.rs:427` | add the new tools and fields; update the tools-list snapshots |
| Resources page | `app/Sources/Resources/ResourcesPage.swift` | show usage |
| PTY lifecycle | `docs/SYSTEM.md` §15.3 | unchanged |

References: [Agent Skills specification](https://agentskills.io/specification) · [Claude Code subagents](https://code.claude.com/docs/en/sub-agents) · [OpenCode agents](https://opencode.ai/docs/agents/) · [OpenCode skills](https://opencode.ai/docs/skills/)
