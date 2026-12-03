// Pure document formatter for the editor: JSON(C), markup (HTML/XML/SVG) and CSS.
// No AppKit and no JSONSerialization: JSON is scanned by hand so key order, number literals and string escapes
// are copied byte-for-byte. Anything this file cannot prove safe returns a Failure and the caller keeps the old text.

public enum DocFormat {
    public struct Failure: Equatable {
        public let line: Int
        public let column: Int
        public let message: String
        public init(line: Int, column: Int, message: String) { self.line = line; self.column = column; self.message = message }
    }

    /// true when `format` can safely rewrite this language.
    /// `.html` is the only markup case: SyntaxLanguage.detect maps html/htm/xml/svg/xhtml/plist/vue/svelte onto it,
    /// so the markup formatter serves HTML, XML and SVG alike.
    public static func supports(_ language: SyntaxLanguage) -> Bool {
        switch language {
        case .json, .html, .css: return true
        default: return false
        }
    }

    /// `indent` is the file's own indentation step (e.g. "  ", "    ", "\t").
    /// Raw-text elements (pre, script, style, textarea) are copied untouched, trailing whitespace inside them included.
    public static func format(_ text: String, language: SyntaxLanguage, indent: String) -> Result<String, Failure> {
        guard supports(language) else {
            return .failure(Failure(line: 1, column: 1, message: "No formatter for \(language.displayName)"))
        }
        let chars = Array(text.replacingOccurrences(of: "\r\n", with: "\n"))
        do {
            switch language {
            case .json: return .success(try JSONFormatter(chars, indent).run())
            case .css: return .success(try CSSFormatter(chars, indent).run())
            default: return .success(try MarkupFormatter(chars, indent).run())
            }
        } catch let f as Failure {
            return .failure(f)
        } catch {
            return .failure(Failure(line: 1, column: 1, message: "\(error)"))
        }
    }
}

extension DocFormat.Failure: Error {}

// MARK: shared helpers

private func lineCol(_ c: [Character], _ index: Int) -> (Int, Int) {
    var line = 1, col = 1
    var k = 0
    let end = min(index, c.count)
    while k < end { if c[k] == "\n" { line += 1; col = 1 } else { col += 1 }; k += 1 }
    return (line, col)
}

private func fail(_ c: [Character], _ index: Int, _ msg: String) -> DocFormat.Failure {
    let (l, col) = lineCol(c, index)
    return DocFormat.Failure(line: l, column: col, message: msg)
}

private func isWS(_ ch: Character) -> Bool { ch == " " || ch == "\t" || ch == "\n" || ch == "\r" || ch == "\u{0C}" }

private func stripTrailing(_ s: String) -> String {
    s.split(separator: "\n", omittingEmptySubsequences: false).map { line -> String in
        var l = Substring(line)
        while let last = l.last, last == " " || last == "\t" || last == "\r" || last == "\u{0C}" { l = l.dropLast() }
        return String(l)
    }.joined(separator: "\n")
}

private func trimWS(_ s: String) -> String {
    var cs = Substring(s)
    while let f = cs.first, isWS(f) { cs = cs.dropFirst() }
    while let l = cs.last, isWS(l) { cs = cs.dropLast() }
    return String(cs)
}

private func repeated(_ s: String, _ n: Int) -> String { String(repeating: s, count: max(0, n)) }

/// Exactly one trailing newline.
private func finish(_ lines: [String]) -> String {
    var l = lines
    while let last = l.last, last.isEmpty { l.removeLast() }
    return l.joined(separator: "\n") + "\n"
}

// MARK: JSON

private final class JSONFormatter {
    let c: [Character]
    let indent: String
    var i = 0
    init(_ c: [Character], _ indent: String) { self.c = c; self.indent = indent }

    enum Entry { case comment(String), item(String) }

    func run() throws -> String {
        var lead: [String] = []
        try skipWS(&lead)
        if i >= c.count { throw fail(c, i, "Empty document") }
        let value = try parseValue(0)
        var trail: [String] = []
        try skipWS(&trail)
        if i < c.count { throw fail(c, i, "Unexpected content after the top-level value") }
        return finish(stripTrailing((lead + [value] + trail).joined(separator: "\n")).components(separatedBy: "\n"))
    }

    /// Whitespace and comments; comments are collected, in order.
    func skipWS(_ comments: inout [String]) throws {
        while i < c.count {
            let ch = c[i]
            if isWS(ch) { i += 1; continue }
            if ch == "/" {
                if i + 1 < c.count, c[i + 1] == "/" {
                    var j = i
                    while j < c.count, c[j] != "\n" { j += 1 }
                    comments.append(String(c[i..<j])); i = j; continue
                }
                if i + 1 < c.count, c[i + 1] == "*" {
                    var j = i + 2
                    while j + 1 < c.count, !(c[j] == "*" && c[j + 1] == "/") { j += 1 }
                    if j + 1 >= c.count { throw fail(c, i, "Unterminated comment") }
                    comments.append(String(c[i...(j + 1)])); i = j + 2; continue
                }
                throw fail(c, i, "Unexpected '/'")
            }
            return
        }
    }

    func skipPlain() { while i < c.count, isWS(c[i]) { i += 1 } }

    func parseValue(_ level: Int) throws -> String {
        guard i < c.count else { throw fail(c, i, "Unexpected end of input") }
        let ch = c[i]
        switch ch {
        case "{": return try parseContainer(level, open: "{", close: "}", object: true)
        case "[": return try parseContainer(level, open: "[", close: "]", object: false)
        case "\"": return try parseString()
        case "-", "0"..."9": return try parseNumber()
        case "t", "f", "n":
            let start = i
            while i < c.count, c[i].isLetter { i += 1 }
            let word = String(c[start..<i])
            if word == "true" || word == "false" || word == "null" { return word }
            throw fail(c, start, "Unexpected '\(word)'")
        default: throw fail(c, i, "Unexpected '\(ch)'")
        }
    }

    func parseString() throws -> String {
        let start = i
        i += 1
        while i < c.count {
            let ch = c[i]
            if ch == "\\" { i += 2; continue }
            if ch == "\n" { break }
            if ch == "\"" { i += 1; return String(c[start..<i]) }
            i += 1
        }
        throw fail(c, start, "Unterminated string")
    }

    func parseNumber() throws -> String {
        let start = i
        while i < c.count, "+-0123456789.eE".contains(c[i]) { i += 1 }
        let s = Array(c[start..<i])
        var k = 0
        func digits() -> Bool { let b = k; while k < s.count, s[k].isASCII, s[k].isNumber { k += 1 }; return k > b }
        var ok = true
        if k < s.count, s[k] == "-" { k += 1 }
        if k < s.count, s[k] == "0" { k += 1 } else if !digits() { ok = false }
        if ok, k < s.count, s[k] == "." { k += 1; if !digits() { ok = false } }
        if ok, k < s.count, s[k] == "e" || s[k] == "E" {
            k += 1
            if k < s.count, s[k] == "+" || s[k] == "-" { k += 1 }
            if !digits() { ok = false }
        }
        if !ok || k != s.count { throw fail(c, start, "Invalid number") }
        return String(s)
    }

    func parseContainer(_ level: Int, open: Character, close: Character, object: Bool) throws -> String {
        let openAt = i
        i += 1
        var entries: [Entry] = []
        var afterItem = false
        let inner = repeated(indent, level + 1)
        while true {
            var comments: [String] = []
            try skipWS(&comments)
            for cm in comments { entries.append(.comment(inner + cm)) }
            guard i < c.count else { throw fail(c, i, "Unterminated \(open == "{" ? "object" : "array") (opened at line \(lineCol(c, openAt).0))") }
            let ch = c[i]
            if ch == close { i += 1; break }
            if ch == "," {
                if !afterItem { throw fail(c, i, "Unexpected ','") }
                afterItem = false; i += 1; continue
            }
            if afterItem { throw fail(c, i, "Expected ',' or '\(close)'") }
            if object {
                guard ch == "\"" else { throw fail(c, i, "Expected a string key") }
                let key = try parseString()
                skipPlain()
                guard i < c.count, c[i] == ":" else { throw fail(c, i, "Expected ':'") }
                i += 1
                skipPlain()
                let v = try parseValue(level + 1)
                entries.append(.item(inner + key + ": " + v))
            } else {
                let v = try parseValue(level + 1)
                entries.append(.item(inner + v))
            }
            afterItem = true
        }
        if entries.isEmpty { return String(open) + String(close) }
        var lastItem = -1
        for (k, e) in entries.enumerated() { if case .item = e { lastItem = k } }
        var lines: [String] = []
        for (k, e) in entries.enumerated() {
            switch e {
            case .comment(let t): lines.append(t)
            case .item(let t): lines.append(k < lastItem ? t + "," : t)
            }
        }
        return String(open) + "\n" + lines.joined(separator: "\n") + "\n" + repeated(indent, level) + String(close)
    }
}

// MARK: CSS

private final class CSSFormatter {
    let c: [Character]
    let indent: String
    init(_ c: [Character], _ indent: String) { self.c = c; self.indent = indent }

