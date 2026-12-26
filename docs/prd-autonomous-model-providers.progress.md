---
status: active
prd: docs/prd-autonomous-model-providers.md
started: 2026-12-25
---

## Phase Outputs

Before the review closed: AC-20 (form and review), the wording of §7.5 and §7.7 were written with tests, because none depends on an open decision.

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-25 | `ProviderForm.swift`, `verify-agent-configuration.py` | Unlock before the list of entries | AC-20 |
| 2026-12-25 | `provider_test.rs`, `model_providers_test.rs` | 401 and 403 sentence | AC-18 |
| 2026-12-25 | `tools.rs`, `broker.rs`, `background.rs` | Past conversations closed to background agents | AC-18 |
| 2026-12-25 | `providers_add.rs`, `provider_test.rs`, `handed.rs`, `broker.rs`, `manager.rs`, `crew_run.rs`, `tools.rs`, `credstore.rs` | Agents add checked providers; entries handed to agents and runs | AC-1 to AC-18, AC-26 to AC-28 |
| 2026-12-25 | `AgentConfigView.swift`, `ProviderForm.swift`, `Notifications.swift` and their logic | The choice, the check before Save and Approve, who added what, notices | AC-20 to AC-23 |
| 2026-12-25 | `verify-agent-configuration.py` | Live: a tab, a background agent and a crew add providers | AC-20 to AC-25 |
| 2026-12-25 | `providers_tests.rs` | Files of 5.0.28 in both directions | AC-19 |

## Decisions

- **A list also binds operations and SSH servers.** Which entry they use stands in a file, so an agent with single entries can use them only with an entry it was given. `ssh_open` and CyberArk accounts are refused beside a list. (Found by the adversarial review; §7.6 changed.)
- **The check before a save uses a stored key only where that save would take it:** the same server, not changed outside Muya. A plain test keeps the stricter rule: exactly the stored destination.
- **The operator's check is bound to what was shown** (`rev`, and the place for a review), like the approval itself.
- **A crew member seated by an older Muya** has no known owner and does not count as the operator.
- **A program that `run_with_secrets` starts belongs to the agent that asked for it,** although Muya is its parent: the same tools and entries. When that agent has ended, the program has none. (Found by the review of the merged release.)
- **A running program of an agent is never forgotten.** Only programs that have ended leave the list; when 512 run, the next one is refused. (Second review of the same part.)
- **The record is compared again under the lock,** right before the key is used for a check. (Same review.)
- **An approved MCP server keeps using its own credentials** for an agent with single entries: the operator approved server and credential together, and attaching `mcp` is a choice.
- **Masks are taken before and after a call,** so a lock in the middle lets nothing through.

## Open

- Providers that an agent added are not marked in the pickers for a model, only on the Configuration page.
- An agent without a sandbox can reach what the operator's own programs reach. That was so before 5.0.29.

## Lessons

- Live checks that start the app must not run beside each other when they replace the app: a new copy waits up to 20 s for every other copy with the same bundle id, and sends no terminal size until then.
- Live checks must not run while the same `target` folder is being built, nor with daemons built without `test-hooks`.

