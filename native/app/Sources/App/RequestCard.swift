import AppKit

@MainActor
final class RequestCard: NSView {
    enum Form { case row, card }
    let request: OperatorRequest
    let form: Form
    private weak var center: RequestCenter?
    private let compactLabel = NSTextField(labelWithString: "")
    private let actions = NSStackView()
    private let actionSpacer = BackgroundAskParts.spacer()
    private var buttons: [String: RequestButton] = [:]
    private var actionOrder: [String] = []
    private let footerInHost: Bool
    private var fixedWidth: CGFloat = 0
    private var okToApprove = false
    private var gate: RequestReadBox?
    private var labels: [NSTextField] = []
    private var expiryLabel: NSTextField?
    private var expiryTimer: Timer?

    init(_ request: OperatorRequest, form: Form, center: RequestCenter, footerInHost: Bool = false) {
        self.request = request; self.form = form; self.center = center; self.footerInHost = footerInHost
        super.init(frame: .zero)
        actions.orientation = .horizontal; actions.alignment = .centerY; actions.distribution = .fill; actions.spacing = 6
        actions.addArrangedSubview(actionSpacer)
        if let title = request.rejectTitle { add("reject", title) { [weak center] in center?.answer(request, allow: false) } }
        if (form == .row && request.kind != .store) || request.kind == .provider {
            add("review", "Review") { [weak center] in center?.review?(request) }
        }
        for extra in request.actions(compact: form == .row) {
            add(extra.id, extra.title) { [weak center] in
                if extra.id == "unlock" { center?.unlockStore?() }
                else { center?.extraAction?(request, extra.id) }
            }
        }
        if let title = request.approveTitle { add("approve", title, primary: true) { [weak center] in center?.answer(request, allow: true) } }
        if form == .row {
            compactLabel.lineBreakMode = .byWordWrapping
            compactLabel.maximumNumberOfLines = 0
            addSubview(compactLabel)
            addSubview(actions)
        } else {
            buildCard()
        }
        NotificationCenter.default.addObserver(self, selector: #selector(refreshButtons), name: RequestCenter.changed, object: center)
        refreshButtons()
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }

    private func add(_ key: String, _ title: String, primary: Bool = false, action: @escaping () -> Void) {
        let b = RequestButton(title, style: primary ? .primary : .ghost, height: form == .row ? 24 : 28, label: "\(title) \(request.name)")
        b.hpad = form == .row ? 7 : 10
        b.keyboard = true
        b.settled = { [weak center] in RequestLogic.settled(changed: center?.changedAt, now: Date()) }
        b.setContentHuggingPriority(.required, for: .horizontal)
        b.setContentCompressionResistancePriority(.required, for: .horizontal)
        b.onClick = { [weak b] in
            guard let b, b.isEnabled else { return }
            if key == "alwaysAllow", b.window == nil || b.isHiddenOrHasHiddenAncestor { return }
            action()
        }
        let index = key == "reveal" ? actionOrder.firstIndex(of: "approve") ?? actionOrder.count : actionOrder.count
        actionOrder.insert(key, at: index); buttons[key] = b
        // Keep the long standing-approval action in the card, not the drawer's narrow footer.
        if !footerInHost { actions.insertArrangedSubview(b, at: index + 1) }
        else if key == "alwaysAllow" { actions.addArrangedSubview(b) }
    }

    private func text(_ s: String, _ token: Theme.Token = .textMuted, bold: Bool = false) -> NSTextField {
        let l = BackgroundAskParts.text(s, ThemeFont.sans(bold ? 13 : 12, bold ? .semibold : .regular), token)
        l.lineBreakMode = .byWordWrapping
        labels.append(l)
        return l
    }

    private func buildCard() {
        var fields: [NSView] = []
        let r = request
        let gated = r.requiresReveal || !r.fits || r.facts.map(\.text).joined().count > 230 || r.title.count > 130
        if gated {
            let box = RequestReadBox(fullText(), label: "Full request for \(r.name)")
            fields += [text("Read the full request before approving.", .warningText), box]
            gate = box
            add("reveal", "Reveal") { [weak self] in self?.gate?.reveal() }
            box.needsReveal = r.requiresReveal
            box.onRead = { [weak self] in self?.allowAfterReview() }
        } else {
            fields.append(text(r.title, .text, bold: true))
            for f in r.facts { fields.append(text(f.text, f.danger ? .dangerText : .textMuted)) }
            okToApprove = r.standingScope == nil
        }
        if !r.detail.isEmpty, !gated { fields.append(BackgroundAskParts.box(r.detail, limit: 130, label: "Details for \(r.name)")) }
        if let expires = r.expires {
            let label = text("", .warningText); fields.append(label); expiryLabel = label
            countdown(expires)
            expiryTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] timer in
                MainActor.assumeIsolated { if let self { self.countdown(expires) } else { timer.invalidate() } }
            }
        }
        if let e = r.error { fields.append(text(e, .dangerText)) }
        if !footerInHost || buttons["alwaysAllow"] != nil { fields.append(actions) }
        let box = ThemedBox(.card)
        Kit.pin(BackgroundAskParts.fill(fields, spacing: 4), in: box, insets: NSEdgeInsets(top: 8, left: 10, bottom: 8, right: 10))
        Kit.pin(box, in: self)
    }

    private func countdown(_ date: Date) {
        let seconds = max(0, Int(date.timeIntervalSinceNow.rounded(.up)))
        expiryLabel?.stringValue = seconds > 0 ? "Expires in \(seconds) s" : "Expired"
    }

    private func allowAfterReview() { okToApprove = true; refreshButtons() }

    private func fullText() -> NSAttributedString {
        let out = NSMutableAttributedString(string: request.title, attributes: [.font: ThemeFont.sans(13, .semibold), .foregroundColor: Theme.dynamic(.text)])
        for f in request.facts {
            out.append(NSAttributedString(string: "\n\(f.text)", attributes: [.font: ThemeFont.mono(12), .foregroundColor: Theme.dynamic(f.danger ? .dangerText : .text)]))
        }
        if !request.detail.isEmpty {
            out.append(NSAttributedString(string: "\n\(request.detail)", attributes: [.font: ThemeFont.mono(12), .foregroundColor: Theme.dynamic(.text)]))
        }
        return out
    }

    private func compactText(summary: Bool) -> NSAttributedString {
        let style = NSMutableParagraphStyle(); style.lineBreakMode = .byWordWrapping
        let out = NSMutableAttributedString(string: "")
        func add(_ value: String, _ font: NSFont, _ color: Theme.Token) {
            out.append(NSAttributedString(string: value, attributes: [.font: font, .foregroundColor: Theme.dynamic(color), .paragraphStyle: style]))
        }
        add(summary ? String(request.title.prefix(70)) + (request.title.count > 70 ? "…" : "") : request.title, ThemeFont.sans(12, .semibold), .text)
        if summary {
            if let warning = request.facts.first(where: \.danger) {
                add("  ·  \(warning.text)", ThemeFont.sans(12), .dangerText)
            }
            add("  ·  Open Review to read the full request.", ThemeFont.sans(12), .textMuted)
        } else {
            for f in request.facts { add("  ·  \(f.text)", ThemeFont.sans(12), f.danger ? .dangerText : .textMuted) }
            if !request.detail.isEmpty { add("  ·  " + request.detail, ThemeFont.mono(11), .textMuted) }
        }
        if let e = request.error { add("  ·  " + String(e.prefix(150)), ThemeFont.sans(12), .dangerText) }
        return out
    }

    // The same calculation sizes a bar row and a reused NSTableView row.
    private func compactLayout(_ width: CGFloat) -> (text: NSAttributedString, width: CGFloat, height: CGFloat, inline: Bool, fits: Bool) {
        func height(_ text: NSAttributedString, _ width: CGFloat) -> CGFloat {
            ceil(text.boundingRect(with: NSSize(width: max(1, width - 5), height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin, .usesFontLeading]).height) + 4
        }
        let full = compactText(summary: false)
        let widths = actionOrder.compactMap { buttons[$0]?.intrinsicContentSize.width }
        let side = width - widths.reduce(0, +) - CGFloat(widths.count + 1) * actions.spacing - 4
        let fits = request.kind == .store || (request.fits && height(full, width) <= 54)
        let shown = fits ? full : compactText(summary: true)
        let inline = side >= 200 && height(shown, side) <= 38
        let textWidth = inline ? side : width
        return (shown, textWidth, height(shown, textWidth), inline, fits)
    }

    func setWidth(_ width: CGFloat) {
        guard width > 1, abs(width - fixedWidth) > 0.5 else { return }
        fixedWidth = width
        if form == .row { invalidateIntrinsicContentSize() }
        for l in labels { l.preferredMaxLayoutWidth = max(20, width - 20) }
        needsLayout = true
    }

    override var intrinsicContentSize: NSSize {
        guard form == .row else { return super.intrinsicContentSize }
        let (_, _, textHeight, inline, _) = compactLayout(fixedWidth > 0 ? fixedWidth : 500)
        return NSSize(width: NSView.noIntrinsicMetric, height: inline ? max(24, textHeight) : textHeight + 28)
    }

    override func layout() {
        super.layout()
        setWidth(bounds.width)
        if form == .card { checkReview(); return }
        guard bounds.width > 1 else { return }
        let (text, width, height, inline, fits) = compactLayout(bounds.width)
        compactLabel.attributedStringValue = text
        compactLabel.frame = NSRect(x: 0, y: 0, width: width, height: height)
        actions.frame = NSRect(x: inline ? width + 4 : 0, y: inline ? max(0, (height - 24) / 2) : height + 4,
                               width: inline ? bounds.width - width - 4 : bounds.width, height: 24)
        okToApprove = fits
        refreshButtons()
    }

    @objc private func refreshButtons() {
        let busy = center?.isBusy(request.id) ?? true
        for (key, button) in buttons {
            let hidden = form == .row && request.hidesInCompact(key, full: okToApprove)
            if hidden { button.restoreFocus() }
            button.isHidden = hidden
            let on = !hidden && request.actionEnabled(key, reviewed: okToApprove, busy: busy)
            if !on { button.restoreFocus() }   // AppKit would move the keyboard to some other control
            button.isEnabled = on
        }
    }

    var footerButtons: [NSView] { actionOrder.filter { $0 != "alwaysAllow" }.compactMap { buttons[$0] } }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard request.standingScope != nil || gate != nil else { return }
        NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: nil)
        for case let clip as NSClipView in sequence(first: self as NSView, next: \.superview) {
            clip.postsBoundsChangedNotifications = true
            NotificationCenter.default.addObserver(self, selector: #selector(checkReview), name: NSView.boundsDidChangeNotification, object: clip)
        }
        needsLayout = true
    }

    @objc private func checkReview() {
        guard form == .card, !okToApprove, window != nil, !isHiddenOrHasHiddenAncestor else { return }
        if let gate { gate.check(); return }
        if labels.allSatisfy({ !$0.bounds.isEmpty && $0.visibleRect.insetBy(dx: -1, dy: -1).contains($0.bounds) }) { allowAfterReview() }
    }
    func restoreFocus() { buttons.values.forEach { $0.restoreFocus() } }
    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { restoreFocus() }
        super.viewWillMove(toWindow: newWindow)
    }

    #if MUYA_TEST_HOOKS
    var debugButtonsFit: Bool {
        debugButtons.values.allSatisfy { b in
            guard let host = b.superview else { return false }
            let frame = host.convert(b.frame, to: nil)
            guard let window = b.window, let content = window.contentView else { return false }
            let bounds = content.convert(content.bounds, to: nil)
            return b.frame.width >= b.intrinsicContentSize.width - 1 && frame.minX >= bounds.minX && frame.maxX <= bounds.maxX
        }
    }
    var debugButtons: [String: ModalButton] { buttons.filter { !$0.value.isHidden }.mapValues { $0 as ModalButton } }
    func debugPress(_ key: String) -> Bool {
        guard let b = debugButtons[key], b.isEnabled else { return false }
        return b.accessibilityPerformPress()
    }
    #endif
}