    var lines: [String] = []
    var level = 0
    var lastWasOpen = false

    func run() throws -> String {
        var i = 0
        var buf = ""
        var blank = false
        var newlines = 0
        var depth = 0
        var stack: [Int] = []

        func begin() { if buf.isEmpty { blank = newlines >= 2; newlines = 0 } }
        func emit(_ text: String, open: Bool = false, useBlank: Bool = true) {
            if useBlank, blank, !lines.isEmpty, !lastWasOpen { lines.append("") }
            blank = false
            lines.append(repeated(indent, level) + text)
            lastWasOpen = open
        }

        while i < c.count {
            let ch = c[i]
            if isWS(ch) {
                if buf.isEmpty { if ch == "\n" { newlines += 1 } }
                else if buf.last != " " { buf.append(" ") }
                i += 1; continue
            }
            if ch == "/", i + 1 < c.count, c[i + 1] == "*" {
                var j = i + 2
                while j + 1 < c.count, !(c[j] == "*" && c[j + 1] == "/") { j += 1 }
                if j + 1 >= c.count { throw fail(c, i, "Unterminated comment") }
                let text = String(c[i...(j + 1)])
                if buf.isEmpty { begin(); emit(text); newlines = 0 } else { buf += text }
                i = j + 2; continue
            }
            if ch == "\"" || ch == "'" {
                var j = i + 1
                var closed = false
                while j < c.count {
                    if c[j] == "\\" { j += 2; continue }
                    if c[j] == "\n" { break }
                    if c[j] == ch { closed = true; break }
                    j += 1
                }
                if !closed { throw fail(c, i, "Unterminated string") }
                begin()
                buf += String(c[i...j]); i = j + 1; continue
            }
            if ch == "(" { begin(); depth += 1; buf.append(ch); i += 1; continue }
            if ch == ")" { depth = max(0, depth - 1); begin(); buf.append(ch); i += 1; continue }
            if depth > 0 { buf.append(ch); i += 1; continue }
            switch ch {
            case "{":
                begin()
                let t = trimWS(buf)
                emit(t.isEmpty ? "{" : t + " {", open: true)
                stack.append(i); level += 1; buf = ""; newlines = 0
            case ";":
                let t = trimWS(buf)
                if !t.isEmpty { emit(t + ";") }
                buf = ""; newlines = 0
            case "}":
                let t = trimWS(buf)
                if !t.isEmpty { emit(t) }
                if stack.isEmpty { throw fail(c, i, "Unexpected '}'") }
                stack.removeLast(); level -= 1
                blank = false
                emit("}", useBlank: false)
                buf = ""; newlines = 0
            default:
                begin(); buf.append(ch)
            }
            i += 1
        }
        if depth > 0 { throw fail(c, c.count, "Unclosed '('") }
        if let open = stack.last { throw fail(c, open, "Unclosed '{'") }
        if !trimWS(buf).isEmpty { throw fail(c, c.count, "Unexpected end of input") }
        return finish(lines.map { stripTrailing($0) })
    }
}

// MARK: markup (HTML / XML / SVG)

private final class MNode {
    enum Kind { case text, cdata, comment, pi, doctype, element }
    let kind: Kind
    var raw: String
    var name = ""
    var open = ""
    var close = ""
    var leaf = false
    var rawContent: String?
    var children: [MNode] = []
    var index = 0
    init(_ kind: Kind, _ raw: String, index: Int) { self.kind = kind; self.raw = raw; self.index = index }
}

private final class MarkupFormatter {
    let c: [Character]
    let indent: String
    init(_ c: [Character], _ indent: String) { self.c = c; self.indent = indent }

