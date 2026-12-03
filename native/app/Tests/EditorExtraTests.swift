// Tests for Sources/Logic/EditorExtras.swift and the bracket-depth part of SyntaxHighlight.swift.

import Foundation

func runEditorExtraTests() {
    test("Tab indents the lines you picked, Shift-Tab takes a step back") {
        let doc = "def a():\n    x = 1\n    y = 2\n" as NSString
        // A bare caret: one step of the file's own width, and the caret moves with it.
        let one = BlockIndent.indent(doc, selection: NSRange(location: 9, length: 0), unit: "    ")
        check(one.replacement == "    " && one.range.length == 0, "a caret gets one step")
        check(one.selection == NSRange(location: 13, length: 0), "the caret sits after it")
        // A selection inside two lines indents both whole lines, not the bit that was picked.
        let two = BlockIndent.indent(doc, selection: NSRange(location: 13, length: 10), unit: "    ")
        check(two.range == NSRange(location: 9, length: 20), "the whole lines are what changes")
        check(two.replacement == "        x = 1\n        y = 2\n", "both lines moved one step in")
        check(two.selection == NSRange(location: 9, length: 28), "the lines stay selected")
        // Dragging down the left edge stops at the next line's start; that line must not come along.
        let edge = BlockIndent.indent(doc, selection: NSRange(location: 0, length: 9), unit: "  ")
        check(edge.replacement == "  def a():\n", "a selection ending on a line start indents one line, not two")
        // A blank line keeps its emptiness instead of collecting trailing spaces.
        let blank = BlockIndent.indent("a\n\nb\n" as NSString, selection: NSRange(location: 0, length: 4), unit: "  ")
        check(blank.replacement == "  a\n\n  b\n", "the blank line is left alone")
        // Shift-Tab takes the step off again: indent then outdent is the text you started with.
        let back = BlockIndent.outdent(two.replacement as NSString, selection: NSRange(location: 0, length: (two.replacement as NSString).length), unit: "    ")
        check(back?.replacement == "    x = 1\n    y = 2\n", "Shift-Tab gives back what Tab did")
        check(BlockIndent.outdent(doc, selection: NSRange(location: 0, length: 8), unit: "    ") == nil, "nothing to take off: the key is left alone")
        check(BlockIndent.outdent("\t\tfoo\n" as NSString, selection: NSRange(location: 3, length: 0), unit: "    ")?.replacement == "\tfoo\n", "one tab counts as one step")
        check(BlockIndent.outdent("      x\n" as NSString, selection: NSRange(location: 7, length: 0), unit: "  ")?.selection == NSRange(location: 5, length: 0), "the caret follows the text it sits in")
        check(BlockIndent.leadingToCut("   x", width: 4) == 3, "a line indented less than one step gives up what it has")
    }

    test("Return keeps the line's indentation, and goes one deeper where a block opens") {
        check(AutoIndent.insertion("    alpha" as NSString, caret: 9) == "\n    ", "four spaces are carried over")
        check(AutoIndent.insertion("alpha" as NSString, caret: 5) == "\n", "an unindented line gets nothing")
        check(AutoIndent.insertion("\t\tfoo" as NSString, caret: 5) == "\n\t\t", "tabs are carried over as tabs")
        check(AutoIndent.insertion("  if x {" as NSString, caret: 8) == "\n    ", "an opening brace goes one unit deeper (2 + 2 in a 2-space file)")
        check(AutoIndent.insertion("    if x {\n        y\n" as NSString, caret: 10) == "\n        ", "4 + 4 in a 4-space file")
        check(AutoIndent.insertion("\tif x {" as NSString, caret: 7) == "\n\t\t", "a tab-indented block opens with a tab")
        check(AutoIndent.insertion("def f():" as NSString, caret: 8) == "\n    ", "a trailing colon opens a block (Python, YAML)")
        check(AutoIndent.insertion("  a = [" as NSString, caret: 7) == "\n    ", "an opening bracket too, one step of the file's own width (2)")
        check(AutoIndent.unit("  a\n    b\n" as NSString) == "  ", "a 2-space file indents by 2")
        check(AutoIndent.unit("    a\n        b\n" as NSString) == "    ", "a 4-space file by 4")
        check(AutoIndent.unit("\tif x {\n" as NSString) == "\t", "a tab file by a tab")
        check(AutoIndent.unit("a\nb\n" as NSString) == "    ", "a file with no indentation: four spaces")
        check(AutoIndent.unit("a\n   \nb\n" as NSString) == "    ", "a whitespace-only line says nothing")
        // The caret in the middle of a line: the indentation is the line's, not what follows the caret.
        check(AutoIndent.insertion("    one two" as NSString, caret: 7) == "\n    ", "split in the middle of a line")
        check(AutoIndent.insertion("a\n    b" as NSString, caret: 7) == "\n    ", "the line the caret is on, not the first line")
        check(AutoIndent.insertion("" as NSString, caret: 0) == "\n", "an empty document")
        check(AutoIndent.insertion("    x" as NSString, caret: 2) == "\n  ", "inside the indentation: only what is before the caret")
    }

    test("folding: indentation blocks, closing line stays visible, blank lines inside, not foldable") {
        let t = "a {\n  b\n\n  c {\n    d\n  }\n}\nz\n" as NSString
        let r = Folding.range(headerLineStart: 0, in: t)!
        check(t.substring(with: r) == "\n  b\n\n  c {\n    d\n  }", "outer block \(r)")
        let inner = Folding.range(headerLineStart: t.range(of: "  c {").location, in: t)!
        check(t.substring(with: inner) == "\n    d", "inner block")
        check(Folding.range(headerLineStart: t.range(of: "z").location, in: t) == nil, "last line")
        check(Folding.range(headerLineStart: t.range(of: "  b").location, in: t) == nil, "no deeper line below")
        check(Folding.range(headerLineStart: 0, in: "x\ny\n" as NSString) == nil, "same indent")
    }

    test("brackets: matching pair, nesting, caret on either side, none") {
        let t = "f(a[1], {b: (c)})" as NSString
        let p = BracketMatch.pair(at: 2, in: t)
        check(p?.0 == 1 && p?.1 == 16, "( at 1 pairs with ) at 16: \(String(describing: p))")
        let q = BracketMatch.pair(at: 17, in: t)
        check(q?.0 == 16 && q?.1 == 1, "caret after the closing bracket: \(String(describing: q))")
        let inner = BracketMatch.pair(at: 13, in: t)
        check(inner?.0 == 12 && inner?.1 == 14, "inner pair \(String(describing: inner))")
        check(BracketMatch.pair(at: 0, in: "( unclosed" as NSString) == nil, "unbalanced")
    }

    test("brackets are coloured by depth, skipped inside strings, depth carried in the state") {
        let u = Array("a(b[\"(\"], {c})".utf16)
        var br: [TokenKind] = []
        let st = u.withUnsafeBufferPointer { b in
            SyntaxScanner.scan(b, from: 0, to: b.count, language: .typescript, state: 0) { _, _, k in if k == .bracket1 || k == .bracket2 || k == .bracket3 { br.append(k) } }
        }
        check(br.count == 6, "six brackets (the one in the string is skipped): \(br.count)")
        check(br.first == .bracket1 && br[1] == .bracket2 && br.last == .bracket1, "depth colours")
        check(st >> 8 == 0, "balanced: depth 0")
        let u2 = Array("f(g[".utf16)
        let st2 = u2.withUnsafeBufferPointer { SyntaxScanner.scan($0, from: 0, to: $0.count, language: .typescript, state: 0, emit: nil) }
        check(st2 >> 8 == 2, "depth carries in the state")
    }

    test("multi-cursor: next occurrence, word selection, wrap, no duplicates") {
        let t = "foo bar foo baz foo" as NSString
        let w = MultiCursor.nextOccurrence(ranges: [NSRange(location: 1, length: 0)], in: t)
        check(w.selectWord == NSRange(location: 0, length: 3) && w.add == nil, "empty caret selects the word first")
        let n1 = MultiCursor.nextOccurrence(ranges: [NSRange(location: 0, length: 3)], in: t)
        check(n1.add == NSRange(location: 8, length: 3), "second foo")
        let n2 = MultiCursor.nextOccurrence(ranges: [NSRange(location: 0, length: 3), NSRange(location: 8, length: 3)], in: t)
        check(n2.add == NSRange(location: 16, length: 3), "third foo")
        let all = MultiCursor.nextOccurrence(ranges: [NSRange(location: 0, length: 3), NSRange(location: 8, length: 3), NSRange(location: 16, length: 3)], in: t)
        check(all.add == nil, "all taken: nothing new")
        let wrap = MultiCursor.nextOccurrence(ranges: [NSRange(location: 16, length: 3)], in: t)
        check(wrap.add == NSRange(location: 0, length: 3), "wraps to the start")
    }
}
