// Parts of the MCP page (docs/prd-mcp-redesign.md §5): the Lucide shapes it uses, small buttons with tooltips, chips, callouts, lines of
// facts, text that opens, and the drawer with the split that puts it beside or over a table. Colours come from Theme tokens only.

import AppKit

extension GlyphIcon {
    private static func circle(_ x: Double, _ y: Double, _ r: Double) -> String { "M\(x - r) \(y)a\(r) \(r) 0 1 0 \(2 * r) 0a\(r) \(r) 0 1 0 \(-2 * r) 0" }
    private static func box(_ x: Double, _ y: Double, _ w: Double, _ h: Double, _ r: Double) -> String {
        "M\(x + r) \(y)h\(w - 2 * r)a\(r) \(r) 0 0 1 \(r) \(r)v\(h - 2 * r)a\(r) \(r) 0 0 1 \(-r) \(r)h\(2 * r - w)a\(r) \(r) 0 0 1 \(-r) \(-r)v\(2 * r - h)a\(r) \(r) 0 0 1 \(r) \(-r)z"
    }
    static let network = GlyphIcon.paths([box(16, 16, 6, 6, 1), box(2, 16, 6, 6, 1), box(9, 2, 6, 6, 1), "M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3", "M12 12V8"])
    static let server = GlyphIcon.paths([box(2, 2, 20, 8, 2), box(2, 14, 20, 8, 2), "M6 6h.01", "M6 18h.01"])
    static let boxes = GlyphIcon.paths(["M2.97 12.92A2 2 0 0 0 2 14.63v3.24a2 2 0 0 0 .97 1.71l3 1.8a2 2 0 0 0 2.06 0L12 19v-5.5l-5-3-4.03 2.42Z", "m7 16.5-4.74-2.85", "m7 16.5 5-3", "M7 16.5v5.17",
        "M12 13.5V19l3.97 2.38a2 2 0 0 0 2.06 0l3-1.8a2 2 0 0 0 .97-1.71v-3.24a2 2 0 0 0-.97-1.71L17 10.5l-5 3Z", "m17 16.5-5-3", "m17 16.5 4.74-2.85", "M17 16.5v5.17",
        "M7.97 4.42A2 2 0 0 0 7 6.13v4.37l5 3 5-3V6.13a2 2 0 0 0-.97-1.71l-3-1.8a2 2 0 0 0-2.06 0l-3 1.8Z", "M12 8 7.26 5.15", "m12 8 4.74-2.85", "M12 13.5V8"])
    static let waypoints = GlyphIcon.paths([circle(12, 4.5, 2.5), "m10.2 6.3-3.9 3.9", circle(4.5, 12, 2.5), "M7 12h10", circle(19.5, 12, 2.5), "m13.8 17.7 3.9-3.9", circle(12, 19.5, 2.5)])
    static let sparkles = GlyphIcon.paths(["M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594z",
        "M20 2v4", "M22 4h-4", circle(4, 20, 2)])
    static let listFilter = GlyphIcon.paths(["M2 5h20", "M6 12h12", "M9 19h6"])
    static let refresh = GlyphIcon.paths(["M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8", "M21 3v5h-5", "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16", "M8 16H3v5"])
    static let settings = GlyphIcon.paths(["M14 17H5", "M19 7h-9", circle(17, 17, 3), circle(7, 7, 3)])
    static let terminal = GlyphIcon.paths(["M12 19h8", "m4 17 6-6-6-6"])
    static let globe = GlyphIcon.paths([circle(12, 12, 10), "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20", "M2 12h20"])
    static let blocks = GlyphIcon.paths(["M10 22V7a1 1 0 0 0-1-1H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-5a1 1 0 0 0-1-1H2", box(14, 2, 8, 8, 1)])
    static let folder = GlyphIcon.paths(["M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"])
    static let columns = GlyphIcon.paths([box(3, 3, 18, 18, 2), "M12 3v18"])
    static let scroll = GlyphIcon.paths(["M15 12h-5", "M15 8h-5", "M19 17V5a2 2 0 0 0-2-2H4", "M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3"])
    static let shieldCheck = GlyphIcon.paths(["M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z", "m9 12 2 2 4-4"])
    static let circleX = GlyphIcon.paths([circle(12, 12, 10), "m15 9-6 6", "m9 9 6 6"])
    static let circleCheck = GlyphIcon.paths([circle(12, 12, 10), "m9 12 2 2 4-4"])
    static let lock = GlyphIcon.paths([circle(12, 16, 1), box(3, 10, 18, 12, 2), "M7 10V7a5 5 0 0 1 10 0v3"])
    static let ellipsis = GlyphIcon.paths([circle(12, 12, 1), circle(19, 12, 1), circle(5, 12, 1)])
    static let key = GlyphIcon.paths(["m15.5 7.5 2.3 2.3a1 1 0 0 0 1.4 0l2.1-2.1a1 1 0 0 0 0-1.4L19 4", "m21 2-9.6 9.6", circle(7.5, 15.5, 5.5)])
    static let cable = GlyphIcon.paths(["M17 19a1 1 0 0 1-1-1v-2a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2a1 1 0 0 1-1 1z", "M17 21v-2", "M19 14V6.5a1 1 0 0 0-7 0v11a1 1 0 0 1-7 0V10", "M21 21v-2", "M3 5V3",
        "M4 10a2 2 0 0 1-2-2V6a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2a2 2 0 0 1-2 2z", "M7 5V3"])