    static let voidNames: Set<String> = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]
    static let rawNames: Set<String> = ["pre", "script", "style", "textarea"]

    var lines: [String] = []

    func run() throws -> String {
        let root = try parse()
        renderRoot(root)
        return finish(lines)
    }

    // parsing

    func starts(_ s: String, at i: Int) -> Bool {
        let a = Array(s)
        if i + a.count > c.count { return false }
        for k in 0..<a.count where c[i + k] != a[k] { return false }
        return true
    }

    func find(_ s: String, from: Int) -> Int? {
        var k = from
        while k < c.count { if starts(s, at: k) { return k }; k += 1 }
        return nil
    }

    func startsCI(_ s: String, at i: Int) -> Bool {
        let a = Array(s)
        if i + a.count > c.count { return false }
        for k in 0..<a.count where Character(c[i + k].lowercased()) != a[k] { return false }
        return true
    }

    func isTagStart(_ j: Int) -> Bool {
        guard c[j] == "<", j + 1 < c.count else { return false }
        let n = c[j + 1]
        return n == "!" || n == "?" || n == "/" || n.isLetter || n == "_" || n == ":"
    }

    func nameEnd(_ from: Int) -> Int {
        var j = from
        while j < c.count, !isWS(c[j]), c[j] != "/", c[j] != ">" { j += 1 }
        return j
    }

    func parse() throws -> MNode {
        // Names that are closed explicitly somewhere are never void (RSS <link>…</link>, XML in general).
        var explicitClose = Set<String>()
        var k = 0
        while k + 1 < c.count {
            if c[k] == "<", c[k + 1] == "/" { explicitClose.insert(String(c[(k + 2)..<nameEnd(k + 2)]).lowercased()) }
            k += 1
        }
        var head = 0
        while head < c.count, isWS(c[head]) { head += 1 }
        let isXML = starts("<?xml", at: head)

        let root = MNode(.element, "", index: 0)
        var stack = [root]
        var i = 0
        while i < c.count {
            if c[i] == "<", isTagStart(i) {
                if starts("<!--", at: i) {
                    guard let e = find("-->", from: i + 4) else { throw fail(c, i, "Unterminated comment") }
                    stack.last!.children.append(MNode(.comment, String(c[i..<(e + 3)]), index: i)); i = e + 3
                } else if starts("<![CDATA[", at: i) {
                    guard let e = find("]]>", from: i + 9) else { throw fail(c, i, "Unterminated CDATA section") }
                    stack.last!.children.append(MNode(.cdata, String(c[i..<(e + 3)]), index: i)); i = e + 3
                } else if starts("<?", at: i) {
                    guard let e = find("?>", from: i + 2) else { throw fail(c, i, "Unterminated processing instruction") }
                    stack.last!.children.append(MNode(.pi, String(c[i..<(e + 2)]), index: i)); i = e + 2
                } else if starts("<!", at: i) {
                    var j = i + 2, br = 0
                    var quote: Character?
                    var done = false
                    while j < c.count {
                        let ch = c[j]
                        if let q = quote { if ch == q { quote = nil } }
                        else if ch == "\"" || ch == "'" { quote = ch }
                        else if ch == "[" { br += 1 } else if ch == "]" { br -= 1 }
                        else if ch == ">", br <= 0 { done = true; break }
                        j += 1
                    }
                    if !done { throw fail(c, i, "Unterminated declaration") }
                    stack.last!.children.append(MNode(.doctype, String(c[i...j]), index: i)); i = j + 1
                } else if starts("</", at: i) {
                    var j = i + 2
                    while j < c.count, c[j] != ">" { j += 1 }
                    if j >= c.count { throw fail(c, i, "Unclosed tag") }
                    let name = trimWS(String(c[(i + 2)..<j])).lowercased()
                    if stack.count == 1 { throw fail(c, i, "Unexpected closing tag </\(name)>") }
                    let top = stack.last!
                    if top.name != name { throw fail(c, i, "Expected </\(top.name)> but found </\(name)>") }
                    top.close = String(c[i...j])
                    stack.removeLast(); i = j + 1
                } else {
                    var j = nameEnd(i + 1)
                    let name = String(c[(i + 1)..<j]).lowercased()
                    var quote: Character?
                    var done = false
                    while j < c.count {
                        let ch = c[j]
                        if let q = quote { if ch == q { quote = nil } }
                        else if ch == "\"" || ch == "'" { quote = ch }
                        else if ch == ">" { done = true; break }
                        j += 1
                    }
                    if !done { throw fail(c, i, "Unclosed tag <\(name)") }
                    var p = j - 1
                    while p > i, isWS(c[p]) { p -= 1 }
                    let selfClosing = c[p] == "/" && p > i + name.count
                    let n = MNode(.element, "", index: i)
                    n.name = name
                    n.open = String(c[i...j])
                    n.leaf = selfClosing || (!isXML && Self.voidNames.contains(name) && !explicitClose.contains(name))
                    stack.last!.children.append(n)
                    i = j + 1
                    if n.leaf { continue }
                    if Self.rawNames.contains(name) {
                        var e = i
                        var found = -1
                        while e < c.count {
                            if c[e] == "<", startsCI("</" + name, at: e) {
                                let after = e + 2 + name.count
                                if after >= c.count || isWS(c[after]) || c[after] == ">" || c[after] == "/" { found = e; break }
                            }
                            e += 1
                        }
                        if found < 0 { throw fail(c, n.index, "Unclosed <\(name)>") }
                        var g = found
                        while g < c.count, c[g] != ">" { g += 1 }
                        if g >= c.count { throw fail(c, found, "Unclosed tag") }
                        n.rawContent = String(c[i..<found])
                        n.close = String(c[found...g])
                        i = g + 1
                    } else {
                        stack.append(n)
                    }
                }
            } else {
                var j = i + 1
                while j < c.count, !isTagStart(j) { j += 1 }
                stack.last!.children.append(MNode(.text, String(c[i..<j]), index: i)); i = j
            }
        }
        if stack.count > 1 { let t = stack.last!; throw fail(c, t.index, "Unclosed <\(t.name)>") }
        return root
    }

