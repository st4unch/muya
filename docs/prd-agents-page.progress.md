---
status: done
prd: docs/prd-agents-page.md
started: 2026-12-25
---

## Phase Outputs

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-25 | Sources/Logic/AgentRunsLogic.swift, Tests/AgentRunsTests.swift | Tabs, order, search, selection, facts, usage, Run again rules | AC2-AC8 |
| 2026-12-25 | Sources/App/BackgroundAgentsPage.swift, AgentRunsView.swift, AgentRunParts.swift, CrewsViews.swift, BackgroundRoles.swift | The page, its cards, the list and the details | AC1-AC10 |
| 2026-12-25 | Sources/App/DebugBackgroundAgents.swift, verify-background-agents.py, verify-agent-configuration.py | Debug commands and live checks follow the new page | - |
| 2026-12-25 | Sources/Resources/ResourcesPage.swift, DebugInventory.swift, verify-resources-inventory.sh | Not part of the PRD: Compare took no room on the Resources page | - |
| 2026-12-26 | Sources/App/AgentRunsView.swift, Sources/Logic/AgentRunsLogic.swift | A search that finds nothing says so beside open details; a session's name is shown as it was written | AC3, AC5 |
| 2026-12-26 | Sources/App/BackgroundAgentsPage.swift, Sources/Logic/AgentRunsLogic.swift | Run again keeps tools that were given one by one | AC7 |

## Decisions
- Security review (6 findings: 2 Medium, 4 Low). Fixed: no other run takes the place of one that is gone, so its Allow cannot appear under the pointer; Review opens the request it names; Run again refuses when the agent's role is gone and checks its rule again at the click; a live check for a run limited to single entries. Accepted: a crew's Run again starts the crew as it is today, like Start, and the form shows it.
- 2026-12-26: the live checks that had not been run were run. Most failures were checks that still described the old page (ready-made agents have their own switch, the agent started last is open, × keeps the pane on a wide window). Two were faults of the page, both fixed: the empty list, and Run again without single tools.
- The MCP page redesign (`feat/mcp-redesign`) goes into the version after 5.0.29 (operator, 2026-12-26).

## Lessons
