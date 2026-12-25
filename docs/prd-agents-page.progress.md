---
status: active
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

## Decisions
- Security review (6 findings: 2 Medium, 4 Low). Fixed: no other run takes the place of one that is gone, so its Allow cannot appear under the pointer; Review opens the request it names; Run again refuses when the agent's role is gone and checks its rule again at the click; a live check for a run limited to single entries. Accepted: a crew's Run again starts the crew as it is today, like Start, and the form shows it.
- Not run on this machine, on the operator's word: the live checks `verify-background-agents.sh`, `verify-agent-configuration.sh`, `verify-laptop-layout.sh`, `verify-resources-inventory.sh`. Seen here: unit tests (656, 0 failures) and the page in mock mode, dark, light, 760, 1024 and 1440 wide.

## Lessons
