---
status: done
created: 2026-12-03
---

# Progress — Format Document

- 2026-12-03: PRD written after the operator asked for a JSON/XML formatter.
- 2026-12-03: done. `Sources/Logic/DocFormat.swift` (JSON/JSONC, markup, CSS) with
  `Tests/FormatTests.swift`; the Format pill and ⌥⇧F are in `Sources/App/EditorPane.swift`.
  Proof: Swift tests 408/0, `verify-markdown.sh` section 5 RESULT: PASS — key order kept on a real
  `package.json` (data compared with python after the round trip), broken JSON reported at 1:7 and
  left untouched, one undo restores, Swift reports "unsupported".
  Scope note: `.html` is the one markup language in `SyntaxLanguage`, and it covers HTML, XML and SVG.
