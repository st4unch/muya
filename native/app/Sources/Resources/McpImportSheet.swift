// Import (docs/prd-mcp-redesign.md, AC-18/19): choose servers of other clients, read and accept what each one may do, then move them one after
// the other. Every server has its own checkbox and its own hash; nothing changes before "Move to Muya" on the review page.

import AppKit

@MainActor
final class McpImportSheet {
    private final class Item {
        let candidate: McpImportCandidate, source: [String: Any]
        var proof: [String: Any]?, agreed = false, wasRevealed = false, step = McpImportLogic.Step.waiting, note = "", test = ""
        init(_ c: McpImportCandidate, _ s: [String: Any]) { candidate = c; source = s }
        /// All of it is on view, or was after Reveal.
        var readable: Bool { proof.map { wasRevealed || McpConsent.hiddenParts($0) == 0 } ?? false }
        var hash: String? { proof?["definitionHash"] as? String }
    }
    private enum Page { case pick, review, moving }

    private let service: ResourcesService
    private let servers: () -> [[String: Any]]
    /// Something was moved: the lists behind the dialog are read again.
    private let changed: () -> Void
    private let dialog = McpDialog(title: "Import MCP Servers", icon: .download, steps: ["Select", "Review", "Result"], width: 660, height: 620)
    private var page = Page.pick
    private var candidates: [McpImportCandidate] = [], sources: [String: [String: Any]] = [:], warnings: [String] = []
    private var loading = true, failure: String?
    private var query = "", client = "", connection = "", selected: [String] = [], first: String?
    private var items: [Item] = [], revealed = Set<String>()
    private var running = false, stopping = false, closed = false

    private var search: NSSearchField!, clients: ThemedSelect!, connections: ThemedSelect!, all: ThemedCheckbox!, allLabel: NSTextField!, count: NSTextField!
    private var next: ModalButton!, back: ModalButton!, move: ModalButton!, cancel: ModalButton!, stop: ModalButton!, again: ModalButton!, done: ModalButton!
    private var clientValues: [String] = []
    private let searchDelegate = SearchDelegate()

    /// `source`: the server whose menu asked for the move; it is chosen when the dialog opens.
    init(service: ResourcesService, source: [String: Any]? = nil, servers: @escaping () -> [[String: Any]], changed: @escaping () -> Void) {
        self.service = service; self.servers = servers; self.changed = changed
        first = source.map(McpImportLogic.key)
        searchDelegate.onText = { [weak self] s in self?.query = s; self?.showPick() }
        search = McpUI.search("Search servers…", label: "Search servers of other clients", width: 230, delegate: searchDelegate)
        clients = McpUI.select("Provider", width: 150) { [weak self] i in guard let self else { return }; self.client = self.clientValues[i]; self.showPick() }
        connections = McpUI.select("Connection type", width: 150) { [weak self] i in self?.connection = ["", "Local", "Remote"][i]; self?.showPick() }
        connections.titles = ["All connections", "Local", "Remote"]
        all = ThemedCheckbox(); all.keyboard = true; all.setAccessibilityLabel("Select all visible servers")
        all.onChange = { [weak self] on in self?.selectAll(on) }
        allLabel = Kit.label("Select all visible", size: 12); count = Kit.label("", size: 12, color: Theme.dynamic(.textMuted))
        cancel = McpUI.button("Cancel") { [weak self] in self?.close() }
        done = McpUI.button("Close", style: .primary) { [weak self] in self?.close() }
        back = McpUI.button("Back") { [weak self] in guard let self else { return }; self.page = .pick; self.showPick(); if self.needsReload { self.load() } }
        next = McpUI.button("Review Selected (0)", style: .primary) { [weak self] in self?.review() }
        move = McpUI.button("Move to Muya", style: .primary) { [weak self] in self?.start() }
        stop = McpUI.button("Stop After This Server") { [weak self] in self?.stopping = true; self?.stop.isEnabled = false }
        again = McpUI.button("Retry", .refresh) { [weak self] in self?.start() }
        dialog.onCancel = { [weak self] in self?.close() }
        dialog.onDefault = { [weak self] in guard let self else { return }; if self.page == .pick { self.review() } else if self.page == .review { self.start() } }
    }

    func present(on host: NSWindow) { showPick(); dialog.present(on: host); dialog.panel?.initialFirstResponder = search; load() }
    private func close() { guard !running else { return }; closed = true; dialog.close(); items = []; sources = [:] }

    private var needsReload = false
    private func load() {
        needsReload = false
        service.gateway("client_entries", [:]) { [weak self] r in
            guard let self, !self.closed else { return }
            self.loading = false
            switch r {
            case let .failure(e): self.failure = e.message
            case let .success(v):
                self.failure = nil
                let d = v as? [String: Any] ?? [:], entries = d["clients"] as? [[String: Any]] ?? []
                self.candidates = McpImportLogic.candidates(entries: entries, servers: self.servers())
                self.sources = entries.reduce(into: [:]) { out, e in if let s = e["source"] as? [String: Any] { out[McpImportLogic.key(s)] = s } }
                self.warnings = (d["warnings"] as? [[String: String]] ?? []).map { "\(McpPageLogic.ownerName(client: $0["client"] ?? "")): \($0["message"] ?? "")" }
                self.selected.removeAll { k in !self.candidates.contains { $0.key == k && $0.blocked == nil } }
                if let f = self.first { self.first = nil; if self.candidates.contains(where: { $0.key == f && $0.blocked == nil }) { self.selected = [f]; return self.review() } }
            }
            if self.page == .pick { self.showPick() }
        }
    }

    // MARK: Select

    private var visible: [McpImportCandidate] { McpImportLogic.filter(candidates, query: query, client: client, connection: connection) }
    private var chosen: [McpImportCandidate] { selected.compactMap { k in candidates.first { $0.key == k } } }
    private func refusal(_ c: McpImportCandidate) -> String? { McpImportLogic.refusal(c, chosen: chosen) }

    private func toggle(_ c: McpImportCandidate) {
        if let i = selected.firstIndex(of: c.key) { selected.remove(at: i) } else if refusal(c) == nil { selected.append(c.key) }
        showPick(keep: true)
    }
    private func selectAll(_ on: Bool) {
        for c in visible { if on { if refusal(c) == nil, !selected.contains(c.key) { selected.append(c.key) } } else { selected.removeAll { $0 == c.key } } }
        showPick(keep: true)
    }

    private func showPick(keep: Bool = false) {
        guard page == .pick else { return }
        let names = Dictionary(candidates.map { ($0.client, $0.owner) }) { a, _ in a }
        clientValues = [""] + names.keys.sorted()
        clients.titles = ["All providers"] + clientValues.dropFirst().map { names[$0] ?? $0 }
        clients.selected = clientValues.firstIndex(of: client) ?? 0
        connections.selected = ["", "Local", "Remote"].firstIndex(of: connection) ?? 0
        let shown = visible, can = shown.filter { selected.contains($0.key) || refusal($0) == nil }
        all.isOn = !can.isEmpty && can.allSatisfy { selected.contains($0.key) }; all.isEnabled = !can.isEmpty
        count.stringValue = "\(selected.count) selected · \(shown.count) of \(candidates.count) shown"
        var rows: [NSView] = warnings.map { McpCallout($0) }
        if loading { rows.append(McpUI.text("Loading…")) }
        else if let failure { rows.append(McpCallout(McpMessage.sentence(failure), tone: .danger, action: McpUI.button("Try Again") { [weak self] in self?.load() })) }
        else if candidates.isEmpty { rows.append(McpUI.text("Claude, Codex and OpenCode have no MCP servers of their own.")) }
        else if shown.isEmpty { rows.append(McpUI.text("No server matches the search and filters.")) }
        for c in shown {
            let on = selected.contains(c.key), why = on ? nil : refusal(c)
            rows.append(McpImportRow(c, on: on, reason: why) { [weak self] in self?.toggle(c) })
        }
        // The bar keeps its views, and with them the text and the cursor of the search.
        let typing = search.currentEditor() != nil, range = search.currentEditor()?.selectedRange
        let bar = Kit.hstack([search, clients, connections, NSView()], spacing: 8); bar.distribution = .fill
        let line = Kit.hstack([all, allLabel, NSView(), count], spacing: 8); line.distribution = .fill
        dialog.show(step: 0, top: [McpUI.text(McpImportLogic.moves), bar, line], rows, spacing: 6, keepScroll: keep)
        if typing { dialog.panel?.makeFirstResponder(search); if let range { search.currentEditor()?.selectedRange = range } }
        next.title = "Review Selected (\(selected.count))"; next.isEnabled = !selected.isEmpty
        dialog.foot([cancel, next]); dialog.say("")
    }