    /// Drawn with its top left corner at `origin` of a flipped view.
    func draw(at origin: NSPoint, size: CGFloat, color: NSColor) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.saveGState(); ctx.translateBy(x: origin.x, y: origin.y)
        draw(in: ctx, size: size, color: color, stroke: 1.75)
        ctx.restoreGState()
    }
}

extension McpTone {
    var color: NSColor {
        switch self {
        case .ok: return Theme.dynamic(.successText)
        case .warn: return Theme.dynamic(.warningText)
        case .danger: return Theme.dynamic(.dangerText)
        case .neutral: return Theme.dynamic(.textMuted)
        case .muted: return Theme.dynamic(.textFaint)
        }
    }
    /// The same meaning as a shape, so a status does not rest on its colour.
    var glyph: GlyphIcon? { self == .ok ? .circleCheck : self == .warn ? .warning : self == .danger ? .circleX : nil }
}

/// A glyph as a view.
final class McpGlyph: NSView {
    var icon: GlyphIcon { didSet { needsDisplay = true } }
    var color: NSColor { didSet { needsDisplay = true } }
    private let size: CGFloat, tile: Bool
    /// `tile`: on the rounded square that carries a server's icon.
    init(_ icon: GlyphIcon, size: CGFloat = 14, color: NSColor = Theme.dynamic(.textMuted), tile: Bool = false) {
        self.icon = icon; self.size = size; self.color = color; self.tile = tile
        super.init(frame: .zero)
        setContentHuggingPriority(.required, for: .horizontal); setContentCompressionResistancePriority(.required, for: .horizontal)
        setContentHuggingPriority(.required, for: .vertical)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override var intrinsicContentSize: NSSize { let s = tile ? size + 12 : size; return NSSize(width: s, height: s) }
    override func draw(_ dirtyRect: NSRect) {
        if tile {
            let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7, yRadius: 7)
            Theme.dynamic(.bgControl).setFill(); p.fill(); Theme.dynamic(.border).setStroke(); p.lineWidth = 1; p.stroke()
        }
        icon.draw(at: NSPoint(x: (bounds.width - size) / 2, y: (bounds.height - size) / 2), size: size, color: color)
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    override func isAccessibilityElement() -> Bool { false }
}

/// A small filled circle in a tone's colour; it follows the appearance.
final class McpStatusDot: NSView {
    var tone: McpTone { didSet { needsDisplay = true } }
    init(_ tone: McpTone) { self.tone = tone; super.init(frame: .zero) }
    required init?(coder: NSCoder) { fatalError() }
    override var intrinsicContentSize: NSSize { NSSize(width: 8, height: 8) }
    override func draw(_ dirtyRect: NSRect) { tone.color.setFill(); NSBezierPath(ovalIn: NSRect(x: 0, y: (bounds.height - 8) / 2, width: 8, height: 8)).fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    override func isAccessibilityElement() -> Bool { false }
}

@MainActor
enum McpUI {
    static func button(_ title: String, _ icon: GlyphIcon? = nil, style: ThemedButton.Style = .ghost, help: String? = nil, label: String? = nil, _ action: @escaping () -> Void) -> ModalButton {
        let b = ModalButton(title, style: style, icon: icon, height: 30, label: label)
        b.toolTip = help; b.keyboard = true; b.onClick = action
        b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal)
        return b
    }

