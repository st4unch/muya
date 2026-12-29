// The Configuration half of the Agents page (docs/prd-agent-model-providers.md §8), top to bottom: Claude, Pi, the default
// model for Pi, the model providers, what waits for the operator, and the button that ends all model access.

import AppKit

/// One provider: name and state, where it sends its work, what the last test said, and its buttons.
@MainActor
final class ProviderRow: NSView {
    private(set) var record: ModelProviderRecord
    private let name = ThemedText.title(""), pill = ThemedPill("", fg: .clear)
    private let detail = BackgroundAskParts.text(""), added = BackgroundAskParts.text(""), tested = BackgroundAskParts.text(""), used = BackgroundAskParts.text(""), error = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    let toggle = ThemedSwitch(), test = ModalButton("Test"), edit = ModalButton("Edit"), remove = ModalButton("Remove"), review = ModalButton("Review", style: .primary), share = ModalButton("Use for all agents")
    let tests = ProviderTestView()

    init(_ p: ModelProviderRecord) {
        record = p
        super.init(frame: .zero)
        name.lineBreakMode = .byTruncatingTail
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        for v in [pill, toggle] as [NSView] { v.setContentHuggingPriority(.required, for: .horizontal); v.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let head = Kit.hstack([name, pill, BackgroundAskParts.spacer(), toggle], spacing: 8)
        head.distribution = .fill
        let buttons = Kit.hstack([review, share, test, edit, remove, BackgroundAskParts.spacer()], spacing: 8)
        for b in [review, share, test, edit, remove] { b.setContentHuggingPriority(.required, for: .horizontal) }
        let col = BackgroundAskParts.fill([head, detail, added, tested, used, error, buttons, tests], spacing: 6)
        Kit.pin(col, in: self)
        setAccessibilityElement(true); setAccessibilityRole(.group)
        show(p)
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ p: ModelProviderRecord, readOnly: Bool = false) {
        record = p
        name.stringValue = p.name; name.toolTip = p.name
        let (words, tone) = AgentConfigLogic.state(p)
        BackgroundAgentCard.paint(pill, words, tone == .good ? .good : tone == .bad ? .bad : tone == .busy ? .busy : .quiet)
        detail.stringValue = AgentConfigLogic.detailLine(p); detail.toolTip = p.baseUrl
        added.stringValue = AgentConfigLogic.addedLine(p) ?? ""; added.isHidden = p.addedBy.isEmpty
        share.isHidden = !p.onlyForItsSession; share.isEnabled = !readOnly
        tested.stringValue = AgentConfigLogic.lastTestLine(p) ?? ""; tested.isHidden = tested.stringValue.isEmpty
        used.stringValue = "Used by " + p.usedBy.joined(separator: ", "); used.isHidden = p.usedBy.isEmpty
        toggle.isOn = p.enabled; toggle.isEnabled = !readOnly && p.approval != "pending"
        toggle.setSpokenLabel("\(p.name) is on")
        let waits = AgentConfigLogic.needsReview(p)
        review.isHidden = !waits; test.isHidden = waits && p.state != "needs_key"
        test.isEnabled = !readOnly && !waits && p.state != "disabled"
        edit.isEnabled = !readOnly && p.approval != "pending"; remove.isEnabled = !readOnly
        review.isEnabled = !readOnly
        for (b, verb) in [(review, "Review"), (share, "Use for all agents:"), (test, "Test"), (edit, "Edit"), (remove, "Remove")] { b.setAccessibilityLabel("\(verb) \(p.name)") }
        setAccessibilityLabel("Model provider \(p.name), \(words)")
    }
    func report(_ why: String) { error.stringValue = why; error.isHidden = why.isEmpty }
    var text: String { [name.stringValue, pill.text, detail.stringValue, added.isHidden ? "" : added.stringValue, tested.isHidden ? "" : tested.stringValue, used.isHidden ? "" : used.stringValue, error.isHidden ? "" : error.stringValue, tests.text].joined(separator: "|") }
}

@MainActor
final class AgentConfigView: NSView {
    private let store: Store
    private var center: BackgroundCenter { store.background }
    private let column = NSStackView()
    private let banner = BackgroundAskParts.text("", ThemeFont.sans(12), .warningText)
    let unlock = ModalButton("Unlock")
    private let bannerRow: NSStackView
    let claudeSwitch = ThemedSwitch()
    private let claudeError = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    let defaultModel = ThemedSelect(["ChatGPT default"])
    private var defaultIDs: [String] = [""]
    private let defaultHelp = BackgroundAskParts.text("", ThemeFont.sans(12), .textFaint)
    let toolDefaults = ToolDefaultsSection()
    private let toolsLabel = ThemedText.label(AgentToolDefaults.title)
    private var revealTools = false
    let add = ModalButton("Add provider", style: .primary, icon: .plus, height: 32)
    let mode = ThemedSelect(AgentConfigLogic.agentsAddChoices)
    private let modeError = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    /// What agents added since the page was last open: it stays until the page is left.
    private let news = BackgroundAskParts.text("", ThemeFont.sans(12), .warningText)
    var newsText: String { news.isHidden ? "" : news.stringValue }
    private let empty = BackgroundAskParts.text(AgentConfigLogic.emptyText, ThemeFont.sans(12), .textFaint)
    private let providerHost = NSView()
    private(set) var rows: [ProviderRow] = []
    private let waitingHost = NSView()
    private(set) var waiting: [(id: String, review: ModalButton, text: String, row: NSView)] = []
    let importButton = ModalButton("Import", height: 32)
    private let imported = BackgroundAskParts.text(AgentConfigLogic.importedText, ThemeFont.sans(12), .textFaint)
    private(set) var importSheet: ImportSheet?
    /// The proposal a notification was clicked for, until its row is on screen.
    private var revealID: String?
    var importedText: String { imported.isHidden ? "" : imported.stringValue }
    let endAccess = ModalButton("End all model access now", style: .danger, height: 32)
    private let endError = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    private(set) var form: ProviderForm?
    private(set) var review: ProviderReview?
    private(set) var ask: AskSheet?
    private var shown: [String] = []
    private var notes: [String: String] = [:]
    /// The switch changed: the page asks Claude Code again what a run would find.
    var onClaudeSignIn: (() -> Void)?

