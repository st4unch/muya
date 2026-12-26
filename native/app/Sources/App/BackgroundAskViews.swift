// A background agent's permission question: a card on the Agents page (with everything the tool would get) and a bar on the Control page.
// The answer names the question that was shown, so an answer can never land on a later one.

import AppKit

@MainActor
enum BackgroundAskParts {
    /// A plain text area in the frame of the other fields.
    @MainActor static func textArea(_ t: DialogTextView, label: String, height: CGFloat) -> NSView {
        t.isRichText = false; t.font = ThemeFont.sans(13); t.textColor = Theme.dynamic(.text)
        t.drawsBackground = false; t.insertionPointColor = Theme.dynamic(.text)
        t.isAutomaticQuoteSubstitutionEnabled = false; t.isAutomaticDashSubstitutionEnabled = false
        t.textContainerInset = NSSize(width: 6, height: 8); t.isVerticallyResizable = true; t.autoresizingMask = [.width]
        t.setAccessibilityLabel(label)
        let scroll = NSScrollView(), frame = InputFrame()
        scroll.documentView = t; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder; scroll.scrollerStyle = .overlay
        Kit.pin(scroll, in: frame, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        frame.heightAnchor.constraint(equalToConstant: height).isActive = true
        return frame
    }

    static func text(_ s: String, _ font: NSFont = ThemeFont.sans(12), _ token: Theme.Token = .textMuted) -> NSTextField {
        let t = ThemedText.plainHelper(s)
        t.font = font; t.textColor = Theme.dynamic(token); t.maximumNumberOfLines = 0
        t.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return t
    }

    /// `body` in a frame as tall as the text, up to `limit`; then it scrolls.
    static func box(_ body: String, limit: CGFloat, label: String) -> NSView {
        let t = text(body, ThemeFont.mono(12), .text)
        t.isSelectable = true; t.translatesAutoresizingMaskIntoConstraints = false
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        Kit.pin(t, in: doc, insets: NSEdgeInsets(top: 8, left: 10, bottom: 8, right: 10))
        let scroll = Kit.scroll(doc, label: label)
        scroll.scrollerStyle = .overlay
        let frame = InputFrame()
        Kit.pin(scroll, in: frame, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        let fit = scroll.heightAnchor.constraint(equalTo: doc.heightAnchor); fit.priority = .defaultHigh
        NSLayoutConstraint.activate([doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor), fit, scroll.heightAnchor.constraint(lessThanOrEqualToConstant: limit)])
        return frame
    }

    static func fill(_ views: [NSView], spacing: CGFloat) -> NSStackView {
        let s = Kit.vstack(views, spacing: spacing)
        for v in views { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: s.widthAnchor).isActive = true }
        return s
    }

    static func spacer() -> NSView { let v = NSView(); v.setContentHuggingPriority(.init(1), for: .horizontal); return v }
}

@MainActor
final class BackgroundAskCard: NSView {
    let ask: BackgroundAsk
    let allow: ModalButton, deny: ModalButton
    private let error = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)

    init(_ ask: BackgroundAsk, center: BackgroundCenter) {
        self.ask = ask
        allow = ModalButton("Allow", style: .primary, label: "Allow \(ask.agentName) to use \(ask.tool)")
        deny = ModalButton("Deny", label: "Deny \(ask.agentName) the use of \(ask.tool)")
        super.init(frame: .zero)
        let title = BackgroundAskParts.text("Wants to use \(ask.tool)" + (ask.description.isEmpty ? "" : " — \(BackgroundAsk.visible(ask.description))"), ThemeFont.sans(12, .semibold), .warningText)
        error.isHidden = true
        // An agent's words: they never push Allow and Deny away.
        for l in [title, error] { l.maximumNumberOfLines = 3; l.cell?.truncatesLastVisibleLine = true }
        title.toolTip = title.stringValue
        var views: [NSView] = [title]
        if !ask.detail.isEmpty { views.append(BackgroundAskParts.box(ask.detail, limit: 200, label: "What \(ask.tool) would do")) }
        views += [error, Kit.hstack([BackgroundAskParts.text("Allows this one use only."), BackgroundAskParts.spacer(), deny, allow])]
        Kit.pin(BackgroundAskParts.fill(views, spacing: 8), in: self, insets: NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12))
        for (b, ok) in [(allow, true), (deny, false)] {
            b.onClick = { [weak self, weak center] in
                self?.busy(true)
                center?.act("answer", ["id": ask.agentID, "askId": ask.id, "allow": ok]) { why in
                    guard let self, let why else { return }
                    self.busy(false); self.error.stringValue = why; self.error.isHidden = false
                }
            }
        }
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel("\(ask.agentName) wants to use \(ask.tool)")
    }
    required init?(coder: NSCoder) { fatalError() }
    private func busy(_ on: Bool) { allow.isEnabled = !on; deny.isEnabled = !on }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        Theme.dynamic(.warningCardBg).setFill(); p.fill()
        Theme.dynamic(.border).setStroke(); p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// The Control page: at most three questions in one box above the composer. Allow is offered only where the whole request is readable in the row;
