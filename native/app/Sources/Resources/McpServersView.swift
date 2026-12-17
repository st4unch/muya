// The Servers tab of the MCP page (docs/prd-mcp-layout.md): a search field, an owner filter and a count over a themed list
// of 48 pt rows, with an inspector for the selected row. It draws what `GatewayManager.serverRows` says; the rules (filter,
// selection kept across reloads, keys) live in McpPageLogic. It asks the daemon for nothing itself: the page loads
// the manager, the manager tells this view, and a switch goes back through the manager.

import AppKit

@MainActor
final class McpServersView: NSView, NSSearchFieldDelegate {
    private let service: ResourcesService
    private let manager: GatewayManager
    let inspector: McpInspectorView

    private let search = NSSearchField()
    private let owners = ThemedSelect(McpPageLogic.ownerFilters)
    private let countLabel = NSTextField(labelWithString: "")
    private let refresh = ThemedButton("Refresh", style: .ghost)
    private let bannerLabel = WrappingLabel(wrappingLabelWithString: "")
    private let bannerDismiss = ThemedButton("Dismiss", style: .ghost)
    private let banner = NSView()
    private let tableBox = ThemedBox(.rows)
    private let scroll = NSScrollView()
    private let doc = McpListDocument()
    private let stack = NSStackView()

    private(set) var query = ""
    private(set) var owner = McpPageLogic.allOwners
    private(set) var allRows: [McpRow] = []
    private(set) var visibleRows: [McpRow] = []
    private(set) var inspectorState = McpPageLogic.InspectorState()
    private var rowViews: [String: McpServerRow] = [:]
    private var shownSignatures: [String] = []
    private var shownNote = ""
    private var modeKnown = false
    private var tableFull: NSLayoutConstraint!
    private var tableDocked: NSLayoutConstraint!
    private var inspectorWidth: NSLayoutConstraint!
    private var inspectorOverlayLeading: NSLayoutConstraint!
    /// How many full list rebuilds happened (live checks watch that a reload does not rebuild an unchanged list).
    private(set) var listBuilds = 0

    var selectedKey: String? { inspectorState.selection }
    var countText: String { countLabel.stringValue }
    /// The message line above the list (empty while hidden).
    var bannerText: String { banner.isHidden ? "" : bannerLabel.stringValue }
    var scrollOffset: CGFloat { scroll.contentView.bounds.origin.y }
    var inspectorVisible: Bool { inspectorState.visible }
    /// True when the selected row lies inside the list's visible area.
    var selectionVisible: Bool {
        window?.layoutIfNeeded()
        guard let key = inspectorState.selection, let view = rowViews[key] else { return false }
        let visible = scroll.contentView.bounds, r = view.convert(view.bounds, to: doc)
        return r.minY >= visible.minY - 0.5 && r.maxY <= visible.maxY + 0.5
    }
    /// Rows lying wholly inside the list's visible area (the layout acceptance counts them).
    var fullyVisibleRowCount: Int {
        window?.layoutIfNeeded()
        let visible = scroll.contentView.bounds
        // The rows live in a (not flipped) stack inside the flipped document: compare in the document's coordinates.
        return rowViews.values.filter { let r = $0.convert($0.bounds, to: doc); return r.minY >= visible.minY - 0.5 && r.maxY <= visible.maxY + 0.5 }.count
    }

    init(service: ResourcesService, manager: GatewayManager) {
        self.service = service
        self.manager = manager
        inspector = McpInspectorView(service: service, manager: manager)
        super.init(frame: .zero)
        build()
        manager.onChange = { [weak self] in self?.reload() }
        reload()
    }
    required init?(coder: NSCoder) { fatalError() }

    // MARK: Layout

