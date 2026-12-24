# PRD: Agent crews

- Date 2026-12-24 · Muya 5 only · Builds on `prd-background-agents.md`, `prd-default-agents.md`, `prd-agent-tools.md`
- Operator, 2026-12-24: group agents into crews that each finish their own kind of work unattended; have Claude, Codex or OpenCode write a crew; let each of them call a whole crew or a part of it. Watch for: endless retries, a clear "done", work shared over a todo, parallel agents in each other's way.

## 1. What it is

A **crew** is a written definition: members (who, with which instructions, engine and tools) and steps (what, by whom, after what, and when it is done). A **run** is one goal given to a crew in one folder. Every run has a **todo**, and everything that happens is an item on it.

**Muya leads the run, not a model.** A fixed program in muyad decides which item starts, whether its answer counts, what is tried again and when it is over. Members only do their item. This is the answer to loops and to a vague "done", and it costs no tokens. No crew starts a crew.

## 2. Definition

| Part | Fields |
|---|---|
| Crew | `name`, `description`, `members`, `steps`, `limits` |
| Member | `id`, `does` (instructions), `role` (a ready-made agent) or `files` (`change`, `check`, `read`), `engine`, `model`, `tools` |
| Step | `id`, `title`, `member`, `task`, `done` (list), `after` (steps), `files` (paths it changes), `kind` |
| Limits | `tries` 3, `parallel` 3, `turns` 60, `minutes` 60 per turn |

Kinds: `work`; `plan`, whose answer adds items to the todo and names a member for each; `check`, which judges the items before it; `crew`, which writes a crew (used by "New crew").

## 3. Rules

1. **Only Muya writes the todo.** A member gives its answer as a fixed block; Muya checks it and marks the item. So two agents never write the todo at once.
2. **Done** means: the item has at least one condition in `done`, and the answer gives evidence for each. Without that, the item is not done. A `check` step must be done by a member that did none of the work and cannot edit files.
3. **After a check:** items it fails are opened again with the reason, for the same agent with its memory; then the check runs again with a new agent.
4. **Retries end.** An item is tried at most `tries` times. An unreadable answer, a failed check, a crash and a turn over `minutes` each count. All turns of a run together stay under `turns`. When a limit is reached the run stops at `needs you` and says which item and why.
5. **A question** is an answer too: `blocked` with the question. Items that do not depend on it go on. The operator, or the agent that started the run, answers, and the item opens again with fresh tries.
6. **No collisions.** An item that changes files names its paths; two items run together only if their paths do not overlap, across all runs. Without paths it claims the whole folder and works alone. Reading members are free.
7. **Used-up plan.** An item stopped by a plan limit is not a try. The run waits and goes on by itself, for 24 hours at most.
8. **Restart of Muya.** Runs go on; an item cut off counts as a try and its new agent is told so.
9. Any verified caller (Claude, Codex, OpenCode) may save and run crews, whole or with `only` some steps. It reads, answers and stops only its own runs. A background agent can do none of it. Built-in crews cannot be overwritten or deleted.
10. Members work without asking, as other background agents do; no crew can ask for bypass. At most 6 background agents run at once, crews included.

## 4. Built in

`developer` (PM, coder, reviewer, QA), `daily` (planner, worker, checker), `video` (producer, writer, visuals, designer, checker). Others, such as a hospital crew, are written on request.

## 5. Where it shows

- **Agents page**, section "Crews" above the ready-made agents: a row per crew with its members and steps, Start, Change and Delete; "New crew" takes a description in plain words.
- Runs above them: goal, state and the todo with who does what; a field to answer a question; Stop and Remove.
- MCP: `list_crews`, `save_crew`, `run_crew`, `read_crew_run`, `continue_crew_run`, `stop_crew_run`.

## 6. Integration

| Existing part | Use |
|---|---|
| `background/manager.rs` `start`, `send`, `stop`, `view` | members are ordinary background agents with a `crew` mark |
| `background/roles.rs` `pick`, `Files` | engine choice, file rules |
| `background/tools.rs` `check` | a member's Muya tools |
| `broker.rs` caller by ancestry | Codex and OpenCode tabs are already recognised |
| `muyad/src/rpc.rs` `background.*` | `background.crew.*`, app only |

Protected: agents outside crews, their records and limits; nothing is written to a project except by the members' own work.

## 7. Acceptance

- [ ] AC1 A definition with an unknown member, a circle, no `done`, or a check by someone who did the work is refused with the reason.
- [ ] AC2 A plan adds items; free ones run together, overlapping or unnamed paths one after another.
- [ ] AC3 A failed check opens the named items with the reason and is repeated; at `tries` the run stops at "needs you".
- [ ] AC4 An answer without evidence is not done. A question waits for an answer, and the rest goes on.
- [ ] AC5 A plan limit is waited out without a try; a restart goes on; `turns` ends a run.
- [ ] AC6 Over MCP: save, run, run a part, read, answer, stop; not from a background agent and not on another caller's run. Also from a Codex and an OpenCode tab.
- [ ] AC7 The page, dark and light.
- [ ] AC8 Live: real Claude writes a crew from one sentence, and the developer crew finishes a small task with a planted mistake.

## 8. Risks

| Risk | Answer |
|---|---|
| A member changes files outside its paths | It is told not to. Muya does not enforce this; the check looks at the whole folder |
| A person or a tab works in the same folder | Muya cannot see that. The start window says so |
| Cost | few members by default, `turns`, tokens shown per run |
| The goal is kept on disk, because a run survives a restart | the file is readable only by the user; the window asks not to put secrets in it |

Sources: [Claude Code agent teams](https://code.claude.com/docs/en/agent-teams) (shared task list, dependencies, own files per member), [Why Do Multi-Agent LLM Systems Fail?](https://arxiv.org/abs/2503.13657) (premature end, missing verification), [CrewAI crews](https://docs.crewai.com/concepts/crews) (members and tasks as data).
