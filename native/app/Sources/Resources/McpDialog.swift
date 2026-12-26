// The dialog of the MCP page for work in steps (Add Server, Import): a title with the steps, a part that stays in sight, a part that
// scrolls and a footer that is always there. Also the form fields and the consent view that both dialogs share.

import AppKit

@MainActor
final class McpDialog {
    let root = ModalFill(.bgPanel)
    private let steps = Kit.hstack([], spacing: 6), names: [String]
    private let top = Kit.vstack([], spacing: 8), scroll = NSScrollView(), doc = ModalDocView(), footer = Kit.hstack([], spacing: 8)
    private(set) var body = Kit.vstack([], spacing: 16)
    private var topHeight: NSLayoutConstraint!
    private(set) var panel: DialogPanel?
    private var focus: NSKeyValueObservation?
    let status = Kit.label("", size: 12, color: Theme.dynamic(.dangerText), lines: 3)
    /// Escape and the X; the owner decides whether it may close now.
    var onCancel: (() -> Void)?
    /// ⌘Return.
    var onDefault: (() -> Void)?

    init(title: String, icon: GlyphIcon, steps names: [String], width: CGFloat, height: CGFloat) {
        self.names = names
        let t = Kit.label(title, size: 15, bold: true); t.setAccessibilityRole(.staticText)
        let close = McpUI.icon(.close, "Close (Escape)") { [weak self] in self?.onCancel?() }
        let head = Kit.hstack([McpGlyph(icon, size: 17, color: Theme.dynamic(.accent)), t, NSView(), steps, close], spacing: 9); head.distribution = .fill
        let headRule = ModalRule(), footRule = ModalRule()
        scroll.documentView = doc; scroll.hasVerticalScroller = true; scroll.scrollerStyle = .overlay; scroll.drawsBackground = false; scroll.borderType = .noBorder; scroll.setAccessibilityLabel(title)
        doc.translatesAutoresizingMaskIntoConstraints = false
        status.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); status.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        for v in [head, headRule, top, scroll, footRule, footer] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; root.addSubview(v) }
        topHeight = top.heightAnchor.constraint(equalToConstant: 0)
        NSLayoutConstraint.activate([
            head.topAnchor.constraint(equalTo: root.topAnchor), head.heightAnchor.constraint(equalToConstant: 52), head.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 20), head.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -14),
            headRule.topAnchor.constraint(equalTo: head.bottomAnchor), headRule.leadingAnchor.constraint(equalTo: root.leadingAnchor), headRule.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            top.topAnchor.constraint(equalTo: headRule.bottomAnchor, constant: 12), top.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 20), top.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -20),
            scroll.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 4), scroll.leadingAnchor.constraint(equalTo: root.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: root.trailingAnchor), scroll.bottomAnchor.constraint(equalTo: footRule.topAnchor),
            footRule.leadingAnchor.constraint(equalTo: root.leadingAnchor), footRule.trailingAnchor.constraint(equalTo: root.trailingAnchor), footRule.bottomAnchor.constraint(equalTo: footer.topAnchor),
            footer.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 20), footer.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -20), footer.bottomAnchor.constraint(equalTo: root.bottomAnchor), footer.heightAnchor.constraint(greaterThanOrEqualToConstant: 56),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            root.widthAnchor.constraint(equalToConstant: width), root.heightAnchor.constraint(equalToConstant: height),
        ])
        footer.distribution = .fill
    }

    func present(on host: NSWindow) {
        let size = root.fittingSize
        let p = DialogPanel(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        p.contentView = root; p.isReleasedWhenClosed = false; p.autorecalculatesKeyViewLoop = true
        p.onCancel = { [weak self] in self?.onCancel?() }; p.onDefault = { [weak self] in self?.onDefault?() }
        panel = p
        // Tab may go on to a field below the edge of the form.
        focus = p.observe(\.firstResponder) { [weak self] p, _ in
            MainActor.assumeIsolated {
                var v = p.firstResponder as? NSView
                if let e = v as? NSTextView, e.isFieldEditor { v = e.delegate as? NSView }
                if let self, let v, v.isDescendant(of: self.doc), !Theme.clicking { self.reveal(v) }
            }
        }
        host.beginFittedSheet(p)
    }
    func close() { if let panel { panel.sheetParent?.endSheet(panel) }; panel = nil; focus = nil }

    /// `keepScroll`: the same step drawn again (a row was added), so the reader stays where they are.
    func show(step: Int, top fixed: [NSView] = [], _ views: [NSView], spacing: CGFloat = 16, keepScroll: Bool = false) {
        steps.setViews(names.enumerated().flatMap { i, n -> [NSView] in
            let l = Kit.label(n, size: 12, color: Theme.dynamic(i == step ? .text : .textFaint)); if i == step { l.font = ThemeFont.sans(12, .semibold); l.setAccessibilityLabel("Step \(i + 1) of \(names.count): \(n)") }
            return i == 0 ? [l] : [McpGlyph(.chevronRight, size: 11, color: Theme.dynamic(.textFaint)), l]
        }, in: .leading)
        for v in top.arrangedSubviews { top.removeArrangedSubview(v); v.removeFromSuperview() }
        fixed.forEach { McpUI.fill(top, $0) }
        topHeight.isActive = fixed.isEmpty
        let y = scroll.contentView.bounds.origin.y
        body.removeFromSuperview()
        body = McpUI.column(views, spacing: spacing)
        doc.addSubview(body)
        NSLayoutConstraint.activate([body.topAnchor.constraint(equalTo: doc.topAnchor, constant: 6), body.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: 20), body.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -20), body.bottomAnchor.constraint(equalTo: doc.bottomAnchor, constant: -20)])
        root.layoutSubtreeIfNeeded()
        scroll.contentView.scroll(to: NSPoint(x: 0, y: keepScroll ? min(y, max(0, doc.frame.height - scroll.contentView.bounds.height)) : 0))
        scroll.reflectScrolledClipView(scroll.contentView)
    }

    func foot(left: [NSView] = [], _ right: [NSView]) { footer.setViews(left + [status] + right, in: .leading) }
    func say(_ s: String) { let s = McpMessage.sentence(s); status.stringValue = s; status.toolTip = s.isEmpty ? nil : s }

    func reveal(_ v: NSView) { root.layoutSubtreeIfNeeded(); doc.scrollToVisible(v.convert(v.bounds, to: doc).insetBy(dx: 0, dy: -12)) }
    #if MUYA_TEST_HOOKS
    /// Whether the whole footer is inside the window (short windows).
    var footerVisible: Bool { root.layoutSubtreeIfNeeded(); return footer.frame.minY >= 0 && footer.frame.maxY <= root.bounds.height && root.bounds.height <= (panel?.frame.height ?? 0) + 1 }
    #endif
}

/// A text field that tells every change.
final class McpField: NSTextField, NSTextFieldDelegate {
    var onText: ((String) -> Void)?
    convenience init(_ value: String, placeholder: String = "", label: String, mono: Bool = false, _ change: @escaping (String) -> Void) {
        self.init(string: value)
        placeholderString = placeholder; delegate = self; onText = change; setAccessibilityLabel(label)
        self.mono = mono
    }
    private(set) var mono = false
    func controlTextDidChange(_ obj: Notification) { onText?(stringValue) }
}

@MainActor
enum McpForm {
    static func box(_ f: McpField, height: CGFloat = 32) -> FieldBox { let b = FieldBox(f, height: height); if f.mono { f.font = ThemeFont.mono(12) }; return b }

    /// Title, control, help and the place where a problem with this field is said.
    static func group(_ title: String, _ control: NSView, help: String? = nil, error: NSTextField? = nil, accessory: NSView? = nil) -> NSView {
        let head = McpUI.line([Kit.label(title, size: 12, color: Theme.dynamic(.textMuted))])
        if let accessory { head.addArrangedSubview(accessory) }
        var v: [NSView] = [head, control]
        if let error { v.append(error) }
        if let help { v.append(McpUI.text(help)) }
        return McpUI.column(v, spacing: 5)
    }
    static func error() -> NSTextField { let l = McpUI.text("", tone: .danger); l.isHidden = true; return l }

    /// What a person agrees to. Arguments and addresses hide what looks like a credential until Reveal.
    static func consent(_ proof: [String: Any], reveal: Bool) -> [NSView] {
        McpConsent.lines(proof, reveal: reveal).map { l in
            l.danger ? McpCallout(l.text, tone: .danger) : l.label == "Network" ? McpCallout(l.text, tone: .neutral, icon: .network) : McpUI.fact(l.label, l.text, mono: l.mono)
        }
    }
}
