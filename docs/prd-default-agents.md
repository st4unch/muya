# PRD — Ready-made agents: Planner, Worker, Verifier, Recheck

- Date 2026-12-23 · Muya 5 only · Builds on `docs/prd-background-agents.md` · Target: the release after background agents

## 1. Problem and goal

A background agent starts empty: whoever starts it writes the role, picks the engine and the model each time. The operator wants a few good agents to be there by default, in Agents or Resources. Not a fleet: nothing starts by itself and no agent directs others. The operator or the calling agent picks a role, and use decides what comes next.

## 2. The four roles

A role belongs to no engine: each one runs on Claude or on Pi (operator, 2026-12-24).

| Role | Does | Must return | Strength | Files | Automatic engine |
|---|---|---|---|---|---|
| **Planner** | Reads the project, turns a goal into small steps | Steps, files touched, how each step is checked, open risks | strong | reads only | Claude, else Pi |
| **Worker** | Does one described task, runs the checks nearest to it | What changed, what was checked, what is left | balanced | changes | Claude, else Pi |
| **Verifier** | Runs the checks and compares the result with the task, item by item | PASS or FAIL per item, each with the command and its output | balanced | runs checks | Claude, else Pi |
| **Recheck** | Looks for what the others missed: reads the change without being told their conclusions | Findings with file and line, by weight, or "nothing found" with what was looked at | strong | reads only | Pi, else Claude |

Strength instead of a model name: strong = Claude `opus` / Pi's default model with `--thinking high`; balanced = Claude `sonnet` / Pi's default model with `--thinking medium`.

Research (2026-12-24):
- Claude Code's subagents and Pi's own sample agents (scout, planner, worker, reviewer) use the same parts: name, description, tools, model, instruction text. Only model and tool names differ, so a role holds none of those. ([Claude Code](https://code.claude.com/docs/en/sub-agents), Pi 1.11.0 `examples/extensions/subagent`)
- Anthropic's own long-running setup separates the planner, the one who builds and the one who judges, because an agent praises its own work; a separate judge can be made skeptical. ([source](https://www.anthropic.com/engineering/harness-design-long-running-apps))
- Pi's sample reviewer says shell limits "are not perfectly enforceable" and only asks for them. Muya enforces them: `sandbox-exec` for Pi, Claude Code's own sandbox (`denyWrite` on the folder, tried with 2.1.357: writing failed, `git diff` worked, `dangerouslyDisableSandbox` did not get out).

Not included now: a cheap "Scout" that only searches. It is the first candidate if the counts in rule 7 show Planner being used for plain searches.

## 3. Rules

1. A role is a name, one line of description, an instruction text, a strength and what it may do with files. The text follows the common background instruction.
2. Files:
   - **changes:** as any background agent.
   - **runs checks:** no Edit or Write tool; the shell may write, because builds and tests must. Muya compares the files git tracks before and after; if they differ the card says so.
   - **reads only:** no Edit or Write tool, and the folder is closed for writing by a sandbox on both engines. Permission choices do not apply.
3. The roles are part of Muya and work on a fresh install. They need no file in `~/.claude`, `~/.codex` or the project, and write none.
4. The operator can change engine, model per engine and instruction text of each role, and return to the default. A Muya update never overwrites a changed role.
5. Engine: an explicit `engine` wins, then the operator's choice for the role, then automatic. Automatic takes the first engine of the role that is ready and has plan left (under 95% in every window); if none has, the first that is ready. When it is not the first one, the card says why.
6. Agents choose a role with one optional field, `role`, in `start_background_agent`. An explicit `model` wins over the role's. An agent cannot edit roles. Without `role` everything stays as it is.
7. Counted per role, on this Mac only: started, failed, tokens, last used. No task text.
8. No chaining: no role starts another (background rule 8). The calling agent or the operator passes the result on.

## 4. Where it shows

- **Agents page**, a section "Ready-made agents" between Connections and Agents: four rows with name, description, engine and model, "Used N times", and the buttons Start and Edit. Start opens the existing form with the role filled in.
- **The form** gets "Role" (None, Planner, Worker, Verifier, Recheck).
- **A card** shows the role next to its engine.
- **Not in Resources:** that page lists files installed for Claude, Codex and OpenCode. These belong to Muya and would look like something to install or delete.

## 5. Integration

| Existing part | Use |
|---|---|
| `native/crates/muya-core/src/background/manager.rs` `StartReq`, `Record`, `Permission` | `role` added with `#[serde(default)]`; old records stay readable |
| `background/worker.rs` `SYSTEM_PROMPT` | role text appended |
| `background/claude.rs` `TOOLS`, `background/pi.rs` `args` | tool list per role |
| `background/sandbox.rs` `profile` | a read-only variant |
| `background/usage.rs` | plan left, for the automatic engine |
| `native/crates/muya-tool-catalog/src/native_tools.rs` | the `role` field; tools-list snapshot |
| `native/app/Sources/App/BackgroundAgentsPage.swift` | section, form field, card |
| `feat/mcp-resource-discovery` (load an installed profile) | independent; later a role could name an installed profile |

Protected: agents without a role, the `permission` choices, existing records, auto-allow.

## 6. Phases and acceptance

**P1 · Roles in the engine**
- [x] AC1. Each role starts with its engine, model, tools and text; explicit engine and model win. *background_roles.rs*
- [x] AC2. A read-only Pi role cannot write in the folder by shell or by tool, and can write in `$TMPDIR`. *background_sandbox.rs, real `sandbox-exec`*
- [x] AC3. Claude reads-only roles start with the sandbox settings, and a real Claude cannot write. A Verifier that changes a tracked file is reported on its record. *background_roles.rs*
- [x] AC4. Every role starts on either engine. Automatic skips an engine that is not ready or out of plan, and says so. *background_roles.rs*
- [x] AC5. An agent starts a role over MCP; an unknown role is refused with the list of roles; a start without `role` gives the same arguments as before. *muyad background.rs*

**P2 · Page**
- [x] AC6. The section, the form and the card, dark and light; Edit, then "Back to default". *verify-background-agents.sh*
- [x] AC7. Counts survive a restart and removing the agent. *background_roles.rs*

**P3 · Does it help**
- [x] AC8. Three small tasks with one planted mistake each: Worker, then Verifier and Recheck on the result. One table: found or missed, time, tokens. A role that finds nothing the others miss is changed or dropped before release.

## 7. Risks

| Risk | Answer |
|---|---|
| Claude Code changes its sandbox settings | `failIfUnavailable`; the live test of AC3 runs before a release |
| Opus uses up the plan | the existing low-plan warning; the model of a role can be changed |
| Verifier and Recheck do the same work | AC8 measures it |
