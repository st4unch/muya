import AppKit

/// The MCP servers an agent added that wait for the operator's word (docs/prd-pending-approvals-everywhere.md), and the tool
/// calls that wait for it (docs/prd-mcp-layout.md, "Ask every time").
/// One card per server, with the same Approve / Reject as its row in the MCP page's server list, so an agent's
/// request can be answered from the Control page without opening the MCP page; one card per waiting call with Approve / Deny.
/// Zero height when none is waiting. It reloads on `.gatewayNotice` (the broker's agent-added / updated / removed and
/// call-pending / call-resolved events), when its host asks, and after its own actions: no polling (the one timer runs only while
/// a call waits, and only hides a request once it lapsed). Approve always sends the consent hash of the card that was SHOWN,
/// and a call is answered with the hash of the call that was SHOWN.
@MainActor
final class PendingApprovalsView: NSView {
    struct Card {
        let name: String
        let hash: String
        let network: String?
        let session: String
        let wants: [String: Any]
    }

    private var service: ResourcesService?
    private let stack = Kit.vstack([], spacing: 8)
    private var wrapped: [NSTextField] = []
    private var barLabels: [NSTextField] = []
    private var errors: [String: String] = [:]
    private var revision = 0
    private var signature = ""
    private(set) var cards: [Card] = []
    /// Tool calls waiting for the operator (those that lapsed are not drawn).
    private(set) var calls: [ToolPolicyLogic.PendingCall] = []
    private var allCalls: [ToolPolicyLogic.PendingCall] = []
    private var callErrors: [String: String] = [:]
    private var callRevision = 0
    private var callSignature = ""
    private var callCards: [PendingCallCard] = []
    private var countdown: Timer?
    private var items: Int { cards.count + calls.count }
    private var buttons: [String: (approve: ThemedButton, reject: ThemedButton)] = [:]
    private var callButtons: [String: (approve: ThemedButton, deny: ThemedButton)] = [:]
    /// Space around the cards, for a host that draws them in a padded column (the MCP page); none in the Control column.
    var insets = NSEdgeInsets() {
        didSet {
            pins.top.constant = insets.top; pins.leading.constant = insets.left
            pins.trailing.constant = -insets.right; pins.bottom.constant = -insets.bottom
            needsLayout = true
        }
    }
    private var pins: (top: NSLayoutConstraint, leading: NSLayoutConstraint, trailing: NSLayoutConstraint, bottom: NSLayoutConstraint)!
    /// A notification bar (Control page, bottom of the terminal area) instead of cards: one compact row per server,
    /// at most `barRows` of them, and a "+N more" button when there are more.
    var compact = false
    var onOpenMCP: (() -> Void)?
    static let barRows = 3
    /// The cards or their height changed: the host lays itself out again.
    var onChange: (() -> Void)?

    init() {
        super.init(frame: .zero)
        isHidden = true
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        let bottom = stack.bottomAnchor.constraint(equalTo: bottomAnchor)
        bottom.priority = .defaultHigh
        pins = (stack.topAnchor.constraint(equalTo: topAnchor), stack.leadingAnchor.constraint(equalTo: leadingAnchor),
                stack.trailingAnchor.constraint(equalTo: trailingAnchor), bottom)
        NSLayoutConstraint.activate([pins.top, pins.leading, pins.trailing, pins.bottom])
        setAccessibilityLabel("MCP servers waiting for approval")
        NotificationCenter.default.addObserver(self, selector: #selector(noticed), name: .gatewayNotice, object: nil)
        // The app may have started before the daemon answered, or a card was handled elsewhere (muyactl, another window).
        NotificationCenter.default.addObserver(self, selector: #selector(noticed), name: NSWindow.didBecomeKeyNotification, object: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    func configure(service: ResourcesService) {
        guard self.service == nil else { return }
        self.service = service
        load()
    }

    @objc private func noticed() { load() }

    func load() {
        guard let service else { return }
        revision += 1
        let request = revision
        service.gateway("servers", [:]) { [weak self] reply in
            guard let self, self.revision == request,
                  case let .success(value) = reply,
                  let rows = (value as? [String: Any])?["servers"] as? [[String: Any]] else { return }
            self.apply(rows)
        }
        callRevision += 1
        let callRequest = callRevision
        service.gateway("calls_pending", [:]) { [weak self] reply in
            // An older daemon has no such call: then there is simply nothing waiting.
            guard let self, self.callRevision == callRequest else { return }
            if case let .success(value) = reply { self.applyCalls(ToolPolicyLogic.parseCalls(value)) } else { self.applyCalls([]) }
        }
    }

    func applyCalls(_ next: [ToolPolicyLogic.PendingCall]) {
        allCalls = next
        let live = ToolPolicyLogic.live(next, now: Date())
        callErrors = callErrors.filter { error in live.contains { $0.id == error.key } }
        let sign = live.map { "\($0.id)|\($0.hash)|\(callErrors[$0.id] ?? "")" }.joined(separator: "\n")
        guard sign != callSignature else { return }
        callSignature = sign
        calls = live
        rebuild()
    }

    /// The timer runs only while a call waits: it counts the expiry down and drops a request once it lapsed.
    private func syncCountdown() {
        if allCalls.isEmpty {
            countdown?.invalidate(); countdown = nil
            return
        }
        guard countdown == nil else { return }
        countdown = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.tick() }
        }
    }

