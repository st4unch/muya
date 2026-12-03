// The Markdown block model and its parser, for the rendered view in Sources/App/MarkdownView.swift.
//
// Foundation only, so the unit tests cover every rule here. The parser decides the BLOCK structure
// (headings, lists, tables, fenced code, quotes, rules, images, front matter); inline styling is left to
// `AttributedString(markdown:)` in the view. It is deliberately a line scanner with one line of lookahead —
// enough for GFM tables and setext headings, which is what our own documents use.

import Foundation

/// A GFM pipe table. `aligns` always has one entry per header cell, and every row is padded or cut to that width,
/// so the view can lay out a rectangle without re-checking.
struct MarkdownTable: Equatable {
    enum Align: String, Equatable { case left, center, right }
    let header: [String]
    let aligns: [Align]
    let rows: [[String]]
}

enum MarkdownBlock: Equatable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case bullet(depth: Int, text: String)
    case numbered(depth: Int, number: Int, text: String)
    /// `- [ ] text` / `- [x] text`
    case task(depth: Int, done: Bool, text: String)
    case code(language: String, text: String)
    case quote(String)
    case rule
    case table(MarkdownTable)
    /// A line that is nothing but `![alt](source)`; an image inside a sentence stays inline text.
    case image(alt: String, source: String)
    /// The `---` … `---` YAML header our own docs start with: shown dimmed instead of as a rule, a stray
    /// `status: active` paragraph and a second rule.
    case frontMatter(String)
}