/// The first non-request responder is kept through a run of Tab presses among request buttons.
final class RequestButton: ModalButton, SupplementalKeyTarget {
    private weak var preceding: NSResponder?
    /// False for a moment after the list changed: a click then may have been meant for what was here before.
    var settled: () -> Bool = { true }
    override func mouseDown(with event: NSEvent) { if settled() { super.mouseDown(with: event) } }
    func prepareFocus(from responder: NSResponder?) {
        if let button = responder as? RequestButton { preceding = button.preceding; return }
        let field = (responder as? NSTextView).flatMap { $0.isFieldEditor ? $0.delegate as? NSView : nil }
        preceding = field ?? responder
    }
    override func becomeFirstResponder() -> Bool {
        if preceding == nil { prepareFocus(from: KeyWalk.nativeTabOrigin) }
        return super.becomeFirstResponder()
    }
    func restoreFocus() {
        guard let w = window, w.firstResponder === self else { return }
        if let preceding, !(preceding is RequestButton), (preceding as? NSView)?.window === w,
           (preceding as? NSView)?.isHiddenOrHasHiddenAncestor == false, w.makeFirstResponder(preceding) { return }
        w.makeFirstResponder(nil)
    }
    override func resignFirstResponder() -> Bool {
        if super.resignFirstResponder() { preceding = nil; return true }
        return false
    }
    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { restoreFocus() }
        super.viewWillMove(toWindow: newWindow)
    }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 36 || event.keyCode == 49 || event.keyCode == 76 {
            if !event.isARepeat, window?.firstResponder === self { _ = accessibilityPerformPress() }
            return
        }
        super.keyDown(with: event)
    }
}

@MainActor
private final class RequestReadBox: NSView {
    var onRead: (() -> Void)?
    var needsReveal = false
    private var height: NSLayoutConstraint?
    private weak var scroll: NSScrollView?

    init(_ contents: NSAttributedString, label: String) {
        super.init(frame: .zero)
        let field = ToolTextBox.make(text: "", mono: true, height: 92, editable: false, label: label)
        field.view.textStorage?.setAttributedString(contents)
        height = field.box.constraints.first { $0.firstAttribute == .height && $0.secondItem == nil }
        Kit.pin(field.box, in: self)
        if let scroll = field.view.enclosingScrollView {
            self.scroll = scroll
            scroll.contentView.postsBoundsChangedNotifications = true
            NotificationCenter.default.addObserver(self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        }
    }
    required init?(coder: NSCoder) { fatalError() }
    func reveal() {
        height?.constant = 166; needsReveal = false; needsLayout = true
        window?.layoutIfNeeded()
        scrollToVisible(bounds)
        check()
    }
    override func layout() { super.layout(); check() }
    @objc private func scrolled() { check() }
    /// Read means that the end of the text is, or was, on screen.
    func check() {
        guard !needsReveal, window != nil, !isHiddenOrHasHiddenAncestor, let text = scroll?.documentView as? NSTextView,
              let container = text.textContainer, let manager = text.layoutManager else { return }
        manager.ensureLayout(for: container)
        let end = manager.usedRect(for: container).maxY + text.textContainerOrigin.y, visible = text.visibleRect
        if visible.height > 1, visible.minY < end, visible.maxY >= end - 2 { onRead?() }
    }
}
