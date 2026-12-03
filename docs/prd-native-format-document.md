# Mini-PRD — Format Document in the Muya 5 editor

## 1. Problem
The operator (2026-12-03): "file formatter var mı json/xml vb. burayı çoğalt lütfen."
There is none: `grep -rn "func format" native/app/Sources` finds only the hex dump and a
status-field helper. A one-line JSON file or a minified XML has to be read as one long
line, and the editor has no way to lay it out.

## 2. Scope
In: a **Format** button in the editor toolbar (⌥⇧F) that rewrites the open file's text
for JSON, XML (also HTML and SVG), CSS and Markdown tables-free whitespace tidy:
- JSON: pretty-print, **key order preserved**, strings/numbers kept byte-exact;
  JSONC-style `//` and `/* */` comments and a trailing comma are tolerated and kept out
  of the output only where they were comments (comments are preserved on their own line).
- XML / HTML / SVG: one element per line, nested indent, self-closing tags kept,
  comments / CDATA / doctype kept verbatim, the contents of `pre`, `script`, `style`
  and `textarea` never touched.
- CSS: one declaration per line, braces indented.
- Every supported language: trailing whitespace removed, exactly one final newline,
  the file's own indentation unit (`AutoIndent.unit`) used.
Out: languages where a wrong guess corrupts code — Swift, Rust, Python, YAML,
JavaScript/TypeScript, shell. The button is disabled there and says why.
The formatter is ours; no external binary (prettier, xmllint) is called.

## 3. Acceptance criteria
- AC1: formatting is pure and total: for every supported language `format(format(x)) == format(x)`,
  and the formatted text parses back to the same data (JSON round-trip, XML element tree).
- AC2: JSON keys keep their order; escapes (`ç`, `\\`, `\"`), big numbers
  (`1e400`, `-0`), empty object/array and deep nesting survive unchanged.
- AC3: broken input is never written: an unparsable file leaves the buffer untouched and
  reports where it failed (line and column).
- AC4: XML/HTML: `<pre>`/`<script>`/`<style>`/`<textarea>` content is byte-identical
  before and after; attributes are not reordered or re-quoted.
- AC5: one undo step puts the file back exactly as it was; the caret stays in range and
  the dirty state and Save follow the edit.
- AC6: the button is enabled only for a supported, editable file; its tooltip names the
  language when disabled.
- AC7: Swift tests for the formatter, a live run through the debug socket
  (`editor-format`), and the suites 5.0.8 already runs stay green.

## 5. Integration
- Logic: new `Sources/Logic/DocFormat.swift` — `DocFormat.supports(SyntaxLanguage)`,
  `DocFormat.format(_ text:language:indent:) -> Result<String, DocFormat.Failure>`.
  Pure, no AppKit, unit-tested in a new `Tests/FormatTests.swift`.
- Language detection reuses `SyntaxLanguage.detect(path:)`; the indent unit reuses
  `AutoIndent.unit` (already cached as `EditorTextView.indentUnit`, L: Tab work).
- UI: a `PillButton` named Format next to Wrap / Map / Diff in `EditorSession`
  (`Sources/App/EditorPane.swift`), applied through the existing text view so the
  undo manager, the dirty flag (`refreshChrome`) and the highlighter all see one edit.
- Shortcut ⌥⇧F through the same path as ⌘S (`EditorTextView.performKeyEquivalent`).
- Debug hook `editor-format` in `Sources/App/Debug.swift`, next to `editor-save`.
