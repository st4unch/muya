// Pure helpers for the editor's code folding, bracket matching and multi-cursor (Foundation only; unit-tested).

import Foundation

// MARK: Return keeps the indentation (what every editor does; the native editor did nothing)

public enum AutoIndent {
    /// What Return inserts at `caret`: the newline plus the indentation the new line starts with — the leading
    /// whitespace of the line the caret is on, one unit deeper when that line opens a block (`{ [ (` or a
    /// trailing `:`, which covers Python and YAML). The unit is a tab when the line is indented with tabs,
    /// else four spaces, so a file keeps its own style.
    public static func insertion(_ text: NSString, caret: Int) -> String {
        let caret = max(0, min(caret, text.length))
        let start = lineStart(text, before: caret)
        var ws = ""
        var i = start
        while i < caret {
            let c = text.character(at: i)
            guard c == 0x20 || c == 0x09 else { break }
            ws.append(Character(UnicodeScalar(c)!))
            i += 1
        }
        let line = text.substring(with: NSRange(location: start, length: caret - start))
        let code = line.trimmingCharacters(in: .whitespaces)
        let opens = code.hasSuffix("{") || code.hasSuffix("[") || code.hasSuffix("(") || code.hasSuffix(":")
        return "\n" + ws + (opens ? (ws.contains("\t") ? "\t" : unit(text)) : "")
    }

    /// The file's own indentation step: a tab if the file indents with tabs, else the smallest indentation it
    /// uses (2 for a 2-space file, 4 for a 4-space one), looking at the first 200 lines. Four spaces when the
    /// file says nothing — guessing wider than the file indents is the one mistake that is visible at once.
    public static func unit(_ text: NSString) -> String {
        var i = 0, lines = 0, smallest = Int.max
        while i < text.length, lines < 200 {
            var spaces = 0, j = i, sawTab = false
            loop: while j < text.length {
                switch text.character(at: j) {
                case 0x20: spaces += 1
                case 0x09: sawTab = true; break loop
                default: break loop
                }
                j += 1
            }
            if sawTab { return "\t" }
            // A line that is only whitespace says nothing about indentation.
            if spaces > 0, j < text.length, text.character(at: j) != 0x0A, text.character(at: j) != 0x0D { smallest = min(smallest, spaces) }
            let nl = text.range(of: "\n", options: .literal, range: NSRange(location: j, length: text.length - j))
            if nl.location == NSNotFound { break }
            i = nl.location + 1
            lines += 1
        }
        return String(repeating: " ", count: smallest == Int.max ? 4 : min(8, smallest))
    }

    /// Start of the line `offset` is on.
    static func lineStart(_ text: NSString, before offset: Int) -> Int {
        var i = offset - 1
        while i >= 0 {
            let c = text.character(at: i)
            if c == 0x0A || c == 0x0D { return i + 1 }
            i -= 1
        }
        return 0
    }
}

// MARK: Tab and Shift-Tab (AppKit replaces a selection with one tab character; nothing outdents)

/// What Tab and Shift-Tab do in code: a step in or out for every line the selection touches, and one step at a
/// bare caret. AppKit's own `insertTab:` replaces a selection with a single tab — it throws away what you picked —
/// and `insertBacktab:` does nothing at all, so the editor answers both itself (L108).
public enum BlockIndent {
    public struct Edit: Equatable {
        public let range: NSRange        // the text to replace
        public let replacement: String
        public let selection: NSRange    // where the selection stands afterwards
        public init(range: NSRange, replacement: String, selection: NSRange) {
            self.range = range; self.replacement = replacement; self.selection = selection
        }
    }

    /// Tab. A bare caret gets one step; a selection moves every line it touches one step in and stays on them.
    public static func indent(_ text: NSString, selection: NSRange, unit: String) -> Edit {
        let sel = clamp(selection, text)
        guard sel.length > 0 else {
            return Edit(range: sel, replacement: unit, selection: NSRange(location: sel.location + (unit as NSString).length, length: 0))
        }
        let block = lines(of: sel, in: text)
        var out = ""
        for line in split(text.substring(with: block)) {
            out += line.isBlank ? line.text : unit + line.text
        }
        return Edit(range: block, replacement: out, selection: NSRange(location: block.location, length: (out as NSString).length))
    }

