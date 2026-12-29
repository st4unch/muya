// The drawer of the Servers tab (docs/prd-mcp-redesign.md): Overview, Configuration, Tools and Diagnostics of the selected server and,
// always in sight, what can be done with it. Everything shown comes from the daemon; values that look like credentials are masked.

import AppKit

@MainActor
final class McpServerDrawer {
    let drawer = McpDrawer(tabs: McpSubtab.allCases.map(\.title), label: "Server details")
    private let service: ResourcesService
    private unowned let manager: GatewayManager
    private let requests: RequestCenter
    private(set) var requestCard: RequestCard?
    private(set) var subtab = McpSubtab.overview
    private var row: McpRow?
    private var shownSignature = ""
    var approvalRuleText: String? { row.flatMap { $0.pending ? nil : $0.ruleHost }.map(McpStandingRule.approvalText(host:)) }
    private var activity: McpServerActivityView?
    private var tools: ServerToolsView?
    /// Everything a person can do with the server goes through the tab, which owns the menu too.
    var onAction: ((McpAction, McpRow) -> Void)?
    var onToggle: ((McpRow, Bool) -> Void)?
    var onSearchInside: ((McpRow, Bool) -> Void)?
    private(set) var searchSwitch: ThemedSwitch?
    var onMenu: ((McpRow, NSView) -> Void)?
    var onWide: ((Bool) -> Void)?

    init(service: ResourcesService, manager: GatewayManager, requests: RequestCenter) {
        self.service = service; self.manager = manager; self.requests = requests
        drawer.onTab = { [weak self] i in self?.select(subtab: McpSubtab(rawValue: i) ?? .overview) }
    }

    /// A new selection, or the same row after a reload. The tab stays; a row that changed nothing visible is not drawn again
    /// (its filters and scroll position stay).
    func show(_ new: McpRow, names: [String: String]) {
        let changed = row?.key != new.key
        let signature = new.signature + "\(new.toolCount ?? -1)\(new.toolNames)\(new.auth)\(new.importedFrom)\(new.oauthEligible)\(new.expiry ?? "")\(new.lastCall ?? "")\(new.unsandboxed)"
            + "\(new.nested)\(new.searchInside)" + McpTableLogic.json(new.definition ?? [:]) + (manager.tests[new.key].map { "\($0)" } ?? "") + (names[new.scopePath] ?? "") + (new.ruleHost ?? "")
        let request = new.pending ? requests.request("server:" + new.name) : nil
        let requestChanged = request != requestCard?.request
        if requestChanged {
            requestCard?.restoreFocus()
            requestCard = request.map { RequestCard($0, form: .card, center: requests, footerInHost: true) }
        }
        row = new; self.names = names
        if changed { activity = nil; tools = nil }
        guard changed || requestChanged || signature != shownSignature else { return }
        shownSignature = signature
        render(keepScroll: !changed)
    }
    private var names: [String: String] = [:]

    func select(subtab t: McpSubtab) {
        subtab = t; drawer.tabs.selected = t.rawValue
        render(keepScroll: false)
    }

    private func render(keepScroll: Bool) {
        guard let r = row else { return }
        let status = NSTextField(labelWithString: "\(r.status.text) · \(r.connection)")
        searchSwitch = nil
        status.font = ThemeFont.sans(12); status.textColor = Theme.dynamic(.textMuted); status.lineBreakMode = .byTruncatingTail
        drawer.head(Self.icon(r), r.name, help: r.scopePath.isEmpty ? r.name : "\(r.name)\n\(r.scopePath)", sub: [McpStatusDot(r.status.tone), status])
        onWide?(subtab == .tools && r.kind == .managed)
        let views: [NSView]
        switch subtab {
        case .overview: views = overview(r)
        case .configuration: views = configuration(r)
        case .tools:
            let v = tools ?? ServerToolsView(service: service, serverKey: r.key, serverName: r.name, kind: r.kind, requests: requests)
            v.toolNames = r.toolNames; v.toolCount = r.toolCount
            v.serverEnabled = r.switchState == .on; v.serverPending = r.pending; v.searchInside = r.searchInside
            tools = v; v.load(); views = [v]
        case .diagnostics: views = diagnostics(r)
        }
        drawer.show((requestCard.map { [$0] } ?? []) + views, keepScroll: keepScroll)
        foot(r)
    }

    static func icon(_ r: McpRow) -> GlyphIcon { r.kind == .builtin ? .blocks : r.connection == "Remote" ? .globe : .terminal }

    private func foot(_ r: McpRow) {
        let can = McpTableLogic.actions(r), testing = manager.tests[r.key]?.running == true
        var views: [NSView] = []
        if can.contains(.test) {
            let b = McpUI.button(testing ? "Testing…" : "Test Connection", .cable, help: McpTableLogic.testHelp(r)) { [weak self] in self?.onAction?(.test, r) }
            b.isEnabled = !testing; views.append(b)
        }
        if can.contains(.edit) { views.append(McpUI.button("Edit", .pencil) { [weak self] in self?.onAction?(.edit, r) }) }
        if can.contains(.moveIn) { views.append(McpUI.button("Move to Muya…", .download, help: "Muya shows you what it takes over before anything changes.") { [weak self] in self?.onAction?(.moveIn, r) }) }
        if r.pending { views.append(McpUI.button("Copy Configuration", .copy) { [weak self] in self?.onAction?(.copy, r) }) }
        else if can.count > 2 {
            var more: ModalButton!
            more = McpUI.button("More", .ellipsis, label: "More actions for \(r.name)") { [weak self] in self?.onMenu?(r, more) }
            views.append(more)
        }
        if let requestCard { views += requestCard.footerButtons }
        drawer.foot(views)
    }

    private func testResult(_ r: McpRow) -> NSView? {
        guard let t = manager.tests[r.key] else { return nil }
        let f = DateFormatter(); f.dateFormat = "HH:mm:ss"
        return McpCallout(t.running ? "Testing the connection…" : "\(t.text)  (\(f.string(from: t.at)))", tone: t.tone, icon: t.running || t.tone == .neutral ? .cable : nil)
    }

    // MARK: Overview

    private func overview(_ r: McpRow) -> [NSView] {
        var out: [NSView] = []
        if r.pending { out.append(McpCallout("Nothing is connected or started until you approve.")) }
        if let text = approvalRuleText { out.append(McpCallout(text, tone: .ok)) }
        if let t = testResult(r) { out.append(t) }
        if r.unsandboxed { out.append(McpCallout("Sandbox disabled. This process can read and write files accessible to your account.", tone: .danger, icon: .warning)) }
        out.append(McpUI.fact("Status", r.status.text, tone: r.status.tone, help: McpTableLogic.statusHelp(r)))
        out.append(r.switchState.offered ? switchRow(r) : McpUI.fact("Enabled", McpTableLogic.lockReason(r)))
        if r.offersSearchInside { out += searchInside(r) }
        out.append(McpUI.fact("Managed by", r.owner))
        out.append(McpUI.fact("Workspace", McpTableLogic.workspaceTitle(r, names: names) + (r.scopePath.isEmpty ? " (\(McpTableLogic.workspaceHelp(r)))" : "")))
        if !r.scopePath.isEmpty { out.append(McpUI.fact("Project", r.scopePath, copy: r.scopePath)) }
        out.append(McpUI.fact("Connection", r.connection))
        out.append(McpUI.fact("Authentication", r.auth.isEmpty ? "None" : r.auth))
        switch r.kind {
        case .managed: out.append(McpUI.fact("Tools", r.toolCount.map { $0 == 0 ? "None discovered yet" : "\($0) discovered" } ?? "Not reported"))
        case .client: out.append(McpUI.fact("Tools", r.toolCount.map { "\($0) reported" } ?? "Not available to Muya"))
        case .builtin: out.append(McpUI.fact("Tools", "Listed by the gateway"))
        }
        out.append(McpUI.fact("Source", r.source))
        if !r.pending, let a = r.addedBy { out.append(McpUI.fact("Added by", RequestLogic.displayName(requests.who(a) ?? RequestLogic.unknown))) }
        if let e = r.expiry { out.append(McpUI.fact("Token expires", e)) }
        return out
    }

    private func switchRow(_ r: McpRow) -> NSView {
        let k = NSTextField(labelWithString: "Enabled"); k.font = ThemeFont.sans(12); k.textColor = Theme.dynamic(.textMuted)
        k.translatesAutoresizingMaskIntoConstraints = false; k.widthAnchor.constraint(equalToConstant: 112).isActive = true
        let sw = ThemedSwitch(isOn: r.switchState.isOn); sw.keyboard = true
        sw.setAccessibilityLabel("Enable \(r.name)")
        sw.onChange = { [weak self] on in self?.onToggle?(r, on) }
        return McpUI.line([k, sw], spacing: 6)
    }

    /// Only for a server with a recognised search and run pair; only the operator turns it on.
    private func searchInside(_ r: McpRow) -> [NSView] {
        let title = ThemedText.title(McpRow.searchInsideTitle); title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let texts = McpUI.column([title, McpUI.text(McpRow.searchInsideHelp)], spacing: 4)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let sw = ThemedSwitch(isOn: r.searchInside); sw.keyboard = true
        sw.setContentHuggingPriority(.required, for: .horizontal); sw.setContentCompressionResistancePriority(.required, for: .horizontal)
        sw.setAccessibilityLabel("\(McpRow.searchInsideTitle): \(r.name)"); sw.setAccessibilityHelp(McpRow.searchInsideHelp)
        sw.onChange = { [weak self] on in self?.onSearchInside?(r, on) }
        searchSwitch = sw
        let row = Kit.hstack([texts, sw], spacing: 12, alignment: .top); row.distribution = .fill
        return r.searchInside ? [row] : [row, McpUI.text(McpRow.searchInsideHint, tone: .warn)]
    }

    // MARK: Configuration

    private func configuration(_ r: McpRow) -> [NSView] {
        switch r.kind {
        case .builtin:
            return [McpUI.text("These are Muya's own tools. They have no settings of their own. Choose how many appear in a session on the Gateway tab.")]
        case .client:
            var out = [McpUI.fact("Client", r.owner), McpUI.fact("Kept in", r.source)]
            if !r.scopePath.isEmpty { out.append(McpUI.fact("Project", r.scopePath, copy: r.scopePath)) }
            out.append(McpUI.text("\(r.owner) owns this configuration. The Inventory tab shows what the scan found in it."))
            out.append(McpUI.text(r.switchState.offered ? "The switch changes this server in \(r.owner)'s own configuration. Muya leaves everything else in it alone." : McpTableLogic.lockReason(r)))
            return out
        case .managed:
            guard let d = r.definition else { return [McpUI.text("The daemon sent no configuration for this server.")] }
            var out: [NSView] = []
            if d["kind"] as? String == "remote" {
                out.append(McpUI.fact("Endpoint", McpTableLogic.safeText(d["url"] as? String ?? ""), mono: true))
                out.append(McpUI.fact("Authentication", McpTableLogic.authTitle(d)))
            } else {
                out.append(McpUI.fact("Command", McpTableLogic.safeText(d["command"] as? String ?? ""), mono: true))
                let args = McpTableLogic.safeArguments(d["args"] as? [String] ?? [])
                out.append(args.isEmpty ? McpUI.fact("Arguments", "None") : McpUI.fact("Arguments", args.joined(separator: "\n"), mono: true))
                let box = d["sandbox"] as? [String: Any], paths = box?["paths"] as? [String] ?? []
                out.append(McpUI.fact("Sandbox", box?["enabled"] as? Bool == false ? "Disabled" : "On", tone: box?["enabled"] as? Bool == false ? .danger : nil))
                if !paths.isEmpty { out.append(McpUI.fact("May also read", paths.joined(separator: "\n"), mono: true)) }
            }
            let refs = McpTableLogic.references(d)
            for ref in refs { out.append(McpUI.fact(ref.use, "From Password Store: \(ref.entry)")) }
            out.append(McpUI.text("Values that look like credentials are hidden. Entries of the Password Store appear by name only."))
            if r.importedFrom { out.append(McpUI.text("Moved here from a client. Move Back returns it to that client's configuration.")) }
            return out + [McpDisclosure("Definition as JSON") { McpCodeBox(McpTableLogic.json(McpTableLogic.safeDefinition(d)), copyLabel: nil) },
                          McpUI.line([McpUI.button("Copy Configuration", .copy, help: "Without the values that look like credentials") { [weak self] in self?.onAction?(.copy, r) }])]
        }
    }

    // MARK: Diagnostics

    private func diagnostics(_ r: McpRow) -> [NSView] {
        var out: [NSView] = []
        if let t = testResult(r) { out.append(t) }
        out.append(McpUI.fact("Status", r.status.text, tone: r.status.tone, help: McpTableLogic.statusHelp(r)))
        if r.kind == .managed { out.append(McpUI.fact("Last call", r.lastCall ?? "No successful call since Muya's service started")) }
        out.append(ThemedText.title("Recent calls through Muya"))
        let v = activity ?? McpServerActivityView(service: service, serverName: r.name, kind: r.kind)
        activity = v; v.load()
        out.append(v)
        if r.kind != .builtin { out.append(McpUI.text("A failed call says nothing about whether the server is healthy.")) }
        return out
    }

    #if MUYA_TEST_HOOKS
    var debugActivity: McpServerActivityView? { activity }
    var debugTools: ServerToolsView? { tools }
    #endif
}

/// The Activity sub-tab: the redacted gateway audit for this one server, with an optional tool and a failures filter,
/// both applied locally to the latest 80 records the daemon returned.
@MainActor
final class McpServerActivityView: NSView {
    private let service: ResourcesService
    private let serverName: String
    private let kind: McpRowKind
    private var records: [[String: Any]] = []
    private var loaded = false
    private var failed: String?
    private var sequence = 0
    private let toolPicker = ThemedSelect(["All tools"])
    private let failures = ThemedSwitch(isOn: false)
    private let list = Kit.vstack([], spacing: 0)
    private var tool: String?
    /// The tool names (original and alias) the daemon lists for this server, so the filter offers tools that were never called.
    private var known: [String] = []
    /// What the list shows (live checks): one `tool outcome` per line.
    private(set) var shownLines: [String] = []

    init(service: ResourcesService, serverName: String, kind: McpRowKind) {
        self.service = service; self.serverName = serverName; self.kind = kind
        super.init(frame: .zero)
        toolPicker.setAccessibilityLabel("Tool filter")
        failures.setAccessibilityLabel("Failures only")
        toolPicker.onChange = { [weak self] i in
            guard let self else { return }
            self.tool = i == 0 ? nil : self.toolPicker.titles[safe: i]
            self.refresh()
        }
        failures.onChange = { [weak self] _ in self?.refresh() }
        let failLabel = NSTextField(labelWithString: "Failures only")
        failLabel.font = ThemeFont.sans(12); failLabel.textColor = Theme.dynamic(.textMuted)
        let controls = Kit.hstack([toolPicker, NSView(), failLabel, failures], spacing: 8)
        controls.distribution = .fill
        let stack = Kit.vstack([controls, list], spacing: 10)
        stack.translatesAutoresizingMaskIntoConstraints = false; addSubview(stack)
        for v in [controls, list] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: leadingAnchor), stack.trailingAnchor.constraint(equalTo: trailingAnchor),
                                     stack.topAnchor.constraint(equalTo: topAnchor), stack.bottomAnchor.constraint(equalTo: bottomAnchor)])
        controls.isHidden = kind == .builtin
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Asks the daemon for this server's calls (once per opening of the sub-tab; never on a timer).
    func load() {
        guard kind != .builtin else { refresh(); return }
        sequence += 1; let mine = sequence
        service.gateway("audit_query", ["filters": ["server": serverName], "limit": McpPageLogic.activityRecords]) { [weak self] reply in
            guard let self, mine == self.sequence else { return }
            self.loaded = true
            switch reply {
            case .failure(let e): self.failed = e.message; self.records = []
            case .success(let v): self.failed = nil; self.records = (v as? [String: Any])?["records"] as? [[String: Any]] ?? []
            }
            self.fillPicker()
            self.refresh()
        }
        if kind == .managed {
            service.gateway("tool_policies", ["name": serverName]) { [weak self] reply in
                guard let self, case .success(let v) = reply, let listing = ToolPolicyListing(json: v) else { return }
                self.known = listing.tools.flatMap { [$0.name] + ($0.alias.map { [$0] } ?? []) }
                self.fillPicker()
            }
        }
        refresh()
    }

    /// The tool filter: what the daemon lists for this server plus what its recent calls name.
    private func fillPicker() {
        let names = Array(Set(known + McpPageLogic.toolsSeen(records))).sorted()
        toolPicker.titles = ["All tools"] + names
        if let t = tool, let at = names.firstIndex(of: t) { toolPicker.selected = at + 1 } else { tool = nil; toolPicker.selected = 0 }
    }

    #if MUYA_TEST_HOOKS
    /// The names the tool filter offers (after "All tools"), and picking one the way a click does.
    var debugToolFilter: [String] { Array(toolPicker.titles.dropFirst()) }
    func debugFilter(_ name: String) -> Bool {
        guard let i = toolPicker.titles.firstIndex(of: name) else { return false }
        toolPicker.selected = i; toolPicker.onChange?(i)
        return true
    }
    #endif

    private func note(_ text: String, color: NSColor = Theme.dynamic(.textMuted)) {
        let l = ThemedText.plainHelper(text); l.textColor = color
        list.addArrangedSubview(l); l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
    }

    private func refresh() {
        list.arrangedSubviews.forEach { list.removeArrangedSubview($0); $0.removeFromSuperview() }
        shownLines = []
        if kind == .builtin { note("Muya's own tool calls are listed on the Activity tab of this page."); return }
        if let failed { note(failed, color: Theme.dynamic(.dangerText)); return }
        if !loaded { note("Loading…"); return }
        let shown = McpPageLogic.activity(records, tool: tool, failuresOnly: failures.isOn)
        if shown.isEmpty {
            note(records.isEmpty ? "No calls recorded for this server." : "No calls match these filters.")
            return
        }
        for (i, r) in shown.enumerated() {
            guard let rec = GatewayRecord(json: r) else { continue }
            let text = GatewayCardLogic.format(rec, timeZone: .current)
            let bad = McpPageLogic.isFailure(outcome: rec.outcome)
            let detail = ToolPolicyLogic.activityDetail(r)
            let line = McpActivityLine(tool: text.tool, time: text.time, outcome: text.outcome, detail: detail, failed: bad, last: i == shown.count - 1)
            list.addArrangedSubview(line); line.translatesAutoresizingMaskIntoConstraints = false; line.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
            shownLines.append("\(text.tool) \(text.outcome)" + (detail.isEmpty ? "" : " | \(detail)") + (rec.via.isEmpty ? "" : " via=\(rec.via)"))
        }
    }
}

/// Two lines: the tool, then when and how it ended.
private final class McpActivityLine: NSView {
    private let last: Bool
    init(tool: String, time: String, outcome: String, detail: String = "", failed: Bool, last: Bool) {
        self.last = last
        super.init(frame: .zero)
        let t = NSTextField(labelWithString: tool); t.font = ThemeFont.mono(12); t.textColor = Theme.dynamic(.text); t.lineBreakMode = .byTruncatingMiddle
        let o = NSTextField(labelWithString: outcome); o.font = ThemeFont.sans(12); o.textColor = Theme.dynamic(failed ? .dangerText : .successText)
        let w = NSTextField(labelWithString: time); w.font = ThemeFont.mono(11); w.textColor = Theme.dynamic(.textMuted)
        for l in [t, o, w] { l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        let second = Kit.hstack([o, w], spacing: 8)
        var lines: [NSView] = [t, second]
        if !detail.isEmpty {
            let d = NSTextField(labelWithString: detail); d.font = ThemeFont.sans(11); d.textColor = Theme.dynamic(.textMuted); d.lineBreakMode = .byTruncatingTail
            d.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            lines.append(d)
        }
        let s = Kit.vstack(lines, spacing: 2)
        s.translatesAutoresizingMaskIntoConstraints = false; addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: leadingAnchor), s.trailingAnchor.constraint(equalTo: trailingAnchor),
                                     s.topAnchor.constraint(equalTo: topAnchor, constant: 8), s.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8)])
        setAccessibilityElement(true); setAccessibilityLabel("\(tool) \(outcome) \(time)" + (detail.isEmpty ? "" : " \(detail)"))
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        guard !last else { return }
        Theme.dynamic(.borderSubtle).setFill(); NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

private extension Array { subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil } }
