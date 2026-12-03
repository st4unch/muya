// The rendered Markdown view (Viewers.swift opens it for .md files).
//
// It is one read-only NSTextView on an EXPLICIT TextKit 1 stack, because the things that make Markdown readable —
// real tables, a code block with padding behind it, the bar next to a quote, a hairline rule — are NSTextTable /
// NSTextBlock, which TextKit 2 does not lay out. The block structure comes from Logic/MarkdownDoc.swift; this file
// only decides how it looks. Colours are tokens (CLAUDE.md), code keeps the editor's Monaco palette so code in a
// document and code in the editor are the same colour.

import AppKit

// MARK: The pane

/// Keeps the text in a measured column: long lines are the main reason a wide window reads badly, so the text view
/// grows its own side inset instead of letting the text run to the window edge.
final class MarkdownTextView: NSTextView {
    /// Measured for 14pt system text: ~85 characters a line.
    static let column: CGFloat = 740
    static let gutter: CGFloat = 26
    private(set) var sideInset: CGFloat = MarkdownTextView.gutter

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        let side = max(MarkdownTextView.gutter, (newSize.width - MarkdownTextView.column) / 2)
        guard abs(sideInset - side) > 0.5 else { return }
        sideInset = side
        textContainerInset = NSSize(width: side, height: 26)
    }
}

final class MarkdownPane: NSView {
    private let storage = NSTextStorage()
    private let layout = NSLayoutManager()
    private let container = NSTextContainer(size: NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
    private let scroll = NSScrollView()
    let textView: MarkdownTextView
    private let blocks: [MarkdownBlock]

    init(blocks: [MarkdownBlock], baseURL: URL, name: String) {
        self.blocks = blocks
        storage.addLayoutManager(layout)
        layout.addTextContainer(container)
        container.widthTracksTextView = true
        textView = MarkdownTextView(frame: .zero, textContainer: container)
        super.init(frame: .zero)

        textView.isEditable = false
        textView.isSelectable = true
        textView.isRichText = true
        textView.allowsUndo = false
        textView.drawsBackground = true
        textView.backgroundColor = Theme.dynamic(.bgPanel)
        textView.isAutomaticLinkDetectionEnabled = false
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.textContainerInset = NSSize(width: MarkdownTextView.gutter, height: 26)
        textView.linkTextAttributes = [.foregroundColor: Theme.dynamic(.accent), .underlineStyle: NSUnderlineStyle.single.rawValue, .cursor: NSCursor.pointingHand]
        textView.usesFindBar = true                 // ⌘F in a long document
        textView.isIncrementalSearchingEnabled = true
        textView.setAccessibilityLabel("Markdown preview, \(name)")
        textView.textStorage?.setAttributedString(MarkdownRenderer.render(blocks, baseURL: baseURL))

        scroll.documentView = textView
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = true
        scroll.backgroundColor = Theme.dynamic(.bgPanel)
        scroll.findBarPosition = .aboveContent
        scroll.translatesAutoresizingMaskIntoConstraints = false
        addSubview(scroll)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor), scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor), scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) { fatalError("not used") }

    #if MUYA_TEST_HOOKS
    /// One line per block kind with its count, then the first table's shape: what `verify-markdown.sh` asserts.
    var describe: String {
        var counts: [String: Int] = [:]
        var tableShape = ""
        for b in blocks {
            switch b {
            case .heading(let l, _): counts["heading\(l)", default: 0] += 1
            case .paragraph: counts["paragraph", default: 0] += 1
            case .bullet: counts["bullet", default: 0] += 1
            case .numbered: counts["numbered", default: 0] += 1
            case .task(_, let done, _): counts[done ? "task-done" : "task-open", default: 0] += 1
            case .code(let lang, _): counts["code:\(lang.isEmpty ? "plain" : lang)", default: 0] += 1
            case .quote: counts["quote", default: 0] += 1
            case .rule: counts["rule", default: 0] += 1
            case .image: counts["image", default: 0] += 1
            case .frontMatter: counts["frontmatter", default: 0] += 1
            case .table(let t):
                counts["table", default: 0] += 1
                if tableShape.isEmpty { tableShape = " first-table=\(t.header.count)x\(t.rows.count) aligns=\(t.aligns.map(\.rawValue).joined(separator: ","))" }
            }
        }
        return counts.keys.sorted().map { "\($0)=\(counts[$0]!)" }.joined(separator: " ") + tableShape
    }

    /// The typography the reading experience is judged on, as the view actually laid it out.
    var metrics: String {
        let used = layout.usedRect(for: container).size
        let tables = storage.string.isEmpty ? 0 : countBlocks()
        return "width=\(Int(bounds.width)) inset=\(Int(textView.sideInset)) text=\(Int(used.width))x\(Int(used.height)) textblocks=\(tables) attachments=\(attachmentCount()) findbar=\(textView.usesFindBar) findbarshown=\(scroll.isFindBarVisible)"
    }

    /// ⌘F, the way the editor does it (a menu item carrying the action's tag).
    func debugFind() {
        let item = NSMenuItem()
        item.tag = NSTextFinder.Action.showFindInterface.rawValue
        textView.performTextFinderAction(item)
    }

    private func attachmentCount() -> Int {
        var n = 0
        storage.enumerateAttribute(.attachment, in: NSRange(location: 0, length: storage.length), options: []) { v, _, _ in if v != nil { n += 1 } }
        return n
    }

    private func countBlocks() -> Int {
        var n = 0
        storage.enumerateAttribute(.paragraphStyle, in: NSRange(location: 0, length: storage.length), options: []) { v, _, _ in
            if let p = v as? NSParagraphStyle, !p.textBlocks.isEmpty { n += 1 }
        }
        return n
    }
    #endif
}

// MARK: Colours

private enum Md {
    static var text: NSColor { Theme.dynamic(.text) }
    static var secondary: NSColor { Theme.dynamic(.textSecondary) }
    static var muted: NSColor { Theme.dynamic(.textMuted) }
    static var accent: NSColor { Theme.dynamic(.accent) }
    static var border: NSColor { Theme.dynamic(.border) }
    static var tableHead: NSColor { Theme.dynamic(.bgTableHead) }
    static var inlineCode: NSColor { Theme.dynamic(.bgInput) }
    /// Monaco's light background is all but white, which on the page reads as no block at all; the dark one is
    /// Monaco's own, so code in a document and code in the editor match.
    static let codeBg = Token.dynamic("mdCodeBg", dark: 0x1E1E1E, light: 0xF3F4F6)
    static var codeFg: NSColor { MonacoPalette.foreground }
}

// MARK: Images

/// Scales a picture down to the column it is laid out in (and never up), so a 2000px screenshot in a document
/// does not get clipped at the right edge.
private final class MarkdownImageCell: NSTextAttachmentCell {
    private let picture: NSImage   // NSTextAttachmentCell already has an `image` property
    init(_ picture: NSImage) { self.picture = picture; super.init() }
    required init(coder: NSCoder) { fatalError("not used") }

    private func fit(_ available: CGFloat) -> NSSize {
        let w = max(picture.size.width, 1), h = max(picture.size.height, 1)
        let width = min(w, max(available, 80))
        return NSSize(width: width, height: (h * width / w).rounded())
    }

    override func cellSize() -> NSSize { fit(MarkdownTextView.column) }

    override func cellFrame(for textContainer: NSTextContainer, proposedLineFragment lineFrag: NSRect, glyphPosition position: NSPoint, characterIndex charIndex: Int) -> NSRect {
        NSRect(origin: .zero, size: fit(lineFrag.width))
    }

    override func draw(withFrame cellFrame: NSRect, in controlView: NSView?) {
        picture.draw(in: cellFrame, from: .zero, operation: .sourceOver, fraction: 1)
    }
}

// MARK: The renderer

enum MarkdownRenderer {
    private static let bodySize: CGFloat = 14
    private static var body: NSFont { .systemFont(ofSize: bodySize) }
    private static var mono: NSFont { .monospacedSystemFont(ofSize: 12.5, weight: .regular) }