    /// Only a glyph: the tooltip and the spoken label say what it does.
    static func icon(_ icon: GlyphIcon, _ label: String, _ action: @escaping () -> Void) -> ModalButton {
        let b = ModalButton("", icon: icon, height: 28, iconOnly: true, label: label)
        b.toolTip = label; b.keyboard = true; b.onClick = action
        b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal)
        return b
    }

    static func select(_ label: String, width: CGFloat, _ change: @escaping (Int) -> Void) -> ThemedSelect {
        let s = ThemedSelect([""]); s.setAccessibilityLabel(label); s.toolTip = label; s.keyboard = true; s.onChange = change
        s.widthAnchor.constraint(equalToConstant: width).isActive = true
        return s
    }

    static func search(_ placeholder: String, label: String, width: CGFloat, delegate: NSSearchFieldDelegate) -> NSSearchField {
        let f = NSSearchField()
        f.placeholderString = placeholder; f.setSpokenLabel(label); f.delegate = delegate; f.font = ThemeFont.sans(13); f.controlSize = .large
        f.translatesAutoresizingMaskIntoConstraints = false
        let w = f.widthAnchor.constraint(equalToConstant: width); w.priority = .defaultHigh; w.isActive = true
        f.widthAnchor.constraint(greaterThanOrEqualToConstant: 140).isActive = true
        f.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return f
    }

    static func text(_ s: String, size: CGFloat = 12, tone: McpTone? = nil, mono: Bool = false) -> NSTextField {
        let l = WrappingLabel(wrappingLabelWithString: s)
        l.font = mono ? ThemeFont.mono(size) : ThemeFont.sans(size); l.textColor = tone?.color ?? Theme.dynamic(.textMuted); l.maximumNumberOfLines = 0
        l.isSelectable = false
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        l.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        return l
    }

    /// A stack whose rows all take its width.
    static func column(_ views: [NSView], spacing: CGFloat) -> NSStackView {
        let s = Kit.vstack([], spacing: spacing); s.translatesAutoresizingMaskIntoConstraints = false
        views.forEach { fill(s, $0) }
        return s
    }
    static func fill(_ stack: NSStackView, _ v: NSView) {
        stack.addArrangedSubview(v); v.translatesAutoresizingMaskIntoConstraints = false
        v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }
    /// Views in a line, then empty space.
    static func line(_ views: [NSView], spacing: CGFloat = 8) -> NSStackView {
        let gap = NSView(); gap.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        gap.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let s = Kit.hstack(views + [gap], spacing: spacing); s.distribution = .fill
        return s
    }

    /// One fact: a name, its value (a tone adds the dot), and Copy where a person may need the exact text.
    static func fact(_ name: String, _ value: String, tone: McpTone? = nil, mono: Bool = false, help: String? = nil, copy: String? = nil) -> NSView {
        let k = NSTextField(labelWithString: name); k.font = ThemeFont.sans(12); k.textColor = Theme.dynamic(.textMuted)
        k.translatesAutoresizingMaskIntoConstraints = false; k.widthAnchor.constraint(equalToConstant: 112).isActive = true
        let v = text(value, size: mono ? 12 : 13, tone: tone, mono: mono); v.isSelectable = true; v.toolTip = help
        if tone == nil { v.textColor = Theme.dynamic(.text) }
        var parts: [NSView] = [k]
        if let tone { parts.append(McpStatusDot(tone)) }
        parts.append(v)
        if let copy { parts.append(icon(.copy, "Copy \(name.lowercased())") { put(copy) }) }
        let row = Kit.hstack(parts, spacing: 6, alignment: tone == nil && copy == nil ? .firstBaseline : .centerY); row.distribution = .fill
        row.setAccessibilityLabel("\(name): \(value)")
        return row
    }

