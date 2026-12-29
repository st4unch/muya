// The parts of the Agents page (docs/prd-agents-page.md): the cards of crews and ready-made agents, the Running / History tabs, a row of
// the list, and the frame every details view shares.

import AppKit

extension GlyphIcon {
    static let sliders = GlyphIcon.paths(["M21 4h-7", "M10 4H3", "M21 12h-9", "M8 12H3", "M21 20h-5", "M12 20H3", "M14 2v4", "M8 10v4", "M16 18v4"])
    static let crew = GlyphIcon.paths(["M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2", "M13 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0z", "M22 21v-2a4 4 0 0 0-3-3.87", "M16 3.13a4 4 0 0 1 0 7.75"])
    static let activity = GlyphIcon.paths(["M22 12h-4l-3 9L9 3l-3 9H2"])
    static let closedCircle = GlyphIcon.paths(["M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0z", "M8 12h8"])
    static let doneCircle = GlyphIcon.paths(["M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0z", "m9 12 2 2 4-4"])
    static let askCircle = GlyphIcon.paths(["M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0z", "M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3", "M12 17h.01"])
    static let failedCircle = GlyphIcon.paths(["M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0z", "M12 8v4", "M12 16h.01"])
    static let again = GlyphIcon.paths(["M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8", "M21 3v5h-5"])
    static let chevronLeft = GlyphIcon.paths(["m15 18-6-6 6-6"])
}

/// A glyph or a letter on a tinted square: what kind of run or agent this is.
final class AgentIconTile: NSView {
    enum Kind { case claude, pi, crew, role }
    private let side: CGFloat, kind: Kind, token: Theme.Token
    private let icon: ThemeIconDef?
    init(_ kind: Kind, side: CGFloat, token: Theme.Token? = nil, icon: ThemeIconDef? = nil) {
        self.icon = icon
        self.kind = kind; self.side = side
        self.token = token ?? (kind == .claude ? .agentClaude : kind == .crew ? .success : .accent)
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        widthAnchor.constraint(equalToConstant: side).isActive = true; heightAnchor.constraint(equalToConstant: side).isActive = true
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let color = Theme.dynamic(token)
        color.withAlphaComponent(0.16).setFill()
        NSBezierPath(roundedRect: bounds, xRadius: side * 0.26, yRadius: side * 0.26).fill()
        if kind == .pi {
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(side * 0.56, .semibold), .foregroundColor: color], s = "π" as NSString, z = s.size(withAttributes: a)
            return s.draw(at: NSPoint(x: bounds.midX - z.width / 2, y: bounds.midY - z.height / 2), withAttributes: a)
        }
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        let icon: GlyphIcon = kind == .claude ? .theme(.claudeKind) : kind == .crew ? .crew : .theme(.agentsRail), size = (side * 0.52).rounded()
        ctx.saveGState(); ctx.translateBy(x: (side - size) / 2, y: (side - size) / 2)
        if let custom = self.icon { ThemeIcons.draw(custom, in: ctx, size: size, color: color) }
        else { icon.draw(in: ctx, size: size, color: color) }
        ctx.restoreGState()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// The card of a crew or a ready-made agent: icon, name, one line, a menu and a round Start.
class AgentTile: NSView {
    static let height: CGFloat = 76
    let start: ModalButton, more = ModalButton("", icon: .theme(.more), iconOnly: true)
    let line = NSTextField(labelWithString: "")
    /// What the menu holds, by title.
    private(set) var choices: [(title: String, run: () -> Void)] = []
    private let tint: Theme.Token

    init(kind: AgentIconTile.Kind, name: String, line text: String, tint: Theme.Token, icon: ThemeIconDef? = nil, onStart: @escaping () -> Void, menu: [(title: String, run: () -> Void)]) {
        self.tint = tint; choices = menu
        start = ModalButton("", icon: .play, height: 34, iconOnly: true, label: "Start \(name)"); start.round = true
        super.init(frame: .zero)
        start.onClick = onStart; start.toolTip = "Start \(name)"
        more.setAccessibilityLabel("More for \(name)"); more.toolTip = menu.map(\.title).joined(separator: ", "); more.isHidden = menu.isEmpty
        more.onClick = { [weak self] in self?.openMenu() }
        let title = ThemedText.title(name); title.font = ThemeFont.sans(14, .semibold)
        line.stringValue = text; line.font = ThemeFont.sans(12); line.textColor = Theme.dynamic(.textMuted)
        for l in [title, line] { l.lineBreakMode = .byTruncatingTail; l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        let texts = BackgroundAskParts.fill([title, line], spacing: 3)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        for b in [more, start] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let row = Kit.hstack([AgentIconTile(kind, side: 40, token: tint, icon: icon), texts, more, start], spacing: 12); row.distribution = .fill
        row.setCustomSpacing(4, after: more)
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        NSLayoutConstraint.activate([row.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14), row.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14), row.centerYAnchor.constraint(equalTo: centerYAnchor)])
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel(name)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }

    private func openMenu() {
        let m = NSMenu()
        for c in choices { m.addItem(BlockMenuItem(title: c.title, run: c.run)) }
        m.popUp(positioning: nil, at: NSPoint(x: 0, y: more.bounds.height + 4), in: more)
    }
    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 10, yRadius: 10), c = Theme.dynamic(tint)
        Theme.dynamic(.bgPanel).setFill(); path.fill()
        NSGradient(starting: c.withAlphaComponent(0.10), ending: c.withAlphaComponent(0.01))?.draw(in: path, angle: 0)
        Theme.dynamic(.border).setStroke(); path.lineWidth = 1; path.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// Cards of one width side by side, as many as fit.
final class TileGrid: NSView {
    static let least: CGFloat = 236, gap: CGFloat = 12
    var tiles: [NSView] = [] { didSet { oldValue.forEach { $0.removeFromSuperview() }; tiles.forEach { $0.translatesAutoresizingMaskIntoConstraints = true; addSubview($0) }; needsLayout = true; place() } }
    private lazy var tall: NSLayoutConstraint = heightAnchor.constraint(equalToConstant: 0)
    init() { super.init(frame: .zero); tall.isActive = true }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func layout() { place(); super.layout() }
    private func place() {
        guard !tiles.isEmpty, bounds.width > 0 else { tall.constant = tiles.isEmpty ? 0 : AgentTile.height; return }
        let n = max(1, min(tiles.count, Int((bounds.width + Self.gap) / (Self.least + Self.gap)))), w = (bounds.width - Self.gap * CGFloat(n - 1)) / CGFloat(n)
        for (i, t) in tiles.enumerated() { t.frame = NSRect(x: CGFloat(i % n) * (w + Self.gap), y: CGFloat(i / n) * (AgentTile.height + Self.gap), width: w, height: AgentTile.height) }
        let rows = CGFloat((tiles.count + n - 1) / n), h = rows * AgentTile.height + (rows - 1) * Self.gap
        if tall.constant != h { tall.constant = h }
    }
}

