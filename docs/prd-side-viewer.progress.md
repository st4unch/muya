---
status: active
prd: docs/prd-side-viewer.md
started: 2026-12-27
---

## Changes
All of section 2, plus what the screenshots showed: the editor was empty when it opened in a new pane (its separator line had no
height and took all of it), the link underline stayed behind when the terminal got narrower, the composer's hint lay over its chips,
the board's note wrapped in the header.

## Checks (2026-12-27)
Swift tests 675 / 0. Live: path-links, queue, rail, editor, markdown, files, files-panel, files-bottom, inspector, p3, p4, p6,
laptop-layout, text-layout, dividers pass. `verify-files.sh` fails 24 lines when it runs beside other scripts; 5.0.31 does the same.

## Decisions
- The inspector makes room while a document is open and the window is narrower than 1700 pt, and comes back after.
- `verify-editor.sh` opens its diff on the Files screen: beside the terminal the diff is the one-column one.
- No prd-review run: it needs subagents, which the operator starts only on request.