    /// AppKit orders Tab by where the controls stand and does not look again when they only move: after a layout the order is read anew.
    static func settleTabOrder(_ v: NSView) {
        DispatchQueue.main.async { [weak v] in
            guard let v, !v.isHiddenOrHasHiddenAncestor, let w = v.window, w.autorecalculatesKeyViewLoop else { return }
            v.superview?.layoutSubtreeIfNeeded()
            w.recalculateKeyViewLoop()
        }
    }

    #if MUYA_TEST_HOOKS
    /// Every text now on view under `root`.
    static func debugTexts(_ root: NSView) -> [String] {
        var out: [String] = []
        func walk(_ v: NSView) { if v.isHidden { return }; if let l = v as? NSTextField, !l.stringValue.isEmpty { out.append(l.stringValue) }; v.subviews.forEach(walk) }
        walk(root)
        return out
    }
    #endif

    static func put(_ text: String) { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(text, forType: .string) }

    /// A menu under a button.
    static func popUp(_ items: [NSMenuItem], under v: NSView) {
        let m = NSMenu(); m.autoenablesItems = false; items.forEach(m.addItem)
        m.popUp(positioning: nil, at: NSPoint(x: 0, y: v.isFlipped ? v.bounds.height + 3 : -3), in: v)
    }
}

/// A menu entry that runs a closure.
final class McpMenuItem: NSMenuItem {
    private let run: () -> Void
    init(_ title: String, on: Bool = false, enabled: Bool = true, help: String? = nil, _ run: @escaping () -> Void) {
        self.run = run
        super.init(title: title, action: #selector(fire), keyEquivalent: "")
        target = self; state = on ? .on : .off; isEnabled = enabled; toolTip = help
    }
    required init(coder: NSCoder) { fatalError() }
    @objc private func fire() { run() }
}

/// A sentence that must not be missed: its glyph, its text, its own quiet background.
final class McpCallout: NSView {
    let label: NSTextField
    private let tone: McpTone
    init(_ text: String, tone: McpTone = .warn, icon: GlyphIcon? = nil, action: ModalButton? = nil) {
        self.tone = tone
        label = MainActor.assumeIsolated { McpUI.text(text, tone: tone == .neutral ? nil : tone) }
        super.init(frame: .zero)
        let glyph = McpGlyph(icon ?? tone.glyph ?? .shieldCheck, color: tone.color)
        for v in [glyph, label] as [NSView] + (action.map { [$0] } ?? []) { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        NSLayoutConstraint.activate([
            glyph.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10), glyph.topAnchor.constraint(equalTo: topAnchor, constant: 9),
            label.leadingAnchor.constraint(equalTo: glyph.trailingAnchor, constant: 8), label.topAnchor.constraint(equalTo: topAnchor, constant: 8),
            label.trailingAnchor.constraint(equalTo: action?.leadingAnchor ?? trailingAnchor, constant: -10),
            label.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -8),
            heightAnchor.constraint(greaterThanOrEqualToConstant: 32),
        ])
        let hug = label.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8); hug.priority = .defaultHigh; hug.isActive = true
        if let action { NSLayoutConstraint.activate([action.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6), action.centerYAnchor.constraint(equalTo: centerYAnchor), bottomAnchor.constraint(greaterThanOrEqualTo: action.bottomAnchor, constant: 4)]) }
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7, yRadius: 7)
        Theme.dynamic(tone == .warn ? .warningBg : tone == .danger ? .dangerBtnBg : .bgControl).setFill(); p.fill()
        Theme.dynamic(tone == .warn ? .warningBorder : tone == .danger ? .dangerBorder : .border).setStroke(); p.lineWidth = 1; p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// A line that opens to what lies under it. The content is built when it opens for the first time.
