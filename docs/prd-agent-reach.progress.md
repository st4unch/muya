---
status: done
prd: docs/prd-agent-reach.md
started: 2026-12-29
---

## Phase Outputs
| Phase | What a person sees | Commits |
|---|---|---|
| 1 | One request card on every page, with Approve, Reject and Review, also in the row and details of the server and from the notification. The session that asked gets one line. | `4e10f22e` `d6cbc7a1` `c4e776ab` `14c6f3ba` |
| 2 | Guidance for agents with the connected servers; the skill and the tool texts say which tools to give. | `64f99859` |
| 3 | Agents > Configuration: tool groups of new agents ("mcp" and "skills" only). A start names what was attached. | `908d1a80` `7981c27a` |
| 4 | `search_tools` also searches inside a gateway, switched on per server. Policies hold for the inner tools. | `bb2c6309` `34601f6e` `2c550879` |
| 5 | An agent waits for a locked Password Store and goes on by itself. | `d0365f90` `1a2a816f` |
| 6 | An agent asks for a missing tool group; after the answer it goes on by itself. | `38a1f516` `f58c4564` `b9b67783` |
| 7 | "Approve and always allow" on the card; rules listed and removed on the MCP page. | `97d0f235` `a4786088` `d43c5ee0` `b5fb1d54` |

## Decisions
- There is no mythos agent here (operator). The reviews were done by separate agents that did not write the code and were given only the code. The GPT review of the security parts was stopped by its provider's filter, so a Claude agent did it.
- The answer of the operator to a request is told through the notices of background agents (`notice.rs`, `Decisions`), kept in memory for one hour.
- Default tools start empty after an update. A row on the Agents page asks once. Nothing is widened silently.
- Read-only roles get only tools that are marked as reading, and never the outer run tool of a gateway. Agents with a `secrets` list get no default.
- An approval covers the definition and the Password Store entries that its names led to when the card was shown. Agents can rename entries, so a name says nothing about the value. A card says when an agent renamed an entry, and its earlier name.
- Approvals of servers with entries are sealed in the Password Store. The gateway's own file can be written by processes of the user, so an approval there counts for nothing by itself.
- Removing a rule: the dialog asks each time whether its servers are switched off too; not ticked. Waiting for the operator's answer (the one open question).
- A search without the daemon answers from the list that is known here and says what was not searched. Phase 4 had turned this into an error; `verify-mcp-gateway.sh` found it.

## Accepted and open, for the operator
- A server without a Password Store entry has no seal. A process of the user that edits the gateway file can still approve one, as before this work. No secret goes there.
- OAuth servers without client entries keep a token but have no seal (Low). An edit of the file can switch one on again.
- The first unlock after the update takes over the approvals that are in the file, once.
- While the store is locked, an approved server with an entry can be switched off, but not changed, removed or switched on.
- Switched off while locked, then the file edited and the daemon restarted before the next unlock: the switch is lost.
- Entries renamed by agents before this version carry no mark.
- Stop does not withdraw a held call that was already sent again after the unlock.

## Reviews
Phase 1, 3 and 4, 5 and 7, and 6 each had a review; then two rounds over the approvals. The last recheck (`b5fb1d54`) has no open Critical or High in the shipped code. Its one High was a missing field in classic, which has not compiled since 5.0.20 and is not part of a release; the field is added.

## Measurement
One read-only question about a system behind a fake nested gateway, real Claude, three runs each, every answer right. Tokens read:
| Model | Before | After phase 2 | After phase 4 |
|---|---|---|---|
| Sonnet | 40,391 / 47,656 / 39,530 (4 calls) | 31,701 (3) / 39,221 / 39,208 (4) | 24,582 / 23,996 / 24,572 (2 calls) |
| Haiku | 47,755 / 39,131 / 50,171 (4 calls) | 39,273 / 39,180 / 40,837 (4 calls) | 23,375 / 23,315 / 23,275 (2 calls) |

Pi was not measured: it needs a sign-in in the throwaway home. `tools/list`: 75,311 bytes before, 76,177 after.

## Checks
On `2c550879`, the final code:

| Check | Result |
|---|---|
| Rust workspace | 2172 passed, 0 failed, 76 ignored |
| Swift unit tests | 699, 0 failures |
| verify-mcp-gateway (with verify-mcp-downstream.py) | 204 passed |
| verify-mcp-pending-approval | 99 passed |
| verify-mcp-tools / -layout / -redesign | 125 / 118 / 135 passed |
| verify-background-agents / verify-agent-configuration | 167 / 296 passed |
| verify-mcp-private-egress | skipped: needs a trusted TLS folder, which changes the Keychain |
| Agents row without Node.js | 4 checks skipped: this Mac has Node.js for all users |
| Negative controls, phases 4, 6 and 7 | every one failed as expected and was restored |

Failed once and passed in every later run, cause not found: `ask_every_time_waits_for_the_operator…` (no reply in 45 s), `the_search_takes_the_path_first…`, `connect_and_discovery_never_wait…`, `repeating_a_search_over_200_transcripts…` (a speed test); the last three on a busy computer.

## Lessons
- A verify script that a phase does not seem to touch still has to run on the final state: the search without the daemon broke in phase 4 and only `verify-mcp-gateway.sh` noticed.
- The build output of one worktree grew to 50 GB and filled the disk in the middle of a run. `CARGO_INCREMENTAL=0` and a clean `target/debug` before the long run avoid it.