    /// Shift-Tab. Takes one step off every line the selection touches (a tab counts as one step), the caret's own
    /// line when nothing is selected. nil when there is nothing to take off, so the keystroke can be left alone.
    public static func outdent(_ text: NSString, selection: NSRange, unit: String) -> Edit? {
        let sel = clamp(selection, text)
        let block = lines(of: sel, in: text)
        let width = (unit as NSString).length
        var out = ""
        var removedBeforeCaret = 0, removedTotal = 0
        var at = block.location
        for line in split(text.substring(with: block)) {
            let cut = leadingToCut(line.text, width: width)
            if cut > 0 {
                removedTotal += cut
                if at < sel.location { removedBeforeCaret += min(cut, max(0, sel.location - at)) }
                out += String((line.text as NSString).substring(from: cut))
            } else {
                out += line.text
            }
            at += (line.text as NSString).length
        }
        guard removedTotal > 0 else { return nil }
        if sel.length == 0 {
            let caret = max(block.location, sel.location - removedBeforeCaret)
            return Edit(range: block, replacement: out, selection: NSRange(location: caret, length: 0))
        }
        return Edit(range: block, replacement: out, selection: NSRange(location: block.location, length: (out as NSString).length))
    }

    /// How much leading whitespace one Shift-Tab takes off a line: a tab, or up to `width` spaces.
    static func leadingToCut(_ line: String, width: Int) -> Int {
        let ns = line as NSString
        guard ns.length > 0 else { return 0 }
        if ns.character(at: 0) == 0x09 { return 1 }
        var n = 0
        while n < width, n < ns.length, ns.character(at: n) == 0x20 { n += 1 }
        return n
    }

    /// The whole lines a selection touches. A selection that ends on a line start does not drag that line in —
    /// selecting three lines by dragging down the left edge indents three, not four.
    static func lines(of sel: NSRange, in text: NSString) -> NSRange {
        var r = sel
        if r.length > 0, NSMaxRange(r) > 0, NSMaxRange(r) <= text.length, isNewline(text.character(at: NSMaxRange(r) - 1)) {
            r.length -= 1
        }
        guard text.length > 0 else { return NSRange(location: 0, length: 0) }
        return text.lineRange(for: NSRange(location: min(r.location, text.length), length: min(r.length, text.length - min(r.location, text.length))))
    }

    private struct Line { let text: String; let isBlank: Bool }

