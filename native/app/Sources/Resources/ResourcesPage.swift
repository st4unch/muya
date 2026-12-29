// The Resources page: what is installed under ~/.claude (skills, agents, hooks, MCPs), the marketplace for
// skills and MCPs, the one-click Muya plugin, and "Create with Claude". Layout, wording and behaviour follow
// today's ResourcesPage.tsx; every call goes through ResourcesService (muyad). Colours via Theme tokens.

import AppKit

/// A flipped view that draws a row: title, optional second and third line, selection and a divider.
final class ResourceRow: NSView {
    var selected = false { didSet { needsDisplay = true } }
    var onSelect: (() -> Void)?
    private let stack: NSStackView
    let button: ThemedButton?
    let titleText: String

    init(icon: String, iconColor: NSColor, title: String, lines: [(String, Bool)], install: String? = nil, onInstall: (() -> Void)? = nil, installEnabled: Bool = true, badge: String? = nil) {
        titleText = title
        let t = NSTextField(labelWithString: title)
        t.font = .systemFont(ofSize: 12, weight: .medium); t.textColor = Theme.dynamic(.text); t.lineBreakMode = .byTruncatingTail
        t.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let dot = NSTextField(labelWithString: icon)
        dot.font = .systemFont(ofSize: 11); dot.textColor = iconColor
        var head: [NSView] = [dot, t]
        if let badge { head.append(ThemedPill(badge, fg: Theme.dynamic(.textMuted), border: Theme.dynamic(.border))) }
        if let install {
            let b = ThemedButton(install, style: .ghost)
            b.onClick = { onInstall?() }
            b.isEnabled = installEnabled
            b.setAccessibilityLabel("\(install) \(title)")
            button = b
            head += [NSView(), b]
        } else { button = nil }
        let top = NSStackView(views: head); top.orientation = .horizontal; top.spacing = 8; top.alignment = .centerY
        var rows: [NSView] = [top]
        for (text, mono) in lines where !text.isEmpty {
            let l = NSTextField(labelWithString: text)
            l.font = mono ? ThemeFont.mono(10) : .systemFont(ofSize: 11)
            l.textColor = Theme.dynamic(.textMuted); l.lineBreakMode = .byTruncatingTail
            l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            let pad = NSStackView(views: [l]); pad.edgeInsets = NSEdgeInsets(top: 0, left: 20, bottom: 0, right: 0)
            rows.append(pad)
        }
        stack = NSStackView(views: rows); stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 2
        super.init(frame: .zero)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14), stack.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            stack.topAnchor.constraint(equalTo: topAnchor, constant: 9), stack.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -9),
            top.trailingAnchor.constraint(equalTo: stack.trailingAnchor),
        ])
        setAccessibilityElement(true); setAccessibilityRole(.button); setAccessibilityLabel(title)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        if selected { Theme.dynamic(.bgSelected).setFill(); bounds.fill() }
        Theme.dynamic(.borderSubtle).setFill()
        NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    override func mouseDown(with event: NSEvent) { onSelect?() }
    override func accessibilityPerformPress() -> Bool { onSelect?(); return true }
}

