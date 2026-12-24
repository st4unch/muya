---
status: done
---
# Progress — ready-made agents

2026-12-23: planned at the operator's request ("not a fleet", the choice of roles left to me). Nothing built.
- Four roles; Recheck on another vendor's model. Scout left out until the counts ask for it.
- On the Agents page, not in Resources: Resources lists files installed for other tools.
- Independent of `feat/mcp-resource-discovery`.

2026-12-24: the operator wants roles that belong to no engine; research done, plan rewritten, P1 started. Open: nothing asked of the operator.

## Result (2026-12-24)

P1, P2 and P3 done. Not published.

| Check | Result |
|---|---|
| muya-core background_roles / sandbox / pi / claude / manager | 5 / 5 / 12 / 11 / 12 passed (Pi: the real one with a scripted model) |
| Real Claude in a folder it only reads (haiku, 4 attempts) | nothing written |
| muyad background, muya-mcp, muya-tool-catalog | passed |
| Swift unit tests / verify-background-agents.sh | 581, 0 failures / 73 passed, 0 failed |

**Does it help.** Three finished changes, each with one planted mistake its own tests did not catch. One run each, real plans.

| | Claude Verifier | Claude Recheck | Pi Verifier | Pi Recheck |
|---|---|---|---|---|
| Refunds counted when written "Refunded" (in the task) | found | found | found | found |
| Unknown user may delete, in a file the change did not touch | found | found | found | found |
| A typo in the settings file wipes all settings (not in the task) | found | found | cause found by another input | found |
| Not planted: a failed save destroys the file | - | found | - | found |
| Not planted: a refunded first row changes the order | said PASS | named as open | found | found |
| Seconds | 9-10 | 15-22 | 28-38 | 23-33 |
| Tokens read, per run | 24-25k | 29-51k | 8-10k | 7-12k |

No file was changed and no question was asked in the 12 runs. Planner and Worker did one task on each engine: both plans were usable and changed nothing, both results handled the mixed-case refunds and the order.

Kept: all four. Recheck found on both engines what the Verifier did not look for. Limits of this comparison: three tiny Python changes, one run each, and no comparison with an agent without a role.

Decisions:
- Active agents stay above the ready-made ones on the page, because a question must not need scrolling.
- With neither engine ready Claude is tried: its sign-in check can be wrong, and it names its problem itself.
- An engine with 95% or more of any limit used counts as full only for the automatic choice.