    // MARK: Review

    private func review() {
        guard !selected.isEmpty else { return }
        items = chosen.compactMap { c in sources[c.key].map { Item(c, $0) } }
        page = .review; revealed = []
        showReview()
        items.forEach(preview)
    }

    /// Reads what the daemon would store. It starts nothing and changes nothing.
    private func preview(_ i: Item) {
        i.step = .previewing; i.proof = nil; i.agreed = false; i.wasRevealed = false; revealed.remove(i.candidate.key)
        service.gateway("client_preview", ["source": i.source]) { [weak self, weak i] r in
            guard let self, let i, !self.closed else { return }
            if case let .success(v) = r, let p = v as? [String: Any], p["definitionHash"] is String, p["definition"] is [String: Any] { i.proof = p; i.step = .ready }
            else if case let .failure(e) = r { i.step = .blocked(e.message) } else { i.step = .blocked("The answer of Muya's service could not be read.") }
            if self.page == .review { self.showReview(keep: true) }
        }
    }

    private var accepted: [Item] { items.filter { $0.agreed && $0.readable && $0.step == .ready } }

    private func showReview(keep: Bool = false) {
        // What cannot be moved comes first, then the rest in the order it will be moved.
        func refused(_ i: Item) -> Bool { if case .blocked = i.step { return true }; return false }
        let order = items.filter(refused) + items.filter { !refused($0) }
        var v: [NSView] = [McpUI.text("Accept each server on its own. Only accepted servers are moved, one after the other.")]
        for i in order {
            var inner: [NSView] = [McpUI.text(McpImportLogic.leaves(i.candidate))]
            if !i.note.isEmpty { inner.append(McpCallout(i.note)) }
            switch i.step {
            case .previewing, .waiting: inner.append(McpUI.text("Reading…"))
            case let .blocked(why): inner.append(McpCallout(McpMessage.sentence(why), tone: .danger))
            default:
                if let p = i.proof {
                    inner += McpForm.consent(p, reveal: revealed.contains(i.candidate.key))
                    let box = ThemedCheckbox(on: i.agreed); box.keyboard = true; box.isEnabled = i.readable; box.alphaValue = i.readable ? 1 : 0.4; box.setAccessibilityLabel("Accept \(i.candidate.name) and move it to Muya")
                    box.onChange = { [weak self, weak i] on in i?.agreed = on; self?.reviewFooter() }
                    inner.append(McpUI.line([box, Kit.label("Move \(i.candidate.name) to Muya and allow the above", size: 13)]))
                }
            }
            let shown = revealed.contains(i.candidate.key), key = i.candidate.key
            let eye = McpUI.icon(shown ? .eyeOff : .eye, shown ? "Hide credentials" : "Reveal arguments and addresses") { [weak self, weak i] in if shown { self?.revealed.remove(key) } else { self?.revealed.insert(key); i?.wasRevealed = true }; self?.showReview(keep: true) }
            v.append(McpImportCard(i.candidate, accessory: i.proof == nil ? nil : eye, inner))
        }
        dialog.show(step: 1, v, spacing: 10, keepScroll: keep)
        reviewFooter()
    }
    private func reviewFooter() {
        let n = accepted.count
        move.title = n == 0 ? "Move to Muya" : "Move \(n) to Muya"; move.isEnabled = n > 0
        dialog.foot([cancel, back, move]); dialog.say("")
    }

    // MARK: Move

    private func start() {
        guard !running else { return }
        if page == .review { let go = accepted; guard !go.isEmpty else { return }; items = items.filter { i in if case .blocked = i.step { return true }; return go.contains { $0 === i } } }
        else { for i in items { if case .failed = i.step { i.step = .ready } else if i.step == .notStarted { i.step = .ready } } }
        page = .moving; running = true; stopping = false; stop.isEnabled = true
        advance()
    }

