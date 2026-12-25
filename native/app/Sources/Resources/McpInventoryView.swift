// The Inventory tab (docs/prd-mcp-redesign.md): what the scan found in the configuration of Claude, Codex and OpenCode. A table with its
// drawer, the scan at a glance, its sources and warnings in groups, and two configurations side by side. The page owns the model, the
// search and the workspace; this view draws them.

import AppKit

/// What the page hands over at every change.
struct McpInventoryState {
    var snapshot: InventorySnapshot?
    /// Set when the daemon is too old for an inventory: the plain list of servers.
    var legacy: [ResourceMcp]?
    var error: String?, loading = false, query = "", workspace: String?, comparing = false, selected: String?
}

@MainActor
final class McpInventoryView: NSView, NSSearchFieldDelegate {
    var onQuery: ((String) -> Void)?
    var onWorkspace: ((String?) -> Void)?
    var onComparing: ((Bool) -> Void)?
    var onSelect: ((String?) -> Void)?
    var onRefresh: (() -> Void)?
    var onCount: ((Int?) -> Void)?
    /// The servers Muya runs, for the comparison.
    var managed: () -> [McpRow] = { [] }

    private var state = McpInventoryState()
    private var tool = "", origin = ""
    private var items: [InventoryItem] = []
    private enum Panel { case none, item, sources, warnings }
    private var panel = Panel.none
    private var shownPanel = ""

    private var search: NSSearchField!
    private var workspaces: ThemedSelect!, tools: ThemedSelect!, origins: ThemedSelect!
    private var workspaceValues: [String?] = [nil], toolOptions: [McpOption] = [], originOptions: [McpOption] = []
    private let mode = ThemedSegmented(options: ["List", "Compare"])
    private var clear: ModalButton!, refresh: ModalButton!
    private let countLabel = Kit.label("", size: 12, color: Theme.dynamic(.textMuted)), scanned = Kit.label("", size: 12, color: Theme.dynamic(.textMuted))
    private let chips = Kit.hstack([], spacing: 6)
    private var shownChips = ""
    private let top = Kit.vstack([], spacing: 8)
    let drawer = McpDrawer(label: "Inventory details")
    let list = McpTable(McpColumns.inventory, label: "Scanned MCP servers")
    private var split: McpSplit!
    private let compare = McpCompareView()