    private func tick() {
        let now = Date()
        let live = ToolPolicyLogic.live(allCalls, now: now)
        if live.count != calls.count { applyCalls(allCalls); return }
        callCards.forEach { $0.tick(now: now) }
    }

    func apply(_ rows: [[String: Any]]) {
        let next: [Card] = rows.compactMap { row in
            guard row["pending"] as? Bool == true,
                  let name = (row["definition"] as? [String: Any])?["name"] as? String else { return nil }
            let wants = row["wants"] as? [String: Any] ?? [:]
            return Card(name: name,
                        hash: (row["consent"] as? [String: Any])?["definitionHash"] as? String ?? "",
                        network: wants["network"] as? String,
                        session: (row["addedBy"] as? [String: Any])?["session"] as? String ?? "",
                        wants: wants)
        }
        errors = errors.filter { error in next.contains { $0.name == error.key } }
        let sign = next.map { "\($0.name)|\($0.hash)|\($0.network ?? "-")|\(errors[$0.name] ?? "")" }.joined(separator: "\n")
        guard sign != signature else { return }
        signature = sign
        cards = next
        rebuild()
    }

    private func rebuild() {
        for view in stack.arrangedSubviews {
            stack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
        wrapped = []
        barLabels = []
        buttons = [:]
        callButtons = [:]
        callCards = []
        if compact { addBar() } else {
            for card in cards { addCard(card) }
            for call in calls { addCallCard(call) }
        }
        syncCountdown()
        refreshHidden()
        invalidateIntrinsicContentSize()
        needsLayout = true
        onChange?()
    }

    /// The host hides the view while its page is not up (the Control bar belongs to the Control page only).
    var suppressed = false { didSet { if suppressed != oldValue { refreshHidden() } } }
    private func refreshHidden() { isHidden = items == 0 || suppressed }

    private func text(_ s: String, size: CGFloat = 11, bold: Bool = false, color: NSColor = Theme.dynamic(.textMuted)) -> NSTextField {
        let label = Kit.label(s, size: size, bold: bold, color: color, lines: 0)
        wrapped.append(label)
        return label
    }

    private func addCard(_ card: Card) {
        let thisMac = card.network == "this Mac"
        let title = text("\(card.name) — an agent wants to add this MCP server", size: 13, bold: true, color: Theme.dynamic(.text))
        var fields: [NSView] = [title]
        let lines = GatewayManager.wantsText(card.wants).components(separatedBy: "\n")
        for (i, line) in lines.enumerated() {
            fields.append(text(line, color: i == 0 && thisMac ? Theme.dynamic(.dangerText) : Theme.dynamic(.textMuted)))
        }
        if thisMac {
            fields.append(text("An agent could be listening here.", color: Theme.dynamic(.dangerText)))
        }
        if !card.session.isEmpty {
            fields.append(text("Added by agent \(String(card.session.prefix(12)))"))
        }
        if let error = errors[card.name] {
            fields.append(text(error, color: Theme.dynamic(.dangerText)))
        }
        let reject = ThemedButton("Reject", style: .ghost)
        let approve = ThemedButton("Approve", style: .primary)
        reject.setAccessibilityLabel("Reject \(card.name)")
        approve.setAccessibilityLabel("Approve \(card.name)")
        // The hash is the one of THIS card, captured now: what the operator saw is what gets approved.
        approve.onClick = { [weak self] in self?.act("server_approve", card, ["name": card.name, "consentHash": card.hash], "Approved \(card.name).") }
        reject.onClick = { [weak self] in self?.act("server_reject", card, ["name": card.name], "Rejected \(card.name).") }
        buttons[card.name] = (approve, reject)
        let actions = Kit.hstack([NSView(), reject, approve], spacing: 8)
        actions.distribution = .fill
        fields.append(actions)
        let body = Kit.vstack(fields, spacing: 4)
        actions.translatesAutoresizingMaskIntoConstraints = false
        actions.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
        let box = ThemedBox(.card)
        Kit.pin(body, in: box, insets: NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12))
        stack.addArrangedSubview(box)
        box.translatesAutoresizingMaskIntoConstraints = false
        box.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    private func addCallCard(_ call: ToolPolicyLogic.PendingCall) {
        let card = PendingCallCard(call: call, error: callErrors[call.id])
        wrapped.append(contentsOf: card.wrapped)
        callCards.append(card)
        card.onDecide = { [weak self] allow in self?.decide(call, allow: allow) }
        stack.addArrangedSubview(card)
        card.translatesAutoresizingMaskIntoConstraints = false
        card.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    /// The answer carries the hash of the call as it was shown: a call that changed since is refused by the daemon.
    private func decide(_ call: ToolPolicyLogic.PendingCall, allow: Bool) {
        callCards.filter { $0.call.id == call.id }.forEach { $0.setBusy(true) }
        service?.gateway("call_decide", ["id": call.id, "hash": call.hash, "allow": allow]) { [weak self] reply in
            guard let self else { return }
            switch reply {
            case .success:
                self.callErrors[call.id] = nil
                NotificationCenter.default.post(name: .gatewayNotice, object: nil, userInfo: ["callDecided": call.id])
            case .failure(let error):
                self.callErrors[call.id] = error.message
                self.callSignature = ""
                self.load()
            }
        }
    }

    /// "<name> — an agent wants to add this MCP server · Connects to <host> (<network>) · wants <secrets> · added by <agent>".
    private func barText(_ card: Card) -> NSAttributedString {
        let muted: NSColor = Theme.dynamic(.textMuted), danger: NSColor = Theme.dynamic(.dangerText)
        let font = ThemeFont.sans(12), bold = ThemeFont.sans(12, .semibold)
        let out = NSMutableAttributedString()
        func add(_ s: String, _ f: NSFont = font, _ c: NSColor = muted) { out.append(NSAttributedString(string: s, attributes: [.font: f, .foregroundColor: c])) }
        add("\(card.name) — an agent wants to add this MCP server", bold, Theme.dynamic(.text))
        if let host = card.wants["host"] as? String {
            add("  ·  Connects to \(host)")
            if let network = card.network {
                let local = network == "this Mac"
                add(" (\(network)\(local ? ", an agent could be listening here" : ""))", font, local ? danger : muted)
            }
        } else if let program = card.wants["program"] as? String {
            add("  ·  Runs \(program)")
        }
        let secrets = (card.wants["secrets"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String }
        add("  ·  wants " + (secrets.isEmpty ? "no vault secret" : secrets.joined(separator: ", ")))
        if !card.session.isEmpty { add("  ·  added by \(String(card.session.prefix(12)))") }
        if let error = errors[card.name] { add("  ·  \(error)", font, danger) }
        return out
    }

    private func callBarRow(_ call: ToolPolicyLogic.PendingCall) -> NSView {
        let out = NSMutableAttributedString()
        func add(_ s: String, _ f: NSFont, _ c: NSColor) { out.append(NSAttributedString(string: s, attributes: [.font: f, .foregroundColor: c])) }
        add("\(call.title) — an agent wants to call this tool", ThemeFont.sans(12, .semibold), Theme.dynamic(.text))
        add("  ·  \(ToolPolicyLogic.sessionText(call.session))  ·  \(ToolPolicyLogic.expiryText(call, now: Date()))", ThemeFont.sans(12), Theme.dynamic(.textMuted))
        let args = call.arguments.replacingOccurrences(of: "\n", with: " ").replacingOccurrences(of: "  ", with: "")
        add("  ·  " + String(args.prefix(120)), ThemeFont.mono(11), Theme.dynamic(.textMuted))
        if let error = callErrors[call.id] { add("  ·  \(error)", ThemeFont.sans(12), Theme.dynamic(.dangerText)) }
        let label = NSTextField(labelWithAttributedString: out)
        label.lineBreakMode = .byWordWrapping; label.maximumNumberOfLines = 0
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentHuggingPriority(.defaultLow, for: .horizontal)
        barLabels.append(label)
        let deny = ThemedButton("Deny", style: .ghost), approve = ThemedButton("Approve", style: .primary)
        deny.setAccessibilityLabel("Deny \(call.title)"); approve.setAccessibilityLabel("Approve \(call.title)")
        deny.onClick = { [weak self] in self?.decide(call, allow: false) }
        approve.onClick = { [weak self] in self?.decide(call, allow: true) }
        callButtons[call.id] = (approve, deny)
        for b in [deny, approve] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let row = Kit.hstack([label, deny, approve], spacing: 8)
        row.distribution = .fill
        return row
    }

    private func addBar() {
        let rows = cards.prefix(Self.barRows).map { card -> NSView in
            let label = NSTextField(labelWithAttributedString: barText(card))
            label.lineBreakMode = .byWordWrapping
            label.maximumNumberOfLines = 0
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            label.setContentHuggingPriority(.defaultLow, for: .horizontal)
            barLabels.append(label)
            let reject = ThemedButton("Reject", style: .ghost)
            let approve = ThemedButton("Approve", style: .primary)
            reject.setAccessibilityLabel("Reject \(card.name)")
            approve.setAccessibilityLabel("Approve \(card.name)")
            // The hash is the one of THIS row, captured now: what the operator saw is what gets approved.
            approve.onClick = { [weak self] in self?.act("server_approve", card, ["name": card.name, "consentHash": card.hash], "Approved \(card.name).") }
            reject.onClick = { [weak self] in self?.act("server_reject", card, ["name": card.name], "Rejected \(card.name).") }
            buttons[card.name] = (approve, reject)
            for b in [reject, approve] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
            let row = Kit.hstack([label, reject, approve], spacing: 8)
            row.distribution = .fill
            return row
        }
        var views: [NSView] = rows
        let room = max(0, Self.barRows - cards.count)
        for call in calls.prefix(room) { views.append(callBarRow(call)) }
        if items > Self.barRows {
            let more = ThemedButton("+\(items - Self.barRows) more — open MCP page", style: .ghost)
            more.onClick = { [weak self] in self?.onOpenMCP?() }
            views.append(Kit.hstack([NSView(), more], spacing: 8))
        }
        let body = Kit.vstack(views, spacing: 10)
        for v in views { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true }
        let box = ThemedBox(.popover)   // the look of ToastCard
        Kit.pin(body, in: box, insets: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14))
        stack.addArrangedSubview(box)
        box.translatesAutoresizingMaskIntoConstraints = false
        box.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    private func act(_ method: String, _ card: Card, _ arguments: [String: Any], _ done: String) {
        buttons[card.name]?.approve.isEnabled = false
        buttons[card.name]?.reject.isEnabled = false
        service?.gateway(method, arguments) { [weak self] reply in
            guard let self else { return }
            switch reply {
            case .success:
                self.errors[card.name] = nil
                // Every instance of this view and the MCP list reload from this.
                NotificationCenter.default.post(name: .gatewayNotice, object: nil, userInfo: ["body": done])
            case .failure(let error):
                self.errors[card.name] = error.message
                self.signature = ""
                self.load()
            }
        }
    }

    /// The height the cards need at `width` (the host lays this view out by frame).
    func height(forWidth width: CGFloat) -> CGFloat {
        guard items > 0 else { return 0 }
        fitLabels(width: width)
        stack.layoutSubtreeIfNeeded()
        return ceil(stack.fittingSize.height + insets.top + insets.bottom)
    }

    private func fitLabels(width: CGFloat) {
        let max = Swift.max(40, width - insets.left - insets.right - 24)
        for label in wrapped where label.preferredMaxLayoutWidth != max { label.preferredMaxLayoutWidth = max }
        // Bar rows: the text takes what the two buttons leave (about 170 pt with the gaps).
        let text = Swift.max(120, width - insets.left - insets.right - 28 - 170)
        for label in barLabels where label.preferredMaxLayoutWidth != text { label.preferredMaxLayoutWidth = text }
    }

    override func layout() {
        fitLabels(width: bounds.width)
        super.layout()
    }

    override var intrinsicContentSize: NSSize {
        items == 0 ? NSSize(width: NSView.noIntrinsicMetric, height: 0) : NSSize(width: NSView.noIntrinsicMetric, height: stack.fittingSize.height + insets.top + insets.bottom)
    }

    #if MUYA_TEST_HOOKS
    /// One line per card: name, network, and the error shown (if any).
    var debugRows: [String] { cards.map { "\($0.name)\t\($0.network ?? "-")\t\(errors[$0.name] ?? "-")" } }

    /// One line per waiting call: id prefix, server.tool, alias, the masked arguments on one line, and the error shown (if any).
    var debugCalls: [[String: Any]] {
        calls.map { ["id": $0.id, "server": $0.server, "tool": $0.tool, "alias": $0.alias, "session": $0.session, "arguments": $0.arguments, "hash": $0.hash,
                     "expires": ToolPolicyLogic.expiryText($0, now: Date()), "error": callErrors[$0.id] ?? ""] }
    }

    /// Presses the REAL Approve / Deny of the call at `index`.
    func debugPressCall(approve: Bool, index: Int) -> Bool {
        guard calls.indices.contains(index) else { return false }
        let id = calls[index].id
        if let card = callCards.first(where: { $0.call.id == id }) {
            guard let click = (approve ? card.approve : card.deny).onClick else { return false }
            click(); return true
        }
        guard let pair = callButtons[id], let click = (approve ? pair.approve : pair.deny).onClick else { return false }
        click(); return true
    }

    /// Presses the REAL button of the card.
    func debugPress(approve: Bool, name: String) -> Bool {
        guard let pair = buttons[name], let click = (approve ? pair.approve : pair.reject).onClick else { return false }
        click()
        return true
    }
    #endif
}