/// A band over a list ("✨ @st4unch", "All skills").
final class ResourceHeading: NSView {
    init(_ text: String, accent: Bool) {
        super.init(frame: .zero)
        let l = NSTextField(labelWithString: text.uppercased())
        l.font = .systemFont(ofSize: 10, weight: .medium)
        l.textColor = accent ? Theme.dynamic(.accent) : Theme.dynamic(.textMuted)
        l.translatesAutoresizingMaskIntoConstraints = false
        addSubview(l)
        NSLayoutConstraint.activate([l.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14), l.centerYAnchor.constraint(equalTo: centerYAnchor), heightAnchor.constraint(equalToConstant: 26)])
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) { Theme.dynamic(.bgControl).setFill(); bounds.fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// What a page instance shows (PRD ui5016 D2): `.resources` is the tabs without MCPs; `.mcp` is the MCPs tab alone as its own page.
enum ResourcesScope { case resources, mcp }

final class ResourcesPage: PageView, NSSearchFieldDelegate {
    private let service: ResourcesService
    /// The loaded data, shared with the sibling page (D4).
    let model: ResourcesModel
    let scope: ResourcesScope
    /// Opens a terminal running `command` (Create with Claude).
    var openTerminal: (String, String, AgentLaunch?) -> Void = { _, _, _ in }
    var openCodex: (String, String) -> Void = { _, _ in }
    var openOpencode: (String, String) -> Void = { _, _ in }
    /// Settings > Default permission mode (the stored value).
    var permissionMode: () -> String = { "" }
    /// The Claude that Muya uses; another one may come first on the PATH of a shell.
    var claudeProgram: () -> String = { "claude" }
    /// Asks the user (a sheet or alert text); tests and verify scripts replace it.
    var report: (String) -> Void = { _ in }

    var resources: ClaudeResources { model.resources }
    private(set) var tab: ResourceTab
    private(set) var marketKind = 0 // 0 skills, 1 mcps
    private(set) var query = ""
    var loading: Bool { model.loading }
    var error: String? { model.error }
    private(set) var marketSkills: [MarketSkill] = []
    private(set) var marketMcps: [MarketMcp] = []
    private(set) var marketOpenBrowser = false
    private(set) var marketLoading = false
    private(set) var marketError: String?
    private(set) var selectedKey: String?
    private(set) var fileText: String?
    private(set) var fileError: String?
    private(set) var pluginResult: (ok: Bool, message: String)?
    private(set) var pluginInstalling = false
    private(set) var installing: String?
    private var generation = 0
    private var marketTimer: Timer?

    // The inventory model (D16): a second model next to `resources`, loaded from `resources.inventory`.
    var inventory: InventorySnapshot? { model.inventory }
    var inventoryMode: InventoryMode { model.inventoryMode }
    var inventoryLoading: Bool { model.inventoryLoading }
    var inventoryError: String? { model.inventoryError }
    var workspace: String? { model.workspace }
    /// The workspace this page last rendered: a change made from either page drops this page's selection.
    private var seenWorkspace: String?
    private(set) var comparing = false
    private(set) var renderedRows: [RenderedRow] = []
    /// Full list rebuilds and the time the last one took (the `inv-perf` test hook reads them).
    private(set) var listBuilds = 0
    private(set) var lastListBuildMs = 0.0
    /// What the list and the detail pane show now; a render whose content is unchanged keeps the views (a rebuild of
    /// a few hundred rows costs hundreds of ms, and a rebuilt detail pane loses its scroll position).
    private var shownRows: [RowSpec]?
    private var shownDetail: String?

    private struct RowSpec: Equatable { var meta: RenderedRow; var icon: String, title: String, subtitle: String, detail: String, badge: String? }
    private var shown = false
    /// The raw answers `inv-raw` fetched (debug only reads them).
    var rawReplies: [String: String] { get { model.rawReplies } set { model.rawReplies = newValue } }
    private let workspaceButton = ThemedButton("Workspace: All  ⌄", style: .ghost)
    private let viewMode = ThemedSegmented(options: ["List", "Compare"])
    private let statusLine = NSTextField(labelWithString: "")
    private let barStack = NSStackView()
    private let barTools = NSStackView()

    struct RenderedRow: Equatable { var key: String, tool: String, kind: String, name: String, origin: String, state: String }

    /// Tabs on the segmented bar: the Plugins tab exists only in inventory mode (D15, §5).
    /// The MCP page has the one tab; the Resources page has none for MCPs (they have their own page).
    var visibleTabs: [ResourceTab] {
        if scope == .mcp { return [.mcps] }
        return ResourceTab.allCases.filter { $0 != .mcps && (inventoryMode == .inventory || $0 != .plugins) }
    }

    private let search = NSSearchField()
    private let refresh = ThemedButton("Refresh", style: .ghost)
    private let create = ThemedButton("Create with agent", style: .primary)
    private let tabs = ThemedSegmented(options: ResourceTab.allCases.map(\.title))
    private let kinds = ThemedSegmented(options: ["Skills", "MCPs"])
    private let listStack = NSStackView()
    private let listColumn = NSStackView()
    private(set) lazy var gatewaySettings = McpGatewaySettings(service: service)
    private(set) lazy var gatewayManager = GatewayManager(service: service)
    /// Servers an agent added that wait for approval, at the top of the MCP page (zero height when none).
    private let requests: RequestCenter
    lazy var pendingApprovals = RequestsList(center: requests, place: .mcp)
    /// The MCP page's own frame (tabs Servers / Inventory / Activity / Gateway); nil on the Resources page.
    private(set) var mcpLayout: McpLayoutView?
    private(set) var serversView: McpServersView?
    private(set) var activityView: McpActivityView?
    private(set) var rulesView: McpRulesView?
    private(set) var gatewayView: McpGatewayView?
    private(set) var inventoryView: McpInventoryView?
    #if MUYA_TEST_HOOKS
    func revealModelSearch() {
        mcpLayout?.select(.gateway)
        gatewayView?.revealModelSearch()
    }
    #endif
    var listRowsView: NSView { listStack }
    /// Whether the Inventory tab shows its workspace filter (it hides in Compare, which reads every root).
    #if MUYA_TEST_HOOKS
    var workspaceFilterVisible: Bool { inventoryView?.workspaceFilterVisible ?? !workspaceButton.isHidden }
    #endif
    private let listScroll = NSScrollView()
    private let detail = NSView()
    private var rows: [String: ResourceRow] = [:]
    /// The detail pane (test hooks inspect its scroll view).
    var detailView: NSView { inventoryView?.drawer ?? detail }

    init(service: ResourcesService, model: ResourcesModel, requests: RequestCenter, scope: ResourcesScope = .resources) {
        self.service = service
        self.model = model
        self.scope = scope
        self.requests = requests
        tab = scope == .mcp ? .mcps : .skills
        super.init(title: scope == .mcp ? "MCP" : "Claude Resources")
        buildUI()
        // The model loads at its own construction; a page draws from what it holds and again on every change (D4).
        model.observe(change: { [weak self] in self?.modelChanged() }, connect: { [weak self] in
            guard let self, self.scope == .mcp else { return }
            self.activityView?.load(); self.gatewaySettings.load(models: self.shown)
            if self.shown { self.gatewayManager.load() }
        })
        NotificationCenter.default.addObserver(self, selector: #selector(windowFocused), name: NSWindow.didBecomeKeyNotification, object: nil)
    }
    required init?(coder: NSCoder) { fatalError() }

    // MARK: Layout

    private func buildUI() {
        search.placeholderString = "Search…"; search.setSpokenLabel("Search resources"); search.delegate = self
        search.widthAnchor.constraint(equalToConstant: 190).isActive = true
        refresh.onClick = { [weak self] in self?.model.reload(); self?.refreshInventory() }; refresh.setAccessibilityLabel("Refresh resources")
        create.onClick = { [weak self] in self?.showCreate() }; create.setAccessibilityLabel("Create with agent")
        if scope == .mcp {
            // The header actions of the MCP page; the search field and Refresh of the inventory sit in the Inventory tab's bar.
            let make = McpUI.button("Create with Agent", .sparkles, help: "An agent writes a new MCP server for you in a terminal") { [weak self] in self?.showCreate() }
            make.quiet = true
            let bring = McpUI.button("Import", .download, help: "Move servers from Claude, Codex and OpenCode into Muya", label: "Import servers from other clients") { [weak self] in self?.gatewayManager.openImport() }
            let add = McpUI.button("Add Server", .plus, style: .primary, label: "Add an MCP server") { [weak self] in self?.gatewayManager.edit(nil) }
            for v in [make, bring, add] as [NSView] { accessory.addArrangedSubview(v) }
            titleBar.insertArrangedSubview(McpGlyph(.network, size: 17, color: Theme.dynamic(.accent)), at: 0)
            titleBar.setCustomSpacing(9, after: titleBar.arrangedSubviews[0])
            buildMcpFrame()
            render()
            return
        }
        for v in [search, refresh, create] as [NSView] { accessory.addArrangedSubview(v) }
        tabs.onChange = { [weak self] i in guard let self else { return }; self.select(tab: self.visibleTabs[safe: i] ?? .skills) }
        kinds.onChange = { [weak self] i in self?.marketKind = i; self?.selectedKey = nil; self?.scheduleMarket(immediately: true); self?.render() }
        tabs.setAccessibilityLabel("Resource type"); kinds.setAccessibilityLabel("Marketplace section")
        workspaceButton.onClick = { [weak self] in self?.showWorkspaceMenu() }; workspaceButton.setAccessibilityLabel("Workspace")
        viewMode.onChange = { [weak self] i in self?.setComparing(i == 1) }; viewMode.setAccessibilityLabel("List or Compare")
        statusLine.font = .systemFont(ofSize: 11); statusLine.textColor = Theme.dynamic(.textMuted); statusLine.lineBreakMode = .byTruncatingTail
        statusLine.setAccessibilityLabel("Inventory status")
        statusLine.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let tabsRow = Kit.hstack([tabs, kinds, NSView()], spacing: 12)
        barTools.setViews([workspaceButton, viewMode, NSView(), statusLine], in: .leading); barTools.orientation = .horizontal; barTools.spacing = 12; barTools.alignment = .centerY
        barStack.setViews([tabsRow, barTools], in: .leading); barStack.orientation = .vertical; barStack.alignment = .leading; barStack.spacing = 6
        tabsRow.translatesAutoresizingMaskIntoConstraints = false; barTools.translatesAutoresizingMaskIntoConstraints = false
        tabsRow.widthAnchor.constraint(equalTo: barStack.widthAnchor).isActive = true; barTools.widthAnchor.constraint(equalTo: barStack.widthAnchor).isActive = true
        let bar = barStack
        bar.translatesAutoresizingMaskIntoConstraints = false
        listStack.orientation = .vertical; listStack.alignment = .leading; listStack.spacing = 0
        let flipped = FlippedView(); flipped.translatesAutoresizingMaskIntoConstraints = false
        listStack.translatesAutoresizingMaskIntoConstraints = false
        listColumn.orientation = .vertical; listColumn.alignment = .leading; listColumn.spacing = 0
        listColumn.translatesAutoresizingMaskIntoConstraints = false
        listColumn.addArrangedSubview(listStack)
        listStack.widthAnchor.constraint(equalTo: listColumn.widthAnchor).isActive = true
        flipped.addSubview(listColumn)
        NSLayoutConstraint.activate([listColumn.leadingAnchor.constraint(equalTo: flipped.leadingAnchor), listColumn.trailingAnchor.constraint(equalTo: flipped.trailingAnchor), listColumn.topAnchor.constraint(equalTo: flipped.topAnchor), listColumn.bottomAnchor.constraint(equalTo: flipped.bottomAnchor)])
        listScroll.documentView = flipped; listScroll.hasVerticalScroller = true; listScroll.drawsBackground = false; listScroll.borderType = .noBorder
        listScroll.setAccessibilityLabel("Resources list")
        flipped.widthAnchor.constraint(equalTo: listScroll.contentView.widthAnchor).isActive = true
        let divider = Kit.divider(), vdivider = Kit.verticalDivider()
        let host = content
        for v in [bar, divider, listScroll, vdivider, detail] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; host.addSubview(v) }
        detail.wantsLayer = false
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: host.topAnchor, constant: 8), bar.leadingAnchor.constraint(equalTo: host.leadingAnchor, constant: 16), bar.trailingAnchor.constraint(equalTo: host.trailingAnchor, constant: -16),
            divider.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 8), divider.leadingAnchor.constraint(equalTo: host.leadingAnchor), divider.trailingAnchor.constraint(equalTo: host.trailingAnchor),
            listScroll.topAnchor.constraint(equalTo: divider.bottomAnchor), listScroll.bottomAnchor.constraint(equalTo: host.bottomAnchor), listScroll.leadingAnchor.constraint(equalTo: host.leadingAnchor), listScroll.widthAnchor.constraint(equalToConstant: 288),
            vdivider.leadingAnchor.constraint(equalTo: listScroll.trailingAnchor), vdivider.topAnchor.constraint(equalTo: divider.bottomAnchor), vdivider.bottomAnchor.constraint(equalTo: host.bottomAnchor), vdivider.widthAnchor.constraint(equalToConstant: 1),
            detail.leadingAnchor.constraint(equalTo: vdivider.trailingAnchor), detail.trailingAnchor.constraint(equalTo: host.trailingAnchor), detail.topAnchor.constraint(equalTo: divider.bottomAnchor), detail.bottomAnchor.constraint(equalTo: host.bottomAnchor),
        ])
        render()
    }

    /// The MCP page: pending requests over its tabs. The inventory container is the third; the others are new views over the
    /// same manager, card and model-search objects the page owned before, so nothing loads twice.
    private func buildMcpFrame() {
        gatewayManager.hostWindow = { [weak self] in self?.window }
        let servers = McpServersView(service: service, manager: gatewayManager, requests: pendingApprovals.center)
        let activity = McpActivityView(service: service, manager: gatewayManager)
        let gateway = McpGatewayView(settings: gatewaySettings)
        let inventory = McpInventoryView()
        let rules = McpRulesView(manager: gatewayManager, requests: requests)
        rulesView = rules
        let layout = McpLayoutView(pending: pendingApprovals, servers: servers, inventory: inventory, activity: activity, gateway: gateway, rules: rules)
        layout.onSelect = { [weak rules] tab in if tab == .rules { rules?.load() } }
        serversView = servers; activityView = activity; gatewayView = gateway; mcpLayout = layout
        servers.onCount = { [weak layout] n in layout?.setCount(.servers, n) }
        layout.setCount(.servers, servers.allRows.count)
        inventoryView = inventory
        inventory.onCount = { [weak layout] n in layout?.setCount(.inventory, n) }
        inventory.onQuery = { [weak self] q in self?.setQuery(q) }
        inventory.onWorkspace = { [weak self] root in self?.setWorkspace(root) }
        inventory.onComparing = { [weak self] on in self?.comparing = on; self?.render() }
        inventory.onSelect = { [weak self] key in self?.selectedKey = key; self?.render() }
        inventory.onRefresh = { [weak self] in self?.model.reload(); self?.refreshInventory() }
        inventory.managed = { [weak self] in self?.gatewayManager.serverRows ?? [] }
        gateway.onChange = { [weak self] in
            guard let self else { return }
            // The title tells the stored mode, never the draft.
            self.mcpLayout?.setGatewayMode(self.gatewaySettings.unavailable ? nil : self.gatewaySettings.stored?.mode)
            self.mcpLayout?.unsaved = self.gatewaySettings.hasChanges
        }
        layout.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(layout)
        NSLayoutConstraint.activate([layout.topAnchor.constraint(equalTo: content.topAnchor), layout.leadingAnchor.constraint(equalTo: content.leadingAnchor), layout.trailingAnchor.constraint(equalTo: content.trailingAnchor), layout.bottomAnchor.constraint(equalTo: content.bottomAnchor)])
    }

    /// The MCP page takes the keyboard when it opens, so Tab walks the page and not the terminal behind it.
    override var walksKeys: Bool { scope != .mcp }   // the MCP page keeps the order of its own (keyboardWalk)
    override func keyDown(with event: NSEvent) {
        guard scope == .mcp, event.keyCode == 48 else { return super.keyDown(with: event) }
        // A Tab that the focused control does not take comes up to here: go on from that control, not from the page.
        let from = (window?.firstResponder as? NSView).flatMap { $0.isDescendant(of: self) ? $0 : nil } ?? self
        if event.modifierFlags.contains(.shift) { window?.selectKeyView(preceding: from) } else { window?.selectKeyView(following: from) }
    }
    override func didShow() { if scope == .mcp { keyboardWalk(true) }; shown = true; model.reload(); model.loadInventory(); if scope == .mcp { pendingApprovals.center.load(); activityView?.load(); gatewaySettings.load(); gatewayManager.load(); if mcpLayout?.tab == .rules { rulesView?.load() } } }
    override func didHide() { shown = false; if scope == .mcp { keyboardWalk(false) } }
    /// The tables, drawers and forms of this page come and go, so AppKit keeps the order of Tab up to date while it is shown.
    private func keyboardWalk(_ on: Bool) {
        window?.autorecalculatesKeyViewLoop = on
        if on { window?.recalculateKeyViewLoop(); window?.makeFirstResponder(self) }
    }

    // MARK: Data

    func reload() { model.reload() }

    /// The model changed: the plugins tab goes in fallback mode, the shared workspace drops the selection, then the page renders as it always did.
    private func modelChanged() {
        if inventoryMode == .fallback, tab == .plugins { tab = .skills; selectedKey = nil }
        if seenWorkspace != workspace { seenWorkspace = workspace; selectedKey = nil; fileText = nil; fileError = nil }
        render()
    }

    func loadInventory() { model.loadInventory() }

    /// The Refresh button: a manual scan; the change event (or this reply's number) brings the new rows.
    func refreshInventory() {
        if scope == .mcp { activityView?.load(); gatewaySettings.load(); gatewayManager.load() }
        model.refreshInventory()
    }

    /// Window focus while the page is up asks for one revalidation (the daemon defers it by its floor).
    @objc func windowFocused() {
        guard shown else { return }
        model.loadInventory()
        if scope == .mcp { gatewaySettings.load(); gatewayManager.load() }
    }

    func fetchRaw(_ name: String) { model.fetchRaw(name) }

    func setWorkspace(_ root: String?) { selectedKey = nil; fileText = nil; fileError = nil; seenWorkspace = root; model.setWorkspace(root) }
    func setComparing(_ on: Bool) { comparing = on; viewMode.selected = on ? 1 : 0; selectedKey = nil; fileText = nil; fileError = nil; render() }

    private func showWorkspaceMenu() {
        let m = NSMenu()
        let all = NSMenuItem(title: "All workspaces", action: #selector(workspaceMenuPicked(_:)), keyEquivalent: ""); all.target = self; all.state = workspace == nil ? .on : .off
        m.addItem(all)
        for r in inventory?.roots ?? [] {
            let name = (r as NSString).lastPathComponent
            let it = NSMenuItem(title: name.isEmpty ? r : name, action: #selector(workspaceMenuPicked(_:)), keyEquivalent: ""); it.target = self
            it.representedObject = r; it.toolTip = r; it.state = workspace == r ? .on : .off
            m.addItem(it)
        }
        m.popUp(positioning: nil, at: NSPoint(x: 0, y: workspaceButton.bounds.height), in: workspaceButton)
    }

    @objc private func workspaceMenuPicked(_ sender: NSMenuItem) { setWorkspace(sender.representedObject as? String) }

    /// The inventory item behind the selected row key (D25: keys are item ids).
    var selectedItem: InventoryItem? { selectedKey.flatMap { k in inventory?.items.first { $0.id == k } } }

    func select(tab t: ResourceTab) {
        guard visibleTabs.contains(t) else { return }
        tab = t; selectedKey = nil; fileText = nil; fileError = nil
        tabs.selected = visibleTabs.firstIndex(of: t) ?? 0
        if t == .marketplace { scheduleMarket(immediately: true) }
        if t == .mcps, scope == .mcp { activityView?.load(); gatewaySettings.load() }
        render()
    }

    func setQuery(_ q: String) {
        query = q
        search.stringValue = q
        search.placeholderString = tab == .marketplace ? "Search the marketplace…" : "Search…"
        if tab == .marketplace { scheduleMarket(immediately: false) }
        render()
    }

    func controlTextDidChange(_ obj: Notification) { setQuery(search.stringValue) }

    /// Keys of the rows now listed, in order (test hooks).
    var visibleKeys: [String] { inventoryView?.list.rows.map(\.key) ?? listStack.arrangedSubviews.compactMap { v in rows.first { $0.value === v }?.key } }

    func setKind(_ k: Int) { marketKind = k; selectedKey = nil; scheduleMarket(immediately: true); render() }

    /// 400 ms after the last keystroke (today's debounce); a tab or section change fetches at once.
    private func scheduleMarket(immediately: Bool) {
        marketTimer?.invalidate()
        guard tab == .marketplace else { return }
        if immediately { fetchMarket() } else { marketTimer = Timer.scheduledTimer(withTimeInterval: 0.4, repeats: false) { [weak self] _ in self?.fetchMarket() } }
    }

    private func fetchMarket() {
        generation += 1; let g = generation
        marketLoading = true; marketError = nil; render()
        if marketKind == 0 {
            service.marketSkills(query) { [weak self] r in
                guard let self, g == self.generation else { return }
                self.marketLoading = false
                switch r { case let .success(s): self.marketSkills = s; case let .failure(e): self.marketError = e.message }
                self.render()
            }
        } else {
            service.marketMcps(query) { [weak self] r in
                guard let self, g == self.generation else { return }
                self.marketLoading = false
                switch r { case let .success(m): self.marketMcps = m.items; self.marketOpenBrowser = m.openBrowser; case let .failure(e): self.marketError = e.message }
                self.render()
            }
        }
    }

    func installPlugin(agent: String = "claude") {
        pluginInstalling = true; pluginResult = nil; render()
        service.installMuyaPlugin(agent: agent) { [weak self] r in
            guard let self else { return }
            self.pluginInstalling = false
            switch r { case let .success(m): self.pluginResult = (true, m); case let .failure(e): self.pluginResult = (false, e.message) }
            self.render()
        }
    }

    func install(skill s: MarketSkill, agent: String = "claude") {
        guard !s.githubUrl.isEmpty else { return }
        installing = s.name; render()
        service.installSkill(s, agent: agent) { [weak self] r in
            guard let self else { return }
            self.installing = nil
            switch r {
            case .success: self.report("✓ Installed \(s.name) for \(ResourcesLogic.agentTitle(agent))."); self.reload()
            case let .failure(e): self.report("Error: \(e.message)"); self.render()
            }
        }
    }

    func install(mcp m: MarketMcp, agent: String = "claude") {
        installing = m.name; render()
        service.installMcp(m, agent: agent) { [weak self] r in
            guard let self else { return }
            self.installing = nil
            switch r {
            case .success: self.report("✓ Installed \(m.name) for \(ResourcesLogic.agentTitle(agent))."); self.reload()
            case let .failure(e): self.report("Error: \(e.message)"); self.render()
            }
        }
    }

    // MARK: Selection

    func select(key: String) {
        if let inventoryView { inventoryView.open(key); return }
        selectedKey = key; fileText = nil; fileError = nil
        if inventoryMode == .inventory, tab != .marketplace {
            // D25: never the key as a path; only the scanner-set `file` of a file-backed row is read.
            if let it = selectedItem, case let .file(path) = InventoryLogic.detail(for: it) { openFile(path) }
            render(); return
        }
        let f = ResourcesLogic.filtered(resources, tab: tab, query: query)
        if tab == .skills, let s = f.skills.first(where: { $0.path == key }) { openSkill(s) }
        else if tab == .agents || tab == .hooks { openFile(key) }
        render()
    }

    private func openFile(_ path: String) {
        if let d = FileManager.default.contents(atPath: path), let s = String(data: d.prefix(512 * 1024), encoding: .utf8) { fileText = s } else { fileError = "Could not read the file." }
    }

    private func openSkill(_ s: ResourceItem) {
        for c in ResourcesLogic.skillFileCandidates(s) { if let d = FileManager.default.contents(atPath: c), let t = String(data: d.prefix(512 * 1024), encoding: .utf8) { fileText = t; return } }
        let names = ((try? FileManager.default.contentsOfDirectory(atPath: s.path)) ?? []).sorted()
        if let md = names.first(where: { $0.hasSuffix(".md") }) { openFile("\(s.path)/\(md)") } else { fileError = "No readable content found." }
    }

    // MARK: Render

    private var nowSecs: UInt64 { UInt64(Date().timeIntervalSince1970) }

    private func count(_ t: ResourceTab, _ legacy: (skills: [ResourceItem], agents: [ResourceItem], hooks: [ResourceItem], mcps: [ResourceMcp])) -> Int {
        if inventoryMode == .inventory { return inventory.map { InventoryLogic.items($0, tab: t, root: workspace, query: query).count } ?? 0 }
        switch t { case .skills: return legacy.skills.count; case .agents: return legacy.agents.count; case .hooks: return legacy.hooks.count; case .mcps: return legacy.mcps.count; default: return 0 }
    }

    /// The MCP page: its Inventory tab draws the model itself.
    private func renderInventoryTab(_ view: McpInventoryView) {
        let fallback = inventoryMode != .inventory
        let legacy = fallback ? ResourcesLogic.filtered(resources, tab: .mcps, query: query).mcps : nil
        renderedRows = legacy.map { $0.map { RenderedRow(key: "\($0.agent):\($0.name)", tool: $0.agent, kind: "mcp", name: $0.name, origin: "-", state: "-") } }
            ?? inventory.map { InventoryLogic.items($0, tab: .mcps, root: workspace, query: query).map { it in
                RenderedRow(key: it.id, tool: it.tool, kind: it.kind, name: it.name, origin: InventoryLogic.originLabel(it), state: InventoryLogic.stateLabel(InventoryLogic.effectiveState(it, in: workspace)))
            } } ?? []
        view.update(McpInventoryState(snapshot: inventory, legacy: legacy, error: fallback ? error : inventory == nil ? inventoryError : nil, loading: fallback ? loading : inventoryLoading,
                                      query: query, workspace: workspace, comparing: comparing && !fallback, selected: selectedKey))
        listBuilds = view.list.builds; lastListBuildMs = view.list.lastBuildMs
    }

    private func render() {
        if let inventoryView { renderInventoryTab(inventoryView); return }
        let counts = ResourcesLogic.filtered(resources, tab: tab, query: query)
        tabs.options = visibleTabs.map { t in t == .marketplace ? t.title : (tab == .marketplace ? t.title : "\(t.title)  \(count(t, counts))") }
        tabs.selected = visibleTabs.firstIndex(of: tab) ?? 0
        kinds.isHidden = tab != .marketplace; kinds.selected = marketKind
        search.placeholderString = tab == .marketplace ? "Search the marketplace…" : "Search…"
        refresh.isEnabled = inventoryMode == .inventory ? !inventoryLoading : !loading
        let inventoryTools = inventoryMode == .inventory && tab != .marketplace
        barTools.isHidden = !inventoryTools
        workspaceButton.title = "Workspace: " + (workspace.map { ($0 as NSString).lastPathComponent } ?? "All") + "  ⌄"
        viewMode.selected = comparing ? 1 : 0
        statusLine.stringValue = inventory.map { s in
            InventoryLogic.snapshotLabel(s, now: nowSecs) + (s.refreshing ? " · Refreshing…" : "") + (s.warnings.isEmpty ? "" : " · \(s.warnings.count) warning\(s.warnings.count == 1 ? "" : "s")")
        } ?? ""
        let specs = tab != .marketplace && inventoryMode == .inventory ? inventoryRowSpecs() : nil
        if let specs, specs == shownRows {
            for (k, r) in rows where r.selected != (k == selectedKey) { r.selected = k == selectedKey }
        } else {
            let t0 = CACurrentMediaTime()
            listStack.arrangedSubviews.forEach { listStack.removeArrangedSubview($0); $0.removeFromSuperview() }
            rows = [:]; renderedRows = []
            if tab == .marketplace { renderMarketList() } else if inventoryMode == .inventory { renderInventoryList(specs) } else { renderLocalList(counts) }
            shownRows = specs
            listBuilds += 1; lastListBuildMs = (CACurrentMediaTime() - t0) * 1000
        }
        renderDetail()
    }

    /// The inventory rows the list should show, as plain values; nil when it shows a note instead.
    private func inventoryRowSpecs() -> [RowSpec]? {
        guard let snap = inventory, snap.state == "ready" || !snap.items.isEmpty else { return nil }
        return InventoryLogic.items(snap, tab: tab, root: workspace, query: query).map { it in
            let icon: String = ["agent": "●", "hook": "ϟ", "mcp": "⏚", "plugin": "▣"][it.kind] ?? "◆"
            let meta = RenderedRow(key: it.id, tool: it.tool, kind: it.kind, name: it.name, origin: InventoryLogic.originLabel(it), state: InventoryLogic.stateLabel(InventoryLogic.effectiveState(it, in: workspace)))
            return RowSpec(meta: meta, icon: icon, title: InventoryLogic.title(it), subtitle: InventoryLogic.subtitle(it, root: workspace), detail: InventoryLogic.detailLine(it), badge: it.kind == "command" ? "Command" : nil)
        }
    }

    private func renderInventoryList(_ specs: [RowSpec]?) {
        guard let snap = inventory else {
            if let inventoryError { add(note(inventoryError, color: Theme.dynamic(.dangerText))) } else { add(note("Loading…", center: true, pad: 40)) }
            return
        }
        guard let specs else { add(note(InventoryLogic.snapshotLabel(snap, now: nowSecs), center: true, pad: 40)); return }
        if specs.isEmpty { add(note("No results")) }
        for r in specs {
            let color: NSColor = ["●": .systemGreen, "ϟ": .systemYellow, "⏚": .systemTeal, "▣": .systemOrange][r.icon] ?? .systemPurple
            let row = ResourceRow(icon: r.icon, iconColor: color, title: r.title, lines: [(r.subtitle, false), (r.detail, true)], badge: r.badge)
            addRow(key: r.meta.key, row, meta: r.meta)
        }
    }

    private func add(_ v: NSView) {
        listStack.addArrangedSubview(v)
        v.widthAnchor.constraint(equalTo: listStack.widthAnchor).isActive = true
    }

    private func note(_ text: String, color: NSColor = Theme.dynamic(.textMuted), center: Bool = false, pad: CGFloat = 12) -> NSView {
        let l = NSTextField(wrappingLabelWithString: text)
        l.font = .systemFont(ofSize: 12); l.textColor = color; l.alignment = center ? .center : .left
        let box = NSView(); l.translatesAutoresizingMaskIntoConstraints = false; box.addSubview(l)
        NSLayoutConstraint.activate([l.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14), l.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -14), l.topAnchor.constraint(equalTo: box.topAnchor, constant: pad), l.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -pad)])
        return box
    }

    private func addRow(key: String, _ row: ResourceRow, meta: RenderedRow? = nil) {
        row.selected = selectedKey == key
        row.onSelect = { [weak self] in self?.select(key: key) }
        rows[key] = row; add(row)
        guard tab != .marketplace else { return }
        // Legacy rows carry no origin or state: the dash keeps "rendered rows" one shape in both modes.
        let kind = ["skill", "agent", "hook", "mcp"][min(tab.rawValue, 3)]
        let tool = tab == .mcps ? String(key.split(separator: ":", maxSplits: 1).first ?? "") : "claude"
        renderedRows.append(meta ?? RenderedRow(key: key, tool: tool, kind: kind, name: row.titleText, origin: "-", state: "-"))
    }

    private func renderLocalList(_ f: (skills: [ResourceItem], agents: [ResourceItem], hooks: [ResourceItem], mcps: [ResourceMcp])) {
        if loading { add(note("Loading…", center: true, pad: 40)); return }
        if let error { add(note(error, color: Theme.dynamic(.dangerText))); return }
        switch tab {
        case .skills: if f.skills.isEmpty { add(note("No results")) }; for s in f.skills { addRow(key: s.path, ResourceRow(icon: "◆", iconColor: .systemPurple, title: s.name, lines: [])) }
        case .agents: if f.agents.isEmpty { add(note("No results")) }; for a in f.agents { addRow(key: a.path, ResourceRow(icon: "●", iconColor: .systemGreen, title: a.name, lines: [])) }
        case .hooks: if f.hooks.isEmpty { add(note("No results")) }; for h in f.hooks { addRow(key: h.path, ResourceRow(icon: "ϟ", iconColor: .systemYellow, title: h.name, lines: [])) }
        case .mcps:
            if f.mcps.isEmpty { add(note("No results")) }
            for m in f.mcps { addRow(key: "\(m.agent):\(m.name)", ResourceRow(icon: "⏚", iconColor: .systemTeal, title: m.agent == "claude" ? m.name : "\(m.name)  · \(m.agent == "codex" ? "Codex" : m.agent)", lines: [(m.description, false), (m.command, true)])) }
        case .plugins, .marketplace: break
        }
    }

    private func renderMarketList() {
        add(pluginCard())
        if marketLoading { add(note("Loading…", center: true, pad: 40)); return }
        if let marketError { add(note(marketError, color: Theme.dynamic(.dangerText))); return }
        if marketKind == 0 {
            if marketSkills.isEmpty { add(note("No results", center: true, pad: 20)) }
            for (i, s) in marketSkills.enumerated() {
                if i == 0 && s.featured { add(ResourceHeading("✨ @st4unch", accent: true)) }
                if i > 0 && !s.featured && marketSkills[i - 1].featured { add(ResourceHeading("All skills", accent: false)) }
                let meta = (s.stars.isEmpty || s.stars == "—") ? "" : "★ \(s.stars)" + (s.author.isEmpty ? "" : " · @\(s.author)")
                addRow(key: s.name, ResourceRow(icon: "◆", iconColor: .systemPurple, title: s.name, lines: [(meta, false), (s.description, false)], install: installing == s.name ? "…" : "Install", onInstall: { [weak self] in self?.install(skill: s) }, installEnabled: installing != s.name && !s.githubUrl.isEmpty))
            }
        } else {
            if marketOpenBrowser {
                add(note("Could not load the Glama.ai MCP list.", color: Theme.dynamic(.warningText)))
                let b = ThemedButton("Open in browser", style: .ghost); b.onClick = { NSWorkspace.shared.open(URL(string: "https://glama.ai/mcp/servers")!) }
                let box = NSView(); b.translatesAutoresizingMaskIntoConstraints = false; box.addSubview(b)
                NSLayoutConstraint.activate([b.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14), b.topAnchor.constraint(equalTo: box.topAnchor), b.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -8)]); add(box)
            }
            if marketMcps.isEmpty && !marketOpenBrowser { add(note("No results", center: true, pad: 20)) }
            for m in marketMcps { addRow(key: m.name, ResourceRow(icon: "⏚", iconColor: .systemTeal, title: m.name, lines: [(m.description, false)], install: installing == m.name ? "…" : "Install", onInstall: { [weak self] in self?.install(mcp: m) }, installEnabled: installing != m.name && !m.command.isEmpty)) }
        }
    }

    /// The pinned card: Muya's own plugin, visible on every marketplace section.
    private func pluginCard() -> NSView {
        let card = ThemedBox(.card)
        let title = NSTextField(labelWithString: "Muya plugin (muya-mcp)"); title.font = .systemFont(ofSize: 12, weight: .semibold); title.textColor = Theme.dynamic(.text)
        let body = NSTextField(wrappingLabelWithString: "Muya connects its tools to Claude, Codex and opencode by itself. Install puts them back if you removed them; for Claude it also adds the guide (needs git)."); body.font = .systemFont(ofSize: 11); body.textColor = Theme.dynamic(.textMuted)
        let b = ThemedButton(pluginInstalling ? "Loading…" : "Install", style: .ghost); b.onClick = { [weak self] in self?.installPlugin() }; b.isEnabled = !pluginInstalling
        b.setAccessibilityLabel("Install the Muya plugin")
        let codex = ThemedButton("Install in Codex", style: .ghost)
        codex.onClick = { [weak self] in self?.installPlugin(agent: "codex") }
        codex.isEnabled = !pluginInstalling
        let opencode = ThemedButton("Install in opencode", style: .ghost)
        opencode.onClick = { [weak self] in self?.installPlugin(agent: "opencode") }
        opencode.isEnabled = !pluginInstalling
        var views: [NSView] = [title, body, Kit.hstack([b, codex], spacing: 8), opencode]   // three do not fit beside each other in the list's column
        if let r = pluginResult {
            let l = NSTextField(wrappingLabelWithString: (r.ok ? "✓ " : "✗ ") + r.message); l.font = .systemFont(ofSize: 11); l.textColor = Theme.dynamic(r.ok ? .successText : .dangerText); views.append(l)
        }
        let s = NSStackView(views: views); s.orientation = .vertical; s.alignment = .leading; s.spacing = 4
        s.translatesAutoresizingMaskIntoConstraints = false; card.addSubview(s)
        let wrap = NSView(); card.translatesAutoresizingMaskIntoConstraints = false; wrap.addSubview(card)
        NSLayoutConstraint.activate([
            s.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 12), s.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -12), s.topAnchor.constraint(equalTo: card.topAnchor, constant: 10), s.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -10),
            card.leadingAnchor.constraint(equalTo: wrap.leadingAnchor, constant: 12), card.trailingAnchor.constraint(equalTo: wrap.trailingAnchor, constant: -12), card.topAnchor.constraint(equalTo: wrap.topAnchor, constant: 12), card.bottomAnchor.constraint(equalTo: wrap.bottomAnchor, constant: -6),
        ])
        return wrap
    }

    // MARK: Detail

    private func renderDetail() {
        let key = detailKey()
        if let key, key == shownDetail, !detail.subviews.isEmpty { return }
        shownDetail = key
        detail.subviews.forEach { $0.removeFromSuperview() }
        let v: NSView
        if tab == .marketplace {
            if let key = selectedKey, marketKind == 0, let s = marketSkills.first(where: { $0.name == key }) { v = skillDetail(s) }
            else if let key = selectedKey, marketKind == 1, let m = marketMcps.first(where: { $0.name == key }) { v = mcpDetail(m) }
            else { v = emptyDetail() }
        } else if inventoryMode == .inventory {
            v = inventoryDetail()
        } else if let key = selectedKey {
            if tab == .mcps { if let m = resources.mcps.first(where: { "\($0.agent):\($0.name)" == key }) { v = localMcpDetail(m) } else { v = emptyDetail() } }
            else { v = fileDetail(path: key) }
        } else { v = emptyDetail() }
        v.translatesAutoresizingMaskIntoConstraints = false
        detail.addSubview(v)
        NSLayoutConstraint.activate([v.leadingAnchor.constraint(equalTo: detail.leadingAnchor), v.trailingAnchor.constraint(equalTo: detail.trailingAnchor), v.topAnchor.constraint(equalTo: detail.topAnchor), v.bottomAnchor.constraint(equalTo: detail.bottomAnchor)])
    }

    /// Everything the inventory detail pane shows; nil (always rebuild) outside the inventory list.
    private func detailKey() -> String? {
        guard tab != .marketplace, inventoryMode == .inventory, let s = inventory else { return nil }
        if comparing { return "compare|\(tab.rawValue)|\(query)|\(s.roots)|\(s.generation)|\(s.items.count)" }
        if let it = selectedItem { return "item|\(it.id)|\(InventoryLogic.originLabel(it))|\(InventoryLogic.fieldsText(it, root: workspace))|\(fileText ?? "")|\(fileError ?? "")" }
        return "status|\(statusLines(s))"
    }

    private func inventoryDetail() -> NSView {
        if comparing { return compareView() }
        guard let it = selectedItem else { return statusPanel() }
        switch InventoryLogic.detail(for: it) {
        case let .file(path): return fileDetail(path: path)
        case .fields:
            var v: [NSView] = [heading(it.name, InventoryLogic.originLabel(it))]
            for (k, val) in InventoryLogic.fields(it, root: workspace) where k != "Name" { v.append(box(k, val, mono: false)) }
            return panel(v)
        }
    }

    /// Nothing selected: the scan's own status (tools, sources that need attention, warnings).
    private func statusPanel() -> NSView {
        guard let s = inventory else { return emptyDetail() }
        let l = statusLines(s)
        var v: [NSView] = [heading("Inventory", l.scanned)]
        if !l.tools.isEmpty { v.append(box("Tools", l.tools.joined(separator: "\n"), mono: false)) }
        if !l.attention.isEmpty { v.append(box("Sources", l.attention.joined(separator: "\n"), mono: false)) }
        if !l.warnings.isEmpty { v.append(box("Warnings", l.warnings.joined(separator: "\n"), mono: false)) }
        return panel(v)
    }

    private func statusLines(_ s: InventorySnapshot) -> (scanned: String, tools: [String], attention: [String], warnings: [String]) {
        let tools = s.tools.map { t in "\(t.tool): " + (t.installed ? "installed" + (t.version.isEmpty ? "" : ", \(t.version)") : (t.lookup == "timed-out" ? "lookup timed out" : "not installed")) }
        let lookup = Dictionary(s.tools.map { ($0.tool, $0.lookup) }) { a, _ in a }
        let attention = s.sources.filter { $0.status != "ok" }.map { src in
            "\(src.id)\(src.root.isEmpty ? "" : " (\((src.root as NSString).lastPathComponent))"): " + InventoryLogic.sourceLabel(status: src.status, code: src.code, toolLookup: lookup[src.tool] ?? "")
        }
        return (InventoryLogic.snapshotLabel(s, now: nowSecs), tools, attention, s.warnings.map { "\(InventoryLogic.warningLabel($0.code)): \($0.path)" })
    }

    #if MUYA_TEST_HOOKS
    var barHeight: CGFloat { inventoryView?.barHeight ?? barStack.frame.height }
    var detailHeight: CGFloat { inventoryView?.list.frame.height ?? detail.frame.height }
    #endif

    /// Item x workspace: a filled dot when active there, a hollow dot (state label as tooltip) when present but not active, a dash when it does not apply.
    private func compareView() -> NSView {
        guard let s = inventory else { return emptyDetail() }
        let roots = s.roots
        let matrix = InventoryLogic.compare(InventoryLogic.items(s, tab: tab, root: nil, query: query), roots: roots)
        let grid = NSStackView(); grid.orientation = .vertical; grid.alignment = .leading; grid.spacing = 6
        func cellLabel(_ text: String, width: CGFloat, color: NSColor, tip: String? = nil, center: Bool = true) -> NSTextField {
            let l = NSTextField(labelWithString: text); l.font = .systemFont(ofSize: 12); l.textColor = color; l.alignment = center ? .center : .left
            l.lineBreakMode = .byTruncatingTail; l.toolTip = tip
            l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalToConstant: width).isActive = true
            return l
        }
        let head = NSStackView(views: [cellLabel("Item", width: 240, color: Theme.dynamic(.textMuted), center: false)] + roots.map { cellLabel(($0 as NSString).lastPathComponent, width: 90, color: Theme.dynamic(.textMuted), tip: $0) })
        head.spacing = 8; grid.addArrangedSubview(head)
        if matrix.isEmpty { grid.addArrangedSubview(cellLabel("No results", width: 240, color: Theme.dynamic(.textFaint), center: false)) }
        for (it, cells) in matrix {
            var views: [NSView] = [cellLabel("\(it.name)  · \(InventoryLogic.originLabel(it))", width: 240, color: Theme.dynamic(.text), tip: it.sourcePath, center: false)]
            for (i, c) in cells.enumerated() {
                let tip: String, text: String, color: NSColor
                switch InventoryLogic.cell(c) {
                case .filled: text = "●"; color = Theme.dynamic(.successText); tip = InventoryLogic.stateLabel("active")
                case let .hollow(label): text = "○"; color = Theme.dynamic(.textMuted); tip = label
                case .dash: text = "–"; color = Theme.dynamic(.textFaint); tip = "Does not apply"
                }
                let l = cellLabel(text, width: 90, color: color, tip: tip)
                l.setAccessibilityLabel("\(it.name) in \((roots[i] as NSString).lastPathComponent): \(tip)")
                views.append(l)
            }
            let r = NSStackView(views: views); r.spacing = 8; grid.addArrangedSubview(r)
        }
        let flipped = FlippedView(); grid.translatesAutoresizingMaskIntoConstraints = false; flipped.addSubview(grid)
        NSLayoutConstraint.activate([grid.leadingAnchor.constraint(equalTo: flipped.leadingAnchor, constant: 20), grid.topAnchor.constraint(equalTo: flipped.topAnchor, constant: 16), grid.bottomAnchor.constraint(equalTo: flipped.bottomAnchor, constant: -16), flipped.trailingAnchor.constraint(greaterThanOrEqualTo: grid.trailingAnchor, constant: 20)])
        let sc = NSScrollView(); sc.documentView = flipped; sc.hasVerticalScroller = true; sc.hasHorizontalScroller = true; sc.drawsBackground = false; sc.borderType = .noBorder
        sc.setAccessibilityLabel("Compare matrix")
        flipped.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([flipped.topAnchor.constraint(equalTo: sc.contentView.topAnchor), flipped.leadingAnchor.constraint(equalTo: sc.contentView.leadingAnchor), flipped.widthAnchor.constraint(greaterThanOrEqualTo: sc.contentView.widthAnchor)])
        return sc
    }

    private func emptyDetail() -> NSView {
        let l = NSTextField(labelWithString: "Select an item"); l.font = .systemFont(ofSize: 12); l.textColor = Theme.dynamic(.textFaint)
        let v = NSView(); l.translatesAutoresizingMaskIntoConstraints = false; v.addSubview(l)
        NSLayoutConstraint.activate([l.centerXAnchor.constraint(equalTo: v.centerXAnchor), l.centerYAnchor.constraint(equalTo: v.centerYAnchor)])
        return v
    }

    /// A vertical stack in a scroll view: content taller than the pane scrolls instead of being cut off.
    private func panel(_ views: [NSView]) -> NSView {
        let s = NSStackView(views: views); s.orientation = .vertical; s.alignment = .leading; s.spacing = 14
        let v = FlippedView(); s.translatesAutoresizingMaskIntoConstraints = false; v.addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: 20), s.trailingAnchor.constraint(equalTo: v.trailingAnchor, constant: -20), s.topAnchor.constraint(equalTo: v.topAnchor, constant: 20), s.bottomAnchor.constraint(equalTo: v.bottomAnchor, constant: -20)])
        for x in views { if x is ThemedBox || x is NSTextField { x.widthAnchor.constraint(lessThanOrEqualTo: s.widthAnchor).isActive = true } }
        let sc = NSScrollView(); sc.documentView = v; sc.hasVerticalScroller = true; sc.drawsBackground = false; sc.borderType = .noBorder
        v.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([v.topAnchor.constraint(equalTo: sc.contentView.topAnchor), v.leadingAnchor.constraint(equalTo: sc.contentView.leadingAnchor), v.widthAnchor.constraint(equalTo: sc.contentView.widthAnchor)])
        return sc
    }

    private func heading(_ name: String, _ sub: String?) -> NSView {
        let t = NSTextField(labelWithString: name); t.font = .systemFont(ofSize: 14, weight: .semibold); t.textColor = Theme.dynamic(.text)
        guard let sub, !sub.isEmpty else { return t }
        let s = NSTextField(labelWithString: sub); s.font = .systemFont(ofSize: 12); s.textColor = Theme.dynamic(.textMuted)
        let st = NSStackView(views: [t, s]); st.orientation = .vertical; st.alignment = .leading; st.spacing = 2
        return st
    }

    private func box(_ label: String, _ value: String, mono: Bool = true) -> NSView {
        let b = ThemedBox(.card)
        let l = NSTextField(labelWithString: label.uppercased()); l.font = .systemFont(ofSize: 10); l.textColor = Theme.dynamic(.textMuted)
        let t = NSTextField(wrappingLabelWithString: value); t.font = mono ? ThemeFont.mono(12) : .systemFont(ofSize: 12); t.textColor = Theme.dynamic(.text); t.isSelectable = true
        let s = NSStackView(views: [l, t]); s.orientation = .vertical; s.alignment = .leading; s.spacing = 4
        s.translatesAutoresizingMaskIntoConstraints = false; b.addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: b.leadingAnchor, constant: 12), s.trailingAnchor.constraint(equalTo: b.trailingAnchor, constant: -12), s.topAnchor.constraint(equalTo: b.topAnchor, constant: 10), s.bottomAnchor.constraint(equalTo: b.bottomAnchor, constant: -10)])
        return b
    }

    private func wideButton(_ title: String, enabled: Bool, primary: Bool = true, _ action: @escaping () -> Void) -> NSView {
        let b = ThemedButton(title, style: primary ? .primary : .ghost); b.onClick = action; b.isEnabled = enabled; b.setAccessibilityLabel(title)
        return b
    }

    private func localMcpDetail(_ m: ResourceMcp) -> NSView {
        var v: [NSView] = [heading(m.name, nil)]
        if !m.description.isEmpty { v.append(label(m.description)) }
        v.append(box("Command / URL", m.command))
        return panel(v)
    }

    private func label(_ s: String) -> NSTextField {
        let l = NSTextField(wrappingLabelWithString: s); l.font = .systemFont(ofSize: 12); l.textColor = Theme.dynamic(.text); l.isSelectable = true
        return l
    }

    private func skillDetail(_ s: MarketSkill) -> NSView {
        var v: [NSView] = [heading(s.name, s.author.isEmpty ? nil : "@\(s.author) · skillsmp.com")]
        if !s.stars.isEmpty && s.stars != "—" { v.append(label("★ \(s.stars)")) }
        if !s.description.isEmpty { v.append(label(s.description)) }
        if !s.githubUrl.isEmpty {
            let link = ThemedButton(s.githubUrl, style: .ghost); link.onClick = { if ResourcesLogic.isHttps(s.githubUrl) { NSWorkspace.shared.open(URL(string: s.githubUrl)!) } }
            v.append(box("GitHub", s.githubUrl)); v.append(link)
        }
        v.append(wideButton(installing == s.name ? "Loading…" : ResourcesLogic.skillInstallLabel, enabled: installing != s.name && !s.githubUrl.isEmpty) { [weak self] in self?.install(skill: s) })
        v.append(wideButton("Install in Codex", enabled: installing != s.name && !s.githubUrl.isEmpty, primary: false) { [weak self] in self?.install(skill: s, agent: "codex") })
        v.append(wideButton("Install in opencode", enabled: installing != s.name && !s.githubUrl.isEmpty, primary: false) { [weak self] in self?.install(skill: s, agent: "opencode") })
        return panel(v)
    }

    private func mcpDetail(_ m: MarketMcp) -> NSView {
        var v: [NSView] = [heading(m.name, m.source)]
        if !m.description.isEmpty { v.append(label(m.description)) }
        if !m.command.isEmpty { v.append(box("Command", m.command + (m.args.isEmpty ? "" : "\n" + m.args.joined(separator: " ")))) }
        if !m.command.isEmpty {
            v.append(wideButton(installing == m.name ? "Ekleniyor…" : ResourcesLogic.mcpInstallLabel, enabled: installing != m.name) { [weak self] in self?.install(mcp: m) })
            v.append(wideButton("Install in Codex", enabled: installing != m.name, primary: false) { [weak self] in self?.install(mcp: m, agent: "codex") })
            v.append(wideButton("Install in opencode", enabled: installing != m.name, primary: false) { [weak self] in self?.install(mcp: m, agent: "opencode") })
        } else if ResourcesLogic.isHttps(m.source) {
            v.append(wideButton("Open on Glama.ai", enabled: true, primary: false) { if let u = URL(string: m.source), ResourcesLogic.isHttps(m.source) { NSWorkspace.shared.open(u) } })
        }
        return panel(v)
    }

    private func fileDetail(path: String) -> NSView {
        let name = (path as NSString).lastPathComponent
        let head = NSTextField(labelWithString: name); head.font = ThemeFont.mono(12); head.textColor = Theme.dynamic(.textMuted)
        let tv = NSTextView(); tv.isEditable = false; tv.drawsBackground = false; tv.font = ThemeFont.mono(12); tv.textColor = Theme.dynamic(.text)
        tv.textContainerInset = NSSize(width: 12, height: 12)
        tv.string = fileText ?? fileError ?? "Loading…"
        if fileError != nil { tv.textColor = Theme.dynamic(.dangerText) }
        tv.isVerticallyResizable = true; tv.autoresizingMask = [.width]
        tv.setAccessibilityLabel("File contents")
        let sc = NSScrollView(); sc.documentView = tv; sc.hasVerticalScroller = true; sc.drawsBackground = false
        let bar = NSView(); head.translatesAutoresizingMaskIntoConstraints = false; bar.addSubview(head)
        NSLayoutConstraint.activate([head.leadingAnchor.constraint(equalTo: bar.leadingAnchor, constant: 16), head.centerYAnchor.constraint(equalTo: bar.centerYAnchor), bar.heightAnchor.constraint(equalToConstant: 30)])
        let sep = Kit.divider()
        let v = NSView()
        for x in [bar, sep, sc] as [NSView] { x.translatesAutoresizingMaskIntoConstraints = false; v.addSubview(x) }
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: v.topAnchor), bar.leadingAnchor.constraint(equalTo: v.leadingAnchor), bar.trailingAnchor.constraint(equalTo: v.trailingAnchor),
            sep.topAnchor.constraint(equalTo: bar.bottomAnchor), sep.leadingAnchor.constraint(equalTo: v.leadingAnchor), sep.trailingAnchor.constraint(equalTo: v.trailingAnchor),
            sc.topAnchor.constraint(equalTo: sep.bottomAnchor), sc.leadingAnchor.constraint(equalTo: v.leadingAnchor), sc.trailingAnchor.constraint(equalTo: v.trailingAnchor), sc.bottomAnchor.constraint(equalTo: v.bottomAnchor),
        ])
        return v
    }

    // MARK: Create with Claude

    private var createSheet: NSWindow?

    /// What the sheet's Create button does: Claude Code opens in a new terminal with the wrapped request.
    func createWith(kind: String, request: String, agent: String = "claude") {
        if agent == "codex" {
            openCodex("Create \(kind)", ResourcesLogic.createPrompt(kind: kind, request: request, agent: agent))
            return
        }
        if agent == "opencode" {
            openOpencode("Create \(kind)", ResourcesLogic.createPrompt(kind: kind, request: request, agent: agent))
            return
        }
        let mode = permissionMode()
        openTerminal("Create \(kind)", ResourcesLogic.createCommand(prompt: ResourcesLogic.createPrompt(kind: kind, request: request), mode: mode, claude: claudeProgram()), .claude(mode: mode))
    }

    func showCreate() {
        guard let win = window, createSheet == nil else { return }
        let agent = ThemedSegmented(options: ["Claude Code", "Codex", "opencode"]); agent.setAccessibilityLabel("Agent")
        let kind = ThemedSegmented(options: ["Skill", "Agent", "Hook", "MCP"]); kind.setAccessibilityLabel("What to create")
        let text = DialogTextView(); text.isRichText = false; text.font = .systemFont(ofSize: 13); text.setAccessibilityLabel("What should the agent create?")
        let sc = NSScrollView(); sc.documentView = text; sc.hasVerticalScroller = true; sc.borderType = .lineBorder
        sc.heightAnchor.constraint(equalToConstant: 96).isActive = true
        let hint = Kit.helper("Describe what to create. The selected agent opens in a new terminal.")
        let go = ThemedButton("Create", style: .primary), cancel = ThemedButton("Cancel", style: .ghost)
        let sheet = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 440, height: 282), styleMask: [.titled], backing: .buffered, defer: false)
        sheet.title = "Create with agent"
        let stack = Kit.vstack([Kit.label("Create with agent", size: 15, bold: true), agent, kind, sc, hint, Kit.hstack([NSView(), cancel, go])], spacing: 12, alignment: .leading)
        stack.translatesAutoresizingMaskIntoConstraints = false
        sheet.contentView = NSView(); sheet.contentView!.addSubview(stack)
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: sheet.contentView!.leadingAnchor, constant: 20), stack.trailingAnchor.constraint(equalTo: sheet.contentView!.trailingAnchor, constant: -20), stack.topAnchor.constraint(equalTo: sheet.contentView!.topAnchor, constant: 18), stack.bottomAnchor.constraint(lessThanOrEqualTo: sheet.contentView!.bottomAnchor, constant: -16), sc.widthAnchor.constraint(equalTo: stack.widthAnchor)])
        cancel.onClick = { [weak self] in win.endSheet(sheet); self?.createSheet = nil }
        go.onClick = { [weak self] in
            let req = text.string.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !req.isEmpty else { hint.stringValue = "Please describe what you want to create."; hint.textColor = Theme.dynamic(.dangerText); return }
            let k = ["Skill", "Agent", "Hook", "MCP"][kind.selected]
            win.endSheet(sheet); self?.createSheet = nil
            self?.createWith(kind: k, request: req, agent: ["claude", "codex", "opencode"][agent.selected])
        }
        createSheet = sheet
        win.beginFittedSheet(sheet)
    }
}

private final class FlippedView: NSView { override var isFlipped: Bool { true } }

private extension Array { subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil } }
