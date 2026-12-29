// The Agents page (docs/prd-background-agents.md, P3): the connections background work uses, and every agent that runs without a terminal, with
// its last answer, its permission questions, a message field and Stop / Close. The daemon owns the agents; this page only shows and asks.

import AppKit

final class BackgroundAgentsPage: PageView {
    unowned let store: Store
    private var center: BackgroundCenter { store.background }
    private let board = NSStackView()
    private let title = NSTextField(labelWithString: "Agents"), message = ThemedText.plainHelper("")
    private let claudePill = ThemedPill("Checking…", fg: Theme.dynamic(.textMuted), bg: Theme.dynamic(.bgControl))
    private let claudeHelper = ThemedText.plainHelper("Asking Claude Code about its sign-in.")
    let claudeUsage = BackgroundUsageLine()
    private var usage: [String: BackgroundAgentsLogic.PlanUsage] = [:]
    private var claudeTone: BackgroundAgentsLogic.Connection.Tone?
    private let recheck = ModalButton("Check again", label: "Check the Claude sign-in again")
    let claudeStep = ModalButton("Sign in to Claude", style: .primary)
    private(set) var claudeNext: BackgroundAgentsLogic.Step?
    let piRow = BackgroundPiRow()
    /// Whether the Configuration view is shown.
    private(set) var isConfig = false
    let configButton = ModalButton("Configuration", icon: .sliders, height: 32)
    private(set) var configView: AgentConfigView!
    private let agentsView = NSStackView()
    private let hint = ThemedText.plainHelper(""), hintLink = ModalButton("Open Configuration")
    private var hintRow = NSStackView()
    let toolQuestion = ToolDefaultsQuestion()
    private var connectionWords: (status: String, helper: String, tone: BackgroundAgentsLogic.Connection.Tone) = ("Checking…", "Asking Claude Code about its sign-in.", .unknown)
    private var newButton = ModalButton("")
    var hintText: String { hintRow.isHidden ? "" : hint.stringValue }
    private(set) var runsView: AgentRunsView!
    var cards: [BackgroundAgentCard] { runsView.cards }
    var runCards: [CrewRunCard] { runsView.runCards }
    /// Crews or ready-made agents.
    let kindSwitch = ThemedSegmented(options: ["Crews", "Ready-made agents"])
    private let rolesGrid = TileGrid(), crewsGrid = TileGrid()
    private(set) var roles: [BackgroundRole] = []
    private var toolGroups: [BackgroundToolGroup] = []
    private(set) var roleRows: [BackgroundRoleRow] = []
    private(set) var roleForm: BackgroundRoleForm?
    private(set) var form: BackgroundAgentForm?
    private(set) var crewRows: [CrewRow] = []
    /// The page is as high as the window, so that the list and the details use the room.
    private var fillWindow: NSLayoutConstraint!
    private(set) var crewForm: CrewForm?
    let newCrew = ModalButton("New crew", icon: .plus)
    private var shown = false
    var claudeStatus: String { "\(claudePill.text)|\(claudeHelper.stringValue)" }
    private(set) var summaryText = ""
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
        title.font = ThemeFont.sans(22, .bold); title.textColor = Theme.dynamic(.text)
        let new = ModalButton("New agent", style: .primary, icon: .plus, height: 32, label: "Start a background agent")
        new.onClick = { [weak self] in self?.openForm() }
        newButton = new
        new.toolTip = "Works in the background, without a terminal. It works without asking, unless you choose otherwise."
        configButton.onClick = { [weak self] in guard let self else { return }; self.showView(self.isConfig ? 0 : 1) }
        let head = Kit.hstack([title, BackgroundAskParts.spacer(), configButton, new], spacing: 10)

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
        runsView = AgentRunsView(center: center)
        runsView.onAgain = { [weak self] a in
            guard let self, AgentRunsLogic.canRunAgain(a) else { return }
            if AgentRunsLogic.roleIsGone(a, roles: self.roles) {
                self.message.stringValue = "\(a.name) had a role that Muya does not find now, so it cannot run again within the same limits. Start a new agent instead."
                self.message.isHidden = false; return
            }
            self.openForm(role: a.role, again: a)
        }
        runsView.onAgainCrew = { [weak self] r in
            guard let self, let c = self.center.crews.first(where: { $0.name == r.crew }), AgentRunsLogic.canRunAgain(r, crewExists: true) else { return }
            self.openCrew(.start(c), folder: r.cwd, goal: r.goal)
        }

