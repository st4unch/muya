---
status: done
prd: docs/prd-history-search.md
started: 2026-12-25
---

## Review
Inline by the implementer (operator rule: no subagents unless asked).

## Results
| Criterion | Evidence |
|---|---|
| 1-5 | `history_search_tests.rs` (9 tests), in the app `verify-history-search.sh` |
| 6, 8, 9 | `muya-core/tests/history_tools.rs`, in a HOME of its own |
| 7 | 600 files, 1026 MB, release build: first search 0.10-0.26 s, the same again 2 ms |
| 10 | `verify-history-search.sh`, screenshots in both themes looked at |

## Decisions
- `read_history` is a tool of its own instead of more arguments for `read_session`: that one is about a running session and its state.
- Codex lists its latest 100 conversations only, OpenCode a limited number too. Folder and name of the others come from their files, so a hit always has a card.
- A hit is a message, on the card and in the preview. Among equal passages the newest is shown.
- Codex and OpenCode conversations that another one started are left out: what counts comes back in the first one.
- Scope gate: mini-PRD. No new dependency, no stored data, no access decision; one tool more is not a breaking change.
