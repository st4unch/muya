// Sessions view: the past Claude, Codex and opencode sessions (muyad: `sessions.history`), as one list or one block per project,
// filters (agent, recency), pins, rename (`sessions.rename`), content search that runs in the daemon and can be cancelled
// (`sessions.search`), resume in a new terminal, export to Markdown (`sessions.export`). docs/prd-sessions-polish.md.

import AppKit

private final class SessionNode: NSObject {
    let section: SessionsLogic.Section?
    let collapsed: Bool
    let entry: HistoryEntry?
    /// The "Running now" header (its children are `agent` nodes).
    let liveHeader: Int?
    let agent: AgentRow?
    /// The amber clean-up strip: a row of the list, between the live and the past sessions (like today's page).
    let isBanner: Bool
    /// Stable child nodes: NSOutlineView tracks items by identity.
    let children: [SessionNode]
    init(section: SessionsLogic.Section, collapsed: Bool) { self.section = section; self.collapsed = collapsed; entry = nil; liveHeader = nil; agent = nil; isBanner = false; children = collapsed ? [] : section.entries.map(SessionNode.init(entry:)) }
    init(entry: HistoryEntry) { self.entry = entry; section = nil; collapsed = false; liveHeader = nil; agent = nil; isBanner = false; children = [] }
    init(live rows: [AgentRow]) { section = nil; collapsed = false; entry = nil; liveHeader = rows.count; agent = nil; isBanner = false; children = rows.map(SessionNode.init(agent:)) }
    init(agent: AgentRow) { self.agent = agent; section = nil; collapsed = false; entry = nil; liveHeader = nil; isBanner = false; children = [] }
    init(banner: Bool) { isBanner = true; section = nil; collapsed = false; entry = nil; liveHeader = nil; agent = nil; children = [] }
    var isHeader: Bool { section != nil || liveHeader != nil }
}

final class SessionsPage: PageView, NSOutlineViewDataSource, NSOutlineViewDelegate, NSSearchFieldDelegate, NSMenuDelegate {
    unowned let store: Store
    private let search = NSSearchField()
    private var searchBox: FieldBox!
    private let outline = KeyOutline()
    private let status = Kit.label("", size: 11, color: Token.textSecondary)
    private let resumeButton: NSButton
    private let exportButton: NSButton
    private let copyButton: NSButton
    private let viewButton: NSButton
    private let cleanupButton: NSButton
    private let agents: AgentService
    private let transcript = TranscriptPanel()
    private(set) var cleanup: CleanupSheet?
    private(set) var agentRows: [AgentRow] = []
    private var codexRows: [AgentRow] = []
    private(set) var agentError: String?
    /// Called with every fresh live-session list (the resume-on-launch snapshot listens).
    var onAgents: (([AgentRow]) -> Void)?
    private let empty = Kit.label("", color: Token.textSecondary)
    private let banner = CleanupBanner()
    private let tabs = SessionTabs(["Agent Sessions", "Terminal History"])
    let termView = TermHistoryView()
    var termHistoryLoader: ((@escaping ([TermHistoryEntries]) -> Void) -> Void)? { didSet { termView.load = termHistoryLoader } }
    private var bannerShown = false
    private let agentSeg = ThemedSegmented(options: SessionFilters.Agent.allCases.map(\.title))
    private let dateSeg = ThemedSegmented(options: SessionFilters.Recency.allCases.map(\.title))
    private let groupSwitch = ThemedSwitch()
    private var filterBar: NSView!
    /// The agent / date / group-by-project choices; kept in the app's UI prefs (`sessionsAgent`, `sessionsDate`, `sessionsGroup`).
    private(set) var filters = SessionFilters()
    private var collapsedKeys = Set<String>()
    private(set) var sections: [SessionsLogic.Section] = []
    /// The id of the selected session: the selection survives a reload and drives the preview.
    private var selectedKey: String?
    /// The last "folder is gone" message (also shown as a toast); nil after a successful resume.
    private(set) var resumeNotice: String?

    /// Past sessions of every agent, as the daemon listed them (Claude rows have a transcript file, the others do not).
    private(set) var entries: [HistoryEntry] = []
    private(set) var matches: [String: ContentMatch]? { didSet { if matches == nil { report = nil } } }
    /// What the last search says is not among its matches.
    private(set) var report: SearchReport?
    private var nodes: [SessionNode] = []
    private var debounce: Timer?
    private var searchReq: UInt64 = 0
    private var searchSerial = 0
    private(set) var searching = false
    private(set) var loadError: String?
    /// Set by the test hook: where an export goes instead of asking with a save panel.
    var exportDestination: URL?
    var onResume: ((HistoryEntry) -> Void)?
    /// Pinned session ids (a Muya-only choice, `sessionsPinned`).
    var pinned: [String] { (store.prefs.get("sessionsPinned") as? [String]) ?? [] }
    var claudeEntries: [HistoryEntry] { entries.filter(\.isClaude) }
    /// "Schedule…" on a live agent row; nil result = the row maps to no single open terminal (the item is left out).
    var onSchedule: ((AgentRow) -> Void)?
    var canSchedule: ((AgentRow) -> Bool)?
    private(set) var lastExport: String?

    init(store: Store, agents: AgentService) {
        self.store = store
        self.agents = agents
        viewButton = Kit.button("View", nil, #selector(viewTapped), label: "Show the end of the selected conversation")
        cleanupButton = Kit.button("Clean up…", nil, #selector(cleanupTapped), label: "Move old or large sessions to the Trash")
        resumeButton = Kit.button("Resume", nil, #selector(resumeTapped), label: "Resume the selected session in a new terminal")
        exportButton = Kit.button("Export .md…", nil, #selector(exportTapped), label: "Export the selected conversation as Markdown")
        copyButton = Kit.button("Copy ID", nil, #selector(copyIDTapped), label: "Copy the selected session id")
        super.init(title: "Sessions")
        for b in [resumeButton, exportButton, copyButton, viewButton, cleanupButton] { b.target = self }
        useOwnHeading()   // WP6: heading "Agent Sessions" + Clean up… / Refresh like today's Muya

        search.placeholderString = "Search all conversations: words, \"exact phrase\", or path=… session=… branch=… id=…"
        search.setSpokenLabel("Search sessions")
        search.font = ThemeFont.mono(11); search.focusRingType = .none   // today's input: mono 11, no focus ring, not focused on arrival
        search.delegate = self
        search.sendsSearchStringImmediately = false
        searchBox = FieldBox(search, height: 28)
        let refresh = Kit.button("Refresh", self, #selector(refreshTapped), label: "Refresh the session list")
        let hint = Kit.label("Filters: session=name  include=text in the conversation  path=  branch=  id=  — combine them, e.g. session=muya branch=main", size: 11, color: Token.textSecondary)
        hint.font = ThemeFont.mono(11)

        filters = SessionFilters(agent: store.prefs.string("sessionsAgent"), date: store.prefs.string("sessionsDate"), groupByProject: store.prefs.bool("sessionsGroup"))
        agentSeg.compact = true; dateSeg.compact = true
        agentSeg.setAccessibilityLabel("Agent filter"); dateSeg.setAccessibilityLabel("Date filter"); groupSwitch.setAccessibilityLabel("Group by project")
        agentSeg.selected = SessionFilters.Agent.allCases.firstIndex(of: filters.agent) ?? 0
        dateSeg.selected = SessionFilters.Recency.allCases.firstIndex(of: filters.date) ?? 0
        groupSwitch.isOn = filters.groupByProject
        agentSeg.onChange = { [weak self] i in self?.setFilters { $0.agent = SessionFilters.Agent.allCases[i] } }
        dateSeg.onChange = { [weak self] i in self?.setFilters { $0.date = SessionFilters.Recency.allCases[i] } }
        groupSwitch.onChange = { [weak self] on in self?.setFilters { $0.groupByProject = on } }
        let groupLabel = Kit.label("Group by project", size: 12, color: Token.textSecondary)
        filterBar = Kit.hstack([agentSeg, dateSeg, NSView(), groupLabel, groupSwitch], spacing: 10)

        let col = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("s"))
        col.resizingMask = .autoresizingMask
        outline.addTableColumn(col)
        outline.outlineTableColumn = col
        outline.headerView = nil
        outline.indentationPerLevel = 0
        outline.dataSource = self
        outline.delegate = self
        outline.style = .plain; outline.backgroundColor = .clear
        outline.intercellSpacing = .zero
        outline.usesAutomaticRowHeights = false
        outline.doubleAction = #selector(resumeTapped)
        outline.target = self
        outline.onReturn = { [weak self] in self?.resumeTapped() }
        outline.onKey = { [weak self] e in self?.listKey(e) ?? false }
        outline.menu = { let m = NSMenu(); m.delegate = self; return m }()
        let scroll = Kit.scroll(outline, label: "Sessions list")

        empty.alignment = .center
        let bottom = Kit.hstack([resumeButton, viewButton, exportButton, copyButton, NSView(), status], spacing: 8)
        for v in [searchBox!, hint, filterBar!, scroll, empty, bottom] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; content.addSubview(v) }
        accessory.addArrangedSubview(cleanupButton)
        accessory.addArrangedSubview(refresh)
        let heading = tabs
        tabs.onChange = { [weak self] i in self?.tabChanged(i) }
        let headClean = ThemedButton("Clean up…"), headRefresh = ThemedButton("Refresh")
        headClean.onClick = { [weak self] in self?.cleanupTapped() }
        headRefresh.onClick = { [weak self] in self?.refreshTapped() }
        for v in [heading, headClean, headRefresh] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; content.addSubview(v) }
        NSLayoutConstraint.activate([
            heading.topAnchor.constraint(equalTo: content.topAnchor, constant: 15), heading.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 20), heading.widthAnchor.constraint(equalToConstant: 300),
            headRefresh.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20), headRefresh.centerYAnchor.constraint(equalTo: heading.centerYAnchor),
            headClean.trailingAnchor.constraint(equalTo: headRefresh.leadingAnchor, constant: -8), headClean.centerYAnchor.constraint(equalTo: heading.centerYAnchor),
        ])
        transcript.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(transcript)
        NSLayoutConstraint.activate([
            transcript.topAnchor.constraint(equalTo: content.topAnchor), transcript.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            transcript.trailingAnchor.constraint(equalTo: content.trailingAnchor), transcript.widthAnchor.constraint(equalToConstant: 460),
        ])
        bottom.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            searchBox.topAnchor.constraint(equalTo: content.topAnchor, constant: 61),
            searchBox.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 20),
            searchBox.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
            hint.topAnchor.constraint(equalTo: searchBox.bottomAnchor, constant: 5),
            hint.leadingAnchor.constraint(equalTo: searchBox.leadingAnchor),
            hint.trailingAnchor.constraint(lessThanOrEqualTo: searchBox.trailingAnchor),
            filterBar.topAnchor.constraint(equalTo: hint.bottomAnchor, constant: 6),
            filterBar.leadingAnchor.constraint(equalTo: searchBox.leadingAnchor), filterBar.trailingAnchor.constraint(equalTo: searchBox.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: filterBar.bottomAnchor, constant: 2),
            scroll.leadingAnchor.constraint(equalTo: content.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            bottom.leadingAnchor.constraint(equalTo: searchBox.leadingAnchor), bottom.trailingAnchor.constraint(equalTo: searchBox.trailingAnchor),
            bottom.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -12),
            empty.centerXAnchor.constraint(equalTo: scroll.centerXAnchor), empty.centerYAnchor.constraint(equalTo: scroll.centerYAnchor),
        ])
        bottom.isHidden = true   // WP6: the actions are on the cards now (the buttons stay for keyboard/menu actions)
        outline.selectionHighlightStyle = .none
        termView.translatesAutoresizingMaskIntoConstraints = false; termView.isHidden = true; content.addSubview(termView)
        NSLayoutConstraint.activate([
            termView.topAnchor.constraint(equalTo: content.topAnchor, constant: 56), termView.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            termView.leadingAnchor.constraint(equalTo: content.leadingAnchor), termView.trailingAnchor.constraint(equalTo: content.trailingAnchor),
        ])
        listViews = [searchBox, hint, filterBar, scroll, empty]
        updateButtons()
    }

    private var listViews: [NSView] = []
    func tabChanged(_ i: Int) {
        let history = i == 1
        for v in listViews { v.isHidden = history }
        termView.isHidden = !history
        if history { termView.reload() }
    }

    required init?(coder: NSCoder) { fatalError() }

    override var acceptsFirstResponder: Bool { true }

    /// The list is read when the page is shown, by Refresh and after the page's own actions. There is no timer: the live list costs a
    /// `claude` process (~0.2 s CPU) and the daemon sends no event when a transcript changes, so nothing is polled behind the user's back.
    override func didShow() {
        reload()
        window?.makeFirstResponder(self)   // the search field is not focused on arrival (no focus ring), like today's page
    }

    override func didHide() {
        cancelSearch()
        transcript.closeTapped()
    }

    /// Changes the filter bar choices, remembers them and redraws the list.
    func setFilters(_ change: (inout SessionFilters) -> Void) {
        let before = filters
        change(&filters)
        store.prefs.set("sessionsAgent", filters.agent.rawValue)
        store.prefs.set("sessionsDate", filters.date.rawValue)
        store.prefs.set("sessionsGroup", filters.groupByProject)
        agentSeg.selected = SessionFilters.Agent.allCases.firstIndex(of: filters.agent) ?? 0
        dateSeg.selected = SessionFilters.Recency.allCases.firstIndex(of: filters.date) ?? 0
        groupSwitch.isOn = filters.groupByProject
        applyFilter()
        // The daemon filters before it cuts, so other filters are another search.
        if query.contentTerm != nil, before.agent != filters.agent || before.date != filters.date {
            matches = nil
            startSearchIfNeeded()
        }
    }

    // MARK: Data

    @objc func refreshTapped() { reload() }

    override func updateLayer() { layer?.backgroundColor = Theme.dynamic(.bgControl).cgColor }   // the page is bg-[var(--bg-control)]

    func reloadAgents() {
        if store.mockMode { agentRows = MockData.agents(home: store.home); agentError = nil; applyFilter(); return }   // dev mock mode
        store.call("agents.codex_list") { [weak self] result in
            guard let self, case let .success(value) = result, let rows = value as? [[String: Any]] else { return }
            self.codexRows = rows.compactMap { row in
                var data = row
                data["sessionId"] = row["id"]
                data["id"] = nil
                data["cwd"] = row["worktree"]
                data["kind"] = "codex"
                data["startedAt"] = (row["createdAt"] as? String).flatMap(Int64.init)
                return AgentRow(json: data)
            }
            self.applyFilter()
        }
        agents.refresh { [weak self] r in
            guard let self else { return }
            switch r {
            case let .success(rows): self.agentRows = rows; self.agentError = nil; self.onAgents?(rows)
            case let .failure(e): self.agentRows = []; self.agentError = e.text
            }
            self.applyFilter()
        }
    }

    /// Codex threads a terminal is running (the daemon reports `agentKind` / `agentSessionId` per terminal); the other threads are past rows.
    private var liveCodexRows: [AgentRow] {
        SessionsLogic.liveCodex(codexRows, running: store.sessions.map { (kind: $0.screen?.agentKind, sessionId: $0.screen?.agentSessionId) })
    }

    /// Ids of the sessions that are running: the clean-up never touches them.
    var liveIds: Set<String> { Set(agentRows.map(\.sessionId)) }

    func reload() {
        reloadAgents()
        if store.mockMode { entries = MockData.history(home: store.home); loadError = nil; applyFilter(); return }
        status.stringValue = "Loading…"
        store.call("sessions.history", ["agents": ["claude", "codex", "opencode"]]) { [weak self] r in
            guard let self else { return }
            switch r {
            case let .success(v):
                self.entries = jsonObjects(v).compactMap(HistoryEntry.init(json:))
                self.cleanup?.setEntries(self.claudeEntries)   // the clean-up works on transcript files: Claude's only
                self.loadError = nil
            case let .failure(e):
                self.loadError = describe(e)
            }
            self.applyFilter()
            self.startSearchIfNeeded()
        }
    }

    var query: SessionQuery { .parse(search.stringValue) }

    /// The entries the search request covers: every filter except the content term itself.
    private func searchScope() -> [HistoryEntry] {
        var q = query; q.text = ""; q.include = ""
        return SessionsLogic.filter(entries, q, matches: nil)
    }

    /// Past rows after the search box, the filter bar and the live list (a codex / opencode session that is running is listed once).
    private func shownEntries() -> [HistoryEntry] {
        let live = Set((agentRows + liveCodexRows).map(\.sessionId))
        let byQuery = SessionsLogic.filter(SessionsLogic.withFound(entries, matches), query, matches: matches)
        return SessionsLogic.dedupe(SessionsLogic.filter(byQuery, filters, now: Date()), live: live)
    }

    func applyFilter() {
        if let k = selectedKeyNow { selectedKey = k }
        let shown = shownEntries()
        // `include=` and free text also find a running session, through the same transcript search (all:true).
        let liveShown = SessionsLogic.filterLive(agentRows + liveCodexRows, query, matches: matches, filters: filters)
        sections = SessionsLogic.sections(shown, pinned: Set(pinned), grouped: filters.groupByProject, home: store.home, matches: matches)
        updateBanner()
        nodes = (liveShown.isEmpty ? [] : [SessionNode(live: liveShown)]) + (bannerShown ? [SessionNode(banner: true)] : [])
            + sections.map { SessionNode(section: $0, collapsed: filters.groupByProject && collapsedKeys.contains($0.key)) }
        outline.reloadData()
        for n in nodes { outline.expandItem(n) }
        restoreSelection()
        if let loadError {
            empty.stringValue = "Could not read the sessions: \(loadError)"; empty.isHidden = false
            status.stringValue = ""
        } else {
            empty.stringValue = entries.isEmpty ? "No transcript history." : "No matching sessions."
            empty.isHidden = !shown.isEmpty || !liveShown.isEmpty
            status.toolTip = report?.unreadable.isEmpty == false ? report?.unreadable.joined(separator: "\n") : nil
            status.stringValue = statusText(shown: shown.count) + (report?.note.map { " · \($0)" } ?? "") + (liveShown.isEmpty ? "" : " · \(liveShown.count) running") + (agentError.map { " · \($0)" } ?? "")
        }
        updateButtons()
    }

    private var selectedKeyNow: String? {
        guard outline.selectedRow >= 0, let n = outline.item(atRow: outline.selectedRow) as? SessionNode else { return nil }
        return n.entry?.sessionId ?? n.agent?.sessionId
    }

    /// Keeps the selected session selected across a reload; else the first past session.
    private func restoreSelection() {
        func row(_ pick: (SessionNode) -> Bool) -> Int? { (0 ..< outline.numberOfRows).first { (outline.item(atRow: $0) as? SessionNode).map(pick) == true } }
        let target = selectedKey.flatMap { k in row { ($0.entry?.sessionId ?? $0.agent?.sessionId) == k } } ?? row { $0.entry != nil }
        if let target { outline.selectRowIndexes([target], byExtendingSelection: false) } else { outline.deselectAll(nil) }
    }

    /// The amber strip of today's Muya: how much history there is, and what clean-up would take.
    private func updateBanner() {
        let now = Date().timeIntervalSince1970 * 1000, day = 86_400_000.0
        let mine = claudeEntries
        let old = mine.filter { now - Double($0.lastModified) > 30 * day }.count
        let big = mine.filter { $0.sizeBytes > 100 * 1_048_576 }.count
        let total = mine.reduce(Int64(0)) { $0 + $1.sizeBytes }
        let show = old > 0 || big > 0
        banner.set(text: "\(mine.count) sessions · \(SessionsLogic.byteSize(total))" + (old > 0 ? " · \(old) not used for 30+ days" : "") + (big > 0 ? " · \(big) over 100 MB" : "") + " — big histories slow Muya and Claude down")
        banner.onClean = { [weak self] in self?.cleanupTapped() }
        bannerShown = show
    }

    func statusText(shown: Int) -> String {
        if searching { return "Searching \(searchScope().count) sessions…" }
        let q = query
        if let term = q.contentTerm, matches != nil { return "\(shown) of \(entries.count) sessions · “\(term)”" }
        return shown == entries.count ? "\(entries.count) sessions" : "\(shown) of \(entries.count) sessions"
    }

    // MARK: Search

    func controlTextDidChange(_ obj: Notification) { searchTextChanged() }
    func searchFieldDidEndSearching(_ sender: NSSearchField) { searchTextChanged() }

    func searchTextChanged() {
        cancelSearch()
        let marked = matches != nil
        matches = nil
        applyFilter()
        debounce?.invalidate()
        guard query.contentTerm != nil else {
            if marked, !transcript.isHidden, let e = shownEntry { showTranscript(e) }   // without the marks
            return
        }
        debounce = Timer.scheduledTimer(withTimeInterval: 0.3, repeats: false) { [weak self] _ in self?.startSearchIfNeeded() }
    }

    /// Sets the box and searches at once (test hook).
    func setSearch(_ text: String) {
        search.stringValue = text
        searchTextChanged()
        debounce?.invalidate()
        startSearchIfNeeded()
    }

    func startSearchIfNeeded() {
        guard let term = query.contentTerm, !entries.isEmpty else { return }
        cancelSearch()
        searchSerial += 1
        let serial = searchSerial
        searching = true
        applyFilter()
        let refs = searchScope().map { ["id": $0.sessionId, "cwd": $0.cwd, "path": $0.path, "agent": $0.agent, "name": $0.name ?? ""] }
        let live = (agentRows + liveCodexRows).map(\.sessionId)
        // all: every conversation of the three agents, so a session that is running now and one that is no longer listed match too.
        // Of those no branch is known.
        let params: [String: Any] = ["query": term, "sessions": refs, "all": query.branch.isEmpty, "report": true,
                                     "filter": SessionsLogic.searchFilter(query, filters, live: live, now: Date())]
        searchReq = store.call("sessions.search", params) { [weak self] r in
            guard let self, serial == self.searchSerial else { return }
            self.searching = false
            self.searchReq = 0
            if case let .success(v) = r, v is NSNull == false {
                let report = SearchReport(v)
                (self.matches, self.report) = (report.matches, report)
            } else if case let .failure(e) = r {
                self.status.stringValue = "Search failed: \(describe(e))"
            }
            self.applyFilter()
            if !self.transcript.isHidden, let e = self.shownEntry { self.showTranscript(e) }
        }
    }

    func cancelSearch() {
        debounce?.invalidate()
        if searching { store.cancelCall(searchReq) }
        searching = false
        searchSerial += 1
    }

    // MARK: Selection and actions

    var selectedEntry: HistoryEntry? { (outline.item(atRow: outline.selectedRow) as? SessionNode)?.entry }
    var selectedAgent: AgentRow? { (outline.item(atRow: outline.selectedRow) as? SessionNode)?.agent }

    /// Claude's and Codex's conversations can be written to a file.
    private func canExport(_ e: HistoryEntry) -> Bool { e.isClaude || e.agent == "codex" }

    private func updateButtons() {
        let e = selectedEntry
        let codex = selectedAgent?.isCodex == true
        resumeButton.isEnabled = e != nil || selectedAgent?.isCodex == true
        exportButton.isEnabled = e.map(canExport) ?? codex; viewButton.isEnabled = e != nil || codex
        copyButton.isEnabled = e != nil || selectedAgent != nil
    }

    @objc func viewTapped() {
        if let e = selectedEntry { showTranscript(e) }
        else if let a = selectedAgent, a.isCodex || matches?[a.sessionId] != nil { viewLive(a) }
    }

    /// Opens the preview: during a search at the best place that was found, else at the end.
    func showTranscript(_ e: HistoryEntry) {
        wantedPreview = e.sessionId
        let found = matches?[e.sessionId]
        if found != nil || e.agent == "opencode" {
            transcript.show(e, query: found == nil ? nil : query.contentTerm, message: found?.passages.first?.message) { [weak self] params, done in
                self?.store.call("sessions.around", params) { r in
                    switch r {
                    case let .success(v): done((v as? [String: Any]).flatMap(ConversationPart.init(json:)).map(Result.success) ?? .failure(.init("unexpected answer")))
                    case let .failure(e): done(.failure(.init(describe(e))))
                    }
                }
            }
        } else if e.isClaude {
            transcript.show(e, projectsRoot: store.home + "/.claude/projects")
        } else {
            readCodex(id: e.sessionId) { [weak self] markdown in
                guard let self, self.wantedPreview == e.sessionId else { return }
                self.transcript.show(id: e.sessionId, title: e.displayName, markdown: markdown)
            }
        }
    }
    private var wantedPreview: String?
    private var shownEntry: HistoryEntry? { transcript.shownId.flatMap(entry(id:)) }
    var transcriptPanel: TranscriptPanel { transcript }
    var outlineForTests: NSView { outline }
    var searchText: String { search.stringValue }

    /// Space: opens the preview on the selection, or closes it.
    func togglePreview() {
        if !transcript.isHidden { transcript.closeTapped(); return }
        viewTapped()
    }

    /// The preview follows the selection while it is open (I6).
    private func followSelection() {
        guard !transcript.isHidden, let e = selectedEntry, transcript.shownId != e.sessionId else { return }
        showTranscript(e)
    }

    @objc func cleanupTapped() { openCleanup() }
    @discardableResult
    func openCleanup() -> CleanupSheet? {
        guard cleanup == nil, let w = window else { return nil }
        let sheet = CleanupSheet(window: w, home: store.home, entries: claudeEntries, live: liveIds, rpc: { [weak self] m, p, done in self?.store.call(m, p, completion: done) }) { [weak self] in self?.reload() }
        sheet.onClosed = { [weak self] in self?.cleanup = nil }
        cleanup = sheet
        return sheet
    }

    @objc func resumeTapped() {
        if let e = selectedEntry { resume(e) }
        else if let a = selectedAgent, a.isCodex { resumeCodex(a) }
    }

    func resumeCodex(_ row: AgentRow) {
        guard UUID(uuidString: row.sessionId) != nil else { return }
        let cwd = FileManager.default.fileExists(atPath: row.cwd) ? row.cwd : store.home
        openCodex(row.sessionId, name: row.name, cwd: cwd) { [weak self] in self?.onClose?() }
    }

    /// Continues a Codex conversation with the program muyad found, the stored permission mode, and its tools inside the tab.
    private func openCodex(_ id: String, name: String, cwd: String, then done: @escaping () -> Void) {
        store.codexCLI { [weak self] bin in
            guard let self else { return }
            guard let bin else {
                self.status.stringValue = "Codex CLI was not found."
                return
            }
            let mode = self.store.prefs.string("codexPermissionMode")
            let base = NewAgentCommand.codexBase(path: bin, mode: mode, subcommand: "resume", noDaemon: self.store.codexNoDaemon)
            self.store.openShell(cwd: cwd, name: name, typing: "\(base) \(NewAgentCommand.singleQuote(id))", agent: "codex", launch: .codex(mode: mode, resume: id))
            done()
        }
    }

    private func readCodex(id: String, use: @escaping (String) -> Void) {
        store.call("agents.codex_transcript", ["sessionId": id]) { [weak self] result in
            guard let self else { return }
            switch result {
            case let .success(value):
                if let markdown = value as? String { use(markdown) }
            case let .failure(error):
                self.status.stringValue = "Could not read Codex conversation: \(describe(error))"
            }
        }
    }

    private func viewLive(_ row: AgentRow) {
        if let e = entry(id: row.sessionId) { showTranscript(e); return }
        wantedPreview = row.sessionId
        readCodex(id: row.sessionId) { [weak self] markdown in
            self?.transcript.show(id: row.sessionId, title: row.name, markdown: markdown)
        }
    }

    private func exportCodex(id: String, name: String) {
        let panel = NSSavePanel()
        panel.title = "Export conversation as Markdown"
        panel.nameFieldStringValue = SessionsLogic.exportFilename(label: name, id: id)
        panel.allowedContentTypes = [.init(filenameExtension: "md") ?? .plainText]
        panel.beginSheetModal(for: window ?? NSApp.mainWindow ?? NSWindow()) { [weak self] response in
            guard response == .OK, let self, let url = panel.url else { return }
            self.readCodex(id: id) { [weak self] markdown in
                do {
                    try markdown.write(to: url, atomically: true, encoding: .utf8)
                    self?.status.stringValue = "Exported to \(url.lastPathComponent)"
                } catch {
                    self?.status.stringValue = "Export failed: \(error.localizedDescription)"
                }
            }
        }
    }
    @objc func exportTapped() {
        if let e = selectedEntry {
            if e.isClaude { export(e) } else if e.agent == "codex" { exportCodex(id: e.sessionId, name: e.displayName) }
        } else if let a = selectedAgent, a.isCodex { exportCodex(id: a.sessionId, name: a.name) }
    }
    @objc func copyIDTapped() {
        guard let id = selectedEntry?.sessionId ?? selectedAgent?.sessionId else { return }
        copyToPasteboard(id); status.stringValue = "Copied \(id)"
    }

    private(set) var lastCopied: String?
    private func copyToPasteboard(_ text: String) {
        lastCopied = text
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    func entry(id: String) -> HistoryEntry? { SessionsLogic.withFound(entries, matches).first { $0.sessionId == id || $0.sessionId.hasPrefix(id) } }

    private static func isDirectory(_ path: String) -> Bool {
        var dir: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &dir) && dir.boolValue
    }

    /// The command to copy, for any terminal: Claude's with the stored permission mode, the others' from the CLI itself.
    func resumeCommandText(_ e: HistoryEntry) -> String? {
        if e.isClaude { return SessionsLogic.resumeCommand(e.sessionId, mode: store.permissionMode, claude: store.claudeProgram) }
        guard let cmd = e.resumeCommand, AgentsLogic.isSafeId(e.sessionId), cmd.contains(e.sessionId) else { return nil }
        return cmd
    }

    /// Resume in the session's own folder. When that folder is gone (or the transcript never named one) nothing starts: a message says so
    /// and offers "Resume in home folder" (`inHome: true` is that explicit choice).
    func resume(_ e: HistoryEntry, inHome: Bool = false) {
        guard let cmd = resumeCommandText(e) else { status.stringValue = "This session id cannot be resumed safely."; return }
        var cwd = store.home
        let place = SessionsLogic.resumePlace(cwd: e.cwd, known: e.cwdKnown, isDirectory: Self.isDirectory)
        if case let .folder(path) = place { cwd = path }
        else if !inHome { warnFolderGone(e, place); return }
        resumeNotice = nil
        let name = "↻ \(e.displayName)"
        switch e.agent {
        case "codex": openCodex(e.sessionId, name: name, cwd: cwd) { [weak self] in self?.onResume?(e) }
        case "opencode":
            store.whenAgentBinsKnown { [weak self] in
                guard let self else { return }
                let mode = self.store.prefs.string("opencodePermissionMode")
                self.store.openShell(cwd: cwd, name: name, typing: NewAgentCommand.opencodeBase(path: self.store.opencodeBin, mode: mode, resume: e.sessionId, standalone: self.store.opencodeStandalone), agent: "opencode", launch: .opencode(mode: mode, resume: e.sessionId))
                self.onResume?(e)
            }
        default:
            store.openShell(cwd: cwd, name: name, typing: cmd, launch: .claude(mode: store.permissionMode, resume: e.sessionId))
            onResume?(e)
        }
    }

    private func warnFolderGone(_ e: HistoryEntry, _ place: SessionsLogic.ResumePlace) {
        let n = SessionsLogic.folderGoneNotice(name: e.displayName, place: place)
        resumeNotice = n.status
        status.stringValue = n.status
        Toasts.center?.show(title: n.title, message: n.message, actions: [("Cancel", false, {}), ("Resume in home folder", true, { [weak self] in self?.resume(e, inHome: true) })], seconds: 30)
    }

    /// Asks where to save (or uses `exportDestination`), then the daemon writes the Markdown.
    func export(_ e: HistoryEntry) {
        if let dest = exportDestination { write(e, to: dest); return }
        let panel = NSSavePanel()
        panel.title = "Export conversation as Markdown"
        panel.nameFieldStringValue = SessionsLogic.exportFilename(label: e.name ?? "", id: e.sessionId)
        panel.allowedContentTypes = [.init(filenameExtension: "md") ?? .plainText]
        panel.beginSheetModal(for: window ?? NSApp.mainWindow ?? NSWindow()) { [weak self] resp in
            guard resp == .OK, let url = panel.url else { return }
            self?.write(e, to: url)
        }
    }

    func write(_ e: HistoryEntry, to url: URL) {
        store.call("sessions.export", ["sessionId": e.sessionId, "cwd": e.cwd, "path": e.path, "dest": url.path, "overwrite": true]) { [weak self] r in   // the save panel already asked about replacing
            switch r {
            case .success: self?.status.stringValue = "Exported to \(url.lastPathComponent)"; self?.lastExport = url.path
            case let .failure(err): self?.status.stringValue = "Export failed: \(describe(err))"; self?.lastExport = nil
            }
        }
    }

    // MARK: Rename, pin, reveal, copy

    @objc func renameTapped() {
        guard let e = selectedEntry, e.isClaude, let w = window else { return }
        Dialogs.shared.rename(over: w, title: "Rename session", current: e.displayName) { [weak self] name in self?.rename(e, to: name) }
    }

    /// `sessions.rename`: the daemon appends the same `custom-title` line Claude Code's /rename writes, so the CLI shows the same name.
    func rename(_ e: HistoryEntry, to name: String) {
        guard e.isClaude else { return }
        store.call("sessions.rename", ["path": e.path, "name": name]) { [weak self] r in
            guard let self else { return }
            switch r {
            case let .success(v):
                let stored = ((v as? [String: Any])?["name"] as? String) ?? name
                self.status.stringValue = "Renamed to “\(stored)”"
                self.selectedKey = e.sessionId
                self.reload()
            case let .failure(err): self.status.stringValue = "Rename failed: \(describe(err))"
            }
        }
    }

    @objc func pinTapped() { if let e = selectedEntry { togglePin(e.sessionId) } }
    func togglePin(_ id: String) {
        store.prefs.set("sessionsPinned", SessionsLogic.toggled(pinned, id))
        selectedKey = id
        applyFilter()
    }

    private func folderURL(_ e: HistoryEntry) -> URL? {
        if e.cwdKnown, Self.isDirectory(e.cwd) { return URL(fileURLWithPath: e.cwd) }
        return e.path.isEmpty ? nil : URL(fileURLWithPath: e.path)
    }
    /// "Reveal in Finder": the session's folder (or its transcript file when the folder is gone).
    @objc func revealTapped() {
        guard let e = selectedEntry, let url = folderURL(e) else { status.stringValue = "There is nothing to show in Finder for this session."; return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }
    @objc func copyPathTapped() {
        guard let e = selectedEntry else { return }
        guard e.cwdKnown, !e.cwd.isEmpty else { status.stringValue = "This session has no known folder."; return }
        copyToPasteboard(e.cwd); status.stringValue = "Copied \(e.cwd.abbreviatingHome(store.home))"
    }
    /// `cd '<folder>' && <resume command>` when the folder exists (the CLIs resume per folder), else just the command.
    @objc func copyResumeTapped() {
        guard let e = selectedEntry, let cmd = resumeCommandText(e) else { status.stringValue = "This session id cannot be resumed safely."; return }
        let text = e.cwdKnown && Self.isDirectory(e.cwd) ? "cd \(NewAgentCommand.singleQuote(e.cwd)) && \(cmd)" : cmd
        copyToPasteboard(text); status.stringValue = "Copied the resume command"
    }

    // MARK: Keyboard (I5)

    private var selectableRows: [Int] { (0 ..< outline.numberOfRows).filter { (outline.item(atRow: $0) as? SessionNode).map { !$0.isHeader && !$0.isBanner } == true } }

    /// ↑ / ↓ from anywhere on the page (also from the search box).
    func moveSelection(_ delta: Int) {
        let rows = selectableRows
        guard !rows.isEmpty else { return }
        let cur = rows.firstIndex(of: outline.selectedRow)
        let next = cur.map { min(rows.count - 1, max(0, $0 + delta)) } ?? (delta > 0 ? 0 : rows.count - 1)
        outline.selectRowIndexes([rows[next]], byExtendingSelection: false)
        outline.scrollRowToVisible(rows[next])
    }

    func focusSearch() {
        guard tabs.selected == 0 else { return }
        window?.makeFirstResponder(search)
        search.selectText(nil)
    }

    /// Esc: the first press clears the search; with an empty box Esc closes the page as before.
    func clearSearch() {
        search.stringValue = ""
        searchTextChanged()
    }
    override func cancelOperation(_ sender: Any?) {
        if !search.stringValue.isEmpty { clearSearch() } else { super.cancelOperation(sender) }
    }

    /// Space (preview) and ⌫ (archive) in the list.
    func listKey(_ e: NSEvent) -> Bool {
        let mods = e.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard mods.isEmpty || mods == .function else { return false }
        switch e.keyCode {
        case 49: guard selectedEntry != nil || selectedAgent?.isCodex == true else { return false }; togglePreview(); return true
        case 51, 117: guard selectedEntry != nil else { return false }; archiveRowTapped(); return true
        default: return false
        }
    }

    /// The page is first responder on arrival: arrow keys and Return already work, without a Tab into the list.
    override func keyDown(with event: NSEvent) {
        if [125, 126, 36, 76, 49, 51, 117].contains(event.keyCode), tabs.selected == 0, window?.firstResponder !== outline, window?.makeFirstResponder(outline) == true { outline.keyDown(with: event); return }   // not when the list already is first responder: an unhandled key would come back here
        super.keyDown(with: event)
    }

    /// ⌘F is the Edit menu's Find…: on this page it focuses the search box.
    override func performTextFinderAction(_ sender: Any?) {
        guard (sender as? NSMenuItem)?.tag == NSTextFinder.Action.showFindInterface.rawValue || sender == nil else { return }
        focusSearch()
    }

    /// ⌘R (the menu's Resources item calls this first): renames the selected Claude session. False when there is nothing to rename here.
    func renameShortcut() -> Bool {
        guard tabs.selected == 0, cleanup == nil, window?.attachedSheet == nil, selectedEntry?.isClaude == true else { return false }
        renameTapped()
        return true
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        switch selector {
        case #selector(NSResponder.moveDown(_:)): moveSelection(1); return true
        case #selector(NSResponder.moveUp(_:)): moveSelection(-1); return true
        case #selector(NSResponder.insertNewline(_:)): if !searching { resumeTapped() }; return true
        case #selector(NSResponder.cancelOperation(_:)): if search.stringValue.isEmpty { return false }; clearSearch(); return true
        default: return false
        }
    }

    // MARK: Outline

    func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int {
        guard let n = item as? SessionNode else { return nodes.count }
        return n.children.count
    }

    func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any {
        guard let n = item as? SessionNode else { return nodes[index] }
        return n.children[index]
    }

    func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool { (item as? SessionNode)?.isHeader == true }
    func outlineView(_ outlineView: NSOutlineView, isGroupItem item: Any) -> Bool { (item as? SessionNode)?.isHeader == true }
    func outlineView(_ outlineView: NSOutlineView, shouldSelectItem item: Any) -> Bool { (item as? SessionNode).map { !$0.isHeader && !$0.isBanner } ?? false }

    func outlineView(_ outlineView: NSOutlineView, heightOfRowByItem item: Any) -> CGFloat {
        if (item as? SessionNode)?.isBanner == true { return 65 }
        guard let n = item as? SessionNode, n.entry != nil || n.agent != nil else { return 26 }
        return cardHeight(n) + 6
    }

    func outlineView(_ outlineView: NSOutlineView, shouldShowOutlineCellForItem item: Any) -> Bool { false }   // the two groups are always open

    /// The two best places found in a conversation. A third would push the next session off the page.
    private func passages(_ node: SessionNode) -> ArraySlice<MarkedText> {
        (node.entry?.sessionId ?? node.agent?.sessionId).flatMap { matches?[$0]?.passages.prefix(2) } ?? []
    }

    private func cardHeight(_ node: SessionNode) -> CGFloat {
        let n = passages(node).count
        return SessionCard.height + (n == 0 ? 0 : CGFloat(n) * SessionCard.snippetExtra + 4)
    }

    func outlineView(_ outlineView: NSOutlineView, viewFor tableColumn: NSTableColumn?, item: Any) -> NSView? {
        let node = item as! SessionNode
        let cell = NSTableCellView()
        if node.isBanner {
            banner.removeFromSuperview(); banner.translatesAutoresizingMaskIntoConstraints = false; cell.addSubview(banner)
            NSLayoutConstraint.activate([banner.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 20), banner.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -20),
                                         banner.topAnchor.constraint(equalTo: cell.topAnchor, constant: 23), banner.heightAnchor.constraint(equalToConstant: 36)])
            cell.setAccessibilityLabel("Clean-up suggestion")
            return cell
        }
        if let n = node.liveHeader {
            let h = SessionSectionHeader("LIVE SESSIONS (\(n))", color: .success); Kit.pin(h, in: cell, insets: NSEdgeInsets(top: 0, left: 20, bottom: 0, right: 20))
            cell.setAccessibilityLabel("Live sessions, \(n)")
            return cell
        }
        if let sec = node.section {
            if filters.groupByProject {
                let key = sec.key
                let h = SessionGroupHeader(title: sec.key == SessionsLogic.pinnedKey ? "PINNED" : sec.title, count: sec.entries.count, collapsed: node.collapsed, tooltip: sec.cwd.isEmpty ? nil : sec.cwd)
                h.onToggle = { [weak self] in self?.toggleSection(key) }
                Kit.pin(h, in: cell, insets: NSEdgeInsets(top: 0, left: 20, bottom: 0, right: 20))
                return cell
            }
            let h = SessionSectionHeader("\(matches == nil ? "PAST SESSIONS" : "RESULTS, BEST FIRST") (\(sec.entries.count))", color: .textMuted); Kit.pin(h, in: cell, insets: NSEdgeInsets(top: 0, left: 20, bottom: 0, right: 20))
            cell.setAccessibilityLabel("Past sessions, \(sec.entries.count)")
            return cell
        }
        let card = SessionCard()
        let now = Date()
        var spoken = ""
        if let a = node.agent {
            card.title = a.name
            let waiting = a.status == "waiting-for-input"
            card.attention = waiting
            var pills: [SessionCard.Pill] = []
            if waiting { pills.append(.init(text: "NEEDS YOU", fg: .warningText, bg: .warningBg, border: .warningBorder, dot: .warning)) }
            if a.isCodex { pills.append(.init(text: "CODEX", fg: .accent, bg: nil)) }
            if a.isOpencode { pills.append(.init(text: "OPENCODE", fg: .successText, bg: nil, raw: StatusPillColors.opencode)) }
            pills.append(.init(text: a.status.uppercased(), fg: .textMuted, bg: nil, raw: StatusPillColors.status(a.status)))
            card.pills = pills
            card.model = a.isOpencode || a.isCodex ? "" : a.kind
            card.agentMeta = (a.cwd.abbreviatingHome(store.home), AgentsLogic.branch(of: a.cwd), AgentsLogic.duration(startedAt: a.startedAt, now: now))
            if store.mockMode, let m = MockData.sessionMeta(a.name) { card.agentMeta = (card.agentMeta!.folder, "main", m.duration); if !m.model { card.model = "" } }   // the web mock's rows
            // Today's buttons: .md always; opencode → Resume; attachable claude → Attach + Stop (red); otherwise Open.
            var acts: [(String, ThemedButton.Style, () -> Void)] = [(".md", .ghost, { [weak self] in
                if let e = self?.entry(id: a.sessionId) { self?.export(e) } else { self?.status.stringValue = "No transcript for this session yet." }
            })]
            let cwd = FileManager.default.fileExists(atPath: a.cwd) ? a.cwd : store.home
            if a.isCodex {
                acts = [
                    (".md", .ghost, { [weak self] in self?.exportCodex(id: a.sessionId, name: a.name) }),
                    ("View", .ghost, { [weak self] in self?.viewLive(a) }),
                    ("Resume", .ghost, { [weak self] in self?.resumeCodex(a) }),
                ]
            } else if a.isOpencode {
                acts.append(("Resume", .ghost, { [weak self] in
                    guard let self else { return }
                    self.store.whenAgentBinsKnown { [weak self] in
                        guard let self, let cmd = AgentsLogic.opencodeResumeCommand(a.sessionId, standalone: self.store.opencodeStandalone, path: self.store.opencodeBin) else { return }
                        self.store.openShell(cwd: cwd, name: a.name, typing: cmd); self.onClose?()
                    }
                }))
            } else if a.attachable {
                acts.append(("Attach", .ghost, { [weak self] in
                    guard let self, let cmd = AgentsLogic.attachCommand(a.attachId ?? a.sessionId, claude: self.store.claudeProgram) else { return }
                    self.store.openShell(cwd: cwd, name: a.name, typing: cmd); self.onClose?()
                }))
                acts.append(("Stop", .danger, { [weak self] in
                    // `claude stop <id>` through the daemon (agents.stop), no confirmation — like today's Stop button.
                    guard let self else { return }
                    _ = self.store.call("agents.stop", ["id": a.attachId ?? a.sessionId]) { [weak self] _ in self?.reloadAgents() }
                }))
            } else {
                acts.append(("Open", .ghost, { [weak self] in self?.store.spawn(cwd: cwd, name: a.name); self?.onClose?() }))
            }
            // What was found in a running session can be read here too.
            if matches?[a.sessionId] != nil, !a.isCodex, let e = entry(id: a.sessionId) { acts.insert(("View", .ghost, { [weak self] in self?.showTranscript(e) }), at: 1) }
            card.actions = acts
            spoken = "\(a.name), \(a.status), \(card.agentMeta!.folder)"
        } else if let e = node.entry {
            card.title = e.displayName
            let folder = e.folderLabel(home: store.home), age = SessionsLogic.relativeTime(ms: e.lastActivity, now: now)
            let meta = "\(folder) · \(age)" + (e.isClaude ? " · \(SessionsLogic.byteSize(e.sizeBytes))" : "")
            card.meta = meta
            card.sizeText = e.isClaude ? SessionsLogic.byteSize(e.sizeBytes) : ""
            card.histMeta = (folder, e.gitBranch ?? "", age, e.sessionId)
            card.toolTip = "Last activity \(SessionsLogic.fullDate(ms: e.lastActivity))" + (e.cwdKnown && !e.cwd.isEmpty ? "\n\(e.cwd)" : "")
            var pills: [SessionCard.Pill] = []
            if pinned.contains(e.sessionId) { pills.append(.init(text: "PINNED", fg: .accent, bg: nil)) }
            switch e.agent {
            case "codex": pills.append(.init(text: "CODEX", fg: .accent, bg: nil))
            case "opencode": pills.append(.init(text: "OPENCODE", fg: .successText, bg: nil, raw: StatusPillColors.opencode))
            default: pills.append(.init(text: "CLAUDE", fg: .textMuted, bg: nil))
            }
            card.pills = pills
            var acts: [(String, ThemedButton.Style, () -> Void)] = []
            if canExport(e) { acts.append((".md", .ghost, { [weak self] in self?.selectAndExport(e) })) }
            acts.append(("View", .ghost, { [weak self] in self?.showTranscript(e) }))
            acts += [("Resume", .ghost, { [weak self] in self?.resume(e) }), ("···", .ghost, { [weak self] in self?.rowMenu(e) })]
            card.actions = acts
            spoken = "\(e.displayName), \(e.agent), \(meta)"
        }
        let agent = node.entry?.agent ?? (node.agent?.isCodex == true ? "codex" : node.agent?.isOpencode == true ? "opencode" : "claude")
        card.passages = passages(node).map { ($0.who(agent), $0.text, $0.marks) }
        if let m = matches?[node.entry?.sessionId ?? node.agent?.sessionId ?? ""], m.matchCount > 0 {
            card.pills.append(.init(text: m.matchCount == 1 ? "1 HIT" : "\(m.matchCount) HITS", fg: .textMuted, bg: nil))
            spoken += ", \(m.matchCount) hits, " + (m.passages.first?.text ?? "")
        }
        card.selected = outline.row(forItem: node) == outline.selectedRow && outline.selectedRow >= 0
        card.translatesAutoresizingMaskIntoConstraints = false
        cell.addSubview(card)
        NSLayoutConstraint.activate([card.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 20), card.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -20),
                                     card.topAnchor.constraint(equalTo: cell.topAnchor, constant: 4), card.heightAnchor.constraint(equalToConstant: cardHeight(node))])
        cell.setAccessibilityLabel(spoken)
        return cell
    }

    func outlineViewSelectionDidChange(_ notification: Notification) {
        if let k = selectedKeyNow { selectedKey = k }
        updateButtons()
        outline.reloadData(forRowIndexes: IndexSet(0 ..< outline.numberOfRows), columnIndexes: IndexSet(integer: 0))
        followSelection()
    }

    /// Folds or opens one block of the grouped list.
    func toggleSection(_ key: String) {
        if collapsedKeys.contains(key) { collapsedKeys.remove(key) } else { collapsedKeys.insert(key) }
        applyFilter()
    }

    private func selectAndExport(_ e: HistoryEntry) {
        if let row = (0 ..< outline.numberOfRows).first(where: { (outline.item(atRow: $0) as? SessionNode)?.entry?.sessionId == e.sessionId }) { outline.selectRowIndexes([row], byExtendingSelection: false) }
        exportTapped()
    }

    // MARK: Context menu

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        menu.autoenablesItems = false
        let row = outline.clickedRow
        if row >= 0, let n = outline.item(atRow: row) as? SessionNode, n.entry != nil { outline.selectRowIndexes([row], byExtendingSelection: false) }
        if let a = selectedAgent {
            if a.isCodex {
                for (title, action) in [("Resume", #selector(resumeTapped)), ("View", #selector(viewTapped)), ("Export .md…", #selector(exportTapped))] {
                    menu.addItem(withTitle: title, action: action, keyEquivalent: "").target = self
                }
            }
            let i = menu.addItem(withTitle: "Copy ID", action: #selector(copyIDTapped), keyEquivalent: ""); i.target = self
            if canSchedule?(a) == true { let sc = menu.addItem(withTitle: "Schedule…", action: #selector(scheduleAgentTapped), keyEquivalent: ""); sc.target = self }
            return
        }
        guard let e = selectedEntry else { return }
        for item in pastMenuItems(e) { menu.addItem(item) }
    }

    /// The menu of a past session (right click and the "···" button): what a row of this agent can do is enabled, the rest is greyed.
    func pastMenuItems(_ e: HistoryEntry) -> [NSMenuItem] {
        func item(_ title: String, _ action: Selector, enabled: Bool = true) -> NSMenuItem {
            let i = NSMenuItem(title: title, action: action, keyEquivalent: ""); i.target = self; i.isEnabled = enabled; return i
        }
        let live = liveIds.contains(e.sessionId)
        return [
            item("Resume", #selector(resumeTapped)),
            item("View", #selector(viewTapped)),
            item("Export .md…", #selector(exportTapped), enabled: canExport(e)),
            item("Rename…", #selector(renameTapped), enabled: e.isClaude),
            item(pinned.contains(e.sessionId) ? "Unpin" : "Pin to top", #selector(pinTapped)),
            .separator(),
            item("Reveal in Finder", #selector(revealTapped), enabled: folderURL(e) != nil),
            item("Copy path", #selector(copyPathTapped), enabled: e.cwdKnown && !e.cwd.isEmpty),
            item("Copy resume command", #selector(copyResumeTapped), enabled: resumeCommandText(e) != nil),
            item("Copy ID", #selector(copyIDTapped)),
            .separator(),
            item("Archive", #selector(archiveRowTapped), enabled: e.isClaude && !live),
            item("Move to Trash…", #selector(trashRowTapped), enabled: e.isClaude && !live),
        ]
    }

    @objc private func scheduleAgentTapped() { if let a = selectedAgent { onSchedule?(a) } }

    /// The "···" button of a past session.
    private func rowMenu(_ e: HistoryEntry) {
        guard let w = window else { return }
        if let row = (0 ..< outline.numberOfRows).first(where: { (outline.item(atRow: $0) as? SessionNode)?.entry?.sessionId == e.sessionId }) { outline.selectRowIndexes([row], byExtendingSelection: false) }
        let m = NSMenu()
        m.autoenablesItems = false
        for i in pastMenuItems(e) { m.addItem(i) }
        m.popUp(positioning: nil, at: outline.convert(w.mouseLocationOutsideOfEventStream, from: nil), in: outline)
    }

    /// The session that gets the selection when the selected one leaves the list (archive): the next one, else the previous.
    private func neighbourKey() -> String? {
        let rows = selectableRows
        guard let i = rows.firstIndex(of: outline.selectedRow) else { return nil }
        let pick = i + 1 < rows.count ? rows[i + 1] : (i > 0 ? rows[i - 1] : nil)
        return pick.flatMap { (outline.item(atRow: $0) as? SessionNode).flatMap { $0.entry?.sessionId ?? $0.agent?.sessionId } }
    }

    private(set) var lastArchived: HistoryEntry?

    /// "Archive" of a past session: the daemon moves the transcript and its folder into Muya's archive (restorable from Clean up → Archived,
    /// or at once with the toast's Undo).
    @objc func archiveRowTapped() {
        guard let e = selectedEntry, e.isClaude else { return }
        status.stringValue = "Archiving…"
        let next = neighbourKey()
        store.call("sessions.archive", ["paths": [e.path], "liveIds": Array(liveIds)]) { [weak self] r in
            guard let self else { return }
            switch r {
            case let .success(v):
                if let o = CleanupLogic.parseOutcome(v) {
                    self.status.stringValue = CleanupLogic.resultLine(verb: "Archived", done: o.done, skipped: o.skipped)
                    if o.done > 0 {
                        self.lastArchived = e
                        Toasts.center?.show(title: "Session archived", message: "“\(e.displayName)” is in Muya's archive.", actions: [("Undo", true, { [weak self] in self?.undoArchive() })], seconds: 10)
                    }
                }
                self.selectedKey = next
                self.reload()
            case let .failure(err): self.status.stringValue = describe(err)
            }
        }
    }

    /// Puts the last archived session back where Claude finds it (the daemon restores by the archived file, so it is looked up by id first).
    func undoArchive() {
        guard let e = lastArchived else { return }
        store.call("sessions.archived") { [weak self] r in
            guard let self else { return }
            guard case let .success(v) = r, let hit = jsonObjects(v).compactMap(HistoryEntry.init(json:)).first(where: { $0.sessionId == e.sessionId }) else {
                self.status.stringValue = "Undo failed: the archived copy was not found."; return
            }
            self.store.call("sessions.restore", ["paths": [hit.path]]) { [weak self] r in
                guard let self else { return }
                switch r {
                case .success: self.status.stringValue = "Restored “\(e.displayName)”"; self.lastArchived = nil; self.selectedKey = e.sessionId; self.reload()
                case let .failure(err): self.status.stringValue = "Undo failed: \(describe(err))"
                }
            }
        }
    }

    /// "Move to Trash…" of a past session: asks first (the web's Confirm dialog), then the transcript and its folder go to the Trash.
    @objc func trashRowTapped() {
        guard let e = selectedEntry, e.isClaude, let w = window else { return }
        Dialogs.shared.confirm(over: w, title: "Move to Trash?", message: "“\(e.displayName)” and its folder go to the Trash. You can put them back from there.", confirmTitle: "Move to Trash", danger: true) { [weak self] in
            guard let self else { return }
            switch CleanupSheet.moveToTrash(e, root: self.store.home + "/.claude/projects", live: self.liveIds) {
            case .success: self.status.stringValue = "Moved to the Trash."; self.reload()
            case let .failure(f): self.status.stringValue = "Not moved: \(f.text)"
            }
        }
    }

    // MARK: Test hook

    func debugState() -> String {
        var lines = ["status=\(status.stringValue)", "searching=\(searching)", "matches=\(matches.map { String($0.count) } ?? "nil")",
                     "filters=\(filters.agent.rawValue),\(filters.date.rawValue),\(filters.groupByProject ? "grouped" : "flat")", "preview=\(transcript.isHidden ? "closed" : (transcript.shownId ?? "open"))"]
        let pins = Set(pinned)
        for n in nodes {
            if n.isBanner { lines.append("banner"); continue }   // the clean-up strip row: neither live nor past
            if n.liveHeader != nil {
                lines.append("live\t\(n.children.count)")
                for c in n.children { guard let a = c.agent else { continue }; lines.append("  \(a.sessionId)\t\(a.name)\t\(a.status)\t\(a.cwd)\t\(a.waitingFor ?? "")") }
                continue
            }
            guard let sec = n.section else { continue }
            if filters.groupByProject { lines.append("group\t\(sec.title)\t\(sec.entries.count)\t\(n.collapsed ? "collapsed" : "open")\t\(sec.key)") }
            else { lines.append("past\t\(sec.entries.count)") }
            // Every card carries its own folder (cwd, 4th field); then agent, branch, pinned, the folder as the card says it.
            for e in n.collapsed ? [] : sec.entries {
                lines.append("  \(e.sessionId)\t\(e.displayName)\t\(matches?[e.sessionId]?.snippet ?? "")\t\(e.cwd)\t\(e.agent)\t\(e.gitBranch ?? "")\t\(pins.contains(e.sessionId) ? "pinned" : "-")\t\(e.folderLabel(home: store.home))\t\(matches?[e.sessionId]?.matchCount ?? 0)\t\(SessionsLogic.relativeTime(ms: e.lastActivity, now: Date()))")
            }
        }
        return lines.joined(separator: "\n")
    }

    /// Selects the row of a session by its id (or id prefix); a past session wins over the live row of the same id.
    func select(id: String) -> Bool {
        func row(_ pastOnly: Bool) -> Int? {
            (0 ..< outline.numberOfRows).first { r in
                let node = outline.item(atRow: r) as? SessionNode
                return (pastOnly ? node?.entry?.sessionId : (node?.entry?.sessionId ?? node?.agent?.sessionId))?.hasPrefix(id) == true
            }
        }
        guard let r = row(true) ?? row(false) else { return false }
        outline.selectRowIndexes([r], byExtendingSelection: false)
        return true
    }
}


/// Amber strip above the session list ("N sessions · 415 MB · … — big histories slow Muya and Claude down" + Clean up…).
final class CleanupBanner: FillView {
    private let label: NSTextField = { let l = Kit.label("", size: 11, color: Theme.dynamic(.warningText)); l.font = ThemeFont.mono(11); return l }()
    private let button = CardButton("Clean up…")
    var onClean: (() -> Void)? { didSet { button.onClick = { [weak self] in self?.onClean?() } } }
    init() {
        super.init(.warningBg)
        addSubview(label); addSubview(button)
        setAccessibilityRole(.group); setAccessibilityLabel("Clean-up suggestion")
    }
    required init?(coder: NSCoder) { fatalError() }
    func set(text: String) { label.stringValue = text; needsLayout = true }
    override func layout() {
        super.layout()
        let bw = button.intrinsicContentSize.width
        button.frame = NSRect(x: bounds.width - 10 - bw, y: (bounds.height - CardButton.height) / 2, width: bw, height: CardButton.height)
        label.frame = NSRect(x: 12, y: (bounds.height - 16) / 2, width: max(0, button.frame.minX - 24), height: 16)
    }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 6, yRadius: 6)
        Theme.dynamic(.warningBg).setFill(); p.fill(); Theme.dynamic(.warningBorder).setStroke(); p.stroke()
    }
}


/// The Tailwind colours of today's status pills (SessionsPage.tsx statusColor, and the opencode badge): foreground, fill, border.
enum StatusPillColors {
    private static func hex(_ v: UInt32, _ a: CGFloat = 1) -> NSColor { NSColor(srgbRed: CGFloat((v >> 16) & 255) / 255, green: CGFloat((v >> 8) & 255) / 255, blue: CGFloat(v & 255) / 255, alpha: a) }
    private static func pair(_ dark: NSColor, _ light: NSColor) -> NSColor { NSColor(name: nil) { a in a.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light } }
    static let opencode = (pair(hex(0x6EE7B7), hex(0x047857)), pair(hex(0x022C22, 0.4), hex(0xECFDF5)), pair(hex(0x047857), hex(0x6EE7B7)))
    static func status(_ s: String) -> (NSColor, NSColor, NSColor) {
        switch s {
        case "working": return (pair(hex(0x4ADE80), hex(0x047857)), pair(hex(0x14532D, 0.3), hex(0xECFDF5)), pair(hex(0x15803D), hex(0xA7F3D0)))
        case "waiting-for-input": return (pair(hex(0xFBBF24), hex(0xB45309)), pair(hex(0x78350F, 0.25), hex(0xFFFBEB)), pair(hex(0xD97706), hex(0xFDE68A)))
        case "stopped": return (pair(hex(0xF87171), hex(0xBE123C)), pair(hex(0x7F1D1D, 0.3), hex(0xFFF1F2)), pair(hex(0xB91C1C), hex(0xFECDD3)))
        default: return (hex(0x1D4ED8), hex(0xEFF6FF), hex(0xBFDBFE))
        }
    }
}
