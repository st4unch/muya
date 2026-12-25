<!-- Created by Claude — Classification: INTERNAL -->
# Screens the ready-state readers are tested with

Escape sequences that draw one screen of 100 x 30, or of the width at the end of the name; a line break only separates the rows. `muyad/tests/screens.rs` says what each must be read as.

| Files | Where they come from |
|---|---|
| `claude/*` without `rebuilt-` | Recorded from Claude Code 2.1.358 on 2026-12-24 and 25, no prompt submitted. `empty-unfocused`: after the terminal reported that it lost the focus |
| `claude/rebuilt-{busy,permission,permission-edit,permission-mcp,plan,empty-after-turn}` | Text of real screens of 2.1.317 (`muya-core/tests/screen-golden.json`); their attributes were not recorded |
| `claude/rebuilt-{question,empty-suggestion,editor}` | Rebuilt, never seen by the recorder |
| `codex/*` without `rebuilt-` | Recorded from Codex 0.144.4 on 2026-12-24 and 25, no prompt submitted |
| `codex/rebuilt-*` | Rebuilt, never seen by the recorder |
| `opencode/rebuilt-*` without a version | Rebuilt around the excerpts of opencode 1.18.32 in `muya-core/src/opencode.rs` |
| `opencode/rebuilt-2.4.6-*` | Rebuilt from the interface code (MIT) inside the program file of opencode 2.4.6: prompt, footer, search bar, subagent composer, permission, question, dialogs. The program was not started, so no real screen of it was seen; colours and texts beside the box are made up, and so is where a hint is cut (`-cut-`, `-no-hints`, `-long-folder`) |

To add one, run `screens_record.rs` (its head says how), look through the file for private text, and add it to `screens.rs`.
