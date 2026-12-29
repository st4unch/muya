import AppKit

@MainActor
class RequestsList: NSView {
    enum Place { case bar, mcp, agent(String) }
    let center: RequestCenter
    private let place: Place
    private let stack = Kit.vstack([], spacing: 6)
    private var scrollHeight: NSLayoutConstraint?
    private var cards: [RequestCard] = []
    private let more = RequestButton("", height: 24)
    private var moreRow: NSView?
    private var firstHidden: OperatorRequest?
    private var rendered: [OperatorRequest] = []
    private var widthPins: [NSView: NSLayoutConstraint] = [:]
    private(set) var visibleRequests: [OperatorRequest] = []
    private var excluded: Set<OperatorRequest.Kind> = []
    private var openAgent: String?
    var onVisibilityChange: (() -> Void)?

    init(center: RequestCenter, place: Place) {
        self.center = center; self.place = place
        super.init(frame: .zero)
        stack.detachesHiddenViews = true
        switch place {
        case .bar:
            let box = ThemedBox(.popover)
            Kit.pin(stack, in: box, insets: NSEdgeInsets(top: 8, left: 10, bottom: 8, right: 10))
            Kit.pin(box, in: self)
            setAccessibilityLabel("Operator requests")
            more.keyboard = true
            more.onClick = { [weak self] in
                guard let self, let firstHidden, !center.isBusy(firstHidden.id) else { return }
                center.review?(firstHidden)
            }
            moreRow = Kit.hstack([BackgroundAskParts.spacer(), more], spacing: 6)
        case .mcp:
            let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
            Kit.pin(stack, in: doc, insets: NSEdgeInsets(top: 10, left: 16, bottom: 2, right: 16))
            let scroller = Kit.scroll(doc, label: "Waiting MCP requests")
            scroller.scrollerStyle = .overlay
            Kit.pin(scroller, in: self)
            doc.widthAnchor.constraint(equalTo: scroller.contentView.widthAnchor).isActive = true
            let fit = scroller.heightAnchor.constraint(equalTo: doc.heightAnchor); fit.priority = .defaultHigh
            let minHeight = scroller.heightAnchor.constraint(greaterThanOrEqualToConstant: 0)
            NSLayoutConstraint.activate([fit, scroller.heightAnchor.constraint(lessThanOrEqualTo: doc.heightAnchor),
                                         scroller.heightAnchor.constraint(lessThanOrEqualToConstant: 224), minHeight])
            scrollHeight = minHeight
        case .agent:
            Kit.pin(stack, in: self)
        }
        isHidden = true
        NotificationCenter.default.addObserver(self, selector: #selector(refresh), name: RequestCenter.changed, object: center)
        refresh()
    }
    required init?(coder: NSCoder) { fatalError() }

    func exclude(_ kinds: Set<OperatorRequest.Kind>, agent: String?) {
        guard excluded != kinds || openAgent != agent else { return }
        excluded = kinds; openAgent = agent; refresh()
    }

    @objc private func refresh() {
        let next: [OperatorRequest], row: Bool
        switch place {
        case .bar:
            row = true
            next = center.requests.filter { !excluded.contains($0.kind) && !(openAgent != nil && $0.owner == openAgent) }
        case .mcp:
            row = false
            next = center.requests.filter { $0.kind == .server || $0.kind == .call }
        case .agent(let id):
            row = false
            next = center.requests.filter { ($0.kind == .ask || $0.kind == .tools) && $0.owner == id }
        }
        firstHidden = row && next.count > 3 ? next[3] : nil
        more.isEnabled = firstHidden.map { !center.isBusy($0.id) } ?? false
        let showing = row ? Array(next.prefix(3)) : next
        let hadMore = moreRow.map { stack.arrangedSubviews.contains($0) } ?? false
        let hasMore = firstHidden != nil
        visibleRequests = showing
        guard showing != rendered || hadMore != hasMore else { if hasMore { titleMore(next.count - 3) }; return }
        rendered = showing
        let existing = cards
        cards = showing.map { r in existing.first { $0.request == r } ?? RequestCard(r, form: row ? .row : .card, center: center) }
        for old in existing where !cards.contains(where: { $0 === old }) { old.restoreFocus(); remove(old) }
        if let moreRow, hadMore && !hasMore { more.restoreFocus(); remove(moreRow) }
        for (index, card) in cards.enumerated() where !stack.arrangedSubviews.contains(card) { insert(card, at: index) }
        if let moreRow, hasMore, !hadMore { insert(moreRow, at: cards.count) }
        if hasMore { titleMore(next.count - 3) }
        let changed = isHidden != showing.isEmpty
        isHidden = showing.isEmpty
        // Keep a one-card viewport on the MCP page even while the outer page is settling its height.
        scrollHeight?.constant = showing.isEmpty ? 0 : 64
        needsLayout = true
        if changed { onVisibilityChange?() }
        McpUI.settleTabOrder(self)
    }

    private func titleMore(_ n: Int) {
        more.title = "+\(n) more"
        more.setAccessibilityLabel("\(n) more operator requests")
    }

    private func remove(_ v: NSView) {
        widthPins.removeValue(forKey: v)?.isActive = false
        stack.removeArrangedSubview(v); v.removeFromSuperview()
    }

    private func insert(_ v: NSView, at index: Int) {
        stack.insertArrangedSubview(v, at: index)
        v.translatesAutoresizingMaskIntoConstraints = false
        let pin = v.widthAnchor.constraint(equalTo: stack.widthAnchor)
        pin.isActive = true; widthPins[v] = pin
    }

    override func layout() {
        let inset: CGFloat
        switch place { case .bar: inset = 20; case .mcp: inset = 32; case .agent: inset = 0 }
        cards.forEach { $0.setWidth(bounds.width - inset) }
        super.layout()
    }

    func reveal(_ id: String) {
        layoutSubtreeIfNeeded()
        guard let card = card(id) else { return }
        card.scrollToVisible(card.bounds)
    }

    func card(_ id: String) -> RequestCard? { cards.first { $0.request.id == id } }

    #if MUYA_TEST_HOOKS
    var debugRows: [String] {
        visibleRequests.filter { $0.kind == .server }.map {
            let network = $0.facts.first { $0.label == "Network" }?.value.components(separatedBy: ". ").first ?? "-"
            return "\($0.target)\t\(network)\t\($0.error ?? "-")"
        }
    }
    func debugPress(approve: Bool, name: String) -> Bool {
        window?.layoutIfNeeded()
        return card("server:" + name)?.debugPress(approve ? "approve" : "reject") ?? false
    }
    func debugPressCall(approve: Bool, index: Int) -> Bool {
        let calls = visibleRequests.filter { $0.kind == .call }
        guard calls.indices.contains(index) else { return false }
        return card(calls[index].id)?.debugPress(approve ? "approve" : "reject") ?? false
    }
    #endif
}
