// The Agents page (docs/prd-background-agents.md, P3): the connections background work uses, and every agent that runs without a terminal, with
// its last answer, its permission questions, a message field and Stop / Close. The daemon owns the agents; this page only shows and asks.

import AppKit

final class BackgroundAgentsPage: PageView {
    unowned let store: Store
    private var center: BackgroundCenter { store.background }
    private let board = NSStackView(), cardsHost = NSStackView()
    private let summary = ThemedText.label("Agents"), message = ThemedText.plainHelper("")
    private let claudePill = ThemedPill("Checking…", fg: Theme.dynamic(.textMuted), bg: Theme.dynamic(.bgControl))
    private let claudeHelper = ThemedText.plainHelper("Asking Claude Code about its sign-in.")
    let claudeUsage = BackgroundUsageLine()
    private var usage: [String: BackgroundAgentsLogic.PlanUsage] = [:]
    private var claudeTone: BackgroundAgentsLogic.Connection.Tone?
    private let recheck = ModalButton("Check again", label: "Check the Claude sign-in again")
    let claudeStep = ModalButton("Sign in to Claude", style: .primary)
    private(set) var claudeNext: BackgroundAgentsLogic.Step?
    let piRow = BackgroundPiRow()
    let viewSwitch = ThemedSegmented(options: ["Agents", "Configuration"])
    private(set) var configView: AgentConfigView!
    private let agentsView = NSStackView()
    private let hint = ThemedText.plainHelper(""), hintLink = ModalButton("Open Configuration")
    private var hintRow = NSStackView()
    private var connectionWords: (status: String, helper: String, tone: BackgroundAgentsLogic.Connection.Tone) = ("Checking…", "Asking Claude Code about its sign-in.", .unknown)
    private var newButton = ModalButton("")
    var hintText: String { hintRow.isHidden ? "" : hint.stringValue }
    private let emptyBox = ThemedBox(.card)
    private(set) var cards: [BackgroundAgentCard] = []
    private let rolesHost = NSView()
    private(set) var roles: [BackgroundRole] = []
    private var toolGroups: [BackgroundToolGroup] = []
    private(set) var roleRows: [BackgroundRoleRow] = []
    private(set) var roleForm: BackgroundRoleForm?
    private(set) var form: BackgroundAgentForm?
    private let crewsHost = NSView(), runsHost = NSStackView(), runsLabel = ThemedText.label("Crews at work")
    private(set) var crewRows: [CrewRow] = [], runCards: [CrewRunCard] = []
    private(set) var crewForm: CrewForm?
    let newCrew = ModalButton("New crew", icon: .plus)
    private var shown = false
    var claudeStatus: String { "\(claudePill.text)|\(claudeHelper.stringValue)" }
    var summaryText: String { summary.stringValue }
    var messageText: String { message.isHidden ? "" : message.stringValue }

    init(store: Store) {
        self.store = store
        super.init(title: "Agents")
        useOwnHeading()
        build()
        NotificationCenter.default.addObserver(self, selector: #selector(changed), name: BackgroundCenter.changed, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(configChanged), name: BackgroundCenter.configChanged, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(piMoved), name: BackgroundCenter.piChanged, object: nil)
    }
    required init?(coder: NSCoder) { fatalError() }

    private func build() {
        let title = NSTextField(labelWithString: "Agents")
        title.font = ThemeFont.sans(18, .semibold); title.textColor = Theme.dynamic(.text)
        let new = ModalButton("New background agent", style: .primary, icon: .plus, height: 32, label: "Start a background agent")
        new.onClick = { [weak self] in self?.openForm() }
        newButton = new
        viewSwitch.selected = 0
        viewSwitch.setAccessibilityLabel("Agents or Configuration")
        viewSwitch.onChange = { [weak self] i in self?.showView(i) }
        let head = Kit.hstack([GlyphView(.theme(.agentsRail), size: 20), title, BackgroundAskParts.spacer(), new], spacing: 10)
        let intro = ThemedText.plainHelper("Agents that work in the background, without a terminal. You or another agent can start one. They work without asking, unless you choose otherwise.")

        recheck.onClick = { [weak self] in self?.checkConnections() }
        let nameRow = Kit.hstack([ThemedText.title("Claude"), claudePill], spacing: 8)
        let texts = BackgroundAskParts.fill([Kit.hstack([nameRow, BackgroundAskParts.spacer()]), claudeHelper, claudeUsage], spacing: 4)
        claudeHelper.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        recheck.setContentHuggingPriority(.required, for: .horizontal); recheck.setContentCompressionResistancePriority(.required, for: .horizontal)
        claudeStep.setContentHuggingPriority(.required, for: .horizontal); claudeStep.setContentCompressionResistancePriority(.required, for: .horizontal)
        claudeStep.isHidden = true; claudeStep.onClick = { [weak self] in self?.runClaudeStep() }
        let row = Kit.hstack([texts, recheck, claudeStep], spacing: 16); row.distribution = .fill; row.setCustomSpacing(8, after: recheck)
        piRow.onAction = { [weak self] in self?.pi($0) }

        message.textColor = Theme.dynamic(.dangerText); message.isHidden = true
        let etitle = ThemedText.title("No background agents yet")
        let ehelp = NSTextField(labelWithString: "Start one here, or ask an agent to hand work to a background agent.")
        ehelp.font = ThemeFont.sans(12); ehelp.textColor = Theme.dynamic(.textFaint); ehelp.lineBreakMode = .byTruncatingTail
        let ecol = Kit.vstack([GlyphView(.theme(.agentsRail), size: 22, token: .textFaint), etitle, ehelp], spacing: 8, alignment: .centerX)
        ecol.translatesAutoresizingMaskIntoConstraints = false
        emptyBox.addSubview(ecol)
        NSLayoutConstraint.activate([ecol.topAnchor.constraint(equalTo: emptyBox.topAnchor, constant: 36), ecol.bottomAnchor.constraint(equalTo: emptyBox.bottomAnchor, constant: -36),
                                     ecol.centerXAnchor.constraint(equalTo: emptyBox.centerXAnchor), ecol.widthAnchor.constraint(lessThanOrEqualTo: emptyBox.widthAnchor, constant: -24)])
        emptyBox.isHidden = true
        cardsHost.orientation = .vertical; cardsHost.spacing = 10; cardsHost.alignment = .leading

        configView = AgentConfigView(store: store, claude: row, pi: piRow)
        configView.onClaudeSignIn = { [weak self] in self?.checkConnections() }
        hintLink.onClick = { [weak self] in self?.showView(1) }
        hint.textColor = Theme.dynamic(.warningText); hint.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        hintLink.setContentHuggingPriority(.required, for: .horizontal); hintLink.setContentCompressionResistancePriority(.required, for: .horizontal)
        hintRow = Kit.hstack([hint, hintLink], spacing: 12); hintRow.distribution = .fill
        hintRow.isHidden = true

        for s in [board, agentsView] { s.orientation = .vertical; s.spacing = 10; s.alignment = .leading }
        let ready = ThemedText.label("Ready-made agents")
        newCrew.onClick = { [weak self] in self?.openCrew(.write(changing: nil)) }
        let crewsHead = Kit.hstack([ThemedText.label("Crews"), BackgroundAskParts.spacer(), newCrew], spacing: 8)
        let crewsHelp = ThemedText.plainHelper("A crew takes a goal and works through it step by step until it is checked and done. Claude, Codex and OpenCode in your terminals can write and start crews too.")
        runsHost.orientation = .vertical; runsHost.spacing = 10; runsHost.alignment = .leading
        func fill(_ stack: NSStackView, _ views: [NSView]) {
            for v in views {
                v.translatesAutoresizingMaskIntoConstraints = false
                stack.addArrangedSubview(v)
                v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            }
        }
        fill(agentsView, [hintRow, intro, runsLabel, runsHost, crewsHead, crewsHelp, crewsHost, summary, message, emptyBox, cardsHost, ready, rolesHost])
        agentsView.setCustomSpacing(20, after: runsHost); agentsView.setCustomSpacing(4, after: crewsHead); agentsView.setCustomSpacing(20, after: crewsHost)
        agentsView.setCustomSpacing(18, after: hintRow); agentsView.setCustomSpacing(18, after: intro); agentsView.setCustomSpacing(20, after: emptyBox); agentsView.setCustomSpacing(20, after: cardsHost)
        let switchRow = Kit.hstack([viewSwitch, BackgroundAskParts.spacer()], spacing: 0)
        viewSwitch.setContentHuggingPriority(.required, for: .horizontal)
        fill(board, [head, switchRow, agentsView, configView])
        board.setCustomSpacing(12, after: head); board.setCustomSpacing(16, after: switchRow)
        configView.isHidden = true
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        Kit.pin(board, in: doc, insets: NSEdgeInsets(top: 24, left: 24, bottom: 24, right: 24))
        let scroll = Kit.scroll(doc, label: "Background agents"); scroll.scrollerStyle = .overlay
        Kit.pin(scroll, in: content)
        doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor).isActive = true
    }

