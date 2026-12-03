# Mini-PRD — Markdown reading in Muya 5 (Native)

## 1. Problem
The operator (2026-12-03): "md editör çok kalitesiz bir okuma tecrübesi sunuyor."
Today's Markdown view (`Viewers.markdownView` → `MarkdownRenderer.render`) is one
NSTextView with a flat attributed string:
- a table (`| a | b |`) is not parsed at all — its lines are joined into one paragraph,
  so every table in our own docs reads as noise;
- text fills the whole window, so a wide window gives 180-character lines;
- `lineSpacing: 2` on 14pt body, headings with no air, a horizontal rule faked with
  40 `─` characters, code blocks whose background is drawn per glyph (ragged, no padding)
  and unhighlighted;
- a quote is only an indent — no bar;
- `- [ ]` task lists, `![](image.png)` images and setext headings (`===` underline)
  show as literal text;
- no find bar in the rendered view.

## 2. Scope
In: a readable rendered view — measured column, typographic scale, real tables,
padded and syntax-highlighted code blocks, quote bar, hairline rule, task checkboxes,
inline images (local paths), setext headings, lazy list continuation, find bar (⌘F).
Out: editing in the rendered view (the Edit/Preview toggle stays), footnotes,
math, HTML blocks, remote images (not fetched — alt text instead).

## 3. Acceptance criteria
- AC1: a GFM pipe table renders as a table with a header row and aligned columns
  (parser returns `.table`, the view lays out one block per row/cell).
- AC2: body text is at most ~740pt wide and centred in a wider window; at a narrow
  window the text still uses the full width minus the gutter.
- AC3: a fenced code block has a padded background that spans the column, monospaced
  text, and `swift`/`json`/… fences are syntax-coloured with the editor's palette.
- AC4: `> quote` has a vertical bar; `---` is a hairline, not characters; `- [ ]` /
  `- [x]` render as ☐ / ☑ with the box dimmed and the text intact.
- AC5: `![alt](relative.png)` next to the file shows the image, scaled to the column;
  a missing or remote image shows its alt text.
- AC6: ⌘F opens the find bar in the rendered view and finds a word.
- AC7: Swift tests, `verify-markdown.sh` (new) and the suites 5.0.8 already runs stay
  green; dark and light screenshots recorded.

## 5. Integration
- Parser: `MarkdownBlock` / `MarkdownParser` stay in `Sources/Logic/FileLogic.swift`
  (unit-tested in `Tests/FileTests.swift`); new cases and the table parser go to a new
  `Sources/Logic/MarkdownDoc.swift` so FileLogic keeps its size.
- View: `MarkdownRenderer` moves out of `Viewers.swift` into a new
  `Sources/App/MarkdownView.swift`. `Viewers.markdownView` keeps its signature and the
  `(NSView, String)` contract, so the Edit/Preview toggle, the open-files list and the
  large-file fallback (`LargeFile.decide`) are untouched.
- The view is built on an explicit TextKit 1 stack (NSLayoutManager + NSTextContainer),
  the same construction the editor uses (`EditorPane.swift`), because `NSTextTable`
  (tables, padded code blocks, the quote bar) is a TextKit 1 feature.
- Code colouring reuses `SyntaxScanner` + `MonacoPalette` from the editor — no second
  highlighter.
- Debug hooks (`md-blocks`, `md-metrics`) go next to the existing `md-edit` in
  `Sources/App/Debug.swift`; `verify-markdown.sh` drives them like `verify-editor.sh`.