    init() {
        super.init(frame: .zero)
        search = McpUI.search("Search the inventory…", label: "Search the inventory", width: 220, delegate: self)
        workspaces = McpUI.select("Workspace", width: 160) { [weak self] i in guard let self else { return }; self.onWorkspace?(self.workspaceValues[i]) }
        tools = McpUI.select("Provider", width: 132) { [weak self] i in guard let self else { return }; self.tool = self.toolOptions[i].value; self.update(self.state) }
        origins = McpUI.select("Scope", width: 132) { [weak self] i in guard let self else { return }; self.origin = self.originOptions[i].value; self.update(self.state) }
        mode.compact = true; mode.keyboard = true; mode.setAccessibilityLabel("List or Compare")
        mode.onChange = { [weak self] i in self?.onComparing?(i == 1) }
        clear = McpUI.button("Clear", help: "Clear the search and every filter") { [weak self] in self?.clearFilters() }
        refresh = McpUI.icon(.refresh, "Scan the configuration files again") { [weak self] in self?.onRefresh?() }
        countLabel.setAccessibilityLabel("Inventory count"); scanned.setAccessibilityLabel("Inventory status")
        for l in [countLabel, scanned] { l.lineBreakMode = .byTruncatingTail; l.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(l === countLabel ? 700 : 300), for: .horizontal) }
        func gap() -> NSView { let v = NSView(); v.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal); return v }
        let bar = Kit.hstack([search, workspaces, tools, origins, clear, gap(), countLabel, mode, refresh], spacing: 8); bar.distribution = .fill
        let scan = Kit.hstack([chips, gap(), scanned], spacing: 8); scan.distribution = .fill
        top.translatesAutoresizingMaskIntoConstraints = false
        McpUI.fill(top, bar); McpUI.fill(top, scan)
        split = McpSplit(main: list, drawer: drawer)
        for v in [top, split, compare] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        NSLayoutConstraint.activate([top.topAnchor.constraint(equalTo: topAnchor, constant: 12), top.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), top.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16)])
        for v in [split, compare] as [NSView] {
            NSLayoutConstraint.activate([v.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 10), v.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), v.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16), v.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -14)])
        }
        list.onSort = { [weak self] id in guard let self else { return }; self.list.sort = self.list.sort?.clicked(id) ?? McpSort(column: id); self.update(self.state) }
        list.onClick = { [weak self] key in self?.open(key) }
        list.onMenu = { [weak self] key, v in self?.showMenu(key, under: v) }
        list.onKey = { [weak self] k in self?.handleKey(k) ?? false }
        drawer.onClose = { [weak self] in _ = self?.closePanel() }
    }
    required init?(coder: NSCoder) { fatalError() }

    // MARK: Data

    func update(_ s: McpInventoryState) {
        state = s
        if search.stringValue != s.query { search.stringValue = s.query }
        mode.selected = s.comparing ? 1 : 0
        let filter = McpInventoryFilter(query: s.query, workspace: s.workspace, tool: tool, origin: origin), scan = s.legacy == nil
        let names = McpTableLogic.projectNames(s.snapshot?.roots ?? [])
        items = scan ? s.snapshot.map { McpInventoryLogic.sort(McpInventoryLogic.items($0, filter), list.sort, root: s.workspace) } ?? [] : []
        fillFilters(names)
        for v in [workspaces, tools, origins] as [NSView] { v.isHidden = !scan || s.comparing }
        for v in [search, countLabel] as [NSView] { v.isHidden = s.comparing }
        mode.isHidden = !scan
        clear.isHidden = s.comparing || !filter.isOn
        refresh.isEnabled = !s.loading

        let rows = scan ? items.map { row($0, names) } : (s.legacy ?? []).map(row)
        let total = scan ? s.snapshot.map { InventoryLogic.items($0, tab: .mcps, root: nil, query: "").count } : nil
        onCount?(total)
        countLabel.stringValue = scan ? "\(rows.count) of \(total ?? 0)" : "\(rows.count) servers"
        showScan()
        list.show(rows)
        list.select(s.selected)
        showEmpty(rows.isEmpty, filtered: filter.isOn)

        if s.selected == nil, panel == .item { panel = .none }
        split.isHidden = s.comparing; compare.isHidden = !s.comparing
        if s.comparing { compare.update((s.snapshot.map { InventoryLogic.items($0, tab: .mcps, root: nil, query: "") } ?? []).map { McpInventoryLogic.comparable($0, names: names) } + managed().compactMap(McpInventoryLogic.comparable)) }
        showPanel(names)
    }

    private func showEmpty(_ none: Bool, filtered: Bool) {
        guard none else { return list.empty.show("", icon: .boxes) }
        if let e = state.error { return list.empty.show(e, icon: .circleX, danger: true, action: ("Try Again", { [weak self] in self?.onRefresh?() })) }
        if filtered { return list.empty.show("Nothing matches the search and filters.", icon: .boxes, action: ("Clear Filters", { [weak self] in self?.clearFilters() })) }
        if state.loading || state.snapshot.map({ $0.state != "ready" }) ?? (state.legacy == nil) { return list.empty.show("Reading the configuration files…", icon: .boxes) }
        list.empty.show("The scan found no MCP server in Claude, Codex or OpenCode.", icon: .boxes)
    }

    private func row(_ it: InventoryItem, _ names: [String: String]) -> McpTableRow {
        let status = InventoryLogic.effectiveState(it, in: state.workspace), word = InventoryLogic.stateLabel(status), connection = McpInventoryLogic.connection(it)
        let workspace = McpInventoryLogic.workspaceTitle(it, names: names), end = McpTableLogic.safeText(McpInventoryLogic.endpoint(it)), source = "\(McpInventoryLogic.toolTitle(it.tool)) · \(InventoryLogic.originLabel(it))"
        return McpTableRow(key: it.id, cells: [
            "server": .name(connection == "Remote" ? .globe : connection == "Local" ? .terminal : .server, it.name, note: it.stale ? "Last known" : "", help: it.name),
            "workspace": .text(workspace, icon: it.root.isEmpty ? nil : .folder, help: it.root.isEmpty ? "Not tied to a project" : it.root),
            "source": .text(source, strong: true),
            "endpoint": .text(end.isEmpty ? "Not reported" : Self.short(end), mono: !end.isEmpty, help: end),
            "status": .status(McpInventoryLogic.tone(state: status), word, help: it.diagnostics.isEmpty ? word : it.diagnostics.map(InventoryLogic.diagnosticLabel).joined(separator: "\n")),
            "actions": .menu(label: "Actions for \(it.name)"),
        ], spoken: "\(it.name), \(workspace), \(source), \(word)")
    }

    private func row(_ m: ResourceMcp) -> McpTableRow {
        let end = McpTableLogic.safeText(m.command)
        return McpTableRow(key: "\(m.agent):\(m.name)", cells: [
            "server": .name(end.hasPrefix("http") ? .globe : .terminal, m.name, note: "", help: m.name), "workspace": .text("Not reported"),
            "source": .text(McpInventoryLogic.toolTitle(m.agent), strong: true), "endpoint": .text(Self.short(end), mono: true, help: end),
            "status": .status(.neutral, "Not reported", help: "Muya's service is older than this app and does not report it."), "actions": .menu(label: "Actions for \(m.name)"),
        ], spoken: "\(m.name), \(m.agent)")
    }

    /// The last folder and the file: the whole path is in the tooltip and in the drawer.
    static func short(_ path: String) -> String {
        guard path.hasPrefix("/") || path.hasPrefix("~/") else { return path }
        let parts = path.split(separator: "/")
        return parts.count > 2 ? "…/" + parts.suffix(2).joined(separator: "/") : path
    }

    // MARK: Filters

    private func fillFilters(_ names: [String: String]) {
        workspaceValues = [nil] + (state.snapshot?.roots ?? []).map { Optional($0) }
        if let w = state.workspace, !workspaceValues.contains(w) { workspaceValues.append(w) }
        let titles = workspaceValues.map { r in r.map { names[$0] ?? ($0 as NSString).lastPathComponent } ?? "All workspaces" }
        if workspaces.titles != titles { workspaces.titles = titles }
        workspaces.selected = workspaceValues.firstIndex(of: state.workspace) ?? 0
        toolOptions = state.snapshot.map(McpInventoryLogic.tools) ?? [McpOption(value: "", title: "All providers")]
        originOptions = state.snapshot.map(McpInventoryLogic.origins) ?? [McpOption(value: "", title: "All scopes")]
        for (s, o, v) in [(tools!, toolOptions, tool), (origins!, originOptions, origin)] {
            if s.titles != o.map(\.title) { s.titles = o.map(\.title) }
            s.selected = o.firstIndex { $0.value == v } ?? 0
        }
    }

    func clearFilters() {
        tool = ""; origin = ""
        if state.workspace != nil { onWorkspace?(nil) }
        onQuery?("")
    }
    func controlTextDidChange(_ obj: Notification) { onQuery?(search.stringValue) }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        guard selector == #selector(NSResponder.moveDown(_:)) else { return false }
        list.focus(); _ = handleKey(.down); return true
    }

    // MARK: Scan at a glance

    private func showScan() {
        guard let s = state.snapshot, state.legacy == nil else { chips.setViews([], in: .leading); shownChips = ""; scanned.stringValue = ""; return }
        scanned.stringValue = InventoryLogic.snapshotLabel(s, now: UInt64(Date().timeIntervalSince1970)) + (s.refreshing ? " · Refreshing…" : "")
        let states = s.tools.map(McpInventoryLogic.chip), signature = "\(states)\(s.sources.count)|\(s.warnings.count)"
        guard signature != shownChips else { return }
        shownChips = signature
        var views: [NSView] = states.map { c in
            let v = McpChip(c.found ? c.text : "\(c.text) not found", icon: c.found ? .circleCheck : nil, tone: c.found ? .ok : .muted); v.toolTip = c.help; v.setAccessibilityLabel(c.help)
            return v
        }
        func open(_ title: String, _ icon: GlyphIcon, _ p: Panel, _ help: String) -> ModalButton {
            let b = ModalButton(title, icon: icon, height: 26, label: title); b.keyboard = true; b.toolTip = help
            b.onClick = { [weak self] in self?.show(p) }
            return b
        }
        views.append(open("Sources \(s.sources.count)", .settings, .sources, "The configuration files the scan looked at"))
        if !s.warnings.isEmpty { views.append(open("Warnings \(s.warnings.count)", .warning, .warnings, "What the scan could not read or did not expect")) }
        chips.setViews(views, in: .leading)
    }

    // MARK: Drawer

    private func show(_ p: Panel) {
        panel = panel == p && p != .item ? .none : p
        if state.comparing { onComparing?(false) }
        showPanel(McpTableLogic.projectNames(state.snapshot?.roots ?? []))
        window?.layoutIfNeeded()
        if panel != .none, p != .item { window?.makeFirstResponder(drawer) }
    }

    func open(_ key: String) {
        panel = .item
        onSelect?(key)
        window?.layoutIfNeeded()
        list.select(key, reveal: true)
    }

    private func handleKey(_ k: McpTable.Key) -> Bool {
        let keys = list.rows.map(\.key)
        func go(_ key: String?) { guard let key else { return }; onSelect?(key); list.select(key, reveal: true) }
        switch k {
        case .down, .up: go(McpPageLogic.move(keys, from: state.selected, by: k == .down ? 1 : -1))
        case .first: go(keys.first)
        case .last: go(keys.last)
        case .enter: guard let key = state.selected else { return false }; open(key); window?.makeFirstResponder(drawer)
        case .toggle: return false
        case .escape: return closePanel()
        }
        return true
    }

    @discardableResult
    private func closePanel() -> Bool {
        guard panel != .none, !state.comparing else { return false }
        panel = .none; split.open = false; shownPanel = ""
        list.focus()
        return true
    }

    private func showPanel(_ names: [String: String]) {
        let s = state.snapshot, item = state.selected.flatMap { k in s?.items.first { $0.id == k } }
        switch panel {
        case .none: break
        case .item:
            if let it = item { showItem(it, s!, names) } else if let m = state.legacy?.first(where: { "\($0.agent):\($0.name)" == state.selected }) { showLegacy(m) } else { panel = .none }
        case .sources: if let s { showSources(s) }
        case .warnings: if let s, !s.warnings.isEmpty { showWarnings(s) } else { panel = .none }
        }
        split.open = panel != .none
    }

    /// Draws the drawer only when it would show something else: what a person opened in it and its scroll position stay.
    private func fill(_ signature: String, _ icon: GlyphIcon, _ title: String, sub: String, help: String? = nil, _ views: @MainActor () -> [NSView], foot: @MainActor () -> [NSView] = { [] }) {
        guard signature != shownPanel else { return }
        let same = signature.prefix { $0 != "\u{1f}" } == shownPanel.prefix { $0 != "\u{1f}" }
        shownPanel = signature
        let l = NSTextField(labelWithString: sub); l.font = ThemeFont.sans(12); l.textColor = Theme.dynamic(.textMuted); l.lineBreakMode = .byTruncatingTail
        drawer.head(icon, title, help: help, sub: [l]); drawer.show(views(), keepScroll: same); drawer.foot(foot())
    }

    private func showItem(_ it: InventoryItem, _ s: InventorySnapshot, _ names: [String: String]) {
        let status = InventoryLogic.effectiveState(it, in: state.workspace), connection = McpInventoryLogic.connection(it)
        fill("item\(it.id)\u{1f}\(it)\(state.workspace ?? "")\(s.roots)", connection == "Remote" ? .globe : .terminal, it.name, sub: "\(McpInventoryLogic.toolTitle(it.tool)) · \(InventoryLogic.originLabel(it))") {
            var out: [NSView] = []
            for d in it.diagnostics { out.append(McpCallout(InventoryLogic.diagnosticLabel(d))) }
            if it.stale { out.append(McpCallout("The last scan could not read this source. These are the last known values.", tone: .neutral, icon: .refresh)) }
            out.append(McpUI.fact("Status", InventoryLogic.stateLabel(status), tone: McpInventoryLogic.tone(state: status)))
            out.append(McpUI.fact("Provider", McpInventoryLogic.toolTitle(it.tool)))
            out.append(McpUI.fact("Scope", InventoryLogic.originLabel(it)))
            out.append(McpUI.fact("Workspace", McpInventoryLogic.workspaceTitle(it, names: names), help: it.root))
            out.append(McpUI.fact("Connection", connection))
            if !it.urlHost.isEmpty { out.append(McpUI.fact("Endpoint", it.urlHost, mono: true)) }
            if !it.command.isEmpty { out.append(McpUI.fact("Command", McpTableLogic.safeText(it.command), mono: true)) }
            if !it.description.isEmpty { out.append(McpUI.fact("Description", it.description)) }
            if !it.sourcePath.isEmpty { out.append(McpDisclosure("Configuration file", detail: Self.short(it.sourcePath)) { McpCodeBox(it.sourcePath, copyLabel: "Copy the path") }) }
            if !s.roots.isEmpty {
                out.append(ThemedText.title("In each workspace"))
                for r in s.roots {
                    let name = names[r] ?? (r as NSString).lastPathComponent
                    if InventoryLogic.applies(it, in: r) { let x = InventoryLogic.effectiveState(it, in: r); out.append(McpUI.fact(name, InventoryLogic.stateLabel(x), tone: McpInventoryLogic.tone(state: x), help: r)) }
                    else { out.append(McpUI.fact(name, "Does not apply", help: r)) }
                }
            }
            out.append(McpUI.text("The scan reads names, commands and addresses. Arguments, environment variables and tools are not part of it."))
            return out
        } foot: {
            [McpUI.button("Compare", .columns, help: "Put this configuration beside another one") { [weak self] in self?.startCompare(it.id) }]
                + (it.sourcePath.isEmpty ? [] : [McpUI.button("Copy Path", .copy, help: "The path of the configuration file") { McpUI.put(it.sourcePath) }])
        }
    }

    private func showLegacy(_ m: ResourceMcp) {
        let end = McpTableLogic.safeText(m.command)
        fill("legacy\(m.agent)\(m.name)\u{1f}\(end)\(m.description)", .server, m.name, sub: McpInventoryLogic.toolTitle(m.agent)) {
            (m.description.isEmpty ? [] : [McpUI.text(m.description)]) + [McpUI.fact("Command / URL", end, mono: true)]
        }
    }

    private func showSources(_ s: InventorySnapshot) {
        let groups = McpInventoryLogic.sources(s)
        fill("sources\u{1f}\(groups)\(s.scannedAt)", .settings, "Scan sources", sub: "\(s.sources.count) files and folders · " + InventoryLogic.snapshotLabel(s, now: UInt64(Date().timeIntervalSince1970))) {
            @MainActor func entries(_ e: [McpSourceGroup.Entry]) -> NSView {
                McpUI.column(e.map { x in
                    McpDisclosure(x.title, detail: x.result, tone: ["ok", "missing"].contains(x.status) ? nil : .warn) { McpCodeBox(x.path, copyLabel: "Copy the path") }
                }, spacing: 2)
            }
            return groups.map { g in
                let detail = "\(g.found.count) found" + (g.missing.isEmpty ? "" : ", \(g.missing.count) not there") + (g.warnings == 0 ? "" : ", \(g.warnings) warning\(g.warnings == 1 ? "" : "s")")
                return McpDisclosure(g.title, detail: detail, open: g.warnings > 0 || groups.count == 1) {
                    let v = McpUI.column((g.found.isEmpty ? [] : [entries(g.found)]) + (g.missing.isEmpty ? [] : [McpDisclosure("Not there", detail: "\(g.missing.count)") { entries(g.missing) }]), spacing: 4)
                    v.edgeInsets = NSEdgeInsets(top: 0, left: 18, bottom: 6, right: 0)
                    return v
                }
            } + [McpUI.text("A file that is not there is normal: Muya looks in every place a client may use.")]
        }
    }

    private func showWarnings(_ s: InventorySnapshot) {
        let groups = McpInventoryLogic.warnings(s)
        fill("warnings\u{1f}\(groups)", .warning, "Scan warnings", sub: "\(s.warnings.count) in \(groups.count) group\(groups.count == 1 ? "" : "s")") {
            groups.map { g in
                McpDisclosure(g.title, detail: "\(g.entries.count)", open: groups.count <= 3) {
                    McpUI.column(g.entries.map { e in
                        let tone = McpInventoryLogic.tone(severity: e.severity)
                        let head = NSTextField(labelWithString: e.component); head.font = ThemeFont.sans(12, .medium); head.textColor = Theme.dynamic(.text); head.lineBreakMode = .byTruncatingMiddle
                        head.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
                        let views: [NSView] = [McpUI.line([McpChip(e.severity, icon: tone.glyph, tone: tone), head]), McpUI.text(e.text)]
                        return McpUI.column(views + (e.path.isEmpty ? [] : [McpDisclosure("Path", detail: Self.short(e.path)) { McpCodeBox(e.path, copyLabel: "Copy the path") }]), spacing: 5)
                    }, spacing: 14)
                }
            }
        }
    }

    // MARK: Actions

    private func startCompare(_ id: String) { compare.start(with: "scan:" + id); onComparing?(true) }

    private func showMenu(_ key: String, under v: NSView) {
        var out: [NSMenuItem] = [McpMenuItem("View Details") { [weak self] in self?.open(key) }]
        if let it = items.first(where: { $0.id == key }) {
            out.append(McpMenuItem("Compare…") { [weak self] in self?.startCompare(key) })
            if !it.sourcePath.isEmpty { out.append(McpMenuItem("Copy Configuration Path") { McpUI.put(it.sourcePath) }) }
        }
        McpUI.popUp(out, under: v)
    }

    #if MUYA_TEST_HOOKS
    var workspaceFilterVisible: Bool { !workspaces.isHidden }
    var barHeight: CGFloat { top.frame.height }
    func debugPanel(_ name: String) { if name == "none" { closePanel() } else { panel = .none; show(name == "sources" ? .sources : .warnings) } }
    var debugDrawer: String { drawer.isHidden ? "" : drawer.title.stringValue }
    var debugCompare: McpCompareView { compare }
    var emptyText: String { list.empty.isHidden ? "" : list.empty.text }
    #endif
}

/// A small fact with a border: a tool and its version, a severity.
final class McpChip: NSView {
    init(_ text: String, icon: GlyphIcon?, tone: McpTone) {
        super.init(frame: .zero)
        let l = NSTextField(labelWithString: text); l.font = ThemeFont.sans(11, .medium); l.textColor = tone == .ok ? Theme.dynamic(.textSecondary) : tone.color
        let s = Kit.hstack((icon.map { [McpGlyph($0, size: 12, color: tone.color)] } ?? []) + [l], spacing: 5)
        s.translatesAutoresizingMaskIntoConstraints = false; addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 8), s.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -8), s.centerYAnchor.constraint(equalTo: centerYAnchor), heightAnchor.constraint(equalToConstant: 24)])
        setContentHuggingPriority(.required, for: .horizontal); setContentCompressionResistancePriority(.required, for: .horizontal)
        setAccessibilityElement(true); setAccessibilityRole(.staticText); setAccessibilityLabel(text)
    }
    required init?(coder: NSCoder) { fatalError() }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 6, yRadius: 6)
        Theme.dynamic(.border).setStroke(); p.lineWidth = 1; p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// Two configurations side by side. A line that differs carries the word as well as the colour.
@MainActor
final class McpCompareView: NSView {
    private var choices: [McpComparable] = []
    private(set) var a: String?, b: String?
    private var differencesOnly = false
    private var shown = ""
    private var pickA: ThemedSelect!, pickB: ThemedSelect!
    private let only = ThemedSwitch(isOn: false), summary = Kit.label("", size: 12, color: Theme.dynamic(.textMuted))
    private let scroll = NSScrollView(), doc = ModalDocView(), empty = McpEmpty()
    private var grid: NSView?

    init() {
        super.init(frame: .zero)
        func pick(_ label: String, _ set: @escaping (McpCompareView, String?) -> Void) -> ThemedSelect {
            let s = ThemedSelect(["Choose a server…"]); s.setAccessibilityLabel(label); s.keyboard = true
            s.onChange = { [weak self] i in guard let self else { return }; set(self, i == 0 ? nil : self.choices[i - 1].key); self.render() }
            s.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            return s
        }
        pickA = pick("Server A") { $0.a = $1 }; pickB = pick("Server B") { $0.b = $1 }
        only.keyboard = true; only.setAccessibilityLabel("Show differences only")
        only.onChange = { [weak self] on in self?.differencesOnly = on; self?.render() }
        let label = Kit.label("Show differences only", size: 12, color: Theme.dynamic(.textMuted))
        let gap = NSView(); gap.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let bar = Kit.hstack([pickA, pickB, gap, summary, label, only], spacing: 8); bar.distribution = .fill
        doc.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = doc; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder; scroll.setAccessibilityLabel("Comparison")
        let box = ThemedBox(.rows)
        for v in [bar, box] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        for v in [scroll, empty] as [NSView] { Kit.pin(v, in: box, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1)) }
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: topAnchor), bar.leadingAnchor.constraint(equalTo: leadingAnchor), bar.trailingAnchor.constraint(equalTo: trailingAnchor),
            pickA.widthAnchor.constraint(equalTo: pickB.widthAnchor), pickA.widthAnchor.constraint(lessThanOrEqualToConstant: 330), pickA.widthAnchor.constraint(greaterThanOrEqualToConstant: 180),
            box.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 10), box.leadingAnchor.constraint(equalTo: leadingAnchor), box.trailingAnchor.constraint(equalTo: trailingAnchor), box.bottomAnchor.constraint(equalTo: bottomAnchor),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
        ])
        let wide = pickA.widthAnchor.constraint(equalToConstant: 330); wide.priority = .defaultHigh; wide.isActive = true
    }
    required init?(coder: NSCoder) { fatalError() }

    func start(with key: String) {
        a = key
        if b == key { b = nil }
        // The likeliest partner has the same name somewhere else.
        let name = choices.first { $0.key == key }?.fields["Server name"]
        if b == nil { b = choices.first { $0.key != key && $0.fields["Server name"] == name }?.key }
    }

    func update(_ new: [McpComparable]) {
        if new != choices {
            choices = new
            for p in [pickA!, pickB!] { p.titles = ["Choose a server…"] + new.map(\.title) }
            if let a, !new.contains(where: { $0.key == a }) { self.a = nil }
            if let b, !new.contains(where: { $0.key == b }) { self.b = nil }
        }
        if a == nil, b == nil {
            // Start with two servers of one name, when there are any.
            let twins = Dictionary(grouping: new) { $0.fields["Server name"] ?? "" }.filter { $0.value.count > 1 }.min { $0.key < $1.key }?.value
            a = twins?.first?.key; b = twins?.dropFirst().first?.key
        } else if let a, b == nil { start(with: a) }
        render()
    }

    private func render() {
        func index(_ k: String?) -> Int { k.flatMap { k in choices.firstIndex { $0.key == k } }.map { $0 + 1 } ?? 0 }
        pickA.selected = index(a); pickB.selected = index(b)
        guard let x = choices.first(where: { $0.key == a }), let y = choices.first(where: { $0.key == b }) else {
            summary.stringValue = ""; grid?.removeFromSuperview(); grid = nil; shown = ""
            empty.show(choices.count < 2 ? "There are not two configurations to compare." : "Choose two servers to compare.", icon: .columns)
            return
        }
        let rows = McpInventoryLogic.compare(x, y, differencesOnly: differencesOnly), n = McpInventoryLogic.compare(x, y, differencesOnly: true).count
        summary.stringValue = n == 0 ? "No differences" : "\(n) difference\(n == 1 ? "" : "s")"
        empty.show(rows.isEmpty ? "The two configurations do not differ in anything both of them report." : "", icon: .circleCheck)
        let signature = "\(x)\(y)\(differencesOnly)"
        guard signature != shown else { return }
        shown = signature
        grid?.removeFromSuperview()
        let g = McpUI.column([line("", x.title, y.title, differs: false, head: true)] + rows.map { r in
            let long = r.field == "Configuration source" || r.field == "Command"
            // Shortened paths that look the same are written out.
            let a = long ? McpInventoryView.short(r.a) : r.a, b = long ? McpInventoryView.short(r.b) : r.b, same = a == b && r.a != r.b
            return line(r.field, same ? r.a : a, same ? r.b : b, help: (r.a, r.b), differs: r.differs)
        }, spacing: 0)
        doc.addSubview(g); grid = g
        NSLayoutConstraint.activate([g.leadingAnchor.constraint(equalTo: doc.leadingAnchor), g.trailingAnchor.constraint(equalTo: doc.trailingAnchor), g.topAnchor.constraint(equalTo: doc.topAnchor), g.bottomAnchor.constraint(equalTo: doc.bottomAnchor)])
        g.isHidden = rows.isEmpty
    }

    private func line(_ field: String, _ x: String, _ y: String, help: (String, String) = ("", ""), differs: Bool, head: Bool = false) -> NSView {
        let v = McpCompareLine(differs: differs, head: head)
        func cell(_ s: String, _ help: String) -> NSTextField {
            let l = McpUI.text(s, size: head ? 12 : 13); l.isSelectable = !head
            l.textColor = Theme.dynamic(s == McpInventoryLogic.notReported ? .textFaint : .text); l.toolTip = help.isEmpty ? nil : help
            if head { l.font = ThemeFont.sans(12, .semibold) }
            l.lineBreakMode = .byCharWrapping
            return l
        }
        let name = Kit.label(field, size: 12, color: Theme.dynamic(.textMuted)), left = cell(x, help.0), right = cell(y, help.1)
        let mark = differs ? McpChip("Different", icon: nil, tone: .warn) : NSView()
        for s in [name, left, right, mark] as [NSView] { s.translatesAutoresizingMaskIntoConstraints = false; v.addSubview(s) }
        NSLayoutConstraint.activate([
            name.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: 14), name.topAnchor.constraint(equalTo: v.topAnchor, constant: 10), name.widthAnchor.constraint(equalToConstant: 140),
            left.leadingAnchor.constraint(equalTo: name.trailingAnchor, constant: 12), left.topAnchor.constraint(equalTo: v.topAnchor, constant: 9),
            right.leadingAnchor.constraint(equalTo: left.trailingAnchor, constant: 16), right.topAnchor.constraint(equalTo: left.topAnchor), right.widthAnchor.constraint(equalTo: left.widthAnchor),
            mark.leadingAnchor.constraint(equalTo: right.trailingAnchor, constant: 12), mark.trailingAnchor.constraint(equalTo: v.trailingAnchor, constant: -14), mark.topAnchor.constraint(equalTo: v.topAnchor, constant: 6),
            v.bottomAnchor.constraint(greaterThanOrEqualTo: left.bottomAnchor, constant: 9), v.bottomAnchor.constraint(greaterThanOrEqualTo: right.bottomAnchor, constant: 9), v.heightAnchor.constraint(greaterThanOrEqualToConstant: 36),
        ])
        // The mark's column has one width on every line, so the values stand under each other.
        let w = mark.widthAnchor.constraint(equalToConstant: 76); w.priority = NSLayoutConstraint.Priority(999); w.isActive = true
        if !head { v.setAccessibilityElement(true); v.setAccessibilityRole(.row); v.setAccessibilityLabel("\(field): \(x), \(y)" + (differs ? ", different" : "")) }
        return v
    }

    #if MUYA_TEST_HOOKS
    func debugPick(_ x: String, _ y: String) { a = choices.first { $0.title.contains(x) }?.key; b = choices.first { $0.title.contains(y) && $0.key != a }?.key; render() }
    func debugOnly(_ on: Bool) { only.isOn = on; differencesOnly = on; render() }
    var debugLines: [String] {
        guard let x = choices.first(where: { $0.key == a }), let y = choices.first(where: { $0.key == b }) else { return [] }
        return McpInventoryLogic.compare(x, y, differencesOnly: differencesOnly).map { "\($0.field)=\($0.a)|\($0.b)|\($0.differs ? "different" : "same")" }
    }
    #endif
}

private final class McpCompareLine: NSView {
    private let differs: Bool, head: Bool
    init(differs: Bool, head: Bool) { self.differs = differs; self.head = head; super.init(frame: .zero) }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        if head { Theme.dynamic(.bgTableHead).setFill(); bounds.fill() } else if differs { Theme.dynamic(.warningBg).setFill(); bounds.fill() }
        Theme.dynamic(.borderSubtle).setFill(); NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}
