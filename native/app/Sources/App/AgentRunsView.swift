// Running and History on the Agents page (docs/prd-agents-page.md): the tabs, the search, the list on the left and the details of one run on
// the right. Every run keeps its own details view, so a half-typed message and an open question stay what they were while another is shown.

import AppKit

final class AgentRunsView: NSView, NSTextFieldDelegate {
    /// Below this width the details open over the list.
    static let narrow: CGFloat = 760
    private let center: BackgroundCenter
    let running = RunTab("Running", icon: .activity), history = RunTab("History", icon: .history)
    let search = Kit.field("Search runs", label: "Search runs")
    let close = ModalButton("", icon: .close, iconOnly: true, label: "Close the details")
    private(set) var cards: [BackgroundAgentCard] = [], runCards: [CrewRunCard] = [], rows: [AgentRunRow] = []
    private(set) var tab = AgentRunsLogic.Tab.running, selected: String?
    /// The user chose the tab; until then it is the one that has something.
    private var tabIsChosen = false
    /// The user closed the details.
    private var closed = false
    /// The next new agent is one the user has just started: it opens.
    private var expecting: Set<String>?
    private var revealWhenListed: String?
    var onDetailsChange: (() -> Void)?
    var openAgentID: String? { selected.flatMap { $0.hasPrefix("agent:") ? String($0.dropFirst(6)) : nil } }
    var onAgain: ((BackgroundAgent) -> Void)?, onAgainCrew: ((CrewRun) -> Void)?

    private let box = ThemedBox(.card), listDoc = ModalDocView(), listStack = NSStackView(), detailsPane = NSView(), detailsHost = NSView(), pick = BackgroundAskParts.text("Choose a run to see its details.", ThemeFont.sans(12), .textFaint)
    private let rule = NSView(), empty = NSView(), emptyTitle = ThemedText.title(""), emptyHelp = BackgroundAskParts.text("", ThemeFont.sans(12), .textFaint)
    private var listScroll: PassScroll!
    private var items: [AgentRunsLogic.Item] = [], loaded = false
    private var isWide: Bool { bounds.width >= Self.narrow }
    var listIsHidden: Bool { listScroll.isHidden }
    var detailsAreHidden: Bool { detailsPane.isHidden }
    var emptyText: String { empty.isHidden ? "" : emptyTitle.stringValue }

    init(center: BackgroundCenter) {
        self.center = center
        super.init(frame: .zero)
        for (t, which) in [(running, AgentRunsLogic.Tab.running), (history, .history)] { t.onClick = { [weak self] in self?.choose(which) } }
        search.delegate = self
        let glass = GlyphView(.theme(.search), size: 14, token: .textFaint), field = FieldBox(search, width: 220)
        let find = Kit.hstack([glass, field], spacing: 8)
        let head = Kit.hstack([running, history, BackgroundAskParts.spacer(), find], spacing: 18)
        listStack.orientation = .vertical; listStack.spacing = 0; listStack.alignment = .leading
        listDoc.translatesAutoresizingMaskIntoConstraints = false
        Kit.pin(listStack, in: listDoc)
        listScroll = PassScroll(listDoc, label: "Runs")
        listDoc.widthAnchor.constraint(equalTo: listScroll.contentView.widthAnchor).isActive = true

        close.onClick = { [weak self] in self?.closeDetails() }; close.toolTip = "Close the details"
        let title = ThemedText.title("Run details"), bar = Kit.hstack([title, BackgroundAskParts.spacer(), close], spacing: 8), under = ModalRule()
        for v in [bar, under, detailsHost, pick] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; detailsPane.addSubview(v) }
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: detailsPane.topAnchor, constant: 8), bar.leadingAnchor.constraint(equalTo: detailsPane.leadingAnchor, constant: 16), bar.trailingAnchor.constraint(equalTo: detailsPane.trailingAnchor, constant: -10),
            under.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 8), under.leadingAnchor.constraint(equalTo: detailsPane.leadingAnchor), under.trailingAnchor.constraint(equalTo: detailsPane.trailingAnchor),
            detailsHost.topAnchor.constraint(equalTo: under.bottomAnchor), detailsHost.leadingAnchor.constraint(equalTo: detailsPane.leadingAnchor), detailsHost.trailingAnchor.constraint(equalTo: detailsPane.trailingAnchor), detailsHost.bottomAnchor.constraint(equalTo: detailsPane.bottomAnchor),
            pick.centerXAnchor.constraint(equalTo: detailsHost.centerXAnchor), pick.centerYAnchor.constraint(equalTo: detailsHost.centerYAnchor),
        ])
        emptyHelp.alignment = .center
        let ecol = Kit.vstack([GlyphView(.theme(.agentsRail), size: 22, token: .textFaint), emptyTitle, emptyHelp], spacing: 8, alignment: .centerX)
        ecol.translatesAutoresizingMaskIntoConstraints = false; empty.addSubview(ecol)
        NSLayoutConstraint.activate([ecol.centerXAnchor.constraint(equalTo: empty.centerXAnchor), ecol.centerYAnchor.constraint(equalTo: empty.centerYAnchor), ecol.widthAnchor.constraint(lessThanOrEqualTo: empty.widthAnchor, constant: -32)])
        rule.wantsLayer = true
        for v in [listScroll!, detailsPane, rule, empty] as [NSView] { box.addSubview(v) }

        for v in [head, box] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        NSLayoutConstraint.activate([
            head.topAnchor.constraint(equalTo: topAnchor), head.leadingAnchor.constraint(equalTo: leadingAnchor), head.trailingAnchor.constraint(equalTo: trailingAnchor),
            box.topAnchor.constraint(equalTo: head.bottomAnchor, constant: 10), box.leadingAnchor.constraint(equalTo: leadingAnchor), box.trailingAnchor.constraint(equalTo: trailingAnchor), box.bottomAnchor.constraint(equalTo: bottomAnchor),
            box.heightAnchor.constraint(greaterThanOrEqualToConstant: 440),
        ])
        arrange()
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }

    // MARK: What is shown

    func show(agents: [BackgroundAgent], runs: [CrewRun], crews: [Crew], problem: String?, loaded: Bool) {
        self.loaded = loaded && problem == nil
        let before = items.first { $0.id == selected }?.tab, known = Set(items.map(\.id))
        items = agents.map { .agent($0) } + runs.map { .crew($0) }
        keepCards(agents, runs, crews)
        if let old = expecting, let new = agents.first(where: { !old.contains($0.id) && $0.owner.isEmpty && $0.crew.isEmpty }), !known.contains("agent:" + new.id) { expecting = nil; open("agent:" + new.id) }
        // What the user looks at stays in front when it ends or goes on.
        if let now = items.first(where: { $0.id == selected })?.tab, let before, now != before { tab = now }
        if let reveal = revealWhenListed, self.loaded { revealWhenListed = nil; open(reveal) }
        if !tabIsChosen, selected == nil { tab = AgentRunsLogic.items(items, .running).isEmpty && !items.isEmpty ? .history : .running }
        relist()
    }
    /// The page was opened: a question must not wait behind another run.
    func surfaceQuestion() {
        let asking = items.filter { if case .agent = $0 { $0.asks } else { false } }
        guard let first = AgentRunsLogic.items(asking, .running).first, !asking.contains(where: { $0.id == selected }) else { return }
        open(first.id); relist()
    }
    /// Called before a start: the agent that comes next opens.
    func expectNew() { expecting = Set(center.agents.map(\.id)) }
    func expectNothing() { expecting = nil }

    func relabel() { cards.forEach { $0.relabel() }; relist() }

    private func keepCards(_ agents: [BackgroundAgent], _ runs: [CrewRun], _ crews: [Crew]) {
        for c in cards where !agents.contains(where: { $0.id == c.agent.id }) { c.removeFromSuperview() }
        cards = agents.map { a in
            if let c = cards.first(where: { $0.agent.id == a.id }) { c.update(a); return c }
            let c = BackgroundAgentCard(a, center: center); c.onAgain = { [weak self] in self?.onAgain?($0) }; return c
        }
        for c in runCards where !runs.contains(where: { $0.id == c.run.id }) { c.removeFromSuperview() }
        runCards = runs.map { r in
            let c = runCards.first { $0.run.id == r.id } ?? CrewRunCard(r, center: center)
            c.onAgain = { [weak self] in self?.onAgainCrew?($0) }
            c.update(r); c.crewExists = crews.contains { $0.name == r.crew }
            return c
        }
    }

    private func engine(_ i: AgentRunsLogic.Item) -> String { if case let .agent(a) = i { AgentConfigLogic.engineLabel(a, center.config) } else { "" } }
    private func relist() {
        let listed = AgentRunsLogic.items(items, tab).filter { AgentRunsLogic.matches($0, search.stringValue, engine: engine($0)) }
        for (t, which) in [(running, AgentRunsLogic.Tab.running), (history, .history)] {
            let mine = items.filter { $0.tab == which }
            t.count = mine.count; t.calls = mine.contains(where: \.asks); t.isOn = tab == which
        }
        let old = rows
        rows = listed.map { i in
            let r = old.first { $0.item.id == i.id } ?? newRow(i)
            r.show(i, engine: engine(i)); return r
        }
        if rows.map(ObjectIdentifier.init) != listStack.arrangedSubviews.map(ObjectIdentifier.init) {
            let focus = rows.first { $0 === window?.firstResponder }
            for r in listStack.arrangedSubviews { listStack.removeArrangedSubview(r); r.removeFromSuperview() }
            for r in rows { listStack.addArrangedSubview(r); r.widthAnchor.constraint(equalTo: listStack.widthAnchor).isActive = true }
            if let focus { window?.makeFirstResponder(focus) }
        }
        let next = AgentRunsLogic.selection(selected, all: items, listed: listed, closed: closed, wide: isWide && loaded)
        if selected != nil, next == nil { closed = true }
        if next != selected { selected = next }
        showSelected()
    }
    private func newRow(_ i: AgentRunsLogic.Item) -> AgentRunRow {
        let r = AgentRunRow(i), id = i.id
        r.translatesAutoresizingMaskIntoConstraints = false; r.heightAnchor.constraint(equalToConstant: AgentRunRow.height).isActive = true
        r.onPick = { [weak self] in self?.pick(id) }
        r.unlock.onClick = { [weak self] in self?.center.requests.unlockStore?() }
        r.onMove = { [weak self] by in
            guard let self, let n = self.rows.firstIndex(where: { $0.item.id == id }), self.rows.indices.contains(n + by) else { return }
            let to = self.rows[n + by]; self.window?.makeFirstResponder(to); to.scrollToVisible(to.bounds)
            if self.isWide { self.pick(to.item.id) }
        }
        return r
    }

    private func showSelected() {
        for r in rows { r.isOn = r.item.id == selected }
        let card: NSView? = cards.first { "agent:" + $0.agent.id == selected } ?? runCards.first { "crew:" + $0.run.id == selected }
        for c in cards { c.setOpen(c === card) }
        if detailsHost.subviews.first !== card {
            detailsHost.subviews.forEach { $0.removeFromSuperview() }
            if let card { Kit.pin(card, in: detailsHost) }
        }
        pick.isHidden = card != nil; close.isHidden = card == nil
        arrange()
        onDetailsChange?()
    }

    private func arrange() {
        let none = rows.isEmpty, nothing = none && selected == nil, wide = isWide
        // Beside open details an empty list still says why it is empty.
        empty.isHidden = !(none && loaded && (nothing || wide))
        if none {
            let searching = !search.stringValue.trimmingCharacters(in: .whitespaces).isEmpty
            emptyTitle.stringValue = searching ? "No run matches" : items.isEmpty ? "No background agents yet" : tab == .running ? "Nothing is running" : "No history yet"
            emptyHelp.stringValue = searching ? "Try another word, or look in the other tab." : items.isEmpty ? "Start an agent or a crew here, or ask an agent to hand work to one." : tab == .running ? "What ended is under History." : "Runs that ended are listed here."
        }
        listScroll.isHidden = none || (!wide && selected != nil)
        detailsPane.isHidden = nothing || (!wide && selected == nil)
        rule.isHidden = nothing || !wide
        needsLayout = true
    }
    override func layout() {
        super.layout()
        let b = box.bounds.insetBy(dx: 1, dy: 1), left = (b.width * 0.46).rounded()
        empty.frame = isWide && !detailsPane.isHidden ? NSRect(x: b.minX, y: b.minY, width: left, height: b.height) : b
        if isWide {
            listScroll.frame = NSRect(x: b.minX, y: b.minY, width: left, height: b.height)
            rule.frame = NSRect(x: b.minX + left, y: b.minY, width: 1, height: b.height)
            detailsPane.frame = NSRect(x: b.minX + left + 1, y: b.minY, width: b.width - left - 1, height: b.height)
        } else { listScroll.frame = b; detailsPane.frame = b }
        effectiveAppearance.performAsCurrentDrawingAppearance { rule.layer?.backgroundColor = Theme.dynamic(.border).cgColor }
    }
    private var wasWide: Bool?
    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        guard newSize.width > 0, wasWide != isWide else { return }
        wasWide = isWide; DispatchQueue.main.async { [weak self] in self?.relist() }   // not from within a layout pass
    }
    override func viewDidChangeEffectiveAppearance() { needsLayout = true }

    // MARK: What the user does

    private func open(_ id: String) {
        guard let i = items.first(where: { $0.id == id }) else { return }
        closed = false; selected = id; tab = i.tab
    }
    func pick(_ id: String) { closed = false; selected = id; showSelected() }
    func closeDetails() { closed = true; selected = nil; showSelected() }
    private func choose(_ t: AgentRunsLogic.Tab) {
        tabIsChosen = true
        guard t != tab else { return }
        tab = t; closed = false; selected = nil
        relist()
    }
    /// Debug commands and "Review" open a run by what it is, wherever it is listed.
    func reveal(_ id: String, whenListed: Bool = false) {
        if whenListed && !loaded { revealWhenListed = id; return }
        open(id); relist()
    }
    func controlTextDidChange(_ obj: Notification) { if selected != nil, !isWide { selected = nil }; relist() }
}
