// The Servers tab (docs/prd-mcp-redesign.md): search and filters, one sortable table of every MCP server Muya knows, and the drawer with
// one server. All data and every action belong to `GatewayManager`; this view keeps what the person chose (filters, order, selection).

import AppKit

@MainActor
final class McpServersView: NSView, NSSearchFieldDelegate {
    private let service: ResourcesService
    private let manager: GatewayManager
    private let requests: RequestCenter
    private var revealKey: String?
    let inspector: McpServerDrawer
    private let list = McpTable(McpColumns.servers, label: "MCP servers")
    private var split: McpSplit!
    private(set) var inspectorState = McpPageLogic.InspectorState()

    private(set) var allRows: [McpRow] = []
    private(set) var visibleRows: [McpRow] = []
    private(set) var filter = McpFilter()
    private var names: [String: String] = [:]
    /// Told when the number of servers may have changed (the tab shows it).
    var onCount: ((Int) -> Void)?

    private var search: NSSearchField!
    private var workspaces: ThemedSelect!, owners: ThemedSelect!, statuses: ThemedSelect!
    private var workspaceOptions: [McpOption] = [], statusOptions: [McpOption] = []
    private var more: ModalButton!, clear: ModalButton!, refresh: ModalButton!
    private let countLabel = Kit.label("", size: 12, color: Theme.dynamic(.textMuted))
    private let top = Kit.vstack([], spacing: 8)
    private var banner: McpCallout?
    private var shownBanner = ""

    // What the live checks and the page ask for
    var query: String { filter.query }
    var owner: String { filter.owner.isEmpty ? McpPageLogic.allOwners : filter.owner }
    var selectedKey: String? { inspectorState.selection }
    var countText: String { countLabel.stringValue }
    var bannerText: String { shownBanner }
    var listBuilds: Int { list.builds }
    var scrollOffset: CGFloat { list.scroll.contentView.bounds.origin.y }
    var inspectorVisible: Bool { inspectorState.visible }
    var selectionVisible: Bool { window?.layoutIfNeeded(); return inspectorState.selection.map(list.isVisible) ?? false }
    var fullyVisibleRowCount: Int { window?.layoutIfNeeded(); return list.fullyVisibleRows }
    var emptyText: String { list.empty.isHidden ? "" : list.empty.text }
    var sort: McpSort? { list.sort }

    init(service: ResourcesService, manager: GatewayManager, requests: RequestCenter) {
        self.service = service; self.manager = manager; self.requests = requests
        inspector = McpServerDrawer(service: service, manager: manager, requests: requests)
        super.init(frame: .zero)
        list.requests = requests
        build()
        NotificationCenter.default.addObserver(self, selector: #selector(requestsChanged), name: RequestCenter.changed, object: requests)
        manager.onChange = { [weak self] in self?.reload() }
        reload()
    }
    required init?(coder: NSCoder) { fatalError() }

    private func build() {
        search = McpUI.search("Search servers or projects…", label: "Search servers", width: 240, delegate: self)
        workspaces = McpUI.select("Workspace", width: 160) { [weak self] i in guard let self else { return }; self.change { $0.workspace = self.workspaceOptions[i].value } }
        owners = McpUI.select("Managed by", width: 128) { [weak self] i in self?.setOwner(McpPageLogic.ownerFilters[i]) }
        owners.titles = McpPageLogic.ownerFilters
        statuses = McpUI.select("Status", width: 132) { [weak self] i in guard let self else { return }; self.change { $0.status = self.statusOptions[i].value } }
        more = McpUI.button("Filters", .listFilter, help: "Filter by status, connection and switch") { [weak self] in self?.showFilters() }
        clear = McpUI.button("Clear", help: "Clear the search and every filter") { [weak self] in self?.clearFilters() }
        refresh = McpUI.icon(.refresh, "Refresh servers and their status") { [weak self] in self?.manager.load(refreshHealth: true) }
        countLabel.setAccessibilityLabel("Server count")
        countLabel.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(700), for: .horizontal)
        let gap = NSView(); gap.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let bar = Kit.hstack([search, workspaces, owners, statuses, more, clear, gap, countLabel, refresh], spacing: 8); bar.distribution = .fill
        top.translatesAutoresizingMaskIntoConstraints = false; McpUI.fill(top, bar)
        split = McpSplit(main: list, drawer: inspector.drawer)
        split.translatesAutoresizingMaskIntoConstraints = false
        addSubview(top); addSubview(split)
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: topAnchor, constant: 12), top.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), top.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            split.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 10), split.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), split.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16), split.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -14),
        ])
        split.onMode = { [weak self] _ in DispatchQueue.main.async { self?.refreshMode() } }

        list.onSort = { [weak self] id in guard let self else { return }; self.list.sort = self.list.sort?.clicked(id) ?? McpSort(column: id); self.reload() }
        list.onClick = { [weak self] key in self?.select(key: key, open: true) }
        list.onToggle = { [weak self] key, on in if let r = self?.row(key) { self?.toggle(r, on) } }
        list.onMenu = { [weak self] key, v in if let r = self?.row(key) { self?.showMenu(r, under: v) } }
        list.onKey = { [weak self] k in self?.handleKey(k) ?? false }
        inspector.drawer.onClose = { [weak self] in _ = self?.closeInspector() }
        inspector.onToggle = { [weak self] r, on in self?.toggle(r, on) }
        inspector.onAction = { [weak self] a, r in self?.run(a, r) }
        inspector.onSearchInside = { [weak self] r, on in self?.manager.setSearchInside(r.name, on) { [weak self] ok in if !ok { self?.reload() } } }
        inspector.onMenu = { [weak self] r, v in self?.showMenu(r, under: v) }
        inspector.onWide = { [weak self] on in self?.split.wide = on }
    }

    override func layout() {
        // A narrow page keeps the status filter in the Filters menu only.
        statuses.isHidden = bounds.width < 940
        super.layout()
    }

    /// Beside the table from 1050 points of page width, over it below. Called when the width crosses the line (and by the live checks).
    func refreshMode() {
        guard bounds.width > 0 else { return }
        let overlay = McpPageLogic.usesOverlay(width: bounds.width)
        guard overlay != inspectorState.overlay else { return }
        inspectorState.overlay = overlay
        // Going narrow keeps an open drawer open.
        inspectorState.overlayOpen = overlay && inspectorState.selection != nil
        applyLayout()
    }
    private func applyLayout() { split.open = inspectorState.visible }

    // MARK: Data

    private func row(_ key: String) -> McpRow? { allRows.first { $0.key == key } }

    @objc private func requestsChanged() {
        list.show(visibleRows.map(cells))
        if let key = selectedKey, let r = row(key) { inspector.show(r, names: names) }
    }

    /// The manager's data changed: redraw what differs, keep the filters, the order, the selection and the scroll position.
    func reload() {
        allRows = manager.serverRows
        names = McpTableLogic.projectNames(allRows.map(\.scopePath))
        visibleRows = McpTableLogic.sort(McpTableLogic.filter(allRows, filter), list.sort)
        inspectorState.select(McpPageLogic.reconcile(selection: inspectorState.selection, rows: allRows), open: false)
        countLabel.stringValue = McpPageLogic.countText(shown: visibleRows.count, total: allRows.count)
        onCount?(allRows.count)
        fillFilters()
        showBanner()
        list.show(visibleRows.map(cells))
        list.select(inspectorState.selection)
        if let e = manager.loadError, allRows.count <= 1 { list.empty.show("Could not load servers: \(e)", icon: .circleX, danger: true, action: ("Try Again", { [weak self] in self?.manager.load() })) }
        else if visibleRows.isEmpty { list.empty.show(manager.loading ? "Loading servers…" : "No server matches the search and filters.", icon: .server, action: manager.loading ? nil : ("Clear Filters", { [weak self] in self?.clearFilters() })) }
        else { list.empty.show("", icon: .server) }
        if let key = inspectorState.selection, let r = row(key) { inspector.show(r, names: names) }
        applyLayout()
        if let key = revealKey, row(key) != nil { openRequest(key) }
    }

    private func cells(_ r: McpRow) -> McpTableRow {
        let workspace = McpTableLogic.workspaceTitle(r, names: names), on = r.switchState.offered ? r.switchState.isOn : nil
        return McpTableRow(key: r.key, cells: [
            "server": .name(McpServerDrawer.icon(r), r.name, note: r.unsandboxed ? "No sandbox" : "", help: r.scopePath.isEmpty ? r.name : "\(r.name)\n\(r.scopePath)"),
            "workspace": .text(workspace, icon: r.scopePath.isEmpty ? nil : .folder, help: McpTableLogic.workspaceHelp(r)),
            "owner": .text(r.owner, strong: true),
            "connection": .text(r.connection),
            "status": .status(r.status.tone, r.status.text, help: McpTableLogic.statusHelp(r)),
            "enabled": .toggle(on, label: "Enable \(r.name)", help: on == nil ? McpTableLogic.lockReason(r) : on! ? "Enabled. Click to disable." : "Disabled. Click to enable."),
            "actions": .menu(label: "Actions for \(r.name)"),
        ], spoken: "\(r.name), \(workspace), managed by \(r.owner), \(r.connection), status \(r.status.text)" + (on.map { $0 ? ", enabled" : ", disabled" } ?? ", read-only"), dimmed: r.pending,
           request: r.pending ? requests.request("server:" + r.name) : nil)
    }

    private func showBanner() {
        let text = McpMessage.sentence(manager.notice)
        guard text != shownBanner else { return }
        shownBanner = text
        banner?.removeFromSuperview(); banner = nil
        guard !text.isEmpty else { return }
        let b = McpCallout(text, tone: manager.loadError == nil ? manager.noticeTone : .danger, action: McpUI.icon(.close, "Dismiss the message") { [weak self] in self?.manager.note("") })
        McpUI.fill(top, b); banner = b
    }

    // MARK: Search, filters, order

    private func change(_ edit: (inout McpFilter) -> Void) { edit(&filter); reload() }

    /// The choices follow the servers; a choice that no server has now stays listed while it is set.
    private func fillFilters() {
        func fill(_ s: ThemedSelect, _ options: [McpOption], _ value: String) -> [McpOption] {
            var o = options
            if !o.contains(where: { $0.value == value }) { o.append(McpOption(value: value, title: (value as NSString).lastPathComponent)) }
            if s.titles != o.map(\.title) { s.titles = o.map(\.title) }
            s.selected = o.firstIndex { $0.value == value } ?? 0
            return o
        }
        workspaceOptions = fill(workspaces, McpTableLogic.workspaces(allRows), filter.workspace)
        statusOptions = fill(statuses, McpTableLogic.statuses(allRows), filter.status)
        owners.selected = McpPageLogic.ownerFilters.firstIndex(of: owner) ?? 0
        let n = filter.extra + (statuses.isHidden && !filter.status.isEmpty ? 1 : 0)
        more.title = n == 0 ? "Filters" : "Filters (\(n))"
        clear.isHidden = !filter.isOn
    }

    private func showFilters() {
        func group(_ title: String, _ options: [McpOption], _ value: String, _ set: @escaping (inout McpFilter, String) -> Void) -> [NSMenuItem] {
            [NSMenuItem.sectionHeader(title: title)] + options.map { o in McpMenuItem(o.title, on: o.value == value) { [weak self] in self?.change { set(&$0, o.value) } } }
        }
        McpUI.popUp(group("Status", statusOptions, filter.status) { $0.status = $1 } + [.separator()]
                    + group("Connection", McpTableLogic.connections, filter.connection) { $0.connection = $1 } + [.separator()]
                    + group("Enabled", McpTableLogic.switches, filter.enabled) { $0.enabled = $1 }, under: more)
    }

    func clearFilters() { filter = McpFilter(); search.stringValue = ""; reload() }
    func setQuery(_ text: String) {
        if search.stringValue != text { search.stringValue = text }
        change { $0.query = text }
    }
    func setOwner(_ name: String) {
        guard McpPageLogic.ownerFilters.contains(name) else { return }
        change { $0.owner = name == McpPageLogic.allOwners ? "" : name }
    }
    func controlTextDidChange(_ obj: Notification) { setQuery(search.stringValue) }
    /// Down leaves the search for the first server.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        guard selector == #selector(NSResponder.moveDown(_:)) else { return false }
        list.focus(); _ = handleKey(.down); return true
    }
    func focusSearch() { window?.makeFirstResponder(search) }

    // MARK: Selection and keys

    func revealRequest(_ name: String) {
        let key = "muya:" + name
        if row(key) != nil { openRequest(key) }
        else { revealKey = key; manager.load() }
    }

    private func openRequest(_ key: String) {
        revealKey = nil
        if !visibleRows.contains(where: { $0.key == key }) { clearFilters() }
        select(key: key, open: true)
        inspector.select(subtab: .overview)
    }

    #if MUYA_TEST_HOOKS
    var debugWidths: [[CGFloat]] { list.debugWidths }
    func debugRequestRow(_ name: String) -> RequestCard? { list.debugRequest("muya:" + name) }
    #endif

    func select(key: String?, open: Bool) {
        refreshMode()
        inspectorState.select(key.flatMap { row($0) == nil ? nil : $0 }, open: open)
        if let key, let r = row(key) { inspector.show(r, names: names) }
        applyLayout()
        window?.layoutIfNeeded()
        list.select(inspectorState.selection, reveal: true)
    }

    func select(subtab: McpSubtab) { inspector.select(subtab: subtab) }

    /// Up and Down move the selection, Return opens the drawer and moves into it, Space turns the switch, Escape closes the drawer.
    func handleKey(_ key: McpTable.Key) -> Bool {
        let keys = visibleRows.map(\.key)
        switch key {
        case .down, .up: if let next = McpPageLogic.move(keys, from: inspectorState.selection, by: key == .down ? 1 : -1) { select(key: next, open: false) }
        case .first: if let k = keys.first { select(key: k, open: false) }
        case .last: if let k = keys.last { select(key: k, open: false) }
        case .enter:
            guard inspectorState.selection != nil else { return false }
            refreshMode()
            inspectorState.overlayOpen = true
            applyLayout()
            window?.layoutIfNeeded()
            window?.makeFirstResponder(inspector.drawer)
        case .toggle:
            // Only a server that is in the list now: a filter may hide the selected one.
            guard let r = inspectorState.selection.flatMap({ key in visibleRows.first { $0.key == key } }), r.switchState.offered else { return false }
            toggle(r, !r.switchState.isOn)
        case .escape: return closeInspector()
        }
        return true
    }

    /// Closes the drawer (Escape or its button). False when nothing was open.
    @discardableResult
    func closeInspector() -> Bool {
        guard inspectorState.escape() else { return false }
        list.select(inspectorState.selection)
        applyLayout()
        list.focus()
        return true
    }

    // MARK: Actions

    /// The Enabled switch of a row or of the drawer. A refused call puts the switch back and the manager shows the error.
    private func toggle(_ r: McpRow, _ on: Bool) {
        let done: (Bool) -> Void = { [weak self] ok in if !ok { self?.reload(); self?.list.redraw(r.key) } }
        switch r.kind {
        case .managed: manager.setEnabled(r.name, on, done: done)
        case .client: if let source = r.clientSource { manager.setClientEnabled(source, on, done: done) }
        case .builtin: break
        }
    }

    func run(_ action: McpAction, _ r: McpRow) {
        switch action {
        case .details: select(key: r.key, open: true)
        case .edit: manager.edit(r.definition)
        case .test: select(key: r.key, open: true); inspector.select(subtab: .diagnostics); manager.test(r)
        case .enable: toggle(r, true)
        case .disable: toggle(r, false)
        case .login: manager.login(r.name)
        case .moveIn: manager.openImport(r.clientSource)
        case .moveBack: manager.moveBack(r.name)
        case .copy: manager.copyConfiguration(r)
        case .remove: manager.remove(r.name)
        }
    }

    private func showMenu(_ r: McpRow, under v: NSView) {
        var items: [NSMenuItem] = []
        for a in McpTableLogic.actions(r) {
            if a == .remove || a == .copy && items.count > 2 { items.append(.separator()) }
            items.append(McpMenuItem(a.title, enabled: !(a == .test && manager.tests[r.key]?.running == true), help: a == .test ? McpTableLogic.testHelp(r) : nil) { [weak self] in self?.run(a, r) })
        }
        McpUI.popUp(items, under: v)
    }

    #if MUYA_TEST_HOOKS
    func debugScroll(_ y: CGFloat) { window?.layoutIfNeeded(); list.debugScroll(y) }
    /// The switch of a listed row, turned the way a click does.
    func debugToggle(key: String) -> Bool { list.debugToggle(key) }
    var debugCut: [String] { list.debugCut }
    func debugSort(_ id: String) { list.onSort?(id) }
    func debugSet(_ edit: (inout McpFilter) -> Void) { change(edit) }
    #endif
}
