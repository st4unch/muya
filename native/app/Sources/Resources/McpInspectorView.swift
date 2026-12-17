// The inspector of the MCP page's Servers tab (docs/prd-mcp-layout.md): 320 pt beside the list, or a full-width overlay
// with Back on narrow windows. Four sub-tabs for the selected server: Overview, Tools, Activity, Settings. Settings holds
// the controls the old server cards had (Edit, Log In, Move Back, Remove, the switch), moved here without changing them.

import AppKit

@MainActor
final class McpInspectorView: NSView {
    private let service: ResourcesService
    private let manager: GatewayManager
    private(set) var row: McpRow?
    private(set) var subtab = McpSubtab.overview
    /// Back (overlay) or the close button (docked).
    var onClose: (() -> Void)?
    /// The Enabled switch: the Servers view owns the call and the rollback, so list and inspector act alike.
    var onToggle: ((McpRow, Bool, ThemedSwitch?) -> Void)?
    /// The docked width the current sub-tab wants (Tools of a managed server is wider).
    var onWidth: ((CGFloat) -> Void)?
    var overlay = false { didSet { back.isHidden = !overlay; close.isHidden = overlay } }

    private let card = ThemedBox(.card)
    private let tile = McpIconTile(size: 28)
    private let title = ThemedText.title("")
    private let back = ThemedButton("Back", style: .ghost)
    private let close = ThemedButton("Close", style: .ghost)
    private let tabs = ThemedSegmented(options: McpSubtab.allCases.map(\.title))
    private let body = FlippedBody()
    private let scroll = NSScrollView()
    private var activity: McpServerActivityView?
    private var tools: ServerToolsView?
    private var shownSignature = ""

    init(service: ResourcesService, manager: GatewayManager) {
        self.service = service
        self.manager = manager
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        card.translatesAutoresizingMaskIntoConstraints = false
        addSubview(card)
        Kit.pin(card, in: self)
        close.setAccessibilityLabel("Close inspector")
        close.onClick = { [weak self] in self?.onClose?() }
        back.setAccessibilityLabel("Back to the server list")
        back.onClick = { [weak self] in self?.onClose?() }
        back.isHidden = true
        title.lineBreakMode = .byTruncatingTail
        title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        tabs.compact = true
        tabs.setAccessibilityLabel("Server details")
        tabs.onChange = { [weak self] i in self?.select(subtab: McpSubtab(rawValue: i) ?? .overview) }
        let head = Kit.hstack([back, tile, title, NSView(), close], spacing: 10)
        head.distribution = .fill
        scroll.documentView = body; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.setAccessibilityLabel("Server details content")
        body.translatesAutoresizingMaskIntoConstraints = false
        for v in [head, tabs, scroll] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; card.addSubview(v) }
        NSLayoutConstraint.activate([
            head.topAnchor.constraint(equalTo: card.topAnchor, constant: 16), head.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 16), head.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -16),
            tabs.topAnchor.constraint(equalTo: head.bottomAnchor, constant: 14), tabs.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 16),
            tabs.trailingAnchor.constraint(lessThanOrEqualTo: card.trailingAnchor, constant: -16),
            scroll.topAnchor.constraint(equalTo: tabs.bottomAnchor, constant: 10), scroll.leadingAnchor.constraint(equalTo: card.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: card.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -4),
            body.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), body.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), body.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
        ])
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel("Server inspector")
        close.setAccessibilityLabel("Close inspector")
    }
    required init?(coder: NSCoder) { fatalError() }

    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { onClose?() } else { super.keyDown(with: event) }
    }
    /// Escape anywhere inside the inspector closes it (the page itself only closes when no inspector is open).
    override func cancelOperation(_ sender: Any?) { onClose?() }

    // MARK: Showing a server

    /// A new selection, or the same row after a reload. The sub-tab stays; a row that changed nothing visible is not redrawn
    /// (its Activity filters and scroll position stay).
    func show(_ new: McpRow, forceRender: Bool = false) {
        let changedServer = row?.key != new.key
        let signature = new.signature + "\(new.toolCount ?? -1)\(new.toolNames)\(new.auth)\(new.importedFrom)\(new.oauthEligible)\(new.expiry ?? "")\(new.lastCall ?? "")"
        row = new
        title.stringValue = new.name
        title.toolTip = new.scopePath.isEmpty ? new.name : "\(new.name)\n\(new.scopePath)"
        if changedServer { activity = nil; tools = nil; scroll.contentView.scroll(to: .zero) }
        guard forceRender || changedServer || signature != shownSignature else { return }
        shownSignature = signature
        render()
    }

    func select(subtab t: McpSubtab) {
        subtab = t
        tabs.selected = t.rawValue
        render()
    }

    private func render() {
        body.subviews.forEach { $0.removeFromSuperview() }
        guard let row else { return }
        onWidth?(McpPageLogic.dockedInspectorWidth(subtab: subtab, kind: row.kind))
        let stack = Kit.vstack([], spacing: 12)
        stack.translatesAutoresizingMaskIntoConstraints = false
        body.addSubview(stack)
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: body.leadingAnchor, constant: 16), stack.trailingAnchor.constraint(equalTo: body.trailingAnchor, constant: -16),
                                     stack.topAnchor.constraint(equalTo: body.topAnchor, constant: 6), stack.bottomAnchor.constraint(equalTo: body.bottomAnchor, constant: -16)])
        func add(_ v: NSView) { stack.addArrangedSubview(v); v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
        switch subtab {
        case .overview: overview(row).forEach(add)
        case .tools:
            let v = tools ?? ServerToolsView(service: service, serverKey: row.key, serverName: row.name, kind: row.kind)
            v.toolNames = row.toolNames; v.toolCount = row.toolCount
            v.serverEnabled = row.switchState == .on; v.serverPending = row.pending
            tools = v
            v.load()
            add(v)
        case .activity:
            let v = activity ?? McpServerActivityView(service: service, serverName: row.name, kind: row.kind)
            activity = v
            add(v)
            v.load()
        case .settings: settings(row).forEach(add)
        }
    }

    // MARK: Overview

    private func pair(_ name: String, _ value: String, tone: McpTone? = nil) -> NSView {
        let k = NSTextField(labelWithString: name)
        k.font = ThemeFont.sans(12); k.textColor = Theme.dynamic(.textMuted)
        k.translatesAutoresizingMaskIntoConstraints = false; k.widthAnchor.constraint(equalToConstant: 104).isActive = true
        let v = WrappingLabel(wrappingLabelWithString: value)
        v.font = ThemeFont.sans(13); v.textColor = tone?.color ?? Theme.dynamic(.text); v.isSelectable = true
        v.maximumNumberOfLines = 0
        v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        var parts: [NSView] = [k]
        if let tone { parts.append(McpStatusDot(tone)) }
        parts.append(v)
        let line = Kit.hstack(parts, spacing: 6, alignment: tone == nil ? .firstBaseline : .centerY)
        line.setAccessibilityLabel("\(name): \(value)")
        return line
    }

    private func overview(_ r: McpRow) -> [NSView] {
        var out: [NSView] = [pair("Managed by", r.owner), pair("Scope", r.scope), pair("Connection", r.connection),
                             pair("Status", r.status.text, tone: r.status.tone), pair("Authentication", r.auth.isEmpty ? "None" : r.auth)]
        let tools: String
        switch r.kind {
        case .managed: tools = r.toolCount.map { $0 == 0 ? "None discovered yet" : "\($0) discovered" } ?? "Not reported"
        case .client: tools = r.toolCount.map { "\($0) reported" } ?? "Not available to Muya"
        case .builtin: tools = "Listed by the gateway"
        }
        out.append(pair("Tools", tools))
        out.append(pair("Source", r.source))
        if !r.scopePath.isEmpty { out.append(pair("Project", r.scopePath)) }
        if r.unsandboxed { out.append(pair("Sandbox", "Disabled", tone: .danger)) }
        if let a = r.addedBy { out.append(pair("Added by", "Agent \(String(a.prefix(12)))")) }
        if let e = r.expiry { out.append(pair("Token expires", e)) }
        if let l = r.lastCall { out.append(pair("Last call", l)) }
        if r.pending, let w = r.wants {
            let warn = ThemedText.plainHelper("Waiting for your approval. Nothing is connected or started until you approve. Review the request at the top of this page.")
            warn.textColor = Theme.dynamic(.warningText)
            let wants = ThemedText.plainHelper(GatewayManager.wantsText(w)); wants.textColor = Theme.dynamic(.textMuted)
            out += [warn, wants]
        }
        return out
    }

    // MARK: Settings

    private func settings(_ r: McpRow) -> [NSView] {
        func help(_ s: String) -> NSTextField { let l = ThemedText.plainHelper(s); l.textColor = Theme.dynamic(.textMuted); return l }
        var out: [NSView] = []
        switch r.kind {
        case .builtin:
            out.append(help("These are Muya's own tools. They are always available to agents. Choose how many appear in a session on the Gateway tab."))
        case .managed:
            if r.pending {
                out.append(help("This server waits for your approval. Use Approve or Reject in the request at the top of the page."))
                break
            }
            if r.switchState.offered { out.append(switchRow(r)) }
            let edit = ThemedButton("Edit", style: .ghost); edit.onClick = { [weak self] in self?.manager.edit(r.definition) }
            edit.setAccessibilityLabel("Edit \(r.name)")
            var buttons: [NSView] = [edit]
            if r.oauthEligible {
                let login = ThemedButton("Log In", style: .ghost); login.onClick = { [weak self] in self?.manager.login(r.name) }
                login.setAccessibilityLabel("Log in to \(r.name)")
                buttons.append(login)
            }
            if r.importedFrom {
                let move = ThemedButton("Move Back", style: .ghost); move.onClick = { [weak self] in self?.manager.moveBack(r.name) }
                move.setAccessibilityLabel("Move \(r.name) back to its client")
                buttons.append(move)
            }
            let row = Kit.hstack(buttons + [NSView()], spacing: 8)
            row.distribution = .fill
            out.append(row)
            if r.importedFrom { out.append(help("Move Back returns this server to its original client configuration.")) }
            let remove = ThemedButton("Remove server", style: .danger); remove.onClick = { [weak self] in self?.manager.remove(r.name) }
            remove.setAccessibilityLabel("Remove \(r.name)")
            out.append(Kit.hstack([remove, NSView()], spacing: 8))
        case .client:
            if r.switchState.offered { out.append(switchRow(r)) }
            if r.client == "claude" {
                out.append(help("Claude manages this server, so Muya shows it read-only. To manage it from Muya, import it; Muya asks you to review it first."))
            } else if r.client == "opencode" && !r.switchState.offered {
                out.append(help("OpenCode does not report a switch for this server, so Muya shows it read-only."))
            } else {
                out.append(help("The switch changes this server in \(r.owner)'s own configuration. Muya leaves everything else in it alone."))
            }
            let imp = ThemedButton("Import…", style: .ghost); imp.onClick = { [weak self] in self?.manager.openImport() }
            imp.setAccessibilityLabel("Import servers from other clients")
            out.append(Kit.hstack([imp, NSView()], spacing: 8))
        }
        return out
    }

    private func switchRow(_ r: McpRow) -> NSView {
        let sw = ThemedSwitch(isOn: r.switchState.isOn)
        sw.setAccessibilityLabel("Enable \(r.name)")
        sw.onChange = { [weak self, weak sw] on in guard let self else { return }; self.onToggle?(r, on, sw) }
        return ModalLayout.settingRow(title: "Enabled", helper: nil, control: sw)
    }

    #if MUYA_TEST_HOOKS
    var debugActivity: McpServerActivityView? { activity }
    var debugTools: ServerToolsView? { tools }
    #endif
}

private final class FlippedBody: NSView { override var isFlipped: Bool { true } }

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