/// "Running 2": an icon, a word, a count, and a line under the chosen one.
final class RunTab: WalkControl {
    let title: String, icon: GlyphIcon
    var count = 0 { didSet { if count != oldValue { invalidateIntrinsicContentSize(); needsDisplay = true; speak() } } }
    /// Someone behind this tab waits for an answer.
    var calls = false { didSet { if calls != oldValue { needsDisplay = true; speak() } } }
    var isOn = false { didSet { if isOn != oldValue { needsDisplay = true; speak() } } }
    var onClick: (() -> Void)?
    init(_ title: String, icon: GlyphIcon) {
        self.title = title; self.icon = icon
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        setAccessibilityElement(true); setAccessibilityRole(.radioButton)
        setContentHuggingPriority(.required, for: .horizontal); setContentCompressionResistancePriority(.required, for: .horizontal)
        speak()
    }
    required init?(coder: NSCoder) { fatalError() }
    private func speak() { setAccessibilityLabel("\(title), \(count)" + (calls ? ", needs you" : "")); setAccessibilityValue(isOn ? 1 : 0) }
    override var isFlipped: Bool { true }
    private let font14 = ThemeFont.sans(13, .semibold), badge = ThemeFont.sans(11, .semibold)
    private func width(_ s: String, _ f: NSFont) -> CGFloat { ceil((s as NSString).size(withAttributes: [.font: f]).width) }
    private var badgeWidth: CGFloat { max(20, width("\(count)", badge) + 12) }
    override var intrinsicContentSize: NSSize { NSSize(width: 4 + 15 + 7 + width(title, font14) + 8 + badgeWidth + 4, height: 38) }
    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        let fg = Theme.dynamic(isOn ? .text : .textMuted), mid = (bounds.height - 2) / 2
        ctx.saveGState(); ctx.translateBy(x: 4, y: mid - 7.5); icon.draw(in: ctx, size: 15, color: isOn ? Theme.dynamic(.accent) : fg); ctx.restoreGState()
        let a: [NSAttributedString.Key: Any] = [.font: font14, .foregroundColor: fg], z = (title as NSString).size(withAttributes: a)
        (title as NSString).draw(at: NSPoint(x: 26, y: mid - z.height / 2), withAttributes: a)
        let r = NSRect(x: 26 + ceil(z.width) + 8, y: mid - 9, width: badgeWidth, height: 18)
        Theme.dynamic(calls ? .warningBg : .bgControl).setFill(); NSBezierPath(roundedRect: r, xRadius: 9, yRadius: 9).fill()
        let b: [NSAttributedString.Key: Any] = [.font: badge, .foregroundColor: Theme.dynamic(calls ? .warningText : isOn ? .text : .textMuted)], n = "\(count)" as NSString, nz = n.size(withAttributes: b)
        n.draw(at: NSPoint(x: r.midX - nz.width / 2, y: r.midY - nz.height / 2), withAttributes: b)
        if isOn { Theme.dynamic(.accent).setFill(); NSRect(x: 0, y: bounds.height - 2, width: bounds.width, height: 2).fill() }
    }
    override func mouseDown(with event: NSEvent) { onClick?() }
    override func accessibilityPerformPress() -> Bool { onClick?(); return true }
    override func drawFocusRingMask() { NSBezierPath(roundedRect: bounds.insetBy(dx: 0, dy: 3), xRadius: 6, yRadius: 6).fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// One run in the list.
final class AgentRunRow: NSControl, KeyListRow {
    var isKeyChoice: Bool { isOn }
    static let height: CGFloat = 60
    private(set) var item: AgentRunsLogic.Item
    var isOn = false { didSet { if isOn != oldValue { needsDisplay = true; setAccessibilitySelected(isOn) } } }
    var onPick: (() -> Void)?, onMove: ((Int) -> Void)?
    private let name = ThemedText.title(""), line = NSTextField(labelWithString: ""), state = NSTextField(labelWithString: ""), time = NSTextField(labelWithString: "")
    private let glyph = GlyphView(.closedCircle, size: 13)
    let unlock = ModalButton("Unlock", height: 24)
    /// The Muya tool groups of an agent.
    private let badges = NSStackView()
    private(set) var labels: [String] = []
    var texts: (name: String, line: String, state: String, time: String) { (name.stringValue, line.stringValue, state.stringValue, time.stringValue) }

    init(_ i: AgentRunsLogic.Item) {
        item = i
        super.init(frame: .zero)
        line.font = ThemeFont.sans(12); line.textColor = Theme.dynamic(.textMuted)
        state.font = ThemeFont.sans(12, .medium); time.font = ThemeFont.sans(11); time.textColor = Theme.dynamic(.textFaint); time.alignment = .right
        for l in [name, line] { l.lineBreakMode = .byTruncatingTail; l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        for l in [state, time] { l.setContentHuggingPriority(.required, for: .horizontal); l.setContentCompressionResistancePriority(.required, for: .horizontal) }
        badges.orientation = .horizontal; badges.spacing = 4; badges.setContentHuggingPriority(.required, for: .horizontal)
        line.setContentHuggingPriority(.defaultHigh, for: .horizontal)
        let under = Kit.hstack([line, badges, BackgroundAskParts.spacer()], spacing: 6); under.distribution = .fill
        let texts = BackgroundAskParts.fill([name, under], spacing: 3); texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        state.lineBreakMode = .byTruncatingTail
        state.setContentCompressionResistancePriority(.defaultHigh, for: .horizontal)
        unlock.keyboard = true
        let word = Kit.hstack([glyph, state], spacing: 5)
        let side = Kit.vstack([word, Kit.hstack([unlock, time], spacing: 6)], spacing: 4, alignment: .trailing)
        for s in [word, side] { s.setHuggingPriority(.required, for: .horizontal) }
        side.setContentCompressionResistancePriority(.required, for: .horizontal)
        let kind: AgentIconTile.Kind = switch i { case let .agent(a): a.engine == "claude" ? .claude : a.engine == "pi" ? .pi : .role; case .crew: .crew }
        let row = Kit.hstack([AgentIconTile(kind, side: 32), texts, side], spacing: 12); row.distribution = .fill
        row.translatesAutoresizingMaskIntoConstraints = false; addSubview(row)
        NSLayoutConstraint.activate([row.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), row.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14), row.centerYAnchor.constraint(equalTo: centerYAnchor)])
        setAccessibilityElement(true); setAccessibilityRole(.button)
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ i: AgentRunsLogic.Item, engine: String) {
        item = i
        let icon: GlyphIcon, token: Theme.Token
        switch i {
        case let .agent(a):
            line.stringValue = engine
            unlock.isHidden = a.storeWaitSinceMs == nil
            (icon, token) = a.problem != nil ? (.failedCircle, .dangerText) : a.state == .waiting ? (.askCircle, .warningLabel) : a.canStop ? (.activity, .accent) : a.state == .idle ? (.doneCircle, .successText) : (.closedCircle, .textMuted)
        case let .crew(r):
            unlock.isHidden = true
            line.stringValue = "Crew  ·  \(r.progress)"
            (icon, token) = switch r.state { case .needsYou: (.askCircle, .warningLabel); case .running, .waiting: (.activity, .accent); case .done: (.doneCircle, .successText); case .stopped: (.closedCircle, .textMuted) }
        }
        name.stringValue = i.name; name.toolTip = i.name; line.toolTip = line.stringValue
        state.stringValue = i.stateLabel; state.toolTip = i.stateLabel; state.textColor = Theme.dynamic(token); glyph.icon = icon; glyph.token = token
        time.stringValue = ScheduleFormat.relTime(ms: i.changedMs, now: Date())
        let next: [String] = if case let .agent(a) = i { AgentRunsLogic.rowLabels(a.shownTools) } else { [] }
        if next != labels {
            labels = next
            badges.arrangedSubviews.forEach { badges.removeArrangedSubview($0); $0.removeFromSuperview() }
            for l in labels { badges.addArrangedSubview(ToolBadge(l, tone: .muted)) }
        }
        badges.isHidden = labels.isEmpty
        setAccessibilityLabel(([i.name, line.stringValue] + labels + [i.stateLabel, time.stringValue]).joined(separator: ", "))
    }
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        if isOn { Theme.dynamic(.bgSelected).setFill(); bounds.fill(); Theme.dynamic(.accent).setFill(); NSRect(x: 0, y: 0, width: 3, height: bounds.height).fill() }
        Theme.dynamic(.border).setFill(); NSRect(x: 0, y: bounds.height - 1, width: bounds.width, height: 1).fill()
    }
    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let hit = super.hitTest(point) else { return nil }
        return hit === unlock ? unlock : self
    }
    override func mouseDown(with event: NSEvent) { window?.makeFirstResponder(self); onPick?() }
    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 36, 49: onPick?()
        case 125: onMove?(1)
        case 126: onMove?(-1)
        default: super.keyDown(with: event)
        }
    }
    override func accessibilityPerformPress() -> Bool { onPick?(); return true }
    override var focusRingMaskBounds: NSRect { bounds }
    override func drawFocusRingMask() { NSBezierPath(roundedRect: bounds.insetBy(dx: 3, dy: 3), xRadius: 7, yRadius: 7).fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// Scrolls only when there is more than fits; otherwise the page behind it scrolls.
final class PassScroll: NSScrollView {
    init(_ doc: NSView, label: String) {
        super.init(frame: .zero)
        documentView = doc; hasVerticalScroller = true; drawsBackground = false; borderType = .noBorder; scrollerStyle = .overlay
        doc.setAccessibilityLabel(label)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func scrollWheel(with event: NSEvent) {
        if let d = documentView, d.frame.height <= contentView.bounds.height + 1 { nextResponder?.scrollWheel(with: event) } else { super.scrollWheel(with: event) }
    }
}

/// Read and written tokens as one bar, with the numbers under it.
final class TokenUsageView: NSView {
    private final class Bar: NSView {
        var share = 0.0 { didSet { needsDisplay = true } }
        override var isFlipped: Bool { true }
        override func draw(_ dirtyRect: NSRect) {
            let path = NSBezierPath(roundedRect: bounds, xRadius: 3, yRadius: 3)
            NSGraphicsContext.saveGraphicsState(); path.addClip()
            // A part that is there is seen, however small.
            let w = min(max(bounds.width * share, share > 0 ? 3 : 0), share < 1 ? bounds.width - 3 : bounds.width)
            Theme.dynamic(.success).setFill(); bounds.fill()
            Theme.dynamic(.accent).setFill(); NSRect(x: 0, y: 0, width: w, height: bounds.height).fill()
            NSGraphicsContext.restoreGraphicsState()
        }
        override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    }
    private let bar = Bar(), total = NSTextField(labelWithString: ""), read = BackgroundAskParts.text(""), written = BackgroundAskParts.text("")
    var text: String { isHidden ? "" : "\(total.stringValue): \(read.stringValue), \(written.stringValue)" }
    init() {
        super.init(frame: .zero)
        total.font = ThemeFont.sans(12, .semibold); total.textColor = Theme.dynamic(.text)
        func dot(_ t: Theme.Token) -> NSView { let p = ThemedDot(t); return p }
        for l in [read, written] { l.maximumNumberOfLines = 1; l.lineBreakMode = .byTruncatingTail }
        bar.translatesAutoresizingMaskIntoConstraints = false; bar.heightAnchor.constraint(equalToConstant: 6).isActive = true
        let legend = Kit.hstack([dot(.accent), read, dot(.success), written, BackgroundAskParts.spacer()], spacing: 6); legend.setCustomSpacing(14, after: read)
        Kit.pin(BackgroundAskParts.fill([Kit.hstack([RunDetails.label("Token usage"), BackgroundAskParts.spacer(), total]), bar, legend], spacing: 7), in: self)
    }
    required init?(coder: NSCoder) { fatalError() }
    func show(_ u: AgentRunsLogic.Usage?) {
        isHidden = u == nil
        guard let u else { return }
        total.stringValue = u.total; read.stringValue = u.readText; written.stringValue = u.writtenText; bar.share = u.readShare
    }
}
final class ThemedDot: NSView {
    private let token: Theme.Token
    init(_ t: Theme.Token) {
        token = t; super.init(frame: .zero); translatesAutoresizingMaskIntoConstraints = false
        widthAnchor.constraint(equalToConstant: 7).isActive = true; heightAnchor.constraint(equalToConstant: 7).isActive = true
    }
    required init?(coder: NSCoder) { fatalError() }
    override func draw(_ dirtyRect: NSRect) { Theme.dynamic(token).setFill(); NSBezierPath(ovalIn: bounds).fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// "Model   Claude · opus": one line for each fact, and the values wrap.
final class FactsView: NSView {
    private(set) var facts: [AgentRunsLogic.Fact] = []
    private let stack = NSStackView()
    private var values: [NSTextField] = []
    init() {
        super.init(frame: .zero)
        stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 7
        Kit.pin(stack, in: self)
    }
    required init?(coder: NSCoder) { fatalError() }
    func show(_ f: [AgentRunsLogic.Fact]) {
        guard f != facts else { return }
        facts = f
        stack.arrangedSubviews.forEach { stack.removeArrangedSubview($0); $0.removeFromSuperview() }
        values = f.map { x in
            let l = NSTextField(labelWithString: x.label)
            let v = BackgroundAskParts.text(x.value, ThemeFont.sans(12), .text)
            l.font = ThemeFont.sans(12); l.textColor = Theme.dynamic(.textMuted); l.widthAnchor.constraint(equalToConstant: 76).isActive = true
            v.isSelectable = true; v.toolTip = x.value
            if x.label == "Folder" { v.lineBreakMode = .byCharWrapping }   // a path has no spaces to break at
            let row = Kit.hstack([l, v], spacing: 10, alignment: .top); row.distribution = .fill
            row.translatesAutoresizingMaskIntoConstraints = false
            stack.addArrangedSubview(row); row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            return v
        }
    }
    /// Whether a value, wrapped at its width, needs more height than it has.
    var isCut: Bool {
        values.contains { v in
            let all = NSAttributedString(string: v.stringValue, attributes: [.font: v.font ?? ThemeFont.sans(12)])
            return all.boundingRect(with: NSSize(width: v.bounds.width - 4, height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin, .usesFontLeading]).height > v.bounds.height + 2
        }
    }
}

/// The details of one run: what there is to read scrolls, what can be done stays at the bottom.
class RunDetails: NSView {
    private(set) var scroll: PassScroll!
    static func label(_ s: String) -> NSTextField { let l = NSTextField(labelWithString: s); l.font = ThemeFont.sans(12, .semibold); l.textColor = Theme.dynamic(.textSecondary); return l }
    func compose(body: [NSView], bar: [NSView], label: String) {
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        let col = BackgroundAskParts.fill(body, spacing: 14), foot = BackgroundAskParts.fill(bar, spacing: 10), rule = ModalRule()
        Kit.pin(col, in: doc, insets: NSEdgeInsets(top: 14, left: 16, bottom: 16, right: 16))
        scroll = PassScroll(doc, label: label)
        for v in [scroll!, rule, foot] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        NSLayoutConstraint.activate([
            doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            scroll.topAnchor.constraint(equalTo: topAnchor), scroll.leadingAnchor.constraint(equalTo: leadingAnchor), scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
            rule.topAnchor.constraint(equalTo: scroll.bottomAnchor), rule.leadingAnchor.constraint(equalTo: leadingAnchor), rule.trailingAnchor.constraint(equalTo: trailingAnchor),
            foot.topAnchor.constraint(equalTo: rule.bottomAnchor, constant: 12), foot.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), foot.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            foot.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -12),
        ])
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel(label)
    }
    /// The buttons at the bottom: Remove on the left, the others on the right.
    static func buttons(_ remove: ModalButton, _ others: [ModalButton]) -> NSView {
        for b in [remove] + others { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        return Kit.hstack([remove, BackgroundAskParts.spacer()] + others, spacing: 8)
    }
    /// Icon, name (whole, on up to three lines) and state.
    static func head(_ kind: AgentIconTile.Kind, _ name: NSTextField, _ under: [NSView]) -> NSView {
        name.font = ThemeFont.sans(15, .semibold); name.textColor = Theme.dynamic(.text); name.maximumNumberOfLines = 3; name.cell?.truncatesLastVisibleLine = true
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let texts = BackgroundAskParts.fill([name, Kit.hstack(under + [BackgroundAskParts.spacer()], spacing: 8)], spacing: 5)
        let r = Kit.hstack([AgentIconTile(kind, side: 40), texts], spacing: 12, alignment: .top); r.distribution = .fill
        return r
    }
}
