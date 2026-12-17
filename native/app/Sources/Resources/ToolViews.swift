// Small views shared by the per-server Tools UI (docs/prd-mcp-layout.md): the state badge, a framed text box for schemas, previews and
// results, and the card of a tool call that waits for the operator. The card is used by the pending list at the top of the MCP page
// and by the Test Tool sheet (a sheet blocks the page behind it, so a call the test itself started must be answerable inside it).

import AppKit

/// A short label with a tone ("Ask every time", "Disabled", "Invalid"). Words, never colour alone.
final class ToolBadge: NSView {
    private let text: String
    private let tone: McpTone
    init(_ text: String, tone: McpTone) {
        self.text = text; self.tone = tone
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        setAccessibilityElement(true); setAccessibilityRole(.staticText); setAccessibilityLabel(text)
    }
    required init?(coder: NSCoder) { fatalError() }
    private var attributes: [NSAttributedString.Key: Any] { [.font: ThemeFont.sans(11, .semibold), .foregroundColor: tone.color] }
    override var intrinsicContentSize: NSSize {
        let w = (text as NSString).size(withAttributes: attributes).width
        return NSSize(width: ceil(w) + 14, height: 18)
    }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 5, yRadius: 5)
        tone.color.withAlphaComponent(0.14).setFill(); path.fill()
        tone.color.withAlphaComponent(0.4).setStroke(); path.lineWidth = 1; path.stroke()
        let size = (text as NSString).size(withAttributes: attributes)
        (text as NSString).draw(at: NSPoint(x: 7, y: (bounds.height - size.height) / 2), withAttributes: attributes)
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// A framed, scrollable text area (--bg-input look) for text that is long: an input schema, an arguments preview, a result.
enum ToolTextBox {
    @MainActor
    static func make(text: String, mono: Bool, height: CGFloat, editable: Bool, label: String) -> (box: InputFrame, view: NSTextView) {
        let tv = NSTextView()
        tv.isRichText = false; tv.drawsBackground = false
        tv.font = mono ? ThemeFont.mono(12) : ThemeFont.sans(13)
        tv.textColor = Theme.dynamic(.text); tv.insertionPointColor = Theme.dynamic(.text)
        tv.isEditable = editable; tv.isSelectable = true
        tv.textContainerInset = NSSize(width: 6, height: 6)
        tv.isVerticallyResizable = true; tv.isHorizontallyResizable = false
        tv.autoresizingMask = [.width]
        tv.textContainer?.widthTracksTextView = true
        tv.isAutomaticQuoteSubstitutionEnabled = false; tv.isAutomaticDashSubstitutionEnabled = false; tv.isAutomaticTextReplacementEnabled = false
        tv.string = text
        tv.setAccessibilityLabel(label)
        let scroll = NSScrollView()
        scroll.documentView = tv; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.scrollerStyle = .overlay
        let box = InputFrame()
        box.translatesAutoresizingMaskIntoConstraints = false
        scroll.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(scroll)
        NSLayoutConstraint.activate([scroll.topAnchor.constraint(equalTo: box.topAnchor, constant: 1), scroll.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -1),
                                     scroll.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 1), scroll.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -1),
                                     box.heightAnchor.constraint(equalToConstant: height)])
        return (box, tv)
    }
}

/// One tool call that waits for the operator: who asked, what it would run, the arguments with sensitive values hidden, when the
/// request lapses. Approve and Deny carry the call as shown (the card's own `call.hash`).
@MainActor
final class PendingCallCard: NSView {
    let call: ToolPolicyLogic.PendingCall
    let approve = ThemedButton("Approve", style: .primary)
    let deny = ThemedButton("Deny", style: .ghost)
    /// true = Approve, false = Deny.
    var onDecide: ((Bool) -> Void)?
    private(set) var wrapped: [NSTextField] = []
    private let expiry = NSTextField(labelWithString: "")

    init(call: ToolPolicyLogic.PendingCall, heading: String? = nil, error: String? = nil, now: Date = Date()) {
        self.call = call
        super.init(frame: .zero)
        let box = ThemedBox(.card)
        Kit.pin(box, in: self)
        func text(_ s: String, size: CGFloat = 11, bold: Bool = false, color: NSColor = Theme.dynamic(.textMuted)) -> NSTextField {
            let l = Kit.label(s, size: size, bold: bold, color: color, lines: 0); wrapped.append(l); return l
        }
        let title = text(heading ?? "An agent wants to call \(call.title)", size: 13, bold: true, color: Theme.dynamic(.text))
        expiry.font = ThemeFont.sans(11); expiry.textColor = Theme.dynamic(.warningText)
        expiry.stringValue = ToolPolicyLogic.expiryText(call, now: now)
        expiry.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let who = Kit.hstack([text(ToolPolicyLogic.sessionText(call.session) + "  ·  Request \(call.hash.prefix(10))"), expiry], spacing: 8)
        who.distribution = .fill
        let args = Kit.label(call.arguments, size: 11, color: Theme.dynamic(.text), lines: 8)
        args.font = ThemeFont.mono(11); args.lineBreakMode = .byTruncatingTail
        wrapped.append(args)
        var fields: [NSView] = [title, who, text("Arguments (sensitive values are hidden)"), args]
        if let error { fields.append(text(error, color: Theme.dynamic(.dangerText))) }
        deny.setAccessibilityLabel("Deny \(call.title)")
        approve.setAccessibilityLabel("Approve \(call.title)")
        deny.onClick = { [weak self] in self?.onDecide?(false) }
        approve.onClick = { [weak self] in self?.onDecide?(true) }
        let actions = Kit.hstack([NSView(), deny, approve], spacing: 8)
        actions.distribution = .fill
        fields.append(actions)
        let body = Kit.vstack(fields, spacing: 4)
        for v in fields { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true }
        Kit.pin(body, in: box, insets: NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12))
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }

    func setWidth(_ width: CGFloat) {
        let max = Swift.max(40, width - 24)
        for l in wrapped where l.preferredMaxLayoutWidth != max { l.preferredMaxLayoutWidth = max }
    }

    func tick(now: Date) { expiry.stringValue = ToolPolicyLogic.expiryText(call, now: now) }

    func setBusy(_ busy: Bool) { approve.isEnabled = !busy; deny.isEnabled = !busy }
}

/// A wrapping label that follows its own width at any line limit (the 2-line description of a tool row).
final class FittingLabel: NSTextField {
    override func layout() {
        if bounds.width > 1, abs(preferredMaxLayoutWidth - bounds.width) > 0.5 {
            preferredMaxLayoutWidth = bounds.width
            invalidateIntrinsicContentSize()
        }
        super.layout()
    }
}