final class McpDisclosure: NSView {
    /// The clear button over the whole line: a stop of Tab with a ring; Space opens it.
    private final class Head: NSButton {
        override var acceptsFirstResponder: Bool { isEnabled && !Theme.clicking }
        override var canBecomeKeyView: Bool { acceptsFirstResponder && !isHiddenOrHasHiddenAncestor }
        override var focusRingMaskBounds: NSRect { bounds }
        override func drawFocusRingMask() { NSBezierPath(roundedRect: bounds, xRadius: 5, yRadius: 5).fill() }
    }
    private let head = Head(title: "", target: nil, action: nil)
    private let chevron = McpGlyph(.chevronRight, size: 12)
    private let stack = Kit.vstack([], spacing: 6)
    private let make: () -> NSView
    private var content: NSView?
    var onToggle: ((Bool) -> Void)?
    private(set) var isOpen = false

    init(_ title: String, detail: String = "", tone: McpTone? = nil, mono: Bool = false, open: Bool = false, content: @escaping () -> NSView) {
        make = content
        super.init(frame: .zero)
        let t = NSTextField(labelWithString: title); t.font = mono ? ThemeFont.mono(12) : ThemeFont.sans(12, .medium); t.textColor = tone?.color ?? Theme.dynamic(.text); t.lineBreakMode = .byTruncatingTail; t.toolTip = title
        t.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let d = NSTextField(labelWithString: detail); d.font = ThemeFont.sans(12); d.textColor = Theme.dynamic(.textMuted)
        d.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        head.isBordered = false; head.isTransparent = true; head.target = self; head.action = #selector(toggle)
        head.setAccessibilityLabel(detail.isEmpty ? title : "\(title), \(detail)")
        let line = Kit.hstack([chevron, t, d], spacing: 8)
        let row = NSView()
        for v in [line, head] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; row.addSubview(v) }
        NSLayoutConstraint.activate([line.leadingAnchor.constraint(equalTo: row.leadingAnchor), line.trailingAnchor.constraint(lessThanOrEqualTo: row.trailingAnchor), line.centerYAnchor.constraint(equalTo: row.centerYAnchor), row.heightAnchor.constraint(equalToConstant: 26)])
        Kit.pin(head, in: row, insets: NSEdgeInsets())
        stack.translatesAutoresizingMaskIntoConstraints = false; addSubview(stack)
        Kit.pin(stack, in: self, insets: NSEdgeInsets())
        MainActor.assumeIsolated { McpUI.fill(stack, row) }
        if open { toggle() } else { head.setAccessibilityValue("closed") }
    }
    required init?(coder: NSCoder) { fatalError() }
    @objc func toggle() {
        isOpen.toggle()
        chevron.icon = isOpen ? .chevronDown : .chevronRight
        head.setAccessibilityValue(isOpen ? "open" : "closed")
        if isOpen, content == nil { let v = make(); content = v; MainActor.assumeIsolated { McpUI.fill(stack, v) } }
        content?.isHidden = !isOpen
        onToggle?(isOpen)
    }
}

/// Text in the fixed font in a box of its own, with Copy.
final class McpCodeBox: NSView {
    init(_ text: String, copyLabel: String? = "Copy") {
        super.init(frame: .zero)
        MainActor.assumeIsolated {
            let l = McpUI.text(text, mono: true); l.isSelectable = true; l.textColor = Theme.dynamic(.text); l.lineBreakMode = .byCharWrapping
            l.translatesAutoresizingMaskIntoConstraints = false; addSubview(l)
            var right = trailingAnchor
            if let copyLabel {
                let b = McpUI.icon(.copy, copyLabel) { McpUI.put(text) }
                addSubview(b); right = b.leadingAnchor
                NSLayoutConstraint.activate([b.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -4), b.topAnchor.constraint(equalTo: topAnchor, constant: 3), bottomAnchor.constraint(greaterThanOrEqualTo: b.bottomAnchor, constant: 3)])
            }
            NSLayoutConstraint.activate([l.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10), l.trailingAnchor.constraint(equalTo: right, constant: -8), l.topAnchor.constraint(equalTo: topAnchor, constant: 8), l.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8)])
        }
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7, yRadius: 7)
        Theme.dynamic(.bgInput).setFill(); p.fill(); Theme.dynamic(.border).setStroke(); p.lineWidth = 1; p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// The panel at the right of a table: icon, name, a status line and Close; tabs; what scrolls; a footer that is always in sight.
@MainActor
final class McpDrawer: NSView {
    let title = NSTextField(labelWithString: "")
    private let glyph = McpGlyph(.server, size: 16, tile: true)
    private let sub = Kit.hstack([], spacing: 6)
    let tabs: ThemedSegmented
    let scroll = NSScrollView()
    private let body = ModalDocView()
    private(set) var stack = Kit.vstack([], spacing: 12)
    private let footer = Kit.hstack([], spacing: 8)
    private let footerRule = ModalRule()
    private var footerHeight: NSLayoutConstraint!
    var onClose: (() -> Void)?
    var onTab: ((Int) -> Void)?

    init(tabs names: [String] = [], label: String) {
        tabs = ThemedSegmented(options: names)
        super.init(frame: .zero)
        title.font = ThemeFont.sans(14, .semibold); title.textColor = Theme.dynamic(.text); title.lineBreakMode = .byTruncatingMiddle
        for v in [title, sub] as [NSView] { v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        let titles = Kit.vstack([title, sub], spacing: 3); titles.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let close = McpUI.icon(.close, "Close details (Escape)") { [weak self] in self?.onClose?() }
        let head = Kit.hstack([glyph, titles, close], spacing: 10); head.distribution = .fill
        tabs.compact = true; tabs.keyboard = true; tabs.setAccessibilityLabel("\(label) sections"); tabs.isHidden = names.isEmpty
        tabs.onChange = { [weak self] i in self?.onTab?(i) }
        scroll.documentView = body; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.setAccessibilityLabel("\(label) content")
        body.translatesAutoresizingMaskIntoConstraints = false
        for v in [head, tabs, scroll, footerRule, footer] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        footerHeight = footer.heightAnchor.constraint(equalToConstant: 0)
        NSLayoutConstraint.activate([
            head.topAnchor.constraint(equalTo: topAnchor, constant: 14), head.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), head.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
            tabs.topAnchor.constraint(equalTo: head.bottomAnchor, constant: names.isEmpty ? -34 : 12), tabs.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16),
            scroll.topAnchor.constraint(equalTo: tabs.bottomAnchor, constant: 10), scroll.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 1), scroll.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -1),
            scroll.bottomAnchor.constraint(equalTo: footerRule.topAnchor),
            footerRule.leadingAnchor.constraint(equalTo: leadingAnchor), footerRule.trailingAnchor.constraint(equalTo: trailingAnchor), footerRule.bottomAnchor.constraint(equalTo: footer.topAnchor),
            footer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), footer.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -16), footer.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -1), footerHeight,
            body.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), body.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), body.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
        ])
        footerRule.isHidden = true
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel(label)
    }
    required init?(coder: NSCoder) { fatalError() }

    func head(_ icon: GlyphIcon, _ name: String, help: String? = nil, sub views: [NSView]) {
        glyph.icon = icon; title.stringValue = name; title.toolTip = help ?? name
        sub.setViews(views, in: .leading)
    }
    func show(_ views: [NSView], keepScroll: Bool = false) {
        stack.removeFromSuperview()
        stack = McpUI.column(views, spacing: 12)
        body.addSubview(stack)
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: body.leadingAnchor, constant: 15), stack.trailingAnchor.constraint(equalTo: body.trailingAnchor, constant: -15),
                                     stack.topAnchor.constraint(equalTo: body.topAnchor, constant: 6), stack.bottomAnchor.constraint(equalTo: body.bottomAnchor, constant: -16)])
        if !keepScroll { scroll.contentView.scroll(to: .zero) }
    }
    func foot(_ views: [NSView]) {
        footer.setViews(views, in: .leading)
        footerRule.isHidden = views.isEmpty; footerHeight.constant = views.isEmpty ? 0 : 50
    }

    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 10, yRadius: 10)
        Theme.dynamic(.bgPanel).setFill(); p.fill(); Theme.dynamic(.border).setStroke(); p.lineWidth = 1; p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) { if event.keyCode == 53 { onClose?() } else { super.keyDown(with: event) } }
    /// Escape anywhere inside closes the drawer (the page itself closes only when no drawer is open).
    override func cancelOperation(_ sender: Any?) { onClose?() }
    /// The table under it gets no clicks through the drawer.
    override func mouseDown(with event: NSEvent) {}
}