    /// The block split into lines, each with its own line break, so joining them back gives the block again.
    private static func split(_ block: String) -> [Line] {
        let ns = block as NSString
        var out: [Line] = []
        var start = 0
        while start < ns.length {
            var end = start
            while end < ns.length, !isNewline(ns.character(at: end)) { end += 1 }
            if end < ns.length { // keep the line break (and a CRLF pair) with its line
                if ns.character(at: end) == 0x0D, end + 1 < ns.length, ns.character(at: end + 1) == 0x0A { end += 1 }
                end += 1
            }
            let text = ns.substring(with: NSRange(location: start, length: end - start))
            out.append(Line(text: text, isBlank: text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            start = end
        }
        return out
    }

    private static func isNewline(_ c: unichar) -> Bool { c == 0x0A || c == 0x0D }
    private static func clamp(_ r: NSRange, _ text: NSString) -> NSRange {
        let loc = max(0, min(r.location, text.length))
        return NSRange(location: loc, length: max(0, min(r.length, text.length - loc)))
    }
}

// MARK: Folding (Monaco's default: indentation based)

public enum Folding {
    /// Columns of leading whitespace of the line starting at `start` (tab = 4); nil for a blank line.
    static func indent(_ ns: NSString, lineStart start: Int, end: Int) -> Int? {
        var col = 0, i = start
        while i < end {
            let c = ns.character(at: i)
            if c == 0x20 { col += 1 } else if c == 0x09 { col += 4 } else if c == 0x0A || c == 0x0D { return nil } else { return col }
            i += 1
        }
        return nil
    }

    /// End of the line (before its "\n") that starts at `start`.
    static func lineEnd(_ ns: NSString, _ start: Int) -> Int {
        let r = ns.range(of: "\n", options: .literal, range: NSRange(location: start, length: ns.length - start))
        return r.location == NSNotFound ? ns.length : r.location
    }

    /// Cheap "does this line have a chevron": the next non-blank line (within 200 lines) is indented deeper. O(1) for the gutter.
    public static func isFoldable(headerLineStart start: Int, in ns: NSString) -> Bool {
        let n = ns.length
        guard start < n else { return false }
        let hEnd = lineEnd(ns, start)
        guard let base = indent(ns, lineStart: start, end: hEnd), hEnd < n else { return false }
        var pos = hEnd + 1, looked = 0
        while pos < n, looked < 200 {
            let e = lineEnd(ns, pos)
            if let ind = indent(ns, lineStart: pos, end: e) { return ind > base }
            pos = e + 1; looked += 1
        }
        return false
    }

    /// The hidden range when the line starting at `headerLineStart` is folded: from the end of that line to the end of the last
    /// line of its more-indented block (the line that closes the block, with the header's indent, stays visible). nil = not foldable.
    /// `limit` bounds the scan (UTF-16 units) so a click on a top-level `[` of a huge file cannot hang.
    public static func range(headerLineStart start: Int, in ns: NSString, limit: Int = 64 << 20) -> NSRange? {
        let n = ns.length
        guard start < n else { return nil }
        let hEnd = lineEnd(ns, start)
        guard let base = indent(ns, lineStart: start, end: hEnd), hEnd < n else { return nil }
        var pos = hEnd + 1, lastEnd = -1
        let stop = min(n, start + limit)
        while pos <= n, pos < stop {
            let e = lineEnd(ns, pos)
            if let ind = indent(ns, lineStart: pos, end: e) {
                if ind <= base { break }
                lastEnd = e
            }
            pos = e + 1
        }
        guard lastEnd > hEnd else { return nil }
        return NSRange(location: hEnd, length: lastEnd - hEnd)
    }
}

// MARK: Bracket matching

public enum BracketMatch {
    /// The bracket next to `caret` (before it, else after it) and its partner: the offsets of both. Plain counting (strings and
    /// comments are not skipped), bounded by `limit` characters each way.
    public static func pair(at caret: Int, in ns: NSString, limit: Int = 200_000) -> (Int, Int)? {
        func partner(_ c: unichar) -> (unichar, Bool)? {
            switch c {
            case 0x28: return (0x29, true)
            case 0x5B: return (0x5D, true)
            case 0x7B: return (0x7D, true)
            case 0x29: return (0x28, false)
            case 0x5D: return (0x5B, false)
            case 0x7D: return (0x7B, false)
            default: return nil
            }
        }
        for pos in [caret - 1, caret] where pos >= 0 && pos < ns.length {
            let c = ns.character(at: pos)
            guard let (other, forward) = partner(c) else { continue }
            var depth = 0, i = pos
            let stop = forward ? min(ns.length - 1, pos + limit) : max(0, pos - limit)
            while forward ? i <= stop : i >= stop {
                let d = ns.character(at: i)
                if d == c { depth += 1 } else if d == other { depth -= 1; if depth == 0 { return (pos, i) } }
                i += forward ? 1 : -1
            }
        }
        return nil
    }
}

// MARK: Multi-cursor helpers

public enum MultiCursor {
    /// ⌘D: the next occurrence of the selected text (or of the word at an empty caret) after the last range, wrapping once.
    /// An empty caret first selects its word (`selectWord`); then each call returns the range to add.
    public static func nextOccurrence(ranges: [NSRange], in ns: NSString) -> (add: NSRange?, selectWord: NSRange?) {
        guard let last = ranges.last else { return (nil, nil) }
        if last.length == 0 {
            let w = wordRange(at: last.location, in: ns)
            return (nil, w.length > 0 ? w : nil)
        }
        let needle = ns.substring(with: last)
        var from = NSMaxRange(last)
        for pass in 0 ..< 2 {
            let r = ns.range(of: needle, options: .literal, range: NSRange(location: from, length: ns.length - from))
            if r.location != NSNotFound, !ranges.contains(where: { NSIntersectionRange($0, r).length > 0 || $0 == r }) { return (r, nil) }
            if pass == 0 { from = 0 }
        }
        return (nil, nil)
    }

    public static func wordRange(at loc: Int, in ns: NSString) -> NSRange {
        func isWord(_ c: unichar) -> Bool { (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5A) || (c >= 0x61 && c <= 0x7A) || c == 0x5F || c > 0x7F }
        var s = loc, e = loc
        while s > 0, isWord(ns.character(at: s - 1)) { s -= 1 }
        while e < ns.length, isWord(ns.character(at: e)) { e += 1 }
        return NSRange(location: s, length: e - s)
    }
}
