import AppKit

@MainActor
final class McpRulesView: NSView {
    private let manager: GatewayManager
    private let requests: RequestCenter
    private let entries = McpUI.column([], spacing: 10)
    private(set) var rules: [McpStandingRule] = []
    private(set) var problem: String?
    private(set) var locked = false
    private var revision = 0
    private var removing = false
    private(set) var confirmation: AskSheet?
    private(set) var switchOff: ThemedCheckbox?
    private(set) var removeButtons: [String: ModalButton] = [:]
    private(set) var unlockButton: ModalButton?

    init(manager: GatewayManager, requests: RequestCenter) {
        self.manager = manager; self.requests = requests
        super.init(frame: .zero)
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        let content = McpUI.column([ThemedText.title("Always allowed"), McpUI.text(McpStandingRule.importHelp), entries], spacing: 10)
        Kit.pin(content, in: doc, insets: NSEdgeInsets(top: 14, left: 16, bottom: 14, right: 16))
        let scroll = Kit.scroll(doc, label: "Always allowed MCP servers")
        Kit.pin(scroll, in: self)
        doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor).isActive = true
        let nc = NotificationCenter.default
        nc.addObserver(self, selector: #selector(changed), name: .gatewayRulesChanged, object: nil)
        nc.addObserver(self, selector: #selector(daemonEvent(_:)), name: Store.eventNotification, object: requests.background.store)
        render()
    }
    required init?(coder: NSCoder) { fatalError() }

    @objc private func changed() { if !isHiddenOrHasHiddenAncestor { load() } }
    @objc private func daemonEvent(_ note: Notification) {
        guard note.userInfo?["name"] as? String == "muya://vault-locked" else { return }
        let sheet = confirmation
        revision += 1; rules = []; locked = true; problem = McpStandingRule.locked
        sheet?.close(); render()
    }

    func load() {
        revision += 1
        let turn = revision
        manager.service.gateway("rules", [:]) { [weak self] reply in
            guard let self, revision == turn else { return }
            switch reply {
            case .success(let value):
                let listed = McpStandingRule.parse(value)
                rules = listed ?? []; locked = false
                problem = listed == nil ? "The rules could not be read." : nil
            case .failure(let error):
                rules = []; locked = error.message.hasPrefix("vault_locked:")
                problem = locked ? McpStandingRule.locked : RequestLogic.sentence(error.message)
            }
            render()
        }
    }

    private func render() {
        entries.arrangedSubviews.forEach { entries.removeArrangedSubview($0); $0.removeFromSuperview() }
        removeButtons = [:]; unlockButton = nil
        if let problem {
            if locked {
                let button = McpUI.button("Unlock") { [weak self] in self?.requests.unlockStore?() }
                unlockButton = button
                McpUI.fill(entries, McpCallout(problem, action: button))
            } else { McpUI.fill(entries, McpCallout(problem, tone: .danger)) }
        }
        if rules.isEmpty, problem == nil { McpUI.fill(entries, McpUI.text("No standing approvals.")) }
        for rule in rules {
            let endpoint = ThemedText.title(rule.scope.endpoint)
            endpoint.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            let remove = McpUI.button("Remove", label: "Remove rule for \(rule.scope.endpoint)") { [weak self] in self?.confirmRemoval(rule) }
            remove.isEnabled = !removing; removeButtons[rule.id] = remove
            let heading = Kit.hstack([endpoint, BackgroundAskParts.spacer(), remove], spacing: 8); heading.distribution = .fill
            let date = rule.since.map { $0.formatted(date: .abbreviated, time: .shortened) } ?? "Unknown"
            let facts = McpUI.column([heading, McpUI.text("Password Store: \(rule.scope.credentials)"),
                                      McpUI.text("Since: \(date)"), McpUI.text("Servers it approved: \(rule.serverNames)")], spacing: 5)
            let card = ThemedBox(.card)
            Kit.pin(facts, in: card, insets: NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12))
            McpUI.fill(entries, card)
        }
        if let window { window.recalculateKeyViewLoop() }
    }

    private func confirmRemoval(_ rule: McpStandingRule) {
        guard !removing, let window, window.attachedSheet == nil else { return }
        let check = ThemedCheckbox(on: false), label = "Also switch off these servers"
        check.keyboard = true; check.setAccessibilityLabel(label)
        let row = McpUI.line([check, ThemedText.title(label)])
        switchOff = check
        let sheet = AskSheet(title: "Remove standing approval", message: rule.removalMessage, accessory: row,
                             confirm: "Remove", danger: true, scrollLongMessage: true, explicitConfirm: true) { [weak self] in
            self?.remove(rule, switchOff: check.isOn)
        }
        confirmation = sheet
        sheet.onClosed = { [weak self] in self?.confirmation = nil; self?.switchOff = nil }
        sheet.present(on: window, first: check)
    }

    private func remove(_ rule: McpStandingRule, switchOff: Bool) {
        guard !removing, !locked else { return }
        guard rules.contains(rule) else {
            Toasts.center?.show(title: "The rule changed", message: "Review it again before removing it.")
            return
        }
        removing = true; removeButtons.values.forEach { $0.isEnabled = false }
        manager.service.gateway("rule_remove", ["id": rule.id, "switchOff": switchOff]) { [weak self] reply in
            guard let self else { return }
            removing = false
            if case .failure(let error) = reply {
                Toasts.center?.show(title: "Could not remove the rule", message: RequestLogic.sentence(error.message))
            }
            load()
            manager.load()
        }
    }
}