    override func didShow() { shown = true; center.load(); checkConnections(); center.loadConfig(); refresh() }

    /// A click on a proposal's notification: the Configuration view, at its row.
    func showProposal(_ id: String) {
        showView(1)
        configView.reveal(id)
    }

    func showView(_ i: Int) {
        viewSwitch.selected = i
        agentsView.isHidden = i != 0; configView.isHidden = i == 0; newButton.isHidden = i != 0
        if i == 1 { configView.show(); center.loadConfig() }
    }

    @objc private func configChanged() {
        configView.show()
        showClaude()
        roleRows.forEach { $0.show(center.config) }
        cards.forEach { $0.relabel() }
        tellForm()
    }
    override func didHide() { shown = false }
    @objc private func changed() { if shown { refresh() } }

    @objc private func piMoved() { if shown { loadPi() } }
    private func loadPi() {
        store.call("background.pi.status") { [weak self] r in
            switch r {
            case let .success(v):
                let before = self?.piRow.state?.row.tone
                self?.piRow.show(BackgroundAgentsLogic.pi(v)); self?.tellForm(); self?.showHint()
                if before != self?.piRow.state?.row.tone { self?.loadUsage() }   // signed in or out
            case let .failure(e): self?.piRow.show(.init(row: .init(status: "Unknown", helper: describe(e), tone: .unknown), problem: nil, actions: [], link: nil))
            }
        }
    }
    private func pi(_ a: BackgroundAgentsLogic.Pi.Action) {
        if a == .openLink { if let u = piRow.state?.link { NSWorkspace.shared.open(u) }; return }
        store.call("background.pi." + a.method) { [weak self] r in
            if case let .failure(e) = r { self?.piRow.report(describe(e)) } else { self?.loadPi() }
        }
    }

    private func tellForm() { form?.learned(piReady: piRow.state?.row.tone == .good, piInstalled: piInstalled, config: center.config, usage: usage) }
    private var piInstalled: Bool { piRow.state.map { $0.row.status != "Not installed" && $0.row.status != "Installing" } ?? false }

    /// The Claude row says what a run would find: a sign-in from the user's settings counts only with the switch.
    private func showClaude() {
        let w = AgentConfigLogic.claudeFromSettings(center.config).map { (status: $0.status, helper: $0.helper, tone: $0.tone == .good ? BackgroundAgentsLogic.Connection.Tone.good : .bad) } ?? connectionWords
        claudeHelper.stringValue = w.helper; claudeTone = w.tone; showClaudeUsage()
        claudeStep.isHidden = claudeNext == nil || w.tone == .good
        BackgroundAgentCard.paint(claudePill, w.status, w.tone == .good ? .good : w.tone == .bad ? .bad : .quiet)
        showHint()
    }

    private func showHint() {
        let text = AgentConfigLogic.engineHint(claudeBad: claudeTone == .bad, pi: piRow.state, config: center.config, roles: roles, agents: center.agents)
        hint.stringValue = text ?? ""
        hintRow.isHidden = text == nil
    }
    private func loadUsage() {
        store.call("background.usage") { [weak self] r in
            guard let self else { return }
            let v: Any = if case let .success(v) = r { v } else { NSNull() }
            for plan in ["claude", "chatgpt"] { self.usage[plan] = BackgroundAgentsLogic.usage(v, plan) }
            self.showClaudeUsage(); self.piRow.usage.show(self.usage["chatgpt"]); self.tellForm()
        }
    }