    private func advance() {
        guard let i = items.first(where: { $0.step == .ready && $0.agreed }), !stopping else {
            for i in items where i.step == .ready && i.agreed { i.step = .notStarted }
            running = false; needsReload = true
            changed(); showResults()
            return
        }
        i.step = .moving; showResults()
        service.gateway("client_move", ["source": i.source, "consentHash": i.hash ?? ""]) { [weak self, weak i] r in
            guard let self, let i else { return }
            switch r {
            case let .success(v): i.step = McpImportLogic.moved(warning: (v as? [String: Any])?["discoveryWarning"] as? String)
            case let .failure(e):
                switch McpImportLogic.afterFailure(e.message) {
                case .review: i.note = "This server's configuration changed since you read it. Read it again."; i.step = .waiting
                case .stop: i.step = .failed(e.message); self.stopping = true
                case .goOn: i.step = .failed(e.message + (e.kind == .noAnswer ? " It may have been moved; look at the list before you try again." : ""))
                }
            }
            self.advance()
        }
    }

    private func reviewAgain() {
        let back = items.filter { $0.step == .waiting }
        guard !back.isEmpty else { return }
        items = back; page = .review; showReview(); back.forEach(preview)
    }

    private func showResults() {
        var v: [NSView] = []
        if !running { v.append(ThemedText.title(McpImportLogic.summary(items.map(\.step)))) }
        // While it runs the order stays; afterwards failures are read first.
        for i in running ? items : items.sorted(by: { McpImportLogic.rank($0.step) < McpImportLogic.rank($1.step) }) {
            let (tone, title, text) = McpImportLogic.words(i.step)
            var inner: [NSView] = [McpUI.line([McpStatusDot(tone), Kit.label(title, size: 12, color: tone == .neutral ? Theme.dynamic(.textMuted) : tone.color)], spacing: 6)]
            if !text.isEmpty { inner.append(McpUI.text(text, tone: tone == .danger ? .danger : nil)) }
            if !i.test.isEmpty { inner.append(McpUI.text(i.test)) }
            var button: ModalButton?
            if !running, case .unconnected = i.step { button = McpUI.button("Test Connection", .cable) { [weak self] in self?.test(i) }; button?.isEnabled = i.test != "Testing…" }
            v.append(McpImportCard(i.candidate, accessory: button, inner))
        }
        dialog.show(step: 2, v, spacing: 10, keepScroll: true)
        let retry = items.contains { if case .failed = $0.step { return true }; return $0.step == .notStarted }
        again.title = items.contains { if case .failed = $0.step { return true }; return false } ? "Retry" : "Continue"
        let look = McpUI.button("Review Again", .refresh) { [weak self] in self?.reviewAgain() }
        dialog.foot(running ? [stop] : (items.contains { $0.step == .waiting } ? [look] : []) + (retry ? [again] : []) + [done])
        dialog.say("")
    }

    private func test(_ i: Item) {
        i.test = "Testing…"; showResults()
        service.gateway("server_discover", ["name": i.candidate.name]) { [weak self] r in
            guard let self, !self.closed else { return }
            switch r { case .success: i.step = .moved("Muya reached it and read its tools."); i.test = ""; case let .failure(e): i.test = McpMessage.sentence(e.message) }
            self.changed(); self.showResults()
        }
    }

    #if MUYA_TEST_HOOKS
    func debug(_ cmd: String, _ arg: String) {
        switch cmd {
        case "query": search.stringValue = arg; query = arg; showPick()
        case "client": client = arg; showPick()
        case "connection": connection = arg; showPick()
        case "all": selectAll(arg != "off")
        case "toggle": if let c = candidates.first(where: { $0.key == arg }) { toggle(c) }
        case "review": review()
        case "agree": for i in items where arg == "all" || i.candidate.key == arg { if i.step == .ready, i.readable { i.agreed = true } }; showReview(keep: true)
        case "reveal": revealed = revealed.isEmpty ? Set(items.map(\.candidate.key)) : []; if !revealed.isEmpty { items.forEach { $0.wasRevealed = true } }; showReview(keep: true)
        case "back": back.onClick?()
        case "move", "retry": start()
        case "again": reviewAgain()
        case "test": if let i = items.first(where: { $0.candidate.key == arg }) { test(i) }
        case "close": close()
        default: break
        }
    }
    var debugInfo: [String: Any] {
        return ["open": dialog.panel != nil, "page": page == .pick ? "select" : page == .review ? "review" : running ? "moving" : "result", "loading": loading, "selected": selected, "shown": visible.map(\.key),
                "refused": Dictionary(uniqueKeysWithValues: candidates.compactMap { c in selected.contains(c.key) ? nil : refusal(c).map { (c.key, $0) } }), "accepted": accepted.map(\.candidate.key), "moveEnabled": move.isEnabled,
                "steps": Dictionary(uniqueKeysWithValues: items.map { ($0.candidate.key, McpImportLogic.words($0.step).title) }), "texts": McpUI.debugTexts(dialog.root), "footer": dialog.footerVisible]
    }
    var debugPanel: NSWindow? { dialog.panel }
    #endif

