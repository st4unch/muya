// The Tools tab of the server inspector (docs/prd-mcp-layout.md, "per-server tools"). A server Muya runs lists its discovered tools with
// the operator's settings (alias, description, Enabled, Ask every time) from the daemon's cached metadata; Refresh asks the server again
// and nothing else ever starts it. Each row has Edit and Test. The built-in entry and the other clients' servers are read-only: Muya
// controls apply only to calls routed through Muya, and a server is never moved into Muya from here.

import AppKit

@MainActor
final class ServerToolsView: NSView, NSSearchFieldDelegate {
    let service: ResourcesService
    private let requests: RequestCenter
    let serverKey: String
    let serverName: String
    let kind: McpRowKind
    /// What the servers payload reported (`tools` when the daemon sends names, `toolCount` always for managed servers).
    var toolNames: [String] = []
    var toolCount: Int?
    /// The managed server's own state: Refresh needs it running or startable.
    var serverEnabled = true
    var serverPending = false
    var searchInside = false
    private(set) lazy var innerRules = InnerRulesView(server: serverName)

    private let stack = Kit.vstack([], spacing: 8)
    /// The sentence the tab shows now (live checks read it).
    private(set) var summary = ""
    /// The Muya-controls note the tab shows (live checks read it).
    private(set) var shownNote = ""

    // Managed servers
    private var shell = false
    private let search = NSSearchField()
    private let refresh = ThemedButton("Refresh", style: .ghost)
    private let countLabel = Kit.label("", size: 12, color: Theme.dynamic(.textMuted))
    private let blockedLabel = ThemedText.plainHelper("")
    private let bannerLabel = ThemedText.plainHelper("")
    private let list = Kit.vstack([], spacing: 0)
    private let footnote = ThemedText.plainHelper(ToolPolicyLogic.note)
    private(set) var listing: ToolPolicyListing?
    private var loading = false
    private var loadError: String?
    private var discovering = false
    private var discoverError: String?
    private var discoveryRan = false
    private var revision = 0
    private(set) var query = ""
    private(set) var state = ToolsPanelState.loading
    private var shownRows: [ToolPolicyEntry] = []
    private(set) var editor: ToolEditorSheet?
    private(set) var tester: ToolTestSheet?

    init(service: ResourcesService, serverKey: String, serverName: String, kind: McpRowKind, requests: RequestCenter) {
        self.requests = requests
        self.service = service
        self.serverKey = serverKey
        self.serverName = serverName
        self.kind = kind
        super.init(frame: .zero)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: leadingAnchor), stack.trailingAnchor.constraint(equalTo: trailingAnchor),
                                     stack.topAnchor.constraint(equalTo: topAnchor), stack.bottomAnchor.constraint(equalTo: bottomAnchor)])
        setAccessibilityLabel("Tools of \(serverName)")
        NotificationCenter.default.addObserver(self, selector: #selector(noticed), name: .gatewayNotice, object: nil)
    }
    required init?(coder: NSCoder) { fatalError() }

    private func add(_ v: NSView) {
        stack.addArrangedSubview(v); v.translatesAutoresizingMaskIntoConstraints = false
        v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    private func text(_ s: String, color: NSColor = Theme.dynamic(.textMuted)) -> NSTextField {
        let l = ThemedText.plainHelper(s); l.textColor = color; return l
    }

    /// Draws what is known now; a managed server also reads the daemon's cached tool list the first time.
    func load() {
        switch kind {
        case .builtin:
            clearStack()
            summary = "Muya's own tools are listed by the gateway. Muya controls apply only to calls routed through Muya."
            add(text(summary))
            shownNote = summary
        case .client:
            clearStack()
            summary = toolNames.isEmpty ? "Muya does not run this server, so it has no tool list for it." : "\(toolNames.count) tool\(toolNames.count == 1 ? "" : "s") reported."
            add(text(summary))
            for n in toolNames { add(toolLine(n)) }
            add(text(ToolPolicyLogic.directNote))
            shownNote = ToolPolicyLogic.directNote
            add(text("Moving a server into Muya is always your choice. Nothing here does it for you."))
        case .managed:
            buildShell()
            shownNote = ToolPolicyLogic.note
            if listing == nil && !loading && loadError == nil { fetch() }
            redraw()
        }
    }

    private func clearStack() {
        shell = false
        stack.arrangedSubviews.forEach { stack.removeArrangedSubview($0); $0.removeFromSuperview() }
    }

    private func toolLine(_ name: String) -> NSView {
        let l = NSTextField(labelWithString: name)
        l.font = ThemeFont.mono(12); l.textColor = Theme.dynamic(.text); l.lineBreakMode = .byTruncatingMiddle; l.toolTip = name
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return l
    }

    // MARK: Managed: shell

    private func buildShell() {
        guard !shell else { return }
        shell = true
        stack.arrangedSubviews.forEach { stack.removeArrangedSubview($0); $0.removeFromSuperview() }
        search.placeholderString = "Search tools by name or alias…"
        search.setSpokenLabel("Search tools"); search.delegate = self
        search.translatesAutoresizingMaskIntoConstraints = false
        search.stringValue = query
        refresh.onClick = { [weak self] in self?.refreshTapped() }
        refresh.setContentHuggingPriority(.required, for: .horizontal)
        let bar = Kit.hstack([search, refresh], spacing: 8)
        bar.distribution = .fill
        search.setContentHuggingPriority(.defaultLow, for: .horizontal)
        add(bar)
        add(countLabel)
        add(blockedLabel); add(bannerLabel)
        add(list)
        innerRules.onSave = { [weak self] id, mode in self?.saveInner(id, mode) }
        add(innerRules)
        add(footnote)
        blockedLabel.isHidden = true; bannerLabel.isHidden = true
    }

    private func refreshTapped() {
        if listing == nil && loadError != nil { fetch(); return }
        discover()
    }

    // MARK: Managed: data

    func fetch() {
        guard kind == .managed, !serverPending else { return }
        revision += 1
        let mine = revision
        loading = true
        service.gateway("tool_policies", ["name": serverName]) { [weak self] reply in
            guard let self, mine == self.revision else { return }
            self.loading = false
            switch reply {
            case .failure(let e): self.loadError = e.message; self.listing = nil
            case .success(let v):
                if let l = ToolPolicyListing(json: v) { self.listing = l; self.loadError = nil }
                else { self.loadError = "Unexpected reply from the daemon."; self.listing = nil }
            }
            self.redraw()
        }
        redraw()
    }

    /// Asks the server for its tools again (this is the only thing that starts it), then reads the list.
    func discover() {
        guard kind == .managed, !discovering, ToolPolicyLogic.refreshBlocked(enabled: serverEnabled, pending: serverPending) == nil else { return }
        discovering = true; discoverError = nil
        redraw()
        service.gateway("server_discover", ["name": serverName]) { [weak self] reply in
            guard let self else { return }
            self.discovering = false
            self.discoveryRan = true
            if case .failure(let e) = reply {
                self.discoverError = "Could not discover the tools: \(e.message) Check that the server starts, then press Refresh."
            }
            self.fetch()
        }
    }

    /// One rule of a tool behind the gateway; nil removes it. The list is read again either way.
    private func saveInner(_ id: String, _ mode: InnerToolRule.Mode?) {
        service.gateway("inner_policy_save", InnerToolRule.request(server: serverName, id: id, mode: mode)) { [weak self] reply in
            guard let self else { return }
            if case let .failure(e) = reply { self.innerRules.report(e.message) } else { self.innerRules.saved(id) }
            self.fetch()
        }
    }

    @objc private func noticed() {
        guard kind == .managed, window != nil, shell, !discovering else { return }
        fetch()
    }

    // MARK: Managed: drawing

    private func redraw() {
        guard kind == .managed, shell else { return }
        innerRules.isHidden = !searchInside || listing == nil
        innerRules.show(listing?.inner ?? [])
        let blocked = ToolPolicyLogic.refreshBlocked(enabled: serverEnabled, pending: serverPending)
        state = serverPending ? .undiscovered : ToolPolicyLogic.classify(listing: listing, loading: loading, error: loadError, discoveryRan: discoveryRan)
        if listing != nil, loading, case .error = state { state = .loading }
        refresh.title = state == .undiscovered ? "Discover Tools" : "Refresh"
        refresh.isEnabled = blocked == nil && !discovering && !(state == .loading && listing == nil)
        refresh.setAccessibilityLabel(refresh.title + " for \(serverName)")
        blockedLabel.stringValue = blocked ?? ""; blockedLabel.isHidden = blocked == nil
        blockedLabel.textColor = Theme.dynamic(.warningText)
        var banner = ""
        if discovering { banner = "Asking the server for its tools…" }
        else if let e = discoverError { banner = e }
        else if state == .stale {
            banner = "This server was changed or replaced after its tool settings were saved. They are not applied to it until you save a tool again here."
        }
        bannerLabel.stringValue = banner; bannerLabel.isHidden = banner.isEmpty
        bannerLabel.textColor = Theme.dynamic(discoverError != nil && !discovering ? .dangerText : (discovering ? .textMuted : .warningText))
        search.isEnabled = listing?.tools.isEmpty == false

        list.arrangedSubviews.forEach { list.removeArrangedSubview($0); $0.removeFromSuperview() }
        shownRows = []
        func note(_ s: String, color: NSColor = Theme.dynamic(.textMuted)) {
            let l = text(s, color: color)
            list.addArrangedSubview(l); l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
        }
        switch state {
        case .loading:
            summary = "Loading tools…"; countLabel.stringValue = ""
            note(summary)
        case .error(let message):
            summary = "Tools could not be loaded."; countLabel.stringValue = ""
            note("\(message) Check that Muya's background service is running, then press Refresh.", color: Theme.dynamic(.dangerText))
        case .undiscovered:
            summary = "No tools discovered yet."; countLabel.stringValue = ""
            note(serverPending ? "Nothing is started until you approve this server, so it has no tools yet."
                 : "Muya has not asked this server for its tools yet. Discover Tools starts the server and lists what it offers. It calls no tool.")
        case .empty:
            summary = "The server reported no tools."; countLabel.stringValue = ""
            note("The server started and answered, but it offers no tools. Check its configuration, then press Refresh.")
        case .stale, .ready:
            let all = listing?.tools ?? []
            summary = "\(all.count) tool\(all.count == 1 ? "" : "s") discovered."
            let rows = ToolPolicyLogic.filter(all, query: query)
            shownRows = rows
            countLabel.stringValue = query.isEmpty ? summary : "\(rows.count) of \(all.count) tools"
            if rows.isEmpty { note("No tools match \"\(query)\".") }
            for (i, t) in rows.enumerated() {
                let row = ToolRowView(entry: t, stale: state == .stale, last: i == rows.count - 1)
                row.onEdit = { [weak self] in self?.edit(t.name) }
                row.onTest = { [weak self] in self?.test(t.name) }
                list.addArrangedSubview(row); row.translatesAutoresizingMaskIntoConstraints = false; row.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
            }
            if let orphaned = listing?.orphaned, !orphaned.isEmpty {
                note("Settings are stored for tools this server no longer offers: \(orphaned.joined(separator: ", ")). They have no effect.")
            }
        }
    }

    func controlTextDidChange(_ obj: Notification) {
        query = search.stringValue
        redraw()
    }

    // MARK: Editing and testing

    func edit(_ tool: String) {
        guard kind == .managed, let listing, let entry = listing.tools.first(where: { $0.name == tool }), let host = window, host.attachedSheet == nil else { return }
        let sheet = ToolEditorSheet(service: service, server: serverName, entry: entry, among: listing.tools)
        sheet.onChanged = { [weak self] in self?.fetch() }
        // The test sheet takes the editor's place on the page: a sheet over a sheet would hang off the editor's edge.
        sheet.onTest = { [weak self, weak sheet] e in sheet?.close(); self?.test(e.name, queued: true) }
        sheet.onClosed = { [weak self] in self?.editor = nil }
        editor = sheet
        sheet.present(on: host)
    }

    /// `queued`: a sheet is closing on the page right now (the editor); the new one waits for it.
    func test(_ tool: String, queued: Bool = false) {
        guard kind == .managed, let listing, let entry = listing.tools.first(where: { $0.name == tool }) else { return }
        guard let host = window, queued || host.attachedSheet == nil else { return }
        let sheet = ToolTestSheet(service: service, requests: requests, server: serverName, entry: entry)
        sheet.onClosed = { [weak self] in self?.tester = nil }
        tester = sheet
        sheet.present(on: host)
    }

    // MARK: Test hooks

    #if MUYA_TEST_HOOKS
    var debugRows: [[String: Any]] {
        shownRows.map { t in
            ["name": t.name, "alias": t.alias ?? "", "description": t.effectiveDescription, "enabled": t.enabled, "ask": t.ask, "state": t.state,
             "badges": ToolRowView.badges(t, stale: state == .stale).map(\.0), "defaults": t.defaults]
        }
    }
    var debugInfo: [String: Any] {
        ["kind": kind.rawValue, "state": "\(state)", "summary": summary, "query": query, "count": countLabel.stringValue, "refreshEnabled": refresh.isEnabled,
         "refreshTitle": refresh.title, "blocked": blockedLabel.isHidden ? "" : blockedLabel.stringValue, "banner": bannerLabel.isHidden ? "" : bannerLabel.stringValue,
         "note": shownNote, "editor": editor != nil, "test": tester != nil, "stale": listing?.stale ?? false, "discovered": listing?.discovered ?? false]
    }
    func debugSetQuery(_ q: String) { query = q; search.stringValue = q; redraw() }
    func debugRefresh() -> Bool { guard refresh.isEnabled else { return false }; refreshTapped(); return true }
    #endif
}

