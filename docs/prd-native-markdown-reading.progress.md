---
status: done
created: 2026-12-03
---

# Progress — Markdown reading

- 2026-12-03: PRD written after the operator reported the rendered view as poor reading.
- 2026-12-03: done. Parser moved to `Sources/Logic/MarkdownDoc.swift` (tables, task lists, images,
  setext headings, front matter, lazy continuation); the view is `Sources/App/MarkdownView.swift`
  on an explicit TextKit 1 stack. Proof: Swift tests 408/0 (21 new markdown checks),
  `verify-markdown.sh` RESULT: PASS, screenshots `native/app/build/markdown-{dark,light}.png`.
  AC1–AC7 all met; the measured column was checked at a 1453pt and a 473pt pane.