/// a longer one has Review, which opens the Agents page.
@MainActor
final class BackgroundAsksBar: NSView {
    static let limit = 3
    private let center: BackgroundCenter
    private(set) var asks: [BackgroundAsk] = []
    private(set) var buttons: [String: [String: ModalButton]] = [:]
    /// The agent whose question is to be reviewed; nil: only the page.
    var onOpen: ((String?) -> Void)?
    var suppressed = false { didSet { isHidden = asks.isEmpty || suppressed } }
    private var errors: [String: String] = [:]

    init(center: BackgroundCenter) {
        self.center = center
        super.init(frame: .zero)
        isHidden = true
        setAccessibilityLabel("Background agents waiting for permission")
        NotificationCenter.default.addObserver(self, selector: #selector(changed), name: BackgroundCenter.changed, object: center)
    }
    required init?(coder: NSCoder) { fatalError() }

    @objc private func changed() { if center.asks != asks { asks = center.asks; rebuild() } }

    private func rebuild() {
        subviews.forEach { $0.removeFromSuperview() }
        buttons = [:]
        isHidden = asks.isEmpty || suppressed
        guard !asks.isEmpty else { return }
        var rows = asks.prefix(Self.limit).map(row)
        if asks.count > Self.limit {
            let more = ModalButton("+\(asks.count - Self.limit) more — open Agents"); more.onClick = { [weak self] in self?.onOpen?(nil) }
            rows.append(Kit.hstack([BackgroundAskParts.spacer(), more]))
        }
        let box = ThemedBox(.popover)
        Kit.pin(BackgroundAskParts.fill(rows, spacing: 10), in: box, insets: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14))
        Kit.pin(box, in: self)
    }

    private func row(_ a: BackgroundAsk) -> NSView {
        let key = "\(a.agentID)/\(a.id)"
        let title = BackgroundAskParts.text("\(a.agentName) wants to use \(a.tool)", ThemeFont.sans(12, .semibold), .text)
        var lines: [NSView] = [title]
        if a.fitsOneLine { if !a.detail.isEmpty { lines.append(BackgroundAskParts.text(a.detail, ThemeFont.mono(11))) } }
        else { lines.append(BackgroundAskParts.text("The request is too long to show here. Review it before you allow it.")) }
        if let e = errors[key] { lines.append(BackgroundAskParts.text(e, ThemeFont.sans(12), .dangerText)) }
        let review = ModalButton("Review", label: "Review the request of \(a.agentName)"), deny = ModalButton("Deny", label: "Deny \(a.agentName) the use of \(a.tool)")
        review.onClick = { [weak self] in self?.onOpen?(a.agentID) }
        deny.onClick = { [weak self] in self?.answer(a, key, false) }
        var set = ["review": review, "deny": deny], order = [review, deny]
        if a.fitsOneLine {
            let allow = ModalButton("Allow", style: .primary, label: "Allow \(a.agentName) to use \(a.tool)")
            allow.onClick = { [weak self] in self?.answer(a, key, true) }
            set["allow"] = allow; order.append(allow)
        }
        buttons[key] = set
        let r = Kit.hstack([BackgroundAskParts.fill(lines, spacing: 2)] + order)
        r.distribution = .fill
        for b in order { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        return r
    }

    private func answer(_ a: BackgroundAsk, _ key: String, _ allow: Bool) {
        buttons[key]?.values.forEach { $0.isEnabled = false }
        center.act("answer", ["id": a.agentID, "askId": a.id, "allow": allow]) { [weak self] why in
            guard let self else { return }
            self.errors[key] = why
            if why != nil { self.rebuild() }
        }
    }
}