/// A table with its drawer: beside it when there is room, over its right side when there is not.
@MainActor
final class McpSplit: NSView {
    private let main: NSView, drawer: McpDrawer
    var open = false { didSet { if open != oldValue { drawer.isHidden = !open; needsLayout = true; layoutSubtreeIfNeeded() } } }
    /// Room asked for by the content (the Tools of a server that Muya runs).
    var wide = false { didSet { if wide != oldValue { needsLayout = true } } }
    var onMode: ((Bool) -> Void)?
    private(set) var overlay = false
    static let gap: CGFloat = 12

    init(main: NSView, drawer: McpDrawer) {
        self.main = main; self.drawer = drawer
        super.init(frame: .zero)
        for v in [main, drawer] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = true; v.autoresizingMask = []; addSubview(v) }
        drawer.isHidden = true
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func layout() {
        let w = bounds.width, h = bounds.height
        // The page keeps 16 points on each side: its own width decides, not what is left of it.
        let over = McpPageLogic.usesOverlay(width: w + 32)
        let d = McpPageLogic.drawerWidth(available: w, overlay: over, wide: wide)
        let m = open && !over ? w - d - Self.gap : w
        main.frame = NSRect(x: 0, y: 0, width: max(0, m), height: h)
        drawer.frame = NSRect(x: w - d, y: 0, width: d, height: h)
        if over != overlay { overlay = over; onMode?(over) }
        super.layout()
    }
}

/// What a table or drawer shows in place of rows.
@MainActor
final class McpEmpty: NSView {
    private let glyph = McpGlyph(.server, size: 22), label = NSTextField(wrappingLabelWithString: "")
    private var button: ModalButton?
    private let stack = Kit.vstack([], spacing: 10, alignment: .centerX)
    private(set) var text = ""
    init() {
        super.init(frame: .zero)
        label.font = ThemeFont.sans(13); label.alignment = .center; label.isSelectable = false
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        stack.translatesAutoresizingMaskIntoConstraints = false; addSubview(stack)
        stack.setViews([glyph, label], in: .leading)
        NSLayoutConstraint.activate([stack.centerXAnchor.constraint(equalTo: centerXAnchor), stack.topAnchor.constraint(equalTo: topAnchor, constant: 36), stack.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, constant: -40), label.widthAnchor.constraint(lessThanOrEqualToConstant: 460)])
    }
    required init?(coder: NSCoder) { fatalError() }
    func show(_ s: String, icon: GlyphIcon, danger: Bool = false, action: (title: String, run: () -> Void)? = nil) {
        text = s; label.stringValue = s; label.textColor = Theme.dynamic(danger ? .dangerText : .textMuted); glyph.icon = icon; glyph.color = Theme.dynamic(danger ? .dangerText : .textFaint)
        button?.removeFromSuperview(); button = nil
        if let action { let b = McpUI.button(action.title) { action.run() }; stack.addArrangedSubview(b); button = b }
        isHidden = s.isEmpty
    }
}