    /// The limits come from the last terminal session, so they outlive the sign-in: shown only when Claude is not known to be unusable.
    private func showClaudeUsage() { claudeUsage.show(claudeTone == nil || claudeTone == .bad ? nil : usage["claude"]) }

    /// Opens a terminal tab with the command, so the user sees what runs and can answer it. The row checks again when the page is next shown.
    private func runClaudeStep() {
        guard let step = claudeNext, store.runInNewTab(step.command, name: step.title) else { return }
        onClose?()
    }

    func checkConnections() {
        loadPi(); loadUsage()
        recheck.isEnabled = false
        store.call("background.connections") { [weak self] r in
            guard let self else { return }
            self.recheck.isEnabled = true
            let c: BackgroundAgentsLogic.Connection
            switch r {
            case let .success(v): c = BackgroundAgentsLogic.claude(v)
            case let .failure(e): c = .init(status: "Unknown", helper: describe(e), tone: .unknown)
            }
            self.connectionWords = (c.status, c.helper, c.tone)
            self.claudeNext = c.step; self.claudeStep.title = c.step?.title ?? ""
            self.showClaude()
        }
    }

    /// Cards are kept and updated in place: a message that is being typed survives every change.
    private func refresh() {
        refreshCrews()
        let agents = BackgroundAgentsLogic.ordered(CrewsLogic.shown(center.agents))
        // A card that moves loses the cursor in it, so nothing moves while a message is being typed.
        let typing = cards.contains { $0.field.currentEditor() != nil }
        message.stringValue = center.problem.map { "Could not read the agents: \($0)" } ?? ""
        message.isHidden = center.problem == nil
        loadRoles()
        showHint()
        // A card of a custom model is named after its provider.
        if center.config == nil && agents.contains(where: { $0.model.hasPrefix("muya-") }) { center.loadConfig() }
        emptyBox.isHidden = !agents.isEmpty || center.problem != nil || !center.loaded
        let line = BackgroundAgentsLogic.summary(agents)
        summary.attributedStringValue = ThemedText.label("Agents" + (line.isEmpty ? "" : "  ·  " + line)).attributedStringValue
        let ids = Set(agents.map(\.id))
        for c in cards where !ids.contains(c.agent.id) { cardsHost.removeArrangedSubview(c); c.removeFromSuperview() }
        cards.removeAll { !ids.contains($0.agent.id) }
        for (i, a) in agents.enumerated() {
            if let c = cards.first(where: { $0.agent.id == a.id }) { c.update(a); continue }
            let c = BackgroundAgentCard(a, center: center)
            c.onToggle = { [weak self] card in
                let open = !card.isOpened
                if open { self?.cards.forEach { if $0 !== card && $0.isOpened { $0.setOpen(false) } } }
                card.setOpen(open)
            }
            c.translatesAutoresizingMaskIntoConstraints = false
            cards.insert(c, at: min(i, cards.count)); cardsHost.insertArrangedSubview(c, at: min(i, cardsHost.arrangedSubviews.count))
            c.widthAnchor.constraint(equalTo: cardsHost.widthAnchor).isActive = true
        }
        let order = agents.map(\.id)
        guard !typing, cards.map(\.agent.id) != order else { return }
        cards.sort { order.firstIndex(of: $0.agent.id)! < order.firstIndex(of: $1.agent.id)! }
        for (i, c) in cards.enumerated() where cardsHost.arrangedSubviews[i] !== c { cardsHost.insertArrangedSubview(c, at: i) }
    }

    private func refreshCrews() {
        let runs = center.runs, ids = runs.map(\.id)
        for c in runCards where !ids.contains(c.run.id) { runsHost.removeArrangedSubview(c); c.removeFromSuperview() }
        runCards.removeAll { !ids.contains($0.run.id) }
        for (i, r) in runs.enumerated() {   // newest first, and that order never changes
            if let c = runCards.first(where: { $0.run.id == r.id }) { c.update(r); continue }
            let c = CrewRunCard(r, center: center)
            c.translatesAutoresizingMaskIntoConstraints = false
            runCards.insert(c, at: min(i, runCards.count)); runsHost.insertArrangedSubview(c, at: min(i, runsHost.arrangedSubviews.count))
            c.widthAnchor.constraint(equalTo: runsHost.widthAnchor).isActive = true
        }
        runsLabel.isHidden = runs.isEmpty; runsHost.isHidden = runs.isEmpty
        guard center.crews != crewRows.map(\.crew) else { return }
        crewRows = center.crews.map { c in
            CrewRow(c, onStart: { [weak self] in self?.openCrew(.start(c)) }, onChange: { [weak self] in self?.openCrew(.write(changing: c)) }, onDelete: { [weak self] in self?.delete(c) })
        }
        crewsHost.subviews.forEach { $0.removeFromSuperview() }
        if !crewRows.isEmpty { Kit.pin(ModalLayout.rowsBox(crewRows, inset: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)), in: crewsHost) }
    }
    func openCrew(_ kind: CrewForm.Kind) {
        guard form == nil, roleForm == nil, crewForm == nil, let window else { return }
        let f = CrewForm(kind, center: center, folder: store.selected?.cwd ?? "", room: window.contentLayoutRect.height)
        f.onDone = { [weak self] in self?.crewForm = nil }
        crewForm = f; f.present(on: window)
    }
    private func delete(_ c: Crew) {
        guard let window else { return }
        let a = NSAlert(); a.messageText = "Delete the crew \(c.name)?"; a.informativeText = "This cannot be undone. Its runs stay in the list."
        a.addButton(withTitle: "Delete").hasDestructiveAction = true; a.addButton(withTitle: "Cancel")
        a.beginSheetModal(for: window) { [weak self] r in
            guard r == .alertFirstButtonReturn else { return }
            self?.center.act("crew.delete", ["name": c.name]) { why in if let why { self?.message.stringValue = why; self?.message.isHidden = false } }
        }
    }

    private func loadRoles(then: (() -> Void)? = nil) {
        store.call("background.roles") { [weak self] r in
            defer { then?() }
            guard let self, case let .success(v) = r else { return }
            self.toolGroups = BackgroundToolGroup.parse(v)
            let next = BackgroundRole.parse(v)
            guard next != self.roles else { return }
            self.roles = next
            defer { self.roleRows.forEach { $0.show(self.center.config) }; self.showHint() }
            self.roleRows = next.map { r in BackgroundRoleRow(r, onStart: { [weak self] in self?.openForm(role: r.id) }, onEdit: { [weak self] in self?.edit(r) }) }
            self.rolesHost.subviews.forEach { $0.removeFromSuperview() }
            Kit.pin(ModalLayout.rowsBox(self.roleRows, inset: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)), in: self.rolesHost)
        }
    }
    private func edit(_ r: BackgroundRole) {
        guard form == nil, roleForm == nil, crewForm == nil, let window else { return }
        let f = BackgroundRoleForm(r, center: center, room: window.contentLayoutRect.height)
        f.onDone = { [weak self] in self?.roleForm = nil; self?.loadRoles() }
        roleForm = f; f.present(on: window)
    }

    /// From the command palette the page may be new: the form needs the roles.
    func openFormWhenReady() { if roles.isEmpty { loadRoles { [weak self] in self?.openForm() } } else { openForm() } }

    func openForm(role: String = "") {
        guard form == nil, roleForm == nil, crewForm == nil, let window else { return }
        let f = BackgroundAgentForm(center: center, roles: roles, tools: toolGroups, role: role, piReady: piRow.state?.row.tone == .good, piInstalled: piInstalled, config: center.config, usage: usage, folder: store.selected?.cwd ?? "", room: window.contentLayoutRect.height)
        f.onDone = { [weak self] in self?.form = nil }
        form = f
        f.present(on: window)
        center.loadConfig()
    }
}