    // rendering

    func isTextual(_ n: MNode) -> Bool {
        switch n.kind {
        case .cdata: return true
        case .text: return !trimWS(n.raw).isEmpty
        default: return false
        }
    }

    func collapse(_ s: String) -> String {
        var out = ""
        var prevSpace = false
        for ch in s {
            if isWS(ch) { if !prevSpace { out.append(" ") }; prevSpace = true } else { out.append(ch); prevSpace = false }
        }
        return out
    }

    /// Children joined on one line with whitespace runs collapsed; markup is never moved, so nothing gains or loses a space.
    func inline(_ nodes: [MNode]) -> (String, Bool) {
        var out = ""
        var raw = false
        for n in nodes {
            switch n.kind {
            case .text: out += collapse(n.raw)
            case .element:
                out += n.open
                if n.leaf { break }
                if let r = n.rawContent { out += r; raw = true } else {
                    let (s, r2) = inline(n.children); out += s; raw = raw || r2
                }
                out += n.close
            default: out += n.raw
            }
        }
        return (out, raw)
    }

    func emit(_ level: Int, _ text: String, raw: Bool) {
        lines.append(repeated(indent, level) + (raw ? text : stripTrailing(text)))
    }

    func renderRoot(_ root: MNode) {
        if root.children.contains(where: isTextual) {
            let (s, raw) = inline(root.children)
            emit(0, trimWS(s), raw: raw)
        } else {
            for n in root.children where !(n.kind == .text) { render(n, 0) }
        }
    }

    func render(_ n: MNode, _ level: Int) {
        guard n.kind == .element else { emit(level, n.raw, raw: false); return }
        if n.leaf { emit(level, n.open, raw: false); return }
        if let r = n.rawContent { emit(level, n.open + r + n.close, raw: true); return }
        let kids = n.children.filter { !($0.kind == .text && trimWS($0.raw).isEmpty) }
        if kids.isEmpty { emit(level, n.open + n.close, raw: false); return }
        if n.children.contains(where: isTextual) {
            let (s, raw) = inline(n.children)
            emit(level, n.open + trimWS(s) + n.close, raw: raw)
            return
        }
        emit(level, n.open, raw: false)
        for k in kids { render(k, level + 1) }
        emit(level, n.close, raw: false)
    }
}