    private func build() {
        search.placeholderString = "Search servers or projects…"
        search.setSpokenLabel("Search servers"); search.delegate = self
        search.translatesAutoresizingMaskIntoConstraints = false
        search.widthAnchor.constraint(equalToConstant: 260).isActive = true
        owners.setAccessibilityLabel("Owner filter")
        owners.onChange = { [weak self] i in self?.setOwner(McpPageLogic.ownerFilters[safe: i] ?? McpPageLogic.allOwners) }
        countLabel.font = ThemeFont.sans(12); countLabel.textColor = Theme.dynamic(.textMuted)
        countLabel.setAccessibilityLabel("Server count")
        refresh.setAccessibilityLabel("Refresh servers and their status")
        refresh.onClick = { [weak self] in self?.manager.load(refreshHealth: true) }
        let toolbar = Kit.hstack([search, owners, countLabel, NSView(), refresh], spacing: 12)
        toolbar.distribution = .fill
        bannerLabel.font = ThemeFont.sans(12); bannerLabel.textColor = Theme.dynamic(.warningText); bannerLabel.maximumNumberOfLines = 0
        bannerLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        bannerLabel.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        bannerDismiss.setContentHuggingPriority(.required, for: .horizontal)
        bannerDismiss.setContentCompressionResistancePriority(.required, for: .horizontal)
        bannerDismiss.setAccessibilityLabel("Dismiss the message")
        bannerDismiss.onClick = { [weak self] in self?.manager.note("") }
        for v in [bannerLabel, bannerDismiss] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; banner.addSubview(v) }
        NSLayoutConstraint.activate([
            bannerLabel.leadingAnchor.constraint(equalTo: banner.leadingAnchor), bannerLabel.topAnchor.constraint(equalTo: banner.topAnchor, constant: 2), bannerLabel.bottomAnchor.constraint(equalTo: banner.bottomAnchor, constant: -2),
            bannerDismiss.trailingAnchor.constraint(equalTo: banner.trailingAnchor), bannerDismiss.centerYAnchor.constraint(equalTo: banner.centerYAnchor),
            bannerLabel.trailingAnchor.constraint(equalTo: bannerDismiss.leadingAnchor, constant: -12),
            banner.heightAnchor.constraint(greaterThanOrEqualTo: bannerDismiss.heightAnchor),
        ])
        banner.isHidden = true
        let top = Kit.vstack([toolbar, banner], spacing: 8)
        for v in [toolbar, banner] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: top.widthAnchor).isActive = true }
        top.translatesAutoresizingMaskIntoConstraints = false
        addSubview(top)

        let header = McpListHeader()
        let clip = NSView(); clip.wantsLayer = true; clip.layer?.cornerRadius = 9; clip.layer?.masksToBounds = true
        stack.orientation = .vertical; stack.alignment = .leading; stack.spacing = 0
        stack.translatesAutoresizingMaskIntoConstraints = false
        doc.addSubview(stack)
        NSLayoutConstraint.activate([stack.leadingAnchor.constraint(equalTo: doc.leadingAnchor), stack.trailingAnchor.constraint(equalTo: doc.trailingAnchor),
                                     stack.topAnchor.constraint(equalTo: doc.topAnchor), stack.bottomAnchor.constraint(equalTo: doc.bottomAnchor)])
        doc.translatesAutoresizingMaskIntoConstraints = false
        doc.onKey = { [weak self] k in self?.handleKey(k) ?? false }
        doc.setAccessibilityRole(.list); doc.setAccessibilityLabel("MCP servers")
        scroll.documentView = doc; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.setAccessibilityLabel("Server list")
        for v in [header, scroll] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; clip.addSubview(v) }
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: clip.topAnchor), header.leadingAnchor.constraint(equalTo: clip.leadingAnchor), header.trailingAnchor.constraint(equalTo: clip.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: header.bottomAnchor), scroll.leadingAnchor.constraint(equalTo: clip.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: clip.trailingAnchor), scroll.bottomAnchor.constraint(equalTo: clip.bottomAnchor),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
        ])
        tableBox.translatesAutoresizingMaskIntoConstraints = false
        addSubview(tableBox)
        Kit.pin(clip, in: tableBox, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))

        inspector.onClose = { [weak self] in _ = self?.closeInspector() }
        inspector.onToggle = { [weak self] row, on, sw in self?.toggle(row, on, sw) }
        inspector.onWidth = { [weak self] width in
            guard let self, self.inspectorWidth.constant != width else { return }
            self.inspectorWidth.constant = width
            self.needsLayout = true
        }
        addSubview(inspector)
        tableFull = tableBox.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16)
        tableDocked = tableBox.trailingAnchor.constraint(equalTo: inspector.leadingAnchor, constant: -16)
        inspectorWidth = inspector.widthAnchor.constraint(equalToConstant: McpPageLogic.inspectorWidth)
        inspectorOverlayLeading = inspector.leadingAnchor.constraint(equalTo: tableBox.leadingAnchor)
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: topAnchor, constant: 14), top.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), top.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            tableBox.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 12), tableBox.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), tableBox.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -16),
            inspector.topAnchor.constraint(equalTo: tableBox.topAnchor), inspector.bottomAnchor.constraint(equalTo: tableBox.bottomAnchor),
            inspector.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            tableFull, inspectorWidth,
        ])
        inspector.isHidden = true
        NotificationCenter.default.addObserver(self, selector: #selector(frameChanged), name: NSView.frameDidChangeNotification, object: self)
        postsFrameChangedNotifications = true
        setAccessibilityElement(false)
    }

    @objc private func frameChanged() { DispatchQueue.main.async { [weak self] in self?.refreshMode() } }

    /// Docked inspector from 1050 pt of width up, overlay below. Called on every size change (and by the test hooks).
    func refreshMode() {
        guard bounds.width > 0 else { return }
        let overlay = McpPageLogic.usesOverlay(width: bounds.width)
        guard overlay != inspectorState.overlay || !modeKnown else { return }
        modeKnown = true
        inspectorState.overlay = overlay
        if !overlay { inspectorState.overlayOpen = false }
        applyLayout()
    }

    private func applyLayout() {
        let visible = inspectorState.visible, overlay = inspectorState.overlay
        inspector.isHidden = !visible
        inspector.overlay = overlay
        if overlay {
            inspectorWidth.isActive = false; inspectorOverlayLeading.isActive = true
            tableDocked.isActive = false; tableFull.isActive = true
        } else {
            inspectorOverlayLeading.isActive = false; inspectorWidth.isActive = true
            if visible { tableFull.isActive = false; tableDocked.isActive = true } else { tableDocked.isActive = false; tableFull.isActive = true }
        }
        // The overlay covers the list: keep it above the table and out of the keyboard path of the rows beneath.
        needsLayout = true
    }

    // MARK: Data

    /// The manager's data changed: redraw what differs, keep the query, the selection and the scroll position.
    func reload() {
        allRows = manager.serverRows
        visibleRows = McpPageLogic.filter(allRows, query: query, owner: owner)
        inspectorState.select(McpPageLogic.reconcile(selection: inspectorState.selection, rows: allRows), open: false)
        countLabel.stringValue = McpPageLogic.countText(shown: visibleRows.count, total: allRows.count)
        let message = manager.notice
        banner.isHidden = message.isEmpty
        bannerLabel.stringValue = message
        bannerLabel.textColor = Theme.dynamic(manager.loadError == nil ? .warningText : .dangerText)
        let note = listNote()
        let signatures = visibleRows.map(\.signature)
        if signatures != shownSignatures || note != shownNote { rebuildList(note: note) }
        for row in visibleRows {
            guard let view = rowViews[row.key] else { continue }
            view.selected = row.key == inspectorState.selection
            // A refused switch call leaves the model unchanged: draw the model again so the switch goes back.
            if let t = view.toggle, t.isOn != row.switchState.isOn { t.isOn = row.switchState.isOn }
        }
        updateInspector()
        applyLayout()
    }

    private func listNote() -> String {
        if let error = manager.loadError { return "Could not load servers: \(error)" }
        if manager.loading { return "Loading servers…" }
        if visibleRows.isEmpty { return query.isEmpty && owner == McpPageLogic.allOwners ? "No servers." : "No servers match the search." }
        return ""
    }

    private func rebuildList(note: String) {
        listBuilds += 1
        let offset = scroll.contentView.bounds.origin.y
        stack.arrangedSubviews.forEach { stack.removeArrangedSubview($0); $0.removeFromSuperview() }
        rowViews = [:]
        for row in visibleRows {
            let view = McpServerRow(row) { [weak self] r, on, sw in self?.toggle(r, on, sw) }
            view.selected = row.key == inspectorState.selection
            view.onSelect = { [weak self] in
                guard let self else { return }
                self.window?.makeFirstResponder(self.doc)
                self.select(key: row.key, open: true)
            }
            rowViews[row.key] = view
            stack.addArrangedSubview(view)
            view.translatesAutoresizingMaskIntoConstraints = false
            view.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        }
        if !note.isEmpty {
            let l = WrappingLabel(wrappingLabelWithString: note)
            l.font = ThemeFont.sans(12); l.maximumNumberOfLines = 0
            l.textColor = Theme.dynamic(manager.loadError == nil ? .textMuted : .dangerText)
            let pad = NSView(); l.translatesAutoresizingMaskIntoConstraints = false; pad.addSubview(l)
            NSLayoutConstraint.activate([l.leadingAnchor.constraint(equalTo: pad.leadingAnchor, constant: McpColumns.inset), l.trailingAnchor.constraint(equalTo: pad.trailingAnchor, constant: -McpColumns.inset),
                                         l.topAnchor.constraint(equalTo: pad.topAnchor, constant: 14), l.bottomAnchor.constraint(equalTo: pad.bottomAnchor, constant: -14)])
            stack.addArrangedSubview(pad); pad.translatesAutoresizingMaskIntoConstraints = false
            pad.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
        }
        shownSignatures = visibleRows.map(\.signature); shownNote = note
        doc.layoutSubtreeIfNeeded()
        let y = McpPageLogic.restoredOffset(previous: offset, contentHeight: doc.frame.height, visibleHeight: scroll.contentView.bounds.height)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y)); scroll.reflectScrolledClipView(scroll.contentView)
    }

    private func updateInspector() {
        guard let key = inspectorState.selection, let row = allRows.first(where: { $0.key == key }) else { return }
        inspector.show(row)
    }

    // MARK: Query, owner, selection

    func setQuery(_ text: String) {
        query = text
        if search.stringValue != text { search.stringValue = text }
        reload()
    }

    func setOwner(_ name: String) {
        guard let i = McpPageLogic.ownerFilters.firstIndex(of: name) else { return }
        owner = name
        owners.selected = i
        reload()
    }

    func controlTextDidChange(_ obj: Notification) { setQuery(search.stringValue) }

    func select(key: String?, open: Bool) {
        refreshMode()
        inspectorState.select(key.flatMap { k in allRows.contains { $0.key == k } ? k : nil }, open: open)
        for (k, view) in rowViews { view.selected = k == inspectorState.selection }
        window?.layoutIfNeeded()
        if let key, let view = rowViews[key] { reveal(view) }
        updateInspector()
        applyLayout()
    }

    /// Scrolls the list just enough for `view` to lie inside it.
    private func reveal(_ view: NSView) {
        doc.layoutSubtreeIfNeeded()
        let r = view.convert(view.bounds, to: doc), visible = scroll.contentView.bounds
        var y = visible.minY
        if r.minY < visible.minY { y = r.minY } else if r.maxY > visible.maxY { y = r.maxY - visible.height }
        guard y != visible.minY else { return }
        scroll.contentView.scroll(to: NSPoint(x: 0, y: max(0, y))); scroll.reflectScrolledClipView(scroll.contentView)
    }

    func select(subtab: McpSubtab) { inspector.select(subtab: subtab) }

    // MARK: Keyboard

    /// Up / Down move the selection, Return opens the inspector and moves focus into it, Escape closes it.
    func handleKey(_ key: McpListDocument.Key) -> Bool {
        switch key {
        case .down, .up:
            guard let next = McpPageLogic.move(visibleRows.map(\.key), from: inspectorState.selection, by: key == .down ? 1 : -1) else { return true }
            select(key: next, open: false)
            return true
        case .enter:
            guard inspectorState.selection != nil else { return false }
            refreshMode()
            inspectorState.overlayOpen = true
            applyLayout()
            window?.layoutIfNeeded()
            window?.makeFirstResponder(inspector)
            return true
        case .escape:
            return closeInspector()
        }
    }

    /// Closes the inspector (Escape, Back or its close button). False when nothing was open.
    @discardableResult
    func closeInspector() -> Bool {
        guard inspectorState.escape() else { return false }
        for (k, view) in rowViews { view.selected = k == inspectorState.selection }
        applyLayout()
        window?.makeFirstResponder(doc)
        return true
    }

    // MARK: Switch

    /// The Enabled switch of a row or of the inspector. A refused call puts the switch back and the manager shows the error.
    private func toggle(_ row: McpRow, _ on: Bool, _ sw: ThemedSwitch?) {
        let done: (Bool) -> Void = { [weak self] ok in
            guard !ok else { return }
            sw?.isOn = !on
            self?.reload()
        }
        switch row.kind {
        case .managed: manager.setEnabled(row.name, on, done: done)
        case .client:
            guard let source = row.clientSource else { return }
            manager.setClientEnabled(source, on, done: done)
        case .builtin: break
        }
    }

    /// Scrolls the list to `y` the way a drag would (live checks).
    func debugScroll(_ y: CGFloat) {
        window?.layoutIfNeeded()
        scroll.contentView.scroll(to: NSPoint(x: 0, y: y)); scroll.reflectScrolledClipView(scroll.contentView)
    }

    /// The switch of a listed row, pressed the way a click does (live checks).
    func debugToggle(key: String) -> Bool {
        guard let sw = rowViews[key]?.toggle else { return false }
        sw.isOn.toggle(); sw.onChange?(sw.isOn)
        return true
    }

    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); if window != nil { DispatchQueue.main.async { [weak self] in self?.refreshMode() } } }
}

private extension Array { subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil } }
