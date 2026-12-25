// The Activity tab (docs/prd-mcp-redesign.md): the calls the gateway and the client hooks recorded, newest first, with a drawer for one call.
// Result and session picks go to the daemon and so reach older calls; search, time and Errors only act on what is loaded.

import AppKit

@MainActor
final class McpActivityView: NSView, NSSearchFieldDelegate {
    static let limit = 100
    private let service: ResourcesService
    private(set) var filter = McpActivityFilter()
    private var calls: [McpCall] = [], shown: [McpCall] = []
    private var outcomes: [McpOption] = [], sessions: [McpOption] = []
    private var seq = 0, loaded = false, failure: String?
    private var selected: String?, open = false

    private var search: NSSearchField!
    private var results: ThemedSelect!, session: ThemedSelect!, range: ThemedSelect!
    private let errors = ThemedSwitch(isOn: false), countLabel = Kit.label("", size: 12, color: Theme.dynamic(.textMuted))
    private var clear: ModalButton!
    let list = McpTable(McpColumns.activity, label: "Recent calls", rowHeight: 38)
    let drawer = McpDrawer(label: "Call details")
    private var split: McpSplit!

    init(service: ResourcesService, manager: GatewayManager) {
        self.service = service
        super.init(frame: .zero)
        search = McpUI.search("Search tools or sessions…", label: "Search calls", width: 220, delegate: self)
        results = McpUI.select("Results", width: 140) { [weak self] i in guard let self else { return }; self.filter.outcome = self.outcomes[i].value; self.render(); self.load() }
        session = McpUI.select("Session", width: 132) { [weak self] i in guard let self else { return }; self.filter.session = self.sessions[i].value; self.render(); self.load() }
        range = McpUI.select("Time range", width: 140) { [weak self] i in self?.filter.minutes = McpActivityLogic.ranges[i].0; self?.render() }
        range.titles = McpActivityLogic.ranges.map(\.1)
        errors.keyboard = true; errors.setAccessibilityLabel("Errors only"); errors.onChange = { [weak self] on in self?.setErrorsOnly(on) }
        clear = McpUI.button("Clear", help: "Clear the search and every filter") { [weak self] in self?.clearFilters() }
        let refresh = McpUI.icon(.refresh, "Read the newest calls again") { [weak self] in self?.load() }
        let audit = McpUI.button("Audit", .scroll, help: "Search the gateway's own record of calls", label: "Open the gateway audit") { [weak manager] in manager?.openAudit() }
        let hooks = McpUI.button("Client Audit", .shieldCheck, help: "Record calls that clients make without Muya", label: "Open the client audit hooks") { [weak manager] in manager?.openHooks() }
        func gap() -> NSView { let v = NSView(); v.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal); return v }
        let bar = Kit.hstack([search, results, session, range, errors, Kit.label("Errors only", size: 12, color: Theme.dynamic(.textMuted)), clear, gap(), refresh], spacing: 8); bar.distribution = .fill
        let note = Kit.label("A failed call says nothing about whether the server is healthy.", size: 12, color: Theme.dynamic(.textMuted))
        note.lineBreakMode = .byTruncatingTail; note.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        countLabel.setAccessibilityLabel("Call count")
        let second = Kit.hstack([note, gap(), countLabel, audit, hooks], spacing: 8); second.distribution = .fill
        let top = McpUI.column([bar, second], spacing: 8)
        split = McpSplit(main: list, drawer: drawer); split.translatesAutoresizingMaskIntoConstraints = false
        addSubview(top); addSubview(split)
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: topAnchor, constant: 12), top.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), top.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            split.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 10), split.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), split.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16), split.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -14),
        ])
        list.onSort = { [weak self] id in guard let self else { return }; self.list.sort = self.list.sort?.clicked(id) ?? McpSort(column: id); self.render() }
        list.onClick = { [weak self] key in self?.select(key, open: true) }
        list.onKey = { [weak self] k in self?.handleKey(k) ?? false }
        drawer.onClose = { [weak self] in _ = self?.close() }
        render()
    }
    required init?(coder: NSCoder) { fatalError() }

    // MARK: Data

    /// Two reads, one list: the query knows more of a call, the tail cannot be crowded out by what client hooks record.
    func load() {
        seq += 1
        let mine = seq
        var filters: [String: String] = [:]
        if !filter.outcome.isEmpty { filters["outcome"] = filter.outcome }
        if !filter.session.isEmpty { filters["session"] = filter.session }
        var query: Result<Any, RpcFailure>?, tail: Result<Any, RpcFailure>?
        func ready() {
            guard mine == seq, let query, let tail else { return }
            func records(_ r: Result<Any, RpcFailure>) -> [[String: Any]]? { if case let .success(v) = r { return (v as? [String: Any])?["records"] as? [[String: Any]] }; return nil }
            let q = records(query), t = records(tail)
            loaded = true
            // One answer is enough (an older daemon has no query). Without any the rows that are there stay.
            failure = q == nil && t == nil ? GatewayCardLogic.unavailableText : nil
            if failure == nil { calls = McpActivityLogic.join(query: q ?? [], tail: t ?? []) }
            render()
        }
        service.gateway("audit_query", ["filters": filters, "limit": Self.limit]) { query = $0; ready() }
        service.gatewayAudit(limit: Self.limit) { tail = $0; ready() }
    }

    private func render() {
        shown = McpActivityLogic.sort(McpActivityLogic.filter(calls, filter), list.sort)
        func fill(_ s: ThemedSelect, _ new: [McpOption], _ value: String, _ title: (String) -> String) -> [McpOption] {
            var o = new
            if !o.contains(where: { $0.value == value }) { o.append(McpOption(value: value, title: title(value))) }
            if s.titles != o.map(\.title) { s.titles = o.map(\.title) }
            s.selected = o.firstIndex { $0.value == value } ?? 0
            return o
        }
        outcomes = fill(results, McpActivityLogic.outcomes(calls), filter.outcome, McpActivityLogic.title)
        sessions = fill(session, McpActivityLogic.sessions(calls), filter.session) { String($0.prefix(8)) }
        range.selected = McpActivityLogic.ranges.firstIndex { $0.0 == filter.minutes } ?? 0
        errors.isOn = filter.errorsOnly
        clear.isHidden = !filter.isOn
        countLabel.stringValue = filter.isOn ? "\(shown.count) of the newest \(calls.count) calls" : "\(calls.count) newest calls"
        list.show(shown.map(row)); list.select(selected)
        if let failure, calls.isEmpty { list.empty.show(failure, icon: .circleX, danger: true, action: ("Try Again", { [weak self] in self?.load() })) }
        else if !loaded { list.empty.show("Loading…", icon: .activity) }
        else if shown.isEmpty, filter.isOn { list.empty.show("No call matches the search and filters.", icon: .activity, action: ("Clear Filters", { [weak self] in self?.clearFilters() })) }
        else if shown.isEmpty { list.empty.show(GatewayCardLogic.emptyText, icon: .activity) }
        else { list.empty.show("", icon: .activity) }
        if let c = calls.first(where: { $0.key == selected }) { showCall(c) } else { selected = nil; open = false }
        split.open = open
    }

    private static func time(_ c: McpCall) -> String { GatewayRecord(json: c.json).map { GatewayCardLogic.format($0, timeZone: .current).time } ?? c.ts }

    private func row(_ c: McpCall) -> McpTableRow {
        let tool = (c.server.isEmpty ? "" : c.server + " · ") + (c.tool.isEmpty ? "-" : c.tool), result = McpActivityLogic.title(c.outcome), why = McpActivityLogic.explain(c.outcome), took = McpActivityLogic.duration(c.durationMs)
        return McpTableRow(key: c.key, cells: [
            "time": .text(Self.time(c), mono: true, help: c.ts), "tool": .text(tool, mono: true, strong: true),
            "session": .text(c.sessionTitle, mono: true, help: c.verified ? c.session : "Muya could not check which session made this call"),
            "via": .text(c.via, mono: true), "result": .status(McpActivityLogic.tone(c.outcome), result, help: why), "duration": .text(took, mono: true, help: c.durationMs == nil ? "Not recorded" : took), "details": .chevron,
        ], spoken: "\(Self.time(c)), \(tool), \(result), \(took)")
    }

    // MARK: Filters

    func setErrorsOnly(_ on: Bool) { filter.errorsOnly = on; render() }
    func clearFilters() { let ask = !filter.outcome.isEmpty || !filter.session.isEmpty; filter = McpActivityFilter(); search.stringValue = ""; render(); if ask { load() } }
    func controlTextDidChange(_ obj: Notification) { filter.query = search.stringValue; render() }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        guard selector == #selector(NSResponder.moveDown(_:)) else { return false }
        list.focus(); _ = handleKey(.down); return true
    }

    // MARK: One call

    private func select(_ key: String?, open o: Bool) {
        guard let key else { return }
        selected = key; if o { open = true }
        if let c = calls.first(where: { $0.key == key }) { showCall(c) }
        split.open = open
        window?.layoutIfNeeded()
        list.select(key, reveal: true)
    }
    private func close() -> Bool {
        guard open else { return false }
        open = false; split.open = false; list.focus()
        return true
    }
    private func handleKey(_ k: McpTable.Key) -> Bool {
        let keys = shown.map(\.key)
        switch k {
        case .down, .up: select(McpPageLogic.move(keys, from: selected, by: k == .down ? 1 : -1), open: false)
        case .first: select(keys.first, open: false)
        case .last: select(keys.last, open: false)
        case .enter: guard let selected else { return false }; select(selected, open: true); window?.makeFirstResponder(drawer)
        case .toggle: return false
        case .escape: return close()
        }
        return true
    }

    private var drawn = ""
    private func showCall(_ c: McpCall) {
        guard drawn != c.key else { return }
        drawn = c.key
        let tone = McpActivityLogic.tone(c.outcome), line = Kit.label("\(McpActivityLogic.title(c.outcome)) · \(Self.time(c))", size: 12, color: Theme.dynamic(.textMuted))
        drawer.head(.activity, c.tool.isEmpty ? "Call" : c.tool, sub: [McpStatusDot(tone), line])
        var out: [NSView] = []
        let why = McpActivityLogic.explain(c.outcome)
        if !why.isEmpty { out.append(McpCallout(why, tone: tone == .ok ? .neutral : tone, icon: tone.glyph)) }
        out.append(McpUI.fact("Result code", c.outcome.isEmpty ? "Not recorded" : c.outcome, mono: true))
        out.append(McpUI.fact("Time", c.date.map { DateFormatter.localizedString(from: $0, dateStyle: .medium, timeStyle: .medium) } ?? c.ts))
        if !c.server.isEmpty { out.append(McpUI.fact("Server", c.server)) }
        let original = McpPageLogic.originalTool(c.json)
        if original != c.tool, !original.isEmpty { out.append(McpUI.fact("Original tool", original, mono: true)) }
        out.append(McpUI.fact("Session", c.session.isEmpty ? "Not recorded" : c.verified ? c.session : "\(c.session) (unverified)", mono: true))
        out.append(McpUI.fact("Via", c.via.isEmpty ? "Not recorded" : c.via, mono: true))
        if !c.client.isEmpty { out.append(McpUI.fact("Client", McpPageLogic.ownerName(client: c.client))) }
        out.append(McpUI.fact("Duration", c.durationMs == nil ? "Not recorded" : McpActivityLogic.duration(c.durationMs)))
        if let n = c.json["resultBytes"] as? Int { out.append(McpUI.fact("Response size", ByteCountFormatter.string(fromByteCount: Int64(n), countStyle: .file))) }
        if let d = c.json["decision"] as? String, !d.isEmpty { out.append(McpUI.fact("Decision", d)) }
        if let r = McpActivityLogic.request(c) { out.append(McpDisclosure("Arguments", detail: "types and lengths, no values") { McpCodeBox(r, copyLabel: nil) }) }
        if let r = McpActivityLogic.response(c) { out.append(McpDisclosure("Response preview", detail: "kept in memory only") { McpCodeBox(r, copyLabel: nil) }) }
        if c.failed { out.append(McpUI.text("A failed call says nothing about whether the server is healthy.")) }
        drawer.show(out)
        drawer.foot([McpUI.button("Copy Details", .copy, help: "The facts of this call, without its arguments and its response") { McpUI.put(McpActivityLogic.safeJSON(c)) }])
    }

    #if MUYA_TEST_HOOKS
    var rowFields: [GatewayRowText] { shown.compactMap { GatewayRecord(json: $0.json).map { GatewayCardLogic.format($0, timeZone: .current) } } }
    var note: String { list.empty.isHidden ? "" : list.empty.text }
    var problem: String? { failure }
    func debugFilter(_ edit: (inout McpActivityFilter) -> Void) { edit(&filter); render() }
    func debugOpen(_ i: Int?) { if let i, shown.indices.contains(i) { select(shown[i].key, open: true) } else { _ = close() } }
    var debugInfo: [String: Any] { ["rows": list.rows.count, "count": countLabel.stringValue, "cut": list.debugCut, "drawer": drawer.isHidden ? "" : drawer.title.stringValue, "empty": note, "texts": McpUI.debugTexts(self),
                                    "copy": calls.first { $0.key == selected }.map(McpActivityLogic.safeJSON) ?? ""] }
    #endif
}