    private final class SearchDelegate: NSObject, NSSearchFieldDelegate {
        var onText: ((String) -> Void)?
        func controlTextDidChange(_ obj: Notification) { if let f = obj.object as? NSSearchField { onText?(f.stringValue) } }
    }
}

/// One server to choose: a click anywhere on it turns its checkbox. One that cannot be chosen says why.
private final class McpImportRow: NSView {
    private let box: ThemedCheckbox, act: () -> Void, usable: Bool
    init(_ c: McpImportCandidate, on: Bool, reason: String?, _ act: @escaping () -> Void) {
        box = ThemedCheckbox(on: on); self.act = act; usable = reason == nil
        super.init(frame: .zero)
        box.keyboard = true; box.isEnabled = usable; box.alphaValue = usable ? 1 : 0.4; box.setAccessibilityLabel([c.name, c.caption, reason ?? ""].filter { !$0.isEmpty }.joined(separator: ", "))
        box.onChange = { _ in act() }
        MainActor.assumeIsolated {
            let name = Kit.label(c.name, size: 13, bold: true, color: Theme.dynamic(usable ? .text : .textMuted))
            let sub = Kit.label(c.caption + (c.enabled == false ? " · Off" : ""), size: 12, color: Theme.dynamic(.textMuted)); sub.toolTip = c.workspacePath.isEmpty ? nil : c.workspacePath
            for l in [name, sub] { l.lineBreakMode = .byTruncatingTail; l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
            var texts: [NSView] = [name, sub]
            if let reason { texts.append(McpUI.text(reason, tone: .warn)) }
            let col = McpUI.column(texts, spacing: 2)
            for v in [box, col, McpGlyph(c.connection == "Local" ? .terminal : .globe)] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
            let glyph = subviews[2]
            NSLayoutConstraint.activate([
                box.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12), box.centerYAnchor.constraint(equalTo: centerYAnchor),
                glyph.leadingAnchor.constraint(equalTo: box.trailingAnchor, constant: 12), glyph.centerYAnchor.constraint(equalTo: centerYAnchor),
                col.leadingAnchor.constraint(equalTo: glyph.trailingAnchor, constant: 10), col.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
                col.topAnchor.constraint(equalTo: topAnchor, constant: 8), col.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -8),
            ])
        }
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func mouseDown(with event: NSEvent) { if usable { act() } }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        Theme.dynamic(.bgPanel).setFill(); p.fill(); Theme.dynamic(box.isOn ? .accent : .border).setStroke(); p.lineWidth = 1; p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// A server on the review and result pages: its name and origin, then what is said about it.
private final class McpImportCard: NSView {
    @MainActor
    init(_ c: McpImportCandidate, accessory: NSView?, _ inner: [NSView]) {
        super.init(frame: .zero)
        let name = ThemedText.title(c.name), sub = Kit.label(c.caption, size: 12, color: Theme.dynamic(.textMuted)); sub.toolTip = c.workspacePath.isEmpty ? nil : c.workspacePath
        for l in [name, sub] as [NSTextField] { l.lineBreakMode = .byTruncatingTail; l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        let head = McpUI.line([name, sub]); if let accessory { head.addArrangedSubview(accessory) }
        let col = McpUI.column([head] + inner, spacing: 9), box = ThemedBox(.card)
        box.translatesAutoresizingMaskIntoConstraints = false; addSubview(box); box.addSubview(col)
        Kit.pin(box, in: self, insets: NSEdgeInsets())
        NSLayoutConstraint.activate([col.topAnchor.constraint(equalTo: box.topAnchor, constant: 11), col.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14), col.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -14), col.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -12)])
    }
    required init?(coder: NSCoder) { fatalError() }
}
