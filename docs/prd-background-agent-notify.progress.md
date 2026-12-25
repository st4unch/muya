---
status: done
prd: docs/prd-background-agent-notify.md
started: 2026-12-24
---

## Phase Outputs
- Built on `feat/agent-end-notice` (`6987e16`..`657bbee`), merged as `e96d6c4`. Suites: notice 24, screens 6, background 8, broker 4, agent_mcp 7,
  rpc 15, refresh 4, term_tools 3, all passed; `verify-background-agents.sh` 122 PASS on the merged code. 27 of 27 negative controls red.

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-25 | `muya-core/src/background/notice.rs`, `notice_reply.rs`, `manager.rs`; `muyad/src/notice_host.rs`; `tests/` | End notices for owners, screen readers for Claude, Codex and OpenCode, tests | AC-1 to AC-20 |

## Decisions
- The reply field is `muyaNotice`; the broker removes it from the results of other servers.
- Names in a line have at most 24 characters. Crew lines carry the run id when lines are joined. The operator gets at most 4 notifications an hour.
- Deviation from AC-14: after a key during removal, the rest of the line stays in the box, because removing it could take the operator's text.
- A Claude outside of every tab hears through its channel (`way: "channel"`), if its session file names the conversation.
- Security review of `3fffb0b`: 0 Critical, 0 High, 3 Medium, 7 Low, all repaired.
- Delta review: one blocking finding, repaired before the push. OpenCode's shell mode is drawn like its box for prompts, so the box counts
  only while the whole `commands` hint is seen below it. A tab under about 44 columns (72 with token usage) therefore holds the line.
- OpenCode 2.4.6 is recognised by the form that its own interface code draws; no real screen of it has been seen yet.
- Held on purpose: Claude in vim visual mode, Codex in vim normal mode, an unknown form of a box. The line waits; nothing is typed.

## Lessons

## Review for 5.0.28 (2026-12-25)
- A question that was answered before its owner heard of it is no longer told; the next question of the same turn is.