enum MarkdownParser {
    static func parse(_ source: String) -> [MarkdownBlock] {
        let lines = source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var out: [MarkdownBlock] = []
        var para: [String] = []
        var quote: [String] = []
        var lastList: Int?   // index in `out` of the list item that a lazy continuation line belongs to
        var i = 0

        func flushPara() { if !para.isEmpty { out.append(.paragraph(para.joined(separator: " "))); para = [] } }
        func flushQuote() { if !quote.isEmpty { out.append(.quote(quote.joined(separator: " "))); quote = [] } }
        func flushAll() { flushPara(); flushQuote() }

        // Front matter, only when it opens on the very first line and closes.
        if lines.first?.trimmingCharacters(in: .whitespaces) == "---" {
            var j = 1
            while j < lines.count, lines[j].trimmingCharacters(in: .whitespaces) != "---" { j += 1 }
            if j < lines.count {
                out.append(.frontMatter(lines[1 ..< j].joined(separator: "\n")))
                i = j + 1
            }
        }

        while i < lines.count {
            let raw = lines[i]
            let t = raw.trimmingCharacters(in: .whitespaces)

            if let fence = ["```", "~~~"].first(where: { t.hasPrefix($0) }) {
                flushAll(); lastList = nil
                let lang = String(t.dropFirst(3)).trimmingCharacters(in: .whitespaces)
                var body: [String] = []
                i += 1
                while i < lines.count, !lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) { body.append(lines[i]); i += 1 }
                i += 1   // the closing fence, or one past the end for an unterminated one
                out.append(.code(language: lang, text: body.joined(separator: "\n")))
                continue
            }

            if t.isEmpty { flushAll(); lastList = nil; i += 1; continue }

            // A table is a row whose NEXT line is the `| --- | :--: |` delimiter with the same number of cells.
            if t.contains("|"), i + 1 < lines.count, let aligns = delimiters(lines[i + 1]) {
                let header = cells(t)
                if !header.isEmpty, header.count == aligns.count {
                    flushAll(); lastList = nil
                    var rows: [[String]] = []
                    var j = i + 2
                    while j < lines.count {
                        let r = lines[j].trimmingCharacters(in: .whitespaces)
                        if r.isEmpty || !r.contains("|") { break }
                        var c = cells(r)
                        if c.count < header.count { c += Array(repeating: "", count: header.count - c.count) }
                        rows.append(Array(c.prefix(header.count)))
                        j += 1
                    }
                    out.append(.table(MarkdownTable(header: header, aligns: aligns, rows: rows)))
                    i = j
                    continue
                }
            }

            if t.hasPrefix(">") {
                flushPara(); lastList = nil
                quote.append(String(t.dropFirst()).trimmingCharacters(in: .whitespaces))
                i += 1; continue
            }
            flushQuote()

            if let h = heading(t) { flushPara(); lastList = nil; out.append(h); i += 1; continue }

            // `===` / `---` under a paragraph is that paragraph's heading (setext), not a rule.
            if !para.isEmpty, let level = setext(t) {
                out.append(.heading(level: level, text: para.joined(separator: " ")))
                para = []; lastList = nil; i += 1; continue
            }

            if isRule(t) { flushPara(); lastList = nil; out.append(.rule); i += 1; continue }

            if let img = imageOnly(t) { flushPara(); lastList = nil; out.append(img); i += 1; continue }

            let indent = raw.prefix { $0 == " " || $0 == "\t" }.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
            if let b = listItem(t, depth: min(indent / 2, 5)) {
                flushPara(); out.append(b); lastList = out.count - 1; i += 1; continue
            }

            // A plain line right under a list item continues that item (CommonMark's lazy continuation).
            if para.isEmpty, let k = lastList, let merged = appending(t, to: out[k]) { out[k] = merged; i += 1; continue }

            para.append(t); i += 1
        }
        flushAll()
        return out
    }

    // MARK: Line shapes

    private static func heading(_ t: String) -> MarkdownBlock? {
        let hashes = t.prefix { $0 == "#" }.count
        guard (1 ... 6).contains(hashes), t.dropFirst(hashes).first == " " else { return nil }
        return .heading(level: hashes, text: String(t.dropFirst(hashes)).trimmingCharacters(in: .whitespaces))
    }

    /// `=====` is an h1 underline, `-----` an h2 one.
    private static func setext(_ t: String) -> Int? {
        let set = Set(t)
        if !t.isEmpty, set == ["="] { return 1 }
        if t.count >= 2, set == ["-"] { return 2 }
        return nil
    }

    private static func isRule(_ t: String) -> Bool {
        let bare = t.replacingOccurrences(of: " ", with: "")
        return bare.count >= 3 && Set(bare).count == 1 && Set(bare).isSubset(of: ["-", "*", "_"])
    }

    private static func listItem(_ t: String, depth: Int) -> MarkdownBlock? {
        for m in ["- ", "* ", "+ "] where t.hasPrefix(m) {
            let rest = String(t.dropFirst(2)).trimmingCharacters(in: .whitespaces)
            return task(rest, depth: depth) ?? .bullet(depth: depth, text: rest)
        }
        let digits = t.prefix { $0.isNumber }
        if !digits.isEmpty, digits.count <= 9, t.dropFirst(digits.count).hasPrefix(". "), let n = Int(digits) {
            let rest = String(t.dropFirst(digits.count + 2)).trimmingCharacters(in: .whitespaces)
            if case let .task(_, done, text)? = task(rest, depth: depth) { return .task(depth: depth, done: done, text: text) }
            return .numbered(depth: depth, number: n, text: rest)
        }
        return nil
    }

    private static func task(_ rest: String, depth: Int) -> MarkdownBlock? {
        for (box, done) in [("[ ]", false), ("[x]", true), ("[X]", true)] where rest.hasPrefix(box) {
            let text = String(rest.dropFirst(box.count)).trimmingCharacters(in: .whitespaces)
            guard rest.count == box.count || rest.dropFirst(box.count).first == " " else { continue }
            return .task(depth: depth, done: done, text: text)
        }
        return nil
    }

    /// `![alt](source)` alone on its line. A title after the source (`(a.png "caption")`) is dropped.
    private static func imageOnly(_ t: String) -> MarkdownBlock? {
        guard t.hasPrefix("!["), t.hasSuffix(")"), let close = t.range(of: "](") else { return nil }
        let alt = String(t[t.index(t.startIndex, offsetBy: 2) ..< close.lowerBound])
        var source = String(t[close.upperBound ..< t.index(before: t.endIndex)]).trimmingCharacters(in: .whitespaces)
        if let q = source.firstIndex(of: "\"") { source = String(source[source.startIndex ..< q]).trimmingCharacters(in: .whitespaces) }
        guard !source.isEmpty, !source.contains("](") else { return nil }
        return .image(alt: alt, source: source)
    }

    private static func appending(_ line: String, to block: MarkdownBlock) -> MarkdownBlock? {
        switch block {
        case let .bullet(d, text): return .bullet(depth: d, text: text + " " + line)
        case let .numbered(d, n, text): return .numbered(depth: d, number: n, text: text + " " + line)
        case let .task(d, done, text): return .task(depth: d, done: done, text: text + " " + line)
        default: return nil
        }
    }

    // MARK: Tables

    /// The cells of a pipe row, without the empty ones the leading and trailing `|` produce. `\|` is a literal pipe.
    static func cells(_ row: String) -> [String] {
        var out: [String] = []
        var cur = ""
        var escaped = false
        for ch in row {
            if escaped { cur.append(ch == "|" ? "|" : ch); escaped = false; continue }
            if ch == "\\" { escaped = true; continue }
            if ch == "|" { out.append(cur); cur = ""; continue }
            cur.append(ch)
        }
        if escaped { cur.append("\\") }
        out.append(cur)
        if out.first?.trimmingCharacters(in: .whitespaces).isEmpty == true { out.removeFirst() }
        if out.last?.trimmingCharacters(in: .whitespaces).isEmpty == true { out.removeLast() }
        return out.map { $0.trimmingCharacters(in: .whitespaces) }
    }

    /// `| --- | :---: | ---: |` → the alignments; nil when the line is not a delimiter row.
    static func delimiters(_ line: String) -> [MarkdownTable.Align]? {
        let t = line.trimmingCharacters(in: .whitespaces)
        guard t.contains("-"), !t.isEmpty, Set(t).isSubset(of: ["|", "-", ":", " ", "\t"]) else { return nil }
        let parts = cells(t)
        guard !parts.isEmpty else { return nil }
        var out: [MarkdownTable.Align] = []
        for p in parts {
            let left = p.hasPrefix(":"), right = p.hasSuffix(":")
            let dashes = p.trimmingCharacters(in: CharacterSet(charactersIn: ":"))
            guard !dashes.isEmpty, Set(dashes) == ["-"] else { return nil }
            out.append(left && right ? .center : right ? .right : .left)
        }
        return out
    }
}

/// The word after a ``` fence, mapped onto a highlighter language.
enum MarkdownFence {
    /// The word after ``` is an extension or a language name; `SyntaxLanguage.detect` already knows both.
    static func language(_ fence: String) -> SyntaxLanguage {
        let f = fence.lowercased().components(separatedBy: CharacterSet(charactersIn: " \t{,")).first ?? ""
        guard !f.isEmpty else { return .plain }
        if let direct = SyntaxLanguage(rawValue: f) { return direct }
        switch f {
        case "sh", "bash", "zsh", "console", "shell-session": return .shell
        case "js", "jsx", "mjs", "cjs": return .javascript
        case "ts", "tsx": return .typescript
        case "py": return .python
        case "rs": return .rust
        case "yml": return .yaml
        case "jsonc", "json5": return .json
        case "objc", "cpp", "c++", "cc", "h", "hpp", "m": return .c
        case "kt", "kotlin": return .java
        case "md": return .markdown
        case "htm", "xml", "svg", "vue": return .html
        default: return SyntaxLanguage.detect(path: "fence.\(f)")
        }
    }
}