        configView = AgentConfigView(store: store, claude: row, pi: piRow)
        configView.onClaudeSignIn = { [weak self] in self?.checkConnections() }
        hintLink.onClick = { [weak self] in self?.showView(1) }
        hint.textColor = Theme.dynamic(.warningText); hint.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        hintLink.setContentHuggingPriority(.required, for: .horizontal); hintLink.setContentCompressionResistancePriority(.required, for: .horizontal)
        hintRow = Kit.hstack([hint, hintLink], spacing: 12); hintRow.distribution = .fill
        hintRow.isHidden = true

        for s in [board, agentsView] { s.orientation = .vertical; s.spacing = 10; s.alignment = .leading }
        newCrew.onClick = { [weak self] in self?.openCrew(.write(changing: nil)) }
        newCrew.toolTip = "Describe a crew in your own words, and Claude writes it. Claude, Codex and OpenCode in your terminals can write and start crews too."
        kindSwitch.toolTip = "A crew takes a goal and works through it step by step until it is checked and done. A ready-made agent does one task."
        kindSwitch.setAccessibilityLabel("Crews or ready-made agents")
        kindSwitch.drawIcon = { i, ctx, color in (i == 0 ? GlyphIcon.crew : .theme(.agentsRail)).draw(in: ctx, size: 14, color: color) }
        kindSwitch.onChange = { [weak self] i in self?.showKind(i) }
        kindSwitch.setContentHuggingPriority(.required, for: .horizontal)
        let kinds = Kit.hstack([kindSwitch, BackgroundAskParts.spacer(), newCrew], spacing: 8)
        func fill(_ stack: NSStackView, _ views: [NSView]) {
            for v in views {
                v.translatesAutoresizingMaskIntoConstraints = false
                stack.addArrangedSubview(v)
                v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            }
        }
        toolQuestion.onSave = { [weak self] tools in
            self?.center.configure("defaultTools", ["tools": tools]) { [weak self] _, e in self?.toolQuestion.report(e?.sentence) }
        }
        toolQuestion.onChoose = { [weak self] in self?.showView(1); self?.configView.revealToolDefaults() }
        fill(agentsView, [toolQuestion, hintRow, kinds, crewsGrid, rolesGrid, message, runsView])
        agentsView.setCustomSpacing(16, after: toolQuestion)
        for v in [kinds, crewsGrid, rolesGrid] as [NSView] { agentsView.setCustomSpacing(v === kinds ? 12 : 18, after: v) }
        agentsView.setCustomSpacing(16, after: hintRow)
        rolesGrid.isHidden = true
        fill(board, [head, agentsView, configView])
        board.setCustomSpacing(18, after: head)
        configView.isHidden = true
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        Kit.pin(board, in: doc, insets: NSEdgeInsets(top: 24, left: 24, bottom: 24, right: 24))
        let scroll = Kit.scroll(doc, label: "Background agents"); scroll.scrollerStyle = .overlay
        Kit.pin(scroll, in: content)
        doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor).isActive = true
        fillWindow = doc.heightAnchor.constraint(greaterThanOrEqualTo: scroll.contentView.heightAnchor); fillWindow.isActive = true
    }

    override func didShow() { shown = true; center.load(); checkConnections(); center.loadConfig(); refresh(); runsView.surfaceQuestion() }

    func showKind(_ i: Int) { kindSwitch.selected = i; crewsGrid.isHidden = i != 0; rolesGrid.isHidden = i == 0; newCrew.isHidden = i != 0 }

    /// A click on a proposal's notification: the Configuration view, at its row.
    func showProposal(_ id: String, review: Bool = false) {
        showView(1)
        configView.reveal(id)
        if review { configView.reviewProposal(id) }
    }

    func showView(_ i: Int) {
        isConfig = i == 1; fillWindow.isActive = i == 0
        title.stringValue = i == 0 ? "Agents" : "Configuration"
        configButton.title = i == 0 ? "Configuration" : "Back to agents"; configButton.icon = i == 0 ? .sliders : .chevronLeft
        configButton.setAccessibilityLabel(configButton.title)
        agentsView.isHidden = i != 0; configView.isHidden = i == 0; newButton.isHidden = i != 0
        if i == 1 { configView.show(); center.loadConfig() }
        runsView.onDetailsChange?()
    }

    @objc private func configChanged() {
        configView.show()
        toolQuestion.show(center.config)
        showClaude()
        roleRows.forEach { $0.show(center.config) }
        runsView.relabel()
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

    private static let tints: [Theme.Token] = [.accent, .success, .agentClaude, .agentOpencode]
    private func refresh() {
        refreshCrews()
        let agents = CrewsLogic.shown(center.agents)
        message.stringValue = center.problem.map { "Could not read the agents: \($0)" } ?? ""
        message.isHidden = center.problem == nil
        loadRoles()
        showHint()
        // An agent with a custom model is named after its provider.
        if center.config == nil && agents.contains(where: { $0.model.hasPrefix("muya-") }) { center.loadConfig() }
        summaryText = BackgroundAgentsLogic.summary(agents)
        runsView.running.toolTip = summaryText.isEmpty ? nil : summaryText; runsView.history.toolTip = runsView.running.toolTip
        runsView.show(agents: agents, runs: center.runs, crews: center.crews, problem: center.problem, loaded: center.loaded)
    }

    private func refreshCrews() {
        guard center.crews != crewRows.map(\.crew) else { return }
        crewRows = center.crews.enumerated().map { i, c in
            CrewRow(c, tint: Self.tints[i % Self.tints.count], onStart: { [weak self] in self?.openCrew(.start(c)) }, onChange: { [weak self] in self?.openCrew(.write(changing: c)) }, onDelete: { [weak self] in self?.delete(c) })
        }
        crewsGrid.tiles = crewRows
    }
    func openCrew(_ kind: CrewForm.Kind, folder: String? = nil, goal: String = "") {
        guard form == nil, roleForm == nil, crewForm == nil, let window else { return }
        let f = CrewForm(kind, center: center, folder: folder ?? store.workFolder ?? "", goal: goal, room: window.contentLayoutRect.height)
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
            self.roleRows = next.enumerated().map { i, r in BackgroundRoleRow(r, tint: Self.tints[i % Self.tints.count], onStart: { [weak self] in self?.openForm(role: r.id) }, onEdit: { [weak self] in self?.edit(r) }) }
            self.rolesGrid.tiles = self.roleRows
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

    func openForm(role: String = "", again: BackgroundAgent? = nil) {
        guard form == nil, roleForm == nil, crewForm == nil, let window else { return }
        let f = BackgroundAgentForm(center: center, roles: roles, tools: toolGroups, role: role, piReady: piRow.state?.row.tone == .good, piInstalled: piInstalled, config: center.config, usage: usage, folder: again?.cwd ?? store.workFolder ?? "", again: again, room: window.contentLayoutRect.height)
        f.onDone = { [weak self] in self?.form = nil }
        f.onStart = { [weak self] in self?.runsView.expectNew() }; f.onRefused = { [weak self] in self?.runsView.expectNothing() }
        form = f
        f.present(on: window)
        center.loadConfig()
    }
}

/// The details of one agent: its answer, its questions, a message field and what can be done with it.
final class BackgroundAgentCard: RunDetails, NSTextFieldDelegate {
    enum Tone { case good, busy, bad, quiet, working }
    private(set) var agent: BackgroundAgent
    private let center: BackgroundCenter
    private let name = ThemedText.plainHelper("")
    private let pill = ThemedPill("", fg: .clear)
    private let note = ThemedText.plainHelper(""), problem = ThemedText.plainHelper(""), error = ThemedText.plainHelper(""), result = ThemedText.plainHelper("")
    let factsView = FactsView(), usage = TokenUsageView()
    private let taskHost = NSStackView()
    private var taskShown = ""
    /// The reply in full, only while the details are open: a box with its own scrolling, and Copy.
    private let replyHost = NSStackView()
    let copy = ModalButton("Copy")
    let unlock = ModalButton("Unlock")
    private var replyBox: NSView?, boxText = "", full: String?, fullKey = ""
    static var pasteboard = NSPasteboard.general
    var onAgain: ((BackgroundAgent) -> Void)?
    private let asksHost: RequestsList
    private let composer = NSStackView()
    let field = Kit.field("", label: "Message")
    let send = ModalButton("Send", style: .primary, height: 32), stop = ModalButton("Stop", height: 32), close = ModalButton("Close", height: 32)
    let remove = ModalButton("", style: .danger, icon: .trash, height: 32, iconOnly: true, label: "Remove"), again = ModalButton("Run again", icon: .again, height: 32)
    private let whyNot = BackgroundAskParts.text("", ThemeFont.sans(12), .textFaint)
    func askCard(_ ask: BackgroundAsk) -> RequestCard? { asksHost.card(RequestLogic.ask(ask).id) }
    #if MUYA_TEST_HOOKS
    var toolCard: RequestCard? { agent.toolRequest.flatMap { asksHost.card(RequestLogic.tools($0).id) } }
    #endif
    private(set) var isOpened = false
    static let replyLimit: CGFloat = 240

    init(_ a: BackgroundAgent, center: BackgroundCenter) {
        agent = a; self.center = center
        asksHost = RequestsList(center: center.requests, place: .agent(a.id))
        super.init(frame: .zero)
        problem.textColor = Theme.dynamic(.dangerText); error.textColor = Theme.dynamic(.dangerText); error.isHidden = true; note.textColor = Theme.dynamic(.warningText)
        for l in [note, problem, error] { l.isSelectable = true; l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); Self.cut(l, lines: 8) }
        for s in [replyHost, taskHost] { s.orientation = .vertical; s.alignment = .leading; s.spacing = 6 }
        copy.setAccessibilityLabel("Copy the reply of \(a.name)")
        copy.onClick = { [weak self] in guard let self else { return }; Self.pasteboard.clearContents(); Self.pasteboard.setString(self.boxText, forType: .string) }
        field.delegate = self; field.target = self; field.action = #selector(submit)
        send.onClick = { [weak self] in self?.submit() }
        unlock.onClick = { [weak self] in self?.center.requests.unlockStore?() }
        stop.onClick = { [weak self] in self?.act("stop") }; close.onClick = { [weak self] in self?.act("close") }; remove.onClick = { [weak self] in self?.act("remove") }
        again.onClick = { [weak self] in guard let self else { return }; self.onAgain?(self.agent) }
        stop.toolTip = "Ends what it is doing now. The agent stays open."
        close.toolTip = "Ends the agent. The conversation is kept, and a message reopens it."
        remove.toolTip = "Takes the agent off this list."
        again.toolTip = "Opens the form with these settings, for a new agent."
        composer.orientation = .horizontal; composer.spacing = 8; composer.distribution = .fill
        composer.addArrangedSubview(FieldBox(field)); composer.addArrangedSubview(send)
        send.setContentHuggingPriority(.required, for: .horizontal)
        // A question comes first: it must not hide below the rest.
        compose(body: [RunDetails.head(a.engine == "claude" ? .claude : a.engine == "pi" ? .pi : .role, name, [pill]), asksHost, problem, note, error, result, replyHost, factsView, usage, taskHost],
                bar: [whyNot, composer, RunDetails.buttons(remove, [unlock, stop, close, again])], label: "Background agent \(a.name)")
        show()
    }
    required init?(coder: NSCoder) { fatalError() }

    func update(_ a: BackgroundAgent) { if a != agent { agent = a; show() } }
    func relabel() { factsView.show(AgentRunsLogic.facts(agent, engine: engineText)) }
    var engineText: String { AgentConfigLogic.engineLabel(agent, center.config) }

    static func paint(_ pill: ThemedPill, _ text: String, _ tone: Tone) {
        let (fg, bg): (Theme.Token, Theme.Token) = switch tone {
        case .good: (.successText, .successBg); case .busy: (.warningText, .warningBg); case .bad: (.dangerText, .dangerPillBg); case .quiet: (.textMuted, .bgControl); case .working: (.accent, .bgSelected)
        }
        pill.text = text; pill.fg = Theme.dynamic(fg); pill.bg = Theme.dynamic(bg); pill.dot = Theme.dynamic(fg)
        pill.setAccessibilityLabel("State: \(text)")
    }

    var taskText: String { taskHost.isHidden ? "" : taskShown }
    var resultText: String { result.isHidden ? "" : result.stringValue }
    var whyNotText: String { whyNot.isHidden ? "" : whyNot.stringValue }
    var replyBoxHeight: CGFloat { replyHost.isHidden ? 0 : replyBox?.frame.height ?? 0 }
    var replyBoxLength: Int { replyHost.isHidden ? 0 : boxText.unicodeScalars.count }
    var replyIsSelectable: Bool { replyBox.map { Self.selectable($0) } ?? false }
    private static func selectable(_ v: NSView) -> Bool { (v as? NSTextField)?.isSelectable == true || v.subviews.contains(where: selectable) }

    /// At most `lines` lines, hard breaks included: a truncating line break mode would not wrap and would ignore the limit.
    private static func cut(_ l: NSTextField, lines: Int) {
        l.cell?.wraps = true; l.lineBreakMode = .byWordWrapping; l.maximumNumberOfLines = lines; l.cell?.truncatesLastVisibleLine = true
    }

    func setOpen(_ open: Bool) {
        guard open != isOpened else { return }
        isOpened = open
        if !open { full = nil; fullKey = "" }
        show()
    }

    /// Fetched when the details open, and again when the agent says something new while they are.
    private func fetchReply() {
        let key = "\(agent.replyLength)|\(agent.changedMs)"
        guard isOpened, agent.replyIsCut, key != fullKey else { return }
        fullKey = key
        center.readReply(agent.id) { [weak self] text in
            guard let self, self.fullKey == key else { return }
            if let text { self.full = text; self.showReply() } else { self.fullKey = "" }
        }
    }
    private static func refill(_ host: NSStackView, _ views: [NSView]) {
        host.arrangedSubviews.forEach { host.removeArrangedSubview($0); $0.removeFromSuperview() }
        for v in views { v.translatesAutoresizingMaskIntoConstraints = false; host.addArrangedSubview(v); v.widthAnchor.constraint(equalTo: host.widthAnchor).isActive = true }
    }
    private func showReply() {
        let text = !isOpened || agent.body.isEmpty || agent.lastReply.isEmpty ? "" : agent.replyIsCut ? full ?? agent.body : agent.body
        replyHost.isHidden = text.isEmpty
        copy.isEnabled = !agent.replyIsCut || full != nil
        guard text != boxText else { return }
        boxText = text; replyBox = nil
        guard !text.isEmpty else { return Self.refill(replyHost, []) }
        let box = BackgroundAskParts.box(text, limit: Self.replyLimit, label: "Reply of \(agent.name)")
        replyBox = box
        Self.refill(replyHost, [Kit.hstack([RunDetails.label("Answer"), BackgroundAskParts.spacer(), copy]), box])
    }
    private func showTask() {
        taskHost.isHidden = agent.task.isEmpty
        guard agent.task != taskShown else { return }
        taskShown = agent.task
        Self.refill(taskHost, taskShown.isEmpty ? [] : [RunDetails.label("Task"), BackgroundAskParts.box(taskShown, limit: 120, label: "Task of \(agent.name)")])
    }

    private func show() {
        let a = agent
        name.stringValue = a.name; relabel()
        Self.paint(pill, a.stateLabel, a.problem != nil ? .bad : a.state == .idle ? .good : a.state == .closed ? .quiet : a.state == .waiting ? .busy : .working)
        usage.show(.init(read: a.read, cached: a.cached, written: a.written))
        note.stringValue = a.hint ?? ""; note.isHidden = a.hint == nil
        problem.stringValue = a.problem ?? ""; problem.isHidden = a.problem == nil; problem.toolTip = a.problem
        result.stringValue = a.resultLine ?? ""; result.isHidden = a.resultLine == nil
        fetchReply(); showReply(); showTask()
        unlock.isHidden = a.storeWaitSinceMs == nil
        stop.isHidden = !a.canStop; close.isHidden = !a.isOpen; remove.isHidden = a.isOpen
        again.isHidden = !AgentRunsLogic.canRunAgain(a)
        whyNot.stringValue = AgentRunsLogic.whyNotAgain(a) ?? ""; whyNot.isHidden = whyNot.stringValue.isEmpty
        field.placeholderAttributedString = NSAttributedString(string: a.sendHint, attributes: [.font: ThemeFont.sans(13), .foregroundColor: Theme.dynamic(.textFaint)])
        send.isEnabled = !field.stringValue.isEmpty && !sending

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
    /// The run that is run again, and whether the operator changed a tick: the defaults then stay away.
    private let earlier: BackgroundAgent?
    private var toolsTouched = false
    #if MUYA_TEST_HOOKS
    /// The `tools` of the last start; the form is gone by the time a check reads it.
    static var debugSentTools: [String]?
    #endif
    private var handed: Bool { earlier.map { $0.limited || !$0.secrets.isEmpty } ?? false }
    /// From the run before, without a button here.
    private var otherTools: [String] = []
    var pickedTools: [String] { toolButtons.filter { $0.state == .on }.map { toolGroups[$0.tag].id } + otherTools }
    var toolHelpText: String { toolHelp.stringValue }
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
    var onDone: (() -> Void)?, onStart: (() -> Void)?, onRefused: (() -> Void)?
    private weak var parent: NSWindow?
    private var scrim: ModalScrim?
    private var busy = false
    private let taskHelp = ThemedText.plainHelper("The agent sees only this text and the folder.")
    var taskHelpText: String { taskHelp.stringValue }

    /// `again`: the settings of that agent, for a new one.
    init(center: BackgroundCenter, roles: [BackgroundRole], tools: [BackgroundToolGroup], role: String, piReady: Bool, piInstalled: Bool, config: AgentConfig?, usage: [String: BackgroundAgentsLogic.PlanUsage], folder path: String, again: BackgroundAgent? = nil, room: CGFloat) {
        self.center = center; self.piReady = piReady; self.piInstalled = piInstalled; self.config = config; self.usage = usage; self.roles = roles; toolGroups = tools
        toolButtons = tools.enumerated().map { DayToggle($1.name, tag: $0, width: 160) }
        earlier = again
        roleSelect = ThemedSelect(["None"] + roles.map(\.name), selected: (roles.firstIndex { $0.id == role } ?? -1) + 1)
        panel = EditorPanel(contentRect: NSRect(x: 0, y: 0, width: 540, height: 560), styleMask: [.titled], backing: .buffered, defer: false)
        super.init()
        for b in toolButtons { b.target = self; b.action = #selector(toolPicked) }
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
        roleSelect.setAccessibilityLabel("Role"); roleSelect.onChange = { [weak self] _ in self?.otherTools = []; self?.showRole() }
        frame.add(frame.group("Role", roleSelect, helper: roleHelp))
        frame.add(frame.group("Name", FieldBox(name)))
        frame.add(frame.group("Task", taskFrame, helper: taskHelp))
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
        if let again { fill(again) }
        showDefaults()
    }

    private func fill(_ a: BackgroundAgent) {
        name.stringValue = a.name; task.string = a.task; rules.isOn = a.projectRules
        if let n = AgentRunsLogic.taskNote(a.task) { taskHelp.stringValue = n; taskHelp.textColor = Theme.dynamic(.warningText) }
        otherTools = AgentRunsLogic.otherTools(a.tools, groups: toolGroups.map(\.id)); showToolHelp()
        if !a.permission.isEmpty { wantedPermission = a.permission }
        choose(engine: a.engine)
        if isPi { fillModels(keep: a.model) } else { model.stringValue = a.model }
        permission.selected = choices.firstIndex { $0.id == wantedPermission } ?? 0
        showEngine()
    }

    @objc private func toolPicked() { toolsTouched = true }
    /// The ticks as they will be sent; the configuration may arrive after the form is open.
    private func showDefaults() {
        let on = AgentToolDefaults.initial(config?.defaultTools, handed: handed, again: earlier?.tools)
        for b in toolButtons {
            let group = toolGroups[b.tag]
            b.title = AgentToolDefaults.tickTitle(group.name, id: group.id, defaults: config?.defaultTools)
            b.setAccessibilityLabel(b.title)
            if !toolsTouched { b.state = on.contains(group.id) ? .on : .off }
        }
        showToolHelp()
    }

    /// The name of the role that was filled in by itself, so that another role may replace it.
    private var filled = ""
    func showRole() {
        let was = engine.options.count == 3 ? BackgroundRole.engineIDs[engine.selected] : ""
        roleHelp.stringValue = role.map { $0.description + ($0.readsOnly ? " The folder is closed for writing." : "") } ?? "It gets only your task, with no ready-made instructions."
        showToolHelp()
        if name.stringValue == filled { filled = role?.name ?? ""; name.stringValue = filled }
        engine.options = role == nil ? ["Claude", "Pi"] : ["Automatic", "Claude", "Pi"]
        choose(engine: role == nil && was.isEmpty ? "claude" : was)
    }

    private func showToolHelp() {
        let usual = role?.readsOnly == true ? "This role gets only the tools that read." : "None are needed for work in the folder. They run outside the agent's sandbox."
        toolHelp.stringValue = [usual, handed ? AgentToolDefaults.handedNote : nil, AgentRunsLogic.otherToolsNote(otherTools)].compactMap { $0 }.joined(separator: " ")
    }

    private var choices: [BackgroundAgentsLogic.PermissionChoice] { BackgroundAgentsLogic.permissions(engine: engineID) }
    /// What the user picked last; it survives a change of the engine, whose list may be another one.
    private var wantedPermission = "auto"
    private func pickedPermission() { wantedPermission = choices[permission.selected].id; showPermission() }
    /// Answers that came after the form was opened.
    func learned(piReady: Bool, piInstalled: Bool, config: AgentConfig?, usage: [String: BackgroundAgentsLogic.PlanUsage]) {
        self.piReady = piReady; self.piInstalled = piInstalled; self.config = config; self.usage = usage; fillModels(); showDefaults(); showEngine()
    }

    /// The ChatGPT models, then the custom ones by provider name; one that cannot start says why and cannot be chosen.
    private func fillModels(keep: String? = nil) {
        let was = keep ?? (piModelIDs.indices.contains(piModel.selected) ? piModelIDs[piModel.selected] : "")
        let custom = AgentConfigLogic.choices(config, piInstalled: piInstalled)
        let fallback = config?.customDefault == true ? "Default model (\(AgentConfigLogic.modelLabel(config!.piDefaultModel, config) ?? ""))" : Self.piDefault
        piModelIDs = [""] + chatModels + custom.map(\.id)
        piModel.titles = [fallback] + chatModels + custom.map(\.label)
        piModel.disabled = Set(custom.enumerated().filter { $0.element.unavailable != nil }.map { 1 + chatModels.count + $0.offset })
        // The model of the run before, while the lists that name it are not here yet, or no longer do.
        if !piModelIDs.contains(was) { piModelIDs.append(was); piModel.titles.append(AgentConfigLogic.modelLabel(was, config) ?? was) }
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
        panel.makeFirstResponder(role == nil && name.stringValue.isEmpty ? name : task)
    }

    func close() {
        scrim?.remove(); scrim = nil
        if let p = parent { p.endSheet(panel) } else { panel.close() }
        onDone?()
    }

    func submit() {
        guard !busy else { return }
        if let why = BackgroundAgentsLogic.formProblem(name: name.stringValue, folder: folder.stringValue, task: task.string) { report(why); return }
        busy = true; start.isEnabled = false; start.title = "Starting…"; report(nil); onStart?()
        let cwd = (folder.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).expandingTildeInPath
        #if MUYA_TEST_HOOKS
        Self.debugSentTools = pickedTools
        #endif
        center.act("start", ["name": name.stringValue, "task": task.string, "cwd": cwd, "engine": engineID, "role": role?.id ?? "",
                             "model": engineID.isEmpty ? "" : !isPi ? model.stringValue : piModelIDs.indices.contains(piModel.selected) ? piModelIDs[piModel.selected] : "", "projectRules": rules.isOn, "tools": pickedTools, "permission": choices[permission.selected].id]) { [weak self] why in
            guard let self else { return }
            self.busy = false; self.start.isEnabled = true; self.start.title = "Start"
            if let why { self.onRefused?(); self.report(why) } else { self.close() }
        }
    }
    private func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil; hint.isHidden = why != nil }
}