/// One tool in the list: its original name, the alias if any, state badges, the effective description (two lines), Test and Edit.
@MainActor
final class ToolRowView: NSView {
    var onEdit: (() -> Void)?
    var onTest: (() -> Void)?
    private let last: Bool

    static func badges(_ t: ToolPolicyEntry, stale: Bool) -> [(String, McpTone)] {
        var out: [(String, McpTone)] = []
        if !t.enabled { out.append(("Disabled", .muted)) }
        if t.ask { out.append(("Ask every time", .warn)) }
        if t.invalid { out.append(("Invalid settings", .danger)) }
        if stale { out.append(("Stale", .warn)) }
        return out
    }

    init(entry t: ToolPolicyEntry, stale: Bool, last: Bool) {
        self.last = last
        super.init(frame: .zero)
        let name = NSTextField(labelWithString: t.name)
        name.font = ThemeFont.mono(12, .semibold); name.textColor = Theme.dynamic(t.enabled ? .text : .textMuted); name.lineBreakMode = .byTruncatingMiddle
        name.toolTip = t.name
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        var head: [NSView] = [name]
        if let a = t.alias {
            let alias = NSTextField(labelWithString: "→ \(a)")
            alias.font = ThemeFont.mono(12); alias.textColor = Theme.dynamic(.accent); alias.lineBreakMode = .byTruncatingMiddle
            alias.toolTip = "Agents see this tool as \(a)"
            alias.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            head.append(alias)
        }
        let test = ThemedButton("Test", style: .ghost); test.setAccessibilityLabel("Test \(t.name)")
        let edit = ThemedButton("Edit", style: .ghost); edit.setAccessibilityLabel("Edit \(t.name)")
        for b in [test, edit] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        test.onClick = { [weak self] in self?.onTest?() }
        edit.onClick = { [weak self] in self?.onEdit?() }
        let spacer = NSView(); spacer.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let top = Kit.hstack(head + [spacer, test, edit], spacing: 8)
        top.distribution = .fill
        var parts: [NSView] = [top]
        let badges = Self.badges(t, stale: stale).map { ToolBadge($0.0, tone: $0.1) }
        if !badges.isEmpty {
            let b = Kit.hstack(badges + [NSView()], spacing: 6); b.distribution = .fill
            parts.append(b)
        }
        let d = FittingLabel(wrappingLabelWithString: t.effectiveDescription.isEmpty ? "No description" : t.effectiveDescription)
        d.font = ThemeFont.sans(12); d.textColor = Theme.dynamic(.textMuted); d.maximumNumberOfLines = 2; d.lineBreakMode = .byTruncatingTail
        d.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        parts.append(d)
        parts.append(McpDisclosure("Description and arguments", mono: false) {
            let schema = McpTableLogic.json(t.inputSchema)
            return McpUI.column([McpUI.text(t.effectiveDescription.isEmpty ? "The server gives no description." : t.effectiveDescription),
                                 schema.isEmpty || t.inputSchema.isEmpty ? McpUI.text("The server gives no argument schema.") : McpCodeBox(schema, copyLabel: "Copy the schema")], spacing: 6)
        })
        let s = Kit.vstack(parts, spacing: 6)
        for v in parts { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: s.widthAnchor).isActive = true }
        s.translatesAutoresizingMaskIntoConstraints = false; addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: leadingAnchor), s.trailingAnchor.constraint(equalTo: trailingAnchor),
                                     s.topAnchor.constraint(equalTo: topAnchor, constant: 8), s.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10)])
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        guard !last else { return }
        Theme.dynamic(.borderSubtle).setFill(); NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}