final class BackgroundAgentCard: NSView, NSTextFieldDelegate {
    enum Tone { case good, busy, bad, quiet }
    private(set) var agent: BackgroundAgent
    private let center: BackgroundCenter
    private let name = ThemedText.title(""), engine = NSTextField(labelWithString: ""), place = ThemedText.plainHelper("")
    private let pill = ThemedPill("", fg: .clear)
    private let note = ThemedText.plainHelper(""), problem = ThemedText.plainHelper(""), task = ThemedText.plainHelper(""), error = ThemedText.plainHelper("")
    private let preview = ThemedText.plainHelper(""), result = ThemedText.plainHelper("")
    /// The reply in full, only while the card is open: a box with its own scrolling, and Copy.
    private let replyHost = NSStackView()
    let copy = ModalButton("Copy")
    private var replyBox: NSView?, boxText = "", full: String?, fullKey = ""
    static var pasteboard = NSPasteboard.general
    /// Opens or folds this card; the page keeps at most one open.
    var onToggle: ((BackgroundAgentCard) -> Void)?
    private let asksHost = NSStackView(), composer = NSStackView()
    let field = Kit.field("", label: "Message")
    let send = ModalButton("Send", style: .primary, height: 32), stop = ModalButton("Stop"), close = ModalButton("Close"), remove = ModalButton("Remove"), fold = ModalButton("Details")
    private(set) var askCards: [BackgroundAskCard] = []
    private(set) var isOpened = false
    static let replyLimit: CGFloat = 240

    init(_ a: BackgroundAgent, center: BackgroundCenter) {
        agent = a; self.center = center
        super.init(frame: .zero)
        engine.font = ThemeFont.sans(12); engine.textColor = Theme.dynamic(.textMuted); engine.lineBreakMode = .byTruncatingTail
        place.font = ThemeFont.mono(11); place.textColor = Theme.dynamic(.textFaint)   // wraps: every part of it matters
        name.lineBreakMode = .byTruncatingTail
        for l in [engine, place, name] { l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        problem.textColor = Theme.dynamic(.dangerText); error.textColor = Theme.dynamic(.dangerText); error.isHidden = true
        preview.textColor = Theme.dynamic(.text); preview.font = ThemeFont.sans(13)
        Self.cut(preview, lines: 2)
        for l in [note, problem, error] { Self.cut(l, lines: 3) }
        replyHost.orientation = .vertical; replyHost.alignment = .trailing; replyHost.spacing = 4
        copy.setAccessibilityLabel("Copy the reply of \(a.name)")
        copy.onClick = { [weak self] in guard let self else { return }; Self.pasteboard.clearContents(); Self.pasteboard.setString(self.boxText, forType: .string) }
        task.isSelectable = true; note.textColor = Theme.dynamic(.warningText)
        asksHost.orientation = .vertical; asksHost.spacing = 8; asksHost.alignment = .leading
        field.delegate = self; field.target = self; field.action = #selector(submit)
        send.onClick = { [weak self] in self?.submit() }
        stop.onClick = { [weak self] in self?.act("stop") }; close.onClick = { [weak self] in self?.act("close") }; remove.onClick = { [weak self] in self?.act("remove") }
        fold.onClick = { [weak self] in guard let self else { return }; if let t = self.onToggle { t(self) } else { self.setOpen(!self.isOpened) } }
        stop.toolTip = "Ends what it is doing now. The agent stays open."
        close.toolTip = "Ends the agent. The conversation is kept, and a message reopens it."
        remove.toolTip = "Takes the agent off this list."
        let head = Kit.hstack([name, pill, engine, BackgroundAskParts.spacer(), fold, stop, close, remove], spacing: 8)
        for v in [pill, fold, stop, close, remove] as [NSView] { v.setContentCompressionResistancePriority(.required, for: .horizontal); v.setContentHuggingPriority(.required, for: .horizontal) }
        composer.orientation = .horizontal; composer.spacing = 8; composer.distribution = .fill
        composer.addArrangedSubview(FieldBox(field)); composer.addArrangedSubview(send)
        send.setContentHuggingPriority(.required, for: .horizontal)
        let col = BackgroundAskParts.fill([head, place, task, result, preview, note, problem, asksHost, error, replyHost, composer], spacing: 8)
        col.setCustomSpacing(3, after: head)
        let box = ThemedBox(.card)
        Kit.pin(col, in: box, insets: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14))
        Kit.pin(box, in: self)
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel("Background agent \(a.name)")
        show()
    }
    required init?(coder: NSCoder) { fatalError() }

    func update(_ a: BackgroundAgent) { if a != agent { agent = a; show() } else { showPlace() } }
    func relabel() { engine.stringValue = AgentConfigLogic.engineLabel(agent, center.config); engine.toolTip = engine.stringValue }
    var engineText: String { engine.stringValue }

    static func paint(_ pill: ThemedPill, _ text: String, _ tone: Tone) {
        let (fg, bg): (Theme.Token, Theme.Token) = switch tone {
        case .good: (.successText, .successBg); case .busy: (.warningText, .warningBg); case .bad: (.dangerText, .dangerPillBg); case .quiet: (.textMuted, .bgControl)
        }
        pill.text = text; pill.fg = Theme.dynamic(fg); pill.bg = Theme.dynamic(bg); pill.dot = Theme.dynamic(fg)
        pill.setAccessibilityLabel("State: \(text)")
    }

    var placeText: String { place.stringValue }
    /// Whether the whole line, wrapped at the label's width, needs more height than the label has.
    var placeIsCut: Bool {
        let all = NSAttributedString(string: place.stringValue, attributes: [.font: place.font ?? ThemeFont.mono(11)])
        return all.boundingRect(with: NSSize(width: place.bounds.width - 4, height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin, .usesFontLeading]).height > place.bounds.height + 2
    }
    var taskText: String { task.isHidden ? "" : task.stringValue }
    var resultText: String { result.isHidden ? "" : result.stringValue }
    var previewText: String { preview.isHidden ? "" : preview.stringValue }
    var previewHeight: CGFloat { preview.isHidden ? 0 : preview.frame.height }
    var replyBoxHeight: CGFloat { replyHost.isHidden ? 0 : replyBox?.frame.height ?? 0 }
    var replyBoxLength: Int { replyHost.isHidden ? 0 : boxText.unicodeScalars.count }
    var replyIsSelectable: Bool { replyBox.map { Self.selectable($0) } ?? false }
    private static func selectable(_ v: NSView) -> Bool { (v as? NSTextField)?.isSelectable == true || v.subviews.contains(where: selectable) }
    func debugScrollIntoView() { window?.layoutIfNeeded(); scrollToVisible(bounds) }

    /// At most `lines` lines, hard breaks included: a truncating line break mode would not wrap and would ignore the limit.
    private static func cut(_ l: NSTextField, lines: Int) {
        l.cell?.wraps = true; l.lineBreakMode = .byWordWrapping; l.maximumNumberOfLines = lines; l.cell?.truncatesLastVisibleLine = true
    }

    func setOpen(_ open: Bool) {
        isOpened = open
        if !open { full = nil; fullKey = "" }
        show()
    }

    /// Fetched when the card opens, and again when the agent says something new while it is open.
    private func fetchReply() {
        let key = "\(agent.replyLength)|\(agent.changedMs)"
        guard isOpened, agent.replyIsCut, key != fullKey else { return }
        fullKey = key
        center.readReply(agent.id) { [weak self] text in
            guard let self, self.fullKey == key else { return }
            if let text { self.full = text; self.showReply() } else { self.fullKey = "" }
        }
    }
    private func showReply() {
        let text = !isOpened || agent.body.isEmpty ? "" : agent.replyIsCut ? full ?? agent.body : agent.body
        replyHost.isHidden = text.isEmpty
        copy.isEnabled = !agent.replyIsCut || full != nil
        guard text != boxText else { return }
        boxText = text
        replyHost.arrangedSubviews.forEach { replyHost.removeArrangedSubview($0); $0.removeFromSuperview() }
        replyBox = nil
        guard !text.isEmpty else { return }
        let box = BackgroundAskParts.box(text, limit: Self.replyLimit, label: "Reply of \(agent.name)")
        replyBox = box
        replyHost.addArrangedSubview(box); box.translatesAutoresizingMaskIntoConstraints = false; box.widthAnchor.constraint(equalTo: replyHost.widthAnchor).isActive = true
        replyHost.addArrangedSubview(copy)
    }
    private func showPlace() {
        place.stringValue = "\(agent.startedBy)  ·  \(agent.cwd)  ·  \(ScheduleFormat.relTime(ms: agent.changedMs, now: Date()))" + (agent.projectRules ? "  ·  project rules" : "") + (agent.tools.isEmpty ? "" : "  ·  Muya tools: \(agent.tools.joined(separator: ", "))") + agent.keysText + (agent.spent.map { "  ·  \($0)" } ?? "")
        place.toolTip = place.stringValue
    }

    private func show() {
        let a = agent, open = isOpened
        name.stringValue = a.name; relabel()
        let tone: Tone = a.problem != nil ? .bad : a.state == .idle ? .good : a.state == .closed ? .quiet : .busy
        Self.paint(pill, a.stateLabel, tone)
        showPlace()
        note.stringValue = a.hint ?? ""; note.isHidden = a.hint == nil
        problem.stringValue = a.problem ?? ""; problem.isHidden = a.problem == nil
        result.stringValue = a.resultLine ?? ""; result.isHidden = a.resultLine == nil
        preview.stringValue = a.preview; preview.isHidden = open || a.preview.isEmpty
        problem.toolTip = a.problem
        fetchReply(); showReply()
        task.stringValue = "Task: " + (open ? a.task : a.task.split(separator: "\n", omittingEmptySubsequences: true).joined(separator: " ")); task.isHidden = a.task.isEmpty
        task.maximumNumberOfLines = open ? 6 : 1; task.toolTip = a.task
        task.lineBreakMode = open ? .byWordWrapping : .byTruncatingTail; task.cell?.truncatesLastVisibleLine = true; task.invalidateIntrinsicContentSize()
        stop.isHidden = !a.canStop; close.isHidden = !a.isOpen; remove.isHidden = a.isOpen
        fold.title = open ? "Fold" : "Details"
        fold.setAccessibilityLabel(open ? "Fold \(a.name)" : "Show \(a.name)")
        composer.isHidden = !open
        field.placeholderAttributedString = NSAttributedString(string: a.sendHint, attributes: [.font: ThemeFont.sans(13), .foregroundColor: Theme.dynamic(.textFaint)])
        send.isEnabled = !field.stringValue.isEmpty && !sending
        if askCards.map(\.ask) != a.asks {   // unchanged questions keep their view: a press never lands on a moved button
            askCards.forEach { asksHost.removeArrangedSubview($0); $0.removeFromSuperview() }
            askCards = a.asks.map { BackgroundAskCard($0, center: center) }
            for c in askCards { c.translatesAutoresizingMaskIntoConstraints = false; asksHost.addArrangedSubview(c); c.widthAnchor.constraint(equalTo: asksHost.widthAnchor).isActive = true }
        }
        asksHost.isHidden = askCards.isEmpty   // shown even when folded: a question must not hide
    }

    private func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil }
    var refusalText: String { error.isHidden ? "" : error.stringValue }
    private func act(_ method: String) {
        [stop, close, remove].forEach { $0.isEnabled = false }
        center.act(method, ["id": agent.id]) { [weak self] why in
            guard let self else { return }
            [self.stop, self.close, self.remove].forEach { $0.isEnabled = true }; self.report(why)
        }
    }

    private var sending = false
    func controlTextDidChange(_ obj: Notification) { send.isEnabled = !field.stringValue.isEmpty && !sending }
    /// The text stays in the field until the daemon took it.
    @objc func submit() {
        let text = field.stringValue
        guard !sending, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        sending = true; send.isEnabled = false; report(nil)
        center.act("send", ["id": agent.id, "text": text]) { [weak self] why in
            guard let self else { return }
            self.sending = false; self.report(why)
            if why == nil, self.field.stringValue == text { self.field.stringValue = "" }
            self.show()
        }
    }
}

/// How much of a plan is used; hidden when not known.
final class BackgroundUsageLine: NSView {
    private let line = ThemedText.plainHelper("")
    var text: String { isHidden ? "" : line.stringValue }
    init() {
        super.init(frame: .zero)
        line.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        Kit.pin(line, in: self); isHidden = true
    }
    required init?(coder: NSCoder) { fatalError() }
    func show(_ u: BackgroundAgentsLogic.PlanUsage?) {
        line.stringValue = u?.text ?? ""; line.textColor = Theme.dynamic(u?.isLow == true ? .warningText : .textMuted); isHidden = u == nil
    }
}

/// Pi under Connections: its state, what went wrong, and the next step.
final class BackgroundPiRow: NSView {
    private let pill = ThemedPill("Checking…", fg: Theme.dynamic(.textMuted), bg: Theme.dynamic(.bgControl))
    private let helper = ThemedText.plainHelper("Looking for Pi."), problem = ThemedText.plainHelper("")
    private let side = NSStackView()
    let usage = BackgroundUsageLine()
    private(set) var state: BackgroundAgentsLogic.Pi?
    private(set) var buttons: [BackgroundAgentsLogic.Pi.Action: ModalButton] = [:]
    var onAction: ((BackgroundAgentsLogic.Pi.Action) -> Void)?
    var textWidth: CGFloat { helper.frame.width }
    var text: String { "\(pill.text)|\(helper.stringValue)|\(problem.isHidden ? "" : problem.stringValue)" }

    init() {
        super.init(frame: .zero)
        problem.textColor = Theme.dynamic(.dangerText); problem.isHidden = true
        for l in [helper, problem] { l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        let texts = BackgroundAskParts.fill([Kit.hstack([ThemedText.title("Pi"), pill, BackgroundAskParts.spacer()], spacing: 8), helper, usage, problem], spacing: 4)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        side.orientation = .horizontal; side.spacing = 8
        side.setHuggingPriority(.required, for: .horizontal); side.setContentHuggingPriority(.required, for: .horizontal); side.setContentCompressionResistancePriority(.required, for: .horizontal)
        let row = Kit.hstack([texts, side], spacing: 16); row.distribution = .fill
        Kit.pin(row, in: self)
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel("Pi")
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ p: BackgroundAgentsLogic.Pi) {
        helper.stringValue = p.row.helper
        BackgroundAgentCard.paint(pill, p.row.status, p.isBusy ? .busy : p.row.tone == .good ? .good : p.row.tone == .bad ? .bad : .quiet)
        report(p.problem)
        // Buttons that stay are not rebuilt: a press never lands on a new one.
        guard p.actions != state?.actions else { state = p; return }
        state = p
        buttons.values.forEach { side.removeArrangedSubview($0); $0.removeFromSuperview() }
        buttons = [:]
        for a in p.actions {
            let b = ModalButton(BackgroundAgentsLogic.Pi.title(a), style: a == .install || a == .installNode || a == .signIn ? .primary : .ghost, label: a == .cancel || a == .signOut ? BackgroundAgentsLogic.Pi.title(a) + " (Pi)" : nil)
            b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal)
            b.onClick = { [weak self] in self?.onAction?(a) }
            buttons[a] = b; side.addArrangedSubview(b)
        }
    }
    func report(_ why: String?) { problem.stringValue = why ?? ""; problem.isHidden = why == nil }
}

/// "New agent": name, task, folder, engine, model, project rules.
@MainActor
final class BackgroundAgentForm: NSObject, NSTextFieldDelegate, NSTextViewDelegate {
    private let center: BackgroundCenter
    let panel: EditorPanel
    let name = Kit.field("Test fixer", label: "Agent name"), folder = Kit.field("/path/to/project", label: "Folder the agent works in"), model = Kit.field("Default, or for example opus, sonnet, haiku", label: "Model")
    let task = DialogTextView(), rules = ThemedSwitch(), permission = ThemedSelect([])
    let engine = ThemedSegmented(options: ["Claude", "Pi"]), piModel = ThemedSelect([BackgroundAgentForm.piDefault])
    private static let piDefault = "Default OpenAI model"
    private let askHelp = ThemedText.plainHelper("")
    private let engineHelp = ThemedText.plainHelper(""), lowPlan = ThemedText.plainHelper("")
    var engineHelpText: String { engineHelp.stringValue }
    private var usage: [String: BackgroundAgentsLogic.PlanUsage]
    var lowPlanText: String { lowPlan.isHidden ? "" : lowPlan.stringValue }
    private lazy var claudeModel = FieldBox(model)
    private var piReady: Bool, piInstalled: Bool
    private var config: AgentConfig?
    private var askedModels = false
    private var chatModels: [String] = []
    /// What each entry of the model list stands for; "" = the default.
    private var piModelIDs = [""]
    private let rulesNote = BackgroundAskParts.text(AgentConfigLogic.rulesRefusal, ThemeFont.sans(12), .warningText)
    var rulesNoteText: String { rulesNote.isHidden ? "" : rulesNote.stringValue }
    private let toolGroups: [BackgroundToolGroup], toolHelp = ThemedText.plainHelper("")
    let toolButtons: [DayToggle]
    var pickedTools: [String] { toolButtons.filter { $0.state == .on }.map { toolGroups[$0.tag].id } }
    private let roles: [BackgroundRole], roleHelp = ThemedText.plainHelper("")
    let roleSelect: ThemedSelect
    private var modelGroup = NSView(), permissionGroup = NSView()
    var role: BackgroundRole? { roleSelect.selected == 0 ? nil : roles[roleSelect.selected - 1] }
    /// Empty = automatic, which only a role has.
    private var engineIDs: [String] { role == nil ? ["claude", "pi"] : BackgroundRole.engineIDs }
    var engineID: String { engineIDs[engine.selected] }
    var isPi: Bool { engineID == "pi" }
    func choose(engine id: String) { engine.selected = engineIDs.firstIndex(of: id) ?? 0; showEngine() }
    let start = ModalButton("Start", style: .primary, height: 32)
    let error = ThemedText.plainHelper(""), hint = ThemedText.plainHelper("⌘ Enter to start")
    var onDone: (() -> Void)?
    private weak var parent: NSWindow?
    private var scrim: ModalScrim?
    private var busy = false

    init(center: BackgroundCenter, roles: [BackgroundRole], tools: [BackgroundToolGroup], role: String, piReady: Bool, piInstalled: Bool, config: AgentConfig?, usage: [String: BackgroundAgentsLogic.PlanUsage], folder path: String, room: CGFloat) {
        self.center = center; self.piReady = piReady; self.piInstalled = piInstalled; self.config = config; self.usage = usage; self.roles = roles; toolGroups = tools
        toolButtons = tools.enumerated().map { DayToggle($1.name, tag: $0, width: 160) }
        roleSelect = ThemedSelect(["None"] + roles.map(\.name), selected: (roles.firstIndex { $0.id == role } ?? -1) + 1)
        panel = EditorPanel(contentRect: NSRect(x: 0, y: 0, width: 540, height: 560), styleMask: [.titled], backing: .buffered, defer: false)
        super.init()
        panel.title = "New background agent"
        panel.onSubmit = { [weak self] in self?.submit() }; panel.onCancel = { [weak self] in self?.close() }
        start.onClick = { [weak self] in self?.submit() }
        let cancel = ModalButton("Cancel", height: 32); cancel.onClick = { [weak self] in self?.close() }
        folder.stringValue = path; folder.font = ThemeFont.mono(12); model.font = ThemeFont.mono(12)
        rules.setSpokenLabel("Use this project's rules")
        let taskFrame = BackgroundAskParts.textArea(task, label: "Task", height: 100)
        let choose = ModalButton("Choose…", icon: .folderOpen, height: 32, label: "Choose the folder")
        choose.onClick = { [weak self] in self?.chooseFolder() }
        let folderRow = Kit.hstack([FieldBox(folder), choose]); folderRow.distribution = .fill
        error.textColor = Theme.dynamic(.dangerText); error.isHidden = true
        error.widthAnchor.constraint(equalToConstant: 310).isActive = true
        let frame = ModalFrame.make(title: panel.title, footerLeft: BackgroundAskParts.fill([hint, error], spacing: 0), footerRight: [cancel, start], width: 540, height: min(672, max(420, room)))
        roleSelect.setAccessibilityLabel("Role"); roleSelect.onChange = { [weak self] _ in self?.showRole() }
        frame.add(frame.group("Role", roleSelect, helper: roleHelp))
        frame.add(frame.group("Name", FieldBox(name)))
        frame.add(frame.group("Task", taskFrame, helper: ThemedText.plainHelper("The agent sees only this text and the folder.")))
        frame.add(frame.group("Folder", folderRow))
        engine.setAccessibilityLabel("Agent"); piModel.setAccessibilityLabel("Pi model")
        engine.onChange = { [weak self] _ in self?.showEngine() }
        lowPlan.textColor = Theme.dynamic(.warningText)
        frame.add(frame.group("Runs with", engine, helper: BackgroundAskParts.fill([engineHelp, lowPlan], spacing: 4)))
        modelGroup = frame.group("Model", BackgroundAskParts.fill([claudeModel, piModel], spacing: 0)); frame.add(modelGroup)
        permission.setAccessibilityLabel("Permissions"); permission.onChange = { [weak self] _ in self?.pickedPermission() }
        permissionGroup = frame.group("Permissions", permission, helper: askHelp); frame.add(permissionGroup)
        if !toolButtons.isEmpty {
            let rows = stride(from: 0, to: toolButtons.count, by: 3).map { Kit.hstack(Array(toolButtons[$0..<min($0 + 3, toolButtons.count)]), spacing: 10) }
            let grid = NSStackView(views: rows); grid.orientation = .vertical; grid.alignment = .leading; grid.spacing = 8
            frame.add(frame.group("Muya tools it may use", grid, helper: toolHelp))
        }
        frame.add(ModalLayout.rowsBox([BackgroundAskParts.fill([ModalLayout.settingRow(title: "Use this project's rules", helper: "Loads the folder's CLAUDE.md. For Claude also its project settings, including tools it already allows and its hooks.", control: rules), rulesNote], spacing: 6)]))
        rules.onChange = { [weak self] _ in self?.showRulesNote() }
        piModel.onChange = { [weak self] _ in self?.showEngine() }
        panel.contentView = frame.root
        fillModels()
        showRole()
    }

    /// The name of the role that was filled in by itself, so that another role may replace it.
    private var filled = ""
    func showRole() {
        let was = engine.options.count == 3 ? BackgroundRole.engineIDs[engine.selected] : ""
        roleHelp.stringValue = role.map { $0.description + ($0.readsOnly ? " The folder is closed for writing." : "") } ?? "It gets only your task, with no ready-made instructions."
        toolHelp.stringValue = role?.readsOnly == true ? "This role gets only the tools that read." : "None are needed for work in the folder. They run outside the agent's sandbox."
        if name.stringValue == filled { filled = role?.name ?? ""; name.stringValue = filled }
        engine.options = role == nil ? ["Claude", "Pi"] : ["Automatic", "Claude", "Pi"]
        choose(engine: role == nil && was.isEmpty ? "claude" : was)
    }

    private var choices: [BackgroundAgentsLogic.PermissionChoice] { BackgroundAgentsLogic.permissions(engine: engineID) }
    /// What the user picked last; it survives a change of the engine, whose list may be another one.
    private var wantedPermission = "auto"
    private func pickedPermission() { wantedPermission = choices[permission.selected].id; showPermission() }
    /// Answers that came after the form was opened.
    func learned(piReady: Bool, piInstalled: Bool, config: AgentConfig?, usage: [String: BackgroundAgentsLogic.PlanUsage]) {
        self.piReady = piReady; self.piInstalled = piInstalled; self.config = config; self.usage = usage; fillModels(); showEngine()
    }

    /// The ChatGPT models, then the custom ones by provider name; one that cannot start says why and cannot be chosen.
    private func fillModels() {
        let was = piModelIDs.indices.contains(piModel.selected) ? piModelIDs[piModel.selected] : ""
        let custom = AgentConfigLogic.choices(config, piInstalled: piInstalled)
        let fallback = config?.customDefault == true ? "Default model (\(AgentConfigLogic.modelLabel(config!.piDefaultModel, config) ?? ""))" : Self.piDefault
        piModelIDs = [""] + chatModels + custom.map(\.id)
        piModel.titles = [fallback] + chatModels + custom.map(\.label)
        piModel.disabled = Set(custom.enumerated().filter { $0.element.unavailable != nil }.map { 1 + chatModels.count + $0.offset })
        piModel.selected = max(0, piModelIDs.firstIndex(of: was) ?? 0)
    }
    /// Whether the chosen Pi model is a custom one, by name or through the default.
    private var customModel: Bool {
        let id = piModelIDs.indices.contains(piModel.selected) ? piModelIDs[piModel.selected] : ""
        return id.hasPrefix("muya-") || (id.isEmpty && config?.customDefault == true)
    }
    private func showRulesNote() {
        rulesNote.isHidden = !(config?.claude.useUserSignIn == true && !isPi)
        rulesNote.textColor = Theme.dynamic(rules.isOn ? .warningText : .textFaint)
    }
    private func showPermission() { askHelp.stringValue = choices[permission.selected].helper }

    func showEngine() {
        claudeModel.isHidden = isPi; piModel.isHidden = !isPi
        modelGroup.isHidden = engineID.isEmpty; permissionGroup.isHidden = role?.readsOnly == true
        engineHelp.stringValue = engineID.isEmpty ? role?.automatic ?? "" : !isPi ? "Claude Code with the sign-in it already has."
            : customModel ? (piInstalled ? "Pi with a model of your own provider." : "Pi is not installed yet. Install it under Agents › Configuration first.")
            : piReady ? "Pi with OpenAI models, on your ChatGPT plan." : "Pi is not ready yet. Set it up under Agents › Configuration first."
        if permission.titles != choices.map(\.title) {
            permission.titles = choices.map(\.title)
            permission.selected = choices.firstIndex { $0.id == wantedPermission } ?? 0
        }
        showPermission()
        let plan = usage[isPi ? "chatgpt" : "claude"], low = !engineID.isEmpty && plan?.isLow == true && (!isPi || piReady && !customModel)
        showRulesNote()
        lowPlan.stringValue = low ? "This plan is almost used up, so the agent may stop before it is done. \(plan!.text)" : ""; lowPlan.isHidden = !low
        guard isPi, piReady, !askedModels else { return }
        askedModels = true
        center.store.call("background.pi.models") { [weak self] r in
            guard let self, case let .success(v) = r else { return }   // the default still works
            self.chatModels = BackgroundAgentsLogic.piModels(v); self.fillModels(); self.showEngine()   // keeps what was chosen meanwhile
        }
    }

    private func chooseFolder() {
        let p = NSOpenPanel()
        p.title = "Folder the agent works in"; p.canChooseDirectories = true; p.canChooseFiles = false; p.allowsMultipleSelection = false
        p.beginSheetModal(for: panel) { [weak self] r in if r == .OK, let u = p.url { self?.folder.stringValue = u.path } }
    }

    func present(on window: NSWindow) {
        parent = window
        scrim = ModalScrim(over: window) {}
        window.beginFittedSheet(panel)
        panel.makeFirstResponder(role == nil ? name : task)
    }

    func close() {
        scrim?.remove(); scrim = nil
        if let p = parent { p.endSheet(panel) } else { panel.close() }
        onDone?()
    }

    func submit() {
        guard !busy else { return }
        if let why = BackgroundAgentsLogic.formProblem(name: name.stringValue, folder: folder.stringValue, task: task.string) { report(why); return }
        busy = true; start.isEnabled = false; start.title = "Starting…"; report(nil)
        let cwd = (folder.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).expandingTildeInPath
        center.act("start", ["name": name.stringValue, "task": task.string, "cwd": cwd, "engine": engineID, "role": role?.id ?? "",
                             "model": engineID.isEmpty ? "" : !isPi ? model.stringValue : piModelIDs.indices.contains(piModel.selected) ? piModelIDs[piModel.selected] : "", "projectRules": rules.isOn, "tools": pickedTools, "permission": choices[permission.selected].id]) { [weak self] why in
            guard let self else { return }
            self.busy = false; self.start.isEnabled = true; self.start.title = "Start"
            if let why { self.report(why) } else { self.close() }
        }
    }
    private func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil; hint.isHidden = why != nil }
}
