---
status: active
prd: docs/prd-agent-profile-delegation.md
started: 2026-12-18
---

## Decisions

- The product has two use paths. A caller can use a resource in its current session through `load_resources` or delegate to a separate worker through `open_session`. Both are verified by the resulting work.
- Start with visible terminal workers to reuse the existing session lifecycle. The background-session work remains paused.
- Reuse search for selection and extend the existing session launch surface for execution. A Claude-specific skill can run in Claude even when Codex is the delegator.
- Use the currently installed Mini-PRD workflow as the first acceptance task and verify the PRD and progress file before an implementation diff.

## Architecture review

- Accepted the reviewer recommendation to reuse the launch surface, resolve resources by inventory ID, keep the task separate from the loaded instructions and correlate launch/result explicitly with the worker.
- Incorporated provider compatibility checks, relative skill roots, caller-bound replay handling and a verified workspace with no fallback. The existing event-only result for Codex and OpenCode is insufficient for this use case.

## Independent PRD review

- Final independent verdict **APPROVE (90/100)**. The reviewer found no open specification blockers after the dependency schema, legacy reference authorization and measurable AC9 fixtures were added.
- The separate adversarial pass raised risks around workspace binding, source revision and reference scope, lost launch replies, effective provider permissions, and nested delegation limits. The revised PRD specifies the controls and their acceptance tests.
- Live gates remain pending. For each provider, verify the actual CLI version, applied profile, effective permissions and acknowledgment for the exact task ID. Run both the multi-skill design/review example and the non-PRD workflow without needing a Claude worker.
- The standalone `prd-devils-advocate` skill was absent on this machine. The independent challenger used the `spec-first-feature` adversarial rubric.

## Changes

| Date | File | Change | AC |
|---|---|---|---|
| 2026-12-18 | `docs/prd-agent-profile-delegation.md` | Initial workflow and acceptance criteria | AC1–AC6 pending |
| 2026-12-18 | `docs/prd-agent-profile-delegation.md` | Current-session resource loading and scoped reference reads | AC7–AC8 pending |
| 2026-12-18 | `docs/prd-agent-profile-delegation.md` | Generic skill composition and independent review corrections | AC9–AC10 pending |
| 2026-12-19 | `docs/prd-agent-profile-delegation.md` | v2 rewrite after a second independent review (62/100) | AC1–AC17 renumbered, all pending |

## v2 decisions (2026-12-19)

- One delivery path for all providers: the worker fetches its skill through Muya MCP. That call is the acknowledgment. Native profile mapping is out of scope.
- The dependency manifest, compatibility records and workflow limits moved to a later PRD. They are not needed for load or delegate.
- P0 probe comes first. Only the CLI versions, flags and MCP configuration are checked so far. **No provider has yet been shown live to call a Muya tool on its first turn.**
- Selected-resource workers run attended. `open_session` defaults to `unattended: true`, which would give a worker more permission than its caller.
- Usage metrics added at the operator's request. Claude keeps `skillUsage` (count and last use per skill). No equivalent counter for agents was found.

## P0 probe results

| Provider | Version | Muya tool on first turn | Prompt detection | Local usage record |
|---|---|---|---|---|
| Claude Code | 2.1.353 | Clean HOME stopped at theme chooser. First-turn load passed with local model fixture | Screen question/options or registry waitingFor, fixture passed, live not proven | Not proven in disposable HOME |
| Codex | 0.179.0 | Clean HOME stopped at sign-in. First-turn load passed with local model fixture | Live MCP approval dialog, list_terminals returned waitingFor null | Not proven |
| OpenCode | 2.5.1 | Yes, one search_resources call, total 0, SubQ Savant 1.4 Free | Permission required screen parser passed fixture, live prompt not proven | Skill/agent fields not proven |

2026-12-19 · Built debug ptyd, muyad, MCP and Swift app. Used run-dev.sh with a fresh HOME, private service port and local MCP registration. Sent open_session with unattended=false and a first message asking for a resource count. Inspected sessions, terminal text, list_terminals and sidecar stdin after 13 seconds per launch. All three waitingFor values were null. The current OpenCode opener still selects auto mode. This does not prove an attended delegation. Claude 2.1.78 on PATH rejected agents --json, so the capable 2.1.353 binary was made available to the isolated stack. Versions measured with --version.

