# Mini-PRD: Agents page, new layout

- Date: 2026-12-25
- Type: mini-PRD
- Scope gate: mini-PRD applies: no new technology, schema, service or permission decision. App only; `muyad` is unchanged.
- Review: `prd-review` was not run. The operator approved the picture and the deviations and asked for it in 5.0.29.

## 0. Intent Lock (closed)

Locked: 2026-12-25, by the operator (picture of the wanted page, and "add it to 29").

| Field | Locked value |
|---|---|
| Actor | The operator on the Agents page |
| Success | Crews and ready-made agents are cards on top; below, Running and History are tabs over one box with a list on the left and the details of one run on the right |
| Failure | Something the old cards could do cannot be reached, a permission question is hidden, or text is cut or unreadable in dark, light or on a 14-inch display |
| Out of scope | The Configuration view itself, the daemon, the Control page |
| Naming | Crews, Ready-made agents, Running, History, Search runs, Run details, Token usage, Run again |

## 1. Problem
The page is one long list of cards. With a few runs, the crews and the answer of an agent are far apart.

## 2. Scope
- In: header with Configuration and New agent, crew and role cards, Running/History, search, list and details, Run again.
- Out: storing the task of an agent. It may hold a secret and stays in memory only.

## 3. Acceptance Criteria
- [ ] AC1: Crews and ready-made agents show as cards, with Start on the card and Change/Delete/Edit in its menu.
- [ ] AC2: Running holds every agent that is open and every crew run that can be stopped; History holds the others. Both tabs show their count.
- [ ] AC3: Search filters both tabs by name, engine, model, folder, task, goal, state and who started it.
- [ ] AC4: Details offers all of: answer in full with Copy, questions with Allow and Deny, message field, Stop, Close, Remove, problems and notes; for a crew its steps, the answer field, Stop and Remove.
- [ ] AC5: When the page opens and an agent asks something, that agent's details are open.
- [ ] AC6: A message that is being typed survives every change of the list and of the selection.
- [ ] AC7: Run again opens the form with name, engine, model, folder, role, tools, permission and project rules of that run, and starts nothing by itself. The task is filled in while Muya still has it; when it is gone or was cut, the form says so. Single tools, which have no button in the form, go along and are named.
- [ ] AC8: An agent or crew run that was limited to entries of the Password Store has no Run again, and the details say why.
- [ ] AC9: Below 760 points the details open over the list, and × goes back to it.
- [ ] AC10: Colours come from Theme tokens only.

## 4. Protection List
- `background.*` calls and their parameters; `BackgroundAskCard` (what is approved is what is read); the Control bar; the forms' checks.
- At most the start of a reply is in the list; the whole one is fetched when its details open.

## 5. Integration
- Service: `BackgroundCenter` (`native/app/Sources/App/BackgroundCenter.swift`) stays the only source; the page only shows and asks.
- Convention: `ModalParts.swift`, `ThemeKit.swift`, `BackgroundAskParts`; pure logic in `Sources/Logic` with unit tests.
- Risk of breakage: the live checks read the old cards. The debug commands and `verify-background-agents.py` change in the same commit.

## 6. Decisions

| # | Decision | Why | Decided by |
|---|---|---|---|
| D1 | Every run keeps its own details view, also while another one is shown | A half-typed message is kept without extra state | drafter |
| D2 | Run again only fills the form | The operator sees what will run; a stored task could leak a secret | operator |
| D3 | No Run again for limited runs | Only a session can hand on entries (`may_hand` in `manager.rs`), so a new start would drop the limit | drafter |
| D4 | Accent colour of Muya instead of the purple of the picture | One accent in the whole app, readable in both themes | drafter |

## 7. 10-Year Operation

| Topic | Answer |
|---|---|
| Dependency lifespan | No new dependency |
| Schema | Unchanged; `permission`, `createdMs` and `limited` are read from what `muyad` already sends, and are optional |
| Keys | No new secret |
| Backward compatibility | An older `muyad` sends the same records |
| Runbook | `native/app/verify-background-agents.sh` |

## 8. Assumption Register

| # | Assumption | Why | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | A ready agent belongs to Running | Its process lives and it can be closed | The operator looks for it in History | Low |

## 9. Open Questions
None.