    /// Inline Markdown (bold, italic, code, links, strikethrough) through AttributedString; plain text if it fails.
    static func inline(_ text: String, base: NSFont, color: NSColor) -> NSAttributedString {
        let opts = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        guard let a = try? AttributedString(markdown: text, options: opts) else {
            return NSAttributedString(string: text, attributes: [.font: base, .foregroundColor: color])
        }
        let out = NSMutableAttributedString()
        for run in a.runs {
            let piece = String(a[run.range].characters)
            var font = base
            let intent = run.inlinePresentationIntent
            var attrs: [NSAttributedString.Key: Any] = [.foregroundColor: color]
            if let i = intent {
                var traits: NSFontDescriptor.SymbolicTraits = []
                if i.contains(.stronglyEmphasized) { traits.insert(.bold) }
                if i.contains(.emphasized) { traits.insert(.italic) }
                if i.contains(.code) {
                    font = .monospacedSystemFont(ofSize: base.pointSize - 1.5, weight: .regular)
                    attrs[.backgroundColor] = Md.inlineCode
                } else if !traits.isEmpty {
                    font = NSFont(descriptor: base.fontDescriptor.withSymbolicTraits(traits), size: base.pointSize) ?? base
                }
                if i.contains(.strikethrough) { attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            }
            attrs[.font] = font
            if let link = run.link { attrs[.link] = link; attrs[.foregroundColor] = Md.accent }
            out.append(NSAttributedString(string: piece, attributes: attrs))
        }
        return out
    }

    static func render(_ blocks: [MarkdownBlock], baseURL: URL? = nil) -> NSAttributedString {
        let out = NSMutableAttributedString()

        func style(after: CGFloat, before: CGFloat = 0, indent: CGFloat = 0, first: CGFloat? = nil, height: CGFloat = 1.42) -> NSMutableParagraphStyle {
            let p = NSMutableParagraphStyle()
            p.paragraphSpacing = after
            p.paragraphSpacingBefore = before
            p.headIndent = indent
            p.firstLineHeadIndent = first ?? indent
            p.lineHeightMultiple = height
            return p
        }
        func add(_ s: NSAttributedString, _ p: NSParagraphStyle) {
            let m = NSMutableAttributedString(attributedString: s)
            m.append(NSAttributedString(string: "\n", attributes: s.length > 0 ? s.attributes(at: s.length - 1, effectiveRange: nil) : [:]))
            m.addAttribute(.paragraphStyle, value: p, range: NSRange(location: 0, length: m.length))
            out.append(m)
        }
        /// One cell that spans the column: what a code block, a quote, the front matter and the rule sit in.
        func fullWidthBlock(padding: CGFloat, background: NSColor?, barOnLeft: Bool = false, hairlineOnTop: Bool = false, airAbove: CGFloat = 6, airBelow: CGFloat = 14) -> NSTextTableBlock {
            let table = NSTextTable()
            table.numberOfColumns = 1
            table.collapsesBorders = true
            table.hidesEmptyCells = false
            let cell = NSTextTableBlock(table: table, startingRow: 0, rowSpan: 1, startingColumn: 0, columnSpan: 1)
            cell.setContentWidth(100, type: .percentageValueType)
            cell.backgroundColor = background
            cell.setWidth(padding, type: .absoluteValueType, for: .padding)
            cell.setWidth(airAbove, type: .absoluteValueType, for: .margin, edge: .minY)
            cell.setWidth(airBelow, type: .absoluteValueType, for: .margin, edge: .maxY)
            if barOnLeft {
                cell.setWidth(3, type: .absoluteValueType, for: .border, edge: .minX)
                cell.setBorderColor(Md.accent, for: .minX)
                cell.setWidth(padding + 10, type: .absoluteValueType, for: .padding, edge: .minX)
            }
            if hairlineOnTop {
                cell.setWidth(1, type: .absoluteValueType, for: .border, edge: .minY)
                cell.setBorderColor(Md.border, for: .minY)
            }
            return cell
        }

        for b in blocks {
            switch b {
            case let .heading(level, text):
                let size: CGFloat = [27, 21, 17, 15, 13.5, 13][min(max(level, 1), 6) - 1]
                let weight: NSFont.Weight = level <= 2 ? .bold : .semibold
                let before: CGFloat = level == 1 ? 26 : level == 2 ? 24 : level == 3 ? 18 : 14
                let p = style(after: level <= 2 ? 10 : 6, before: out.length == 0 ? 2 : before, height: 1.22)
                add(inline(text, base: .systemFont(ofSize: size, weight: weight), color: level >= 5 ? Md.secondary : Md.text), p)

            case let .paragraph(text):
                add(inline(text, base: body, color: Md.text), style(after: 13))

            case let .bullet(depth, text):
                let glyph = [" • ", " ◦ ", " ▪ "][min(depth, 2)].trimmingCharacters(in: .whitespaces)
                add(listLine(glyph, text, depth: depth, color: Md.secondary), listStyle(depth: depth, marker: 14))

            case let .numbered(depth, n, text):
                add(listLine("\(n).", text, depth: depth, color: Md.secondary), listStyle(depth: depth, marker: 22))

            case let .task(depth, done, text):
                let box = NSMutableAttributedString(string: done ? "☑\t" : "☐\t", attributes: [.font: NSFont.systemFont(ofSize: bodySize + 1), .foregroundColor: done ? Md.accent : Md.muted])
                box.append(inline(text, base: body, color: done ? Md.secondary : Md.text))
                add(box, listStyle(depth: depth, marker: 20))

            case let .code(language, text):
                let cell = fullWidthBlock(padding: 11, background: Md.codeBg)
                let p = style(after: 0, before: 0, height: 1.3)
                p.textBlocks = [cell]
                add(highlighted(text, language: language), p)

            case let .quote(text):
                let cell = fullWidthBlock(padding: 8, background: nil, barOnLeft: true)
                let p = style(after: 0, before: 0)
                p.textBlocks = [cell]
                add(inline(text, base: body, color: Md.secondary), p)

            case .rule:
                let cell = fullWidthBlock(padding: 0, background: nil, hairlineOnTop: true, airAbove: 18, airBelow: 18)
                let p = style(after: 0, before: 0)
                p.textBlocks = [cell]
                add(NSAttributedString(string: " ", attributes: [.font: NSFont.systemFont(ofSize: 1), .foregroundColor: Md.border]), p)

            case let .frontMatter(text):
                let cell = fullWidthBlock(padding: 9, background: Md.tableHead, airAbove: 8, airBelow: 18)
                let p = style(after: 0, before: 0, height: 1.25)
                p.textBlocks = [cell]
                add(NSAttributedString(string: text, attributes: [.font: NSFont.monospacedSystemFont(ofSize: 11, weight: .regular), .foregroundColor: Md.muted]), p)

            case let .image(alt, source):
                add(imageLine(alt: alt, source: source, baseURL: baseURL), style(after: 14, before: 4))

            case let .table(t):
                appendTable(t, to: out)
            }
        }
        return out
    }

    // MARK: Pieces

    private static func listStyle(depth: Int, marker: CGFloat) -> NSMutableParagraphStyle {
        let indent = CGFloat(20 + depth * 20)
        let p = NSMutableParagraphStyle()
        p.paragraphSpacing = 4
        p.lineHeightMultiple = 1.38
        p.headIndent = indent
        p.firstLineHeadIndent = max(indent - marker, 0)
        p.tabStops = [NSTextTab(textAlignment: .left, location: indent)]
        return p
    }

    private static func listLine(_ marker: String, _ text: String, depth: Int, color: NSColor) -> NSAttributedString {
        let s = NSMutableAttributedString(string: marker + "\t", attributes: [.font: body, .foregroundColor: color])
        s.append(inline(text, base: body, color: Md.text))
        return s
    }

    /// A fenced block in the editor's colours; an unknown or missing language stays plain.
    private static func highlighted(_ text: String, language: String) -> NSAttributedString {
        let out = NSMutableAttributedString(string: text, attributes: [.font: mono, .foregroundColor: Md.codeFg])
        let lang = MarkdownFence.language(language)
        guard lang != .plain, !text.isEmpty else { return out }
        let ns = text as NSString
        var buf = [UInt16](repeating: 0, count: ns.length)
        buf.withUnsafeMutableBufferPointer { ns.getCharacters($0.baseAddress!, range: NSRange(location: 0, length: ns.length)) }
        buf.withUnsafeBufferPointer { b in
            _ = SyntaxScanner.scan(b, from: 0, to: b.count, language: lang, state: ScanState.normal) { loc, len, kind in
                guard kind != .plain, loc + len <= out.length else { return }
                out.addAttribute(.foregroundColor, value: MonacoPalette.color(kind), range: NSRange(location: loc, length: len))
            }
        }
        return out
    }

    private static func imageLine(alt: String, source: String, baseURL: URL?) -> NSAttributedString {
        let remote = source.hasPrefix("http://") || source.hasPrefix("https://")
        if !remote, let base = baseURL {
            let url = source.hasPrefix("/") ? URL(fileURLWithPath: source) : base.appendingPathComponent(source).standardized
            if let img = NSImage(contentsOf: url), img.size.width > 0 {
                let a = NSTextAttachment()
                a.attachmentCell = MarkdownImageCell(img)
                let s = NSMutableAttributedString(attributedString: NSAttributedString(attachment: a))
                s.append(NSAttributedString(string: "\n" + (alt.isEmpty ? source : alt), attributes: [.font: NSFont.systemFont(ofSize: 11), .foregroundColor: Md.muted]))
                return s
            }
        }
        // Remote or missing: say what it was instead of pretending to show it.
        let label = alt.isEmpty ? source : alt
        let s = NSMutableAttributedString(string: "🖼 \(label)", attributes: [.font: NSFont.systemFont(ofSize: bodySize), .foregroundColor: Md.secondary])
        s.append(NSAttributedString(string: remote ? "  (not downloaded)" : "  (not found: \(source))", attributes: [.font: NSFont.systemFont(ofSize: 11), .foregroundColor: Md.muted]))
        return s
    }

    private static func appendTable(_ t: MarkdownTable, to out: NSMutableAttributedString) {
        let columns = max(t.header.count, 1)
        let table = NSTextTable()
        table.numberOfColumns = columns
        table.collapsesBorders = true
        table.hidesEmptyCells = false
        table.layoutAlgorithm = .automaticLayoutAlgorithm

        func cell(row: Int, column: Int, head: Bool) -> NSTextTableBlock {
            let c = NSTextTableBlock(table: table, startingRow: row, rowSpan: 1, startingColumn: column, columnSpan: 1)
            c.setContentWidth(100 / CGFloat(columns), type: .percentageValueType)
            c.setWidth(1, type: .absoluteValueType, for: .border)
            c.setBorderColor(Md.border)
            c.setWidth(7, type: .absoluteValueType, for: .padding)
            c.verticalAlignment = .topAlignment
            if head { c.backgroundColor = Md.tableHead }
            return c
        }
        func align(_ i: Int) -> NSTextAlignment {
            switch t.aligns.indices.contains(i) ? t.aligns[i] : .left {
            case .left: return .left
            case .center: return .center
            case .right: return .right
            }
        }
        func row(_ cells: [String], index: Int, head: Bool) {
            for c in 0 ..< columns {
                let p = NSMutableParagraphStyle()
                p.textBlocks = [cell(row: index, column: c, head: head)]
                p.alignment = align(c)
                p.lineHeightMultiple = 1.3
                p.paragraphSpacing = 0
                if index == 0, c == 0 { p.paragraphSpacingBefore = 8 }
                let text = cells.indices.contains(c) ? cells[c] : ""
                let font = head ? NSFont.systemFont(ofSize: 13, weight: .semibold) : NSFont.systemFont(ofSize: 13)
                let m = NSMutableAttributedString(attributedString: inline(text, base: font, color: head ? Md.text : Md.secondary))
                m.append(NSAttributedString(string: "\n", attributes: [.font: font]))
                m.addAttribute(.paragraphStyle, value: p, range: NSRange(location: 0, length: m.length))
                out.append(m)
            }
        }
        row(t.header, index: 0, head: true)
        for (i, r) in t.rows.enumerated() { row(r, index: i + 1, head: false) }
        // Air after the table: the last cell's paragraph cannot carry it (it is inside the table).
        let tail = NSMutableParagraphStyle()
        tail.paragraphSpacing = 10
        out.append(NSAttributedString(string: "\n", attributes: [.font: NSFont.systemFont(ofSize: 4), .paragraphStyle: tail]))
    }
}