From native, cargo test -p muya-core --lib the_permission_dialog_is_found_with_its_command and cargo test -p muya-core --test screen_subagents permission_prompt_wins each passed 1/1. No real account keys or transcripts used. Rule 13's pair cannot be tested at P0 because neither tool exists at this revision. Onboarding is before tool approval. Treat delegation as unverified for these configurations until a real attended probe, without inferring that an authenticated CLI failed the pre-allowed pair.

## P1 · Load verification (2026-12-19)

P0 commit `4c4112da`. The P1 rerun adds the local-model observations to the table above. All commands below run from `native/` with the project build environment. Built the debug app with `bash app/build.sh` and the services with `cargo build -p muyad -p muya-ptyd -p muya-mcp`. Only disposable homes, fixture inventory and private test sockets were used.

| AC | Result | Command and observation |
|---|---|---|
| AC1 | PASS (live CLIs) | `bash app/verify-resource-load.sh` exited 0. OpenCode tab 1 PID 51723, Codex tab 2 PID 51948, Claude tab 3 PID 52045. Each CLI wrote result.txt with role-marker-7f3 and template-marker-91c. All 9 source digests matched file bytes, trust and notice matched. Each tab list and MCP parent PID remained unchanged during the task. |
| AC2 | PASS | `cargo test -p muya-core --test resource_load` 12/12 overall. Six separate cases rejected absolute, parent, symlink, hardlink, dotenv and 66560-byte reads with INVALID_REFERENCE and no content. |
| AC3 | PASS | Same core test and `bash app/verify-resource-load.sh`. Claude using the Codex handle got FORBIDDEN. Editing SKILL.md yielded RESOURCE_CHANGED. Restarted only the fixture muyad, which recovered 3 tabs in 81 ms. A new load worked and the old ID returned RESOURCE_NOT_FOUND. |
| AC4 | PASS | `cargo test -p muyad --test rpc resource_load` 1/1. Real daemon and PTY with a fixture registry. Wrong kind and six skills returned INCOMPATIBLE_RESOURCE, unknown ID returned RESOURCE_NOT_FOUND, no partial data. Outside search worked and load returned UNVERIFIED_CALLER, also through the real sidecar in `python3 -I app/verify-mcp-resources.py target/debug` (20/20). |
| AC5 | PASS | `cargo test -p muya-core --test resource_load` hook and plugin returned metadata, no command or document, no sentinel. The existing discovery check also exercised scanned fixtures. |

- Live test boundary. OpenCode used its default free model with synthetic data. Claude and Codex ran their installed interactive CLIs against deterministic loopback model responses, with per-tool approvals in temporary configuration. The model fixture derives marker strings from the actual tool results. The CLIs call the sidecar and write the files. Authenticated vendor inference, native usage record fields, and attended delegation under rule 13 remain **not proven**. Codex showed a real MCP approval prompt without a waitingFor signal before the per-tool grants were added.
- ID selection and instruction extraction are shared with discovery. A single skill accepts load_id and relative_path alone. With several skills use the existing id field to choose a loaded skill, avoiding ambiguous paths. Each reference is pinned on first read. All linked files are refused using descriptor-relative opens and link counts. This is stricter than allowing in-folder links because the existing reader never follows links.
- Session access requires current ancestry, a live Muya tab and its canonical working directory under a pushed root on every request. The daemon keeps at most 16 handles per caller for one hour, removes expired or dead owners on access, and checks every covered file before returning a reference. The tests cover eviction, folder binding, disabled resources, total size and edited references. No hour-long wall-clock expiry run.
- Targeted catalog checks passed. `cargo test -p muya-tool-catalog --test catalog` 10/10, `cargo test -p muya-mcp --test gateway` with filters `full_list`, `meta_tool_descriptions_are_final`, `compact_mode` 4/4 combined, `cargo test -p muya-mcp --test connect version_line` 1/1. Full list 57, compact list 9.
- Stopped before P2. No changes to launch behaviour, usage collection, release metadata or the PRD.
