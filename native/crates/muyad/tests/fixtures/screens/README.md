<!-- Created by Claude — Classification: INTERNAL -->
# Screens the ready-state readers are tested with

Escape sequences that draw one 100 x 30 screen; a line break only separates the rows. `muyad/tests/screens.rs` says what each must be read as.

| Files | Where they come from |
|---|---|
| `claude/*` without `rebuilt-` | Recorded from Claude Code 2.1.358 on 2026-12-24, no prompt submitted |
| `claude/rebuilt-{busy,permission,permission-edit,permission-mcp,plan,empty-after-turn}` | Text of real screens of 2.1.317 (`muya-core/tests/screen-golden.json`); their attributes were not recorded |
| `claude/rebuilt-{question,empty-suggestion,editor}` | Rebuilt, never seen by the recorder |
| `codex/*` without `rebuilt-` | Recorded from Codex 0.144.4 on 2026-12-24, no prompt submitted |
| `codex/rebuilt-*` | Rebuilt, never seen by the recorder |
| `opencode/rebuilt-*` | Rebuilt around the excerpts of opencode 1.18.32 in `muya-core/src/opencode.rs`. No screen of opencode 2 was seen |

To add one, run `screens_record.rs` (its head says how), look through the file for private text, and add it to `screens.rs`.