    var bannerText: String { bannerRow.isHidden ? "" : banner.stringValue }
    var errorTexts: String { [claudeError, modeError, endError].filter { !$0.isHidden }.map(\.stringValue).joined(separator: "|") }
    var defaultText: String { "\(defaultModel.titleOfSelectedItem ?? "")|\(defaultHelp.isHidden ? "" : defaultHelp.stringValue)" }
    var emptyText: String { empty.isHidden ? "" : empty.stringValue }

    /// `claude` and `pi`: the connection rows the page keeps up to date.
    init(store: Store, claude: NSView, pi: NSView) {
        self.store = store
        bannerRow = Kit.hstack([banner, unlock], spacing: 12)
        super.init(frame: .zero)
        bannerRow.distribution = .fill
        unlock.setContentHuggingPriority(.required, for: .horizontal); unlock.setContentCompressionResistancePriority(.required, for: .horizontal)
        unlock.onClick = { [weak self] in self?.unlockStore() }
        bannerRow.isHidden = true

        claudeSwitch.setSpokenLabel(AgentConfigLogic.claudeSwitch)
        claudeSwitch.onChange = { [weak self] on in self?.setClaudeSignIn(on) }
        claudeSwitch.isEnabled = false
        claudeError.isHidden = true
        let switchRow = BackgroundAskParts.fill([ModalLayout.settingRow(title: AgentConfigLogic.claudeSwitch, helper: AgentConfigLogic.claudeSwitchHelp, control: claudeSwitch), claudeError], spacing: 4)
        let sentence = BackgroundAskParts.text(AgentConfigLogic.claudeSentence)
        let inset = NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)
        let claudeBox = ModalLayout.rowsBox([claude, sentence, switchRow], inset: inset)
        let piBox = ModalLayout.rowsBox([pi], inset: inset)

        defaultModel.setAccessibilityLabel("Default model for Pi")
        defaultModel.onChange = { [weak self] i in self?.pickDefault(i) }
        defaultModel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let defaultBox = ModalLayout.rowsBox([BackgroundAskParts.fill([ThemedText.title("Default model for Pi"), defaultModel, defaultHelp], spacing: 6)], inset: inset)

        mode.setAccessibilityLabel(AgentConfigLogic.agentsAddTitle)
        mode.onChange = { [weak self] i in self?.pickMode(i == 1) }
        mode.widthAnchor.constraint(equalToConstant: 170).isActive = true
        mode.isEnabled = false
        modeError.isHidden = true; news.isHidden = true
        let modeRow = BackgroundAskParts.fill([ModalLayout.settingRow(title: AgentConfigLogic.agentsAddTitle, helper: nil, control: mode), BackgroundAskParts.text(AgentConfigLogic.agentsAddHelp, ThemeFont.sans(12), .textFaint), modeError], spacing: 4)
        let modeBox = ModalLayout.rowsBox([modeRow], inset: inset)

        add.onClick = { [weak self] in self?.openForm(nil) }
        add.setContentHuggingPriority(.required, for: .horizontal)
        importButton.onClick = { [weak self] in self?.openImport() }
        importButton.setContentHuggingPriority(.required, for: .horizontal)
        imported.isHidden = true
        let addRow = Kit.hstack([add, importButton, BackgroundAskParts.spacer()], spacing: 8)
        endAccess.onClick = { [weak self] in self?.confirmEndAccess() }
        endAccess.setContentHuggingPriority(.required, for: .horizontal)
        endError.isHidden = true
        let endRow = BackgroundAskParts.fill([Kit.hstack([endAccess, BackgroundAskParts.spacer()], spacing: 0), endError], spacing: 4)
        empty.isHidden = true

        toolDefaults.onSave = { [weak self] tools in
            self?.center.configure("defaultTools", ["tools": tools]) { [weak self] _, e in self?.toolDefaults.report(e?.sentence); self?.show() }
        }
        column.orientation = .vertical; column.alignment = .leading; column.spacing = 10
        let blocks: [NSView] = [bannerRow, ThemedText.label("Connections"), claudeBox, piBox, defaultBox, toolsLabel, toolDefaults, ThemedText.label("Model providers"), modeBox, news, empty, providerHost, addRow, imported, ThemedText.label("Waiting for you"), waitingHost, endRow]
        for v in blocks {
            v.translatesAutoresizingMaskIntoConstraints = false
            column.addArrangedSubview(v)
            v.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true
        }
        column.setCustomSpacing(20, after: defaultBox); column.setCustomSpacing(20, after: toolDefaults); column.setCustomSpacing(20, after: imported); column.setCustomSpacing(24, after: waitingHost)
        column.setCustomSpacing(18, after: bannerRow)
        Kit.pin(column, in: self)
        NotificationCenter.default.addObserver(self, selector: #selector(changed), name: BackgroundCenter.configChanged, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(testMoved), name: BackgroundCenter.testMoved, object: nil)
    }
    required init?(coder: NSCoder) { fatalError() }

    @objc private func changed() { show() }

    /// Rows keep what they showed while the list is read again or cannot be read.
    func show() {
        let problem = center.configProblem.map { "Could not read the configuration: \($0)" }
        guard let c = center.config else {
            banner.stringValue = problem ?? ""; bannerRow.isHidden = problem == nil; unlock.isHidden = true
            add.isEnabled = false; importButton.isEnabled = false; endAccess.isEnabled = true
            return
        }
        let locked = c.vaultLocked ? "The Password Store is locked. Providers with a key need an unlock." : nil
        let why = c.readOnly ?? problem ?? locked
        banner.stringValue = why ?? ""; bannerRow.isHidden = why == nil
        unlock.isHidden = !(c.vaultLocked && c.readOnly == nil)
        let readOnly = c.readOnly != nil
        add.isEnabled = !readOnly; importButton.isEnabled = !readOnly
        mode.selected = c.agentsAdd ? 1 : 0; mode.isEnabled = !readOnly && c.vault != "missing"
        showNews(c)
        claudeSwitch.isOn = c.claude.useUserSignIn; claudeSwitch.isEnabled = !readOnly

        let (choices, selected) = AgentConfigLogic.defaultChoices(c)
        defaultIDs = choices.map(\.id)
        defaultModel.titles = choices.map(\.label)
        defaultModel.disabled = Set(choices.indices.filter { choices[$0].unavailable != nil && $0 != selected })
        defaultModel.selected = selected
        defaultModel.isEnabled = !readOnly
        defaultHelp.stringValue = AgentConfigLogic.defaultHelp(c)
        defaultHelp.textColor = Theme.dynamic(c.defaultState == "ok" ? .textFaint : .warningText)

        // A file that cannot be read gives no providers and no default: neither is said to be missing.
        empty.isHidden = !c.providers.isEmpty || readOnly
        defaultHelp.isHidden = readOnly
        let ids = c.providers.map(\.id)
        if ids != shown {
            shown = ids
            rows = c.providers.map(makeRow)
            providerHost.subviews.forEach { $0.removeFromSuperview() }
            if !rows.isEmpty { Kit.pin(ModalLayout.rowsBox(rows, inset: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)), in: providerHost) }
        }
        providerHost.isHidden = rows.isEmpty
        for (row, p) in zip(rows, c.providers) { row.show(p, readOnly: readOnly); row.report(notes[p.id] ?? "") }
        toolDefaults.show(c)
        showWaiting(c)
        testMoved()
        showToolsReveal()
    }

    private func makeRow(_ p: ModelProviderRecord) -> ProviderRow {
        let row = ProviderRow(p)
        row.toggle.onChange = { [weak self, weak row] on in guard let self, let row else { return }; self.run("enable", ["id": row.record.id, "on": on], for: row.record.id) }
        row.test.onClick = { [weak self, weak row] in guard let row else { return }; self?.test(row.record) }
        row.edit.onClick = { [weak self, weak row] in guard let row else { return }; self?.openForm(row.record) }
        row.remove.onClick = { [weak self, weak row] in guard let row else { return }; self?.remove(row.record) }
        row.share.onClick = { [weak self, weak row] in guard let row else { return }; self?.run("share", ["id": row.record.id], for: row.record.id) }
        row.review.onClick = { [weak self, weak row] in guard let row else { return }; self?.openReview(row.record) }
        row.tests.onCancel = { [weak self] in self?.center.cancelTest() }
        row.tests.onApply = { [weak self, weak row] s in guard let row else { return }; self?.apply(s, to: row.record) }
        return row
    }

    private func showWaiting(_ c: AgentConfig) {
        waitingHost.subviews.forEach { $0.removeFromSuperview() }
        waiting = []
        guard !c.waiting.isEmpty else {
            Kit.pin(BackgroundAskParts.text("Nothing waits for you.", ThemeFont.sans(12), .textFaint), in: waitingHost)
            return
        }
        let views: [NSView] = c.waiting.map { p in
            let title = ThemedText.title(p.name)
            title.lineBreakMode = .byTruncatingTail; title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            let why = BackgroundAsk.visible(AgentConfigLogic.waitingText(p))
            let address = BackgroundAskParts.text(p.baseUrl, ThemeFont.mono(11), .textFaint)
            address.lineBreakMode = .byCharWrapping
            // An agent's text stands below the address, and says whose it is.
            let note = p.approval == "pending" && !p.note.isEmpty ? "Note from the agent: " + BackgroundAsk.visible(String(p.note.prefix(200))) : ""
            let texts = BackgroundAskParts.fill([title, address, BackgroundAskParts.text(why)] + (note.isEmpty ? [] : [BackgroundAskParts.text(note)]), spacing: 3)
            texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
            let review = ModalButton("Review", style: .primary, label: "Review \(p.name)")
            review.isEnabled = c.readOnly == nil
            review.setContentHuggingPriority(.required, for: .horizontal); review.setContentCompressionResistancePriority(.required, for: .horizontal)
            review.onClick = { [weak self] in self?.openReview(p) }
            let row = Kit.hstack([texts, review], spacing: 12); row.distribution = .fill
            waiting.append((p.id, review, "\(p.name)|\(why)" + (note.isEmpty ? "" : "|\(note)"), row))
            return row
        }
        Kit.pin(ModalLayout.rowsBox(views, inset: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)), in: waitingHost)
        showReveal()
    }

    /// "Choose…" on the Agents page: scrolls to the two switches.
    func revealToolDefaults() { revealTools = true; showToolsReveal() }
    private func showToolsReveal() {
        guard revealTools, center.config != nil else { return }
        revealTools = false
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.window?.layoutIfNeeded()
            self.toolDefaults.scrollToVisible(self.toolDefaults.bounds.insetBy(dx: 0, dy: -36))
        }
    }

    /// Scrolls to a proposal. It never opens the review: only that click may look its host up.
    func reveal(_ id: String) { revealID = id; showReveal() }
    private func showReveal() {
        guard let id = revealID, let found = waiting.first(where: { $0.id == id })?.row ?? rows.first(where: { $0.record.id == id }) else { return }
        revealID = nil
        DispatchQueue.main.async { [weak self] in
            self?.window?.layoutIfNeeded()
            found.scrollToVisible(found.bounds.insetBy(dx: 0, dy: -24))
        }
    }
    func inView(_ id: String) -> Bool { (waiting.first { $0.id == id }?.row ?? rows.first { $0.record.id == id }).map { $0.visibleRect.height >= $0.bounds.height - 1 } ?? false }

    @objc private func testMoved() {
        for row in rows {
            row.tests.show(center.testOwner == row.record.id ? center.test : nil)
            if center.test?.done == false { row.test.isEnabled = false } else { row.show(row.record, readOnly: center.config?.readOnly != nil) }
        }
    }

    // MARK: Actions

    /// An action of a row; its refusal stays under that row until the next action.
    private func run(_ method: String, _ params: [String: Any], for id: String, _ then: (@MainActor () -> Void)? = nil) {
        notes[id] = nil
        center.configure(method, params) { [weak self] _, e in
            guard let self else { return }
            if let e { self.notes[id] = e.sentence; self.rows.first { $0.record.id == id }?.report(e.sentence) } else { then?() }
        }
    }

    private func test(_ p: ModelProviderRecord) {
        notes[p.id] = nil; rows.first { $0.record.id == p.id }?.report("")
        center.startTest(p.id, ["id": p.id]) { [weak self] e in
            self?.notes[p.id] = e.sentence; self?.rows.first { $0.record.id == p.id }?.report(e.sentence)
        }
    }
    private func apply(_ s: ProviderTestRun.Suggestion, to p: ModelProviderRecord) {
        var draft = ProviderDraft(p)
        draft.compat[s.field] = s.value
        run("save", draft.saveParams(p), for: p.id) { [weak self] in self?.test(p) }
    }

    func openForm(_ p: ModelProviderRecord?, imported draft: ImportDraft? = nil) {
        guard form == nil, review == nil, let window else { return }
        let f = ProviderForm(p, imported: draft, store: store, window: window)
        f.onImported = { [weak self] in self?.imported.isHidden = false }
        f.onClosed = { [weak self] in self?.form = nil; self?.center.loadConfig() }
        form = f
        f.present(on: window, first: f.name)
    }

    private func openImport() {
        guard form == nil, review == nil, importSheet == nil, let window else { return }
        let s = ImportSheet(store: store, window: window)
        s.onClosed = { [weak self, weak s] in if self?.importSheet === s { self?.importSheet = nil } }
        s.onUse = { [weak self] d in self?.openForm(nil, imported: d) }
        importSheet = s
        s.present(on: window)
    }

    /// The open review shows what is no longer there: read again, then ask anew with the fresh record.
    private func reviewAgain(_ p: ModelProviderRecord) {
        center.loadConfig { [weak self] in
            guard let self else { return }
            self.review?.close()
            if let fresh = self.center.config?.provider(p.id), AgentConfigLogic.needsReview(fresh) { self.openReview(fresh, notice: AgentConfigLogic.changedText) }
        }
    }

    func reviewProposal(_ id: String) {
        guard let p = center.config?.provider(id), p.approval == "pending" else { return }
        openReview(p)
    }

    private func openReview(_ p: ModelProviderRecord, notice: String = "") {
        guard form == nil, review == nil, let window else { return }
        let r = ProviderReview(p, notice: notice, store: store, window: window)
        r.onChanged = { [weak self] p in self?.reviewAgain(p) }
        r.onClosed = { [weak self] in self?.review = nil; self?.center.loadConfig() }
        r.onRemove = { [weak self] p in DispatchQueue.main.async { self?.remove(p) } }
        review = r
        r.present(on: window, first: p.auth == "none" ? nil : r.secrets.key)
    }

    private func present(_ sheet: AskSheet) {
        guard let window else { return }
        sheet.onClosed = { [weak self, weak sheet] in if self?.ask === sheet { self?.ask = nil } }
        ask = sheet
        sheet.present(on: window)
    }

    private func remove(_ p: ModelProviderRecord) {
        guard ask == nil, let c = center.config else { return }
        // A removed default stays as "model missing", so the way to another one is offered here.
        var choice: ThemedSelect?, ids: [String] = []
        var accessory: NSView?
        if AgentConfigLogic.isDefault(p, c) {
            let others = AgentConfigLogic.defaultChoices(c).choices.filter { !$0.id.hasPrefix(p.id + "/") && $0.unavailable == nil && $0.id != "lost" }
            ids = [c.piDefaultModel] + others.map(\.id)
            let select = ThemedSelect(["Keep it, shown as model missing"] + others.map { "Use \($0.title)" })
            select.setAccessibilityLabel("Default model for Pi after removal")
            choice = select; accessory = select
        }
        present(AskSheet(title: "Remove \(p.name)?", message: AgentConfigLogic.removeQuestion(p, c), accessory: accessory, confirm: "Remove", danger: true) { [weak self] in
            let next = choice.flatMap { $0.selected == 0 ? nil : ids[$0.selected] }
            self?.sendRemove(p, closeAgents: false, newDefault: next)
        })
    }
    private func sendRemove(_ p: ModelProviderRecord, closeAgents: Bool, newDefault: String?) {
        notes[p.id] = nil
        var params: [String: Any] = ["id": p.id]
        if closeAgents { params["closeAgents"] = true }
        center.configure("remove", params) { [weak self] _, e in
            guard let self else { return }
            guard let e else {
                if let newDefault { self.center.configure("setDefault", ["model": newDefault]) { _, _ in } }
                return
            }
            if e.code == "IN_USE" {
                return self.present(AskSheet(title: "Agents use \(p.name)", message: "Still used by \(e.users). They are closed, and their access ends before the provider is removed.", confirm: "Close them and remove", danger: true) { [weak self] in
                    self?.sendRemove(p, closeAgents: true, newDefault: newDefault)
                })
            }
            self.notes[p.id] = e.sentence; self.rows.first { $0.record.id == p.id }?.report(e.sentence)
        }
    }

    private func pickDefault(_ i: Int) {
        guard let c = center.config, defaultIDs.indices.contains(i) else { return }
        let model = defaultIDs[i]
        if model == "lost" || (model == c.piDefaultModel && c.defaultState == "ok") { return }
        let set: () -> Void = { [weak self] in
            self?.center.configure("setDefault", ["model": model]) { [weak self] _, e in if let e { self?.endError.stringValue = e.sentence; self?.endError.isHidden = false } else { self?.endError.isHidden = true } }
        }
        guard !model.isEmpty else { set(); return }
        // Nothing has changed yet: the list shows the old default until the answer.
        show()
        present(AskSheet(title: "Use \(AgentConfigLogic.modelLabel(model, c) ?? model)?", message: AgentConfigLogic.defaultQuestion(c), confirm: "Use this model", onConfirm: set))
    }

    // MARK: Agents that add providers

    private func showNews(_ c: AgentConfig) {
        guard window != nil, !isHiddenOrHasHiddenAncestor, let line = AgentConfigLogic.newlyAddedLine(c) else { return }
        news.stringValue = line; news.isHidden = false
        // It is on the screen now; the answer is the same list again and is not needed.
        store.call("background.config.get", ["seen": true]) { _ in }
    }
    override func viewDidHide() { super.viewDidHide(); news.isHidden = true }
    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); if window == nil { news.isHidden = true } }

    private func pickMode(_ on: Bool, unlocked: Bool = false) {
        guard let c = center.config, let window else { return }
        // Nothing has changed yet: the list shows the old choice until the answer.
        mode.selected = c.agentsAdd ? 1 : 0; modeError.isHidden = true
        guard on != c.agentsAdd else { return }
        if c.vaultLocked && !unlocked {
            return VaultUnlock.run(over: window, store: store) { [weak self] in self?.pickMode(on, unlocked: true) }
        }
        center.configure("agentsAdd", ["on": on]) { [weak self] _, e in
            guard let self else { return }
            if let e { self.modeError.stringValue = e.sentence; self.modeError.isHidden = false; return }
            if !on, let left = AgentConfigLogic.offQuestion(c) { self.offerToSwitchOff(left.ids, left.text) }
        }
    }
    private func offerToSwitchOff(_ ids: [String], _ text: String) {
        guard ask == nil else { return }
        present(AskSheet(title: "Also switch off the providers agents added?", message: text, confirm: AgentConfigLogic.offConfirm) { [weak self] in
            for id in ids { self?.run("enable", ["id": id, "on": false], for: id) }
        })
    }

    private func setClaudeSignIn(_ on: Bool) {
        claudeError.isHidden = true
        center.configure("claudeSignIn", ["on": on]) { [weak self] _, e in
            guard let self, let e else { self?.onClaudeSignIn?(); return }
            self.claudeSwitch.isOn = !on
            self.claudeError.stringValue = e.sentence; self.claudeError.isHidden = false
        }
    }

    private func confirmEndAccess() {
        guard ask == nil else { return }
        present(AskSheet(title: "End all model access now?", message: AgentConfigLogic.endAccessAsk, confirm: "End all model access now", danger: true) { [weak self] in
            self?.endError.isHidden = true
            self?.center.configure("endAccess", [:]) { [weak self] _, e in if let e { self?.endError.stringValue = e.sentence; self?.endError.isHidden = false } }
        })
    }

    private func unlockStore() {
        guard let window else { return }
        VaultUnlock.run(over: window, store: store) { [weak self] in self?.center.loadConfig() }
    }
}
