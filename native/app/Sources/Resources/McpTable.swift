// The one table of the MCP page (docs/prd-mcp-redesign.md §5), used by Servers, Inventory and Activity: a header that sorts and stays in
// sight, rows AppKit reuses (hundreds cost nothing), columns that give way when it gets narrow, hover, one selected row, and the keyboard
// (arrows, Home, End, Return, Space for the switch, Escape). What a row shows is plain data; the tabs only make that data.

import AppKit

/// What one cell shows.
enum McpCell: Equatable {
    /// The first column: icon on its tile, name, a quiet word after it.
    case name(GlyphIcon, String, note: String, help: String)
    case text(String, icon: GlyphIcon? = nil, mono: Bool = false, strong: Bool = false, help: String = "")
    case status(McpTone, String, help: String)
    /// nil: no switch, a lock that says why.
    case toggle(Bool?, label: String, help: String)
    case menu(label: String)
    case chevron
}

extension GlyphIcon: Equatable {
    static func == (a: GlyphIcon, b: GlyphIcon) -> Bool {
        switch (a, b) {
        case let (.theme(x), .theme(y)): return x == y
        case let (.paths(x), .paths(y)): return x == y
        default: return false
        }
    }
}

struct McpTableRow: Equatable {
    var key: String
    var cells: [String: McpCell]
    /// Read out for the whole row.
    var spoken: String
    var dimmed = false
    var request: OperatorRequest?
}

@MainActor
final class McpTable: NSView, NSTableViewDataSource, NSTableViewDelegate {
    enum Key { case up, down, first, last, enter, escape, toggle }
    let columns: [McpColumn]
    fileprivate let rowHeight: CGFloat
    weak var requests: RequestCenter?
    private(set) var rows: [McpTableRow] = []
    private(set) var selected: String?
    var sort: McpSort? { didSet { header.sort = sort } }
    /// A title was clicked, a row was clicked, a row's switch was turned, a row's menu was opened, a key was pressed (false: it goes on).
    var onSort: ((String) -> Void)?
    var onClick: ((String) -> Void)?
    var onToggle: ((String, Bool) -> Void)?
    var onMenu: ((String, NSView) -> Void)?
    var onKey: ((Key) -> Bool)?
    /// Full reloads of the rows (the live checks see that a reload without changes makes none).
    private(set) var builds = 0
    private(set) var lastBuildMs = 0.0

    let empty = McpEmpty()
    let table = McpTableView()
    let scroll = NSScrollView()
    private let header: McpTableHeader

    init(_ columns: [McpColumn], label: String, rowHeight: CGFloat = McpPageLogic.rowHeight) {
        self.columns = columns; self.rowHeight = rowHeight
        header = McpTableHeader(columns)
        super.init(frame: .zero)
        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("row")); column.resizingMask = .autoresizingMask
        table.addTableColumn(column)
        table.headerView = nil; table.style = .plain; table.intercellSpacing = .zero; table.backgroundColor = .clear; table.gridStyleMask = []
        table.selectionHighlightStyle = .none; table.focusRingType = .none; table.rowHeight = rowHeight; table.usesAutomaticRowHeights = false
        table.columnAutoresizingStyle = .firstColumnOnlyAutoresizingStyle; table.allowsTypeSelect = false
        table.dataSource = self; table.delegate = self
        table.setAccessibilityLabel(label)
        table.onKey = { [weak self] k in self?.onKey?(k) ?? false }
        table.onFocus = { [weak self] in self?.needsDisplay = true }
        scroll.documentView = table; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.setAccessibilityLabel(label)
        // The rows' width settles after this view's own layout (a page that was resized while hidden), so the header follows the rows themselves.
        scroll.contentView.postsFrameChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(rowsResized), name: NSView.frameDidChangeNotification, object: scroll.contentView)
        header.onSort = { [weak self] id in self?.onSort?(id) }
        let clip = NSView(); clip.wantsLayer = true; clip.layer?.cornerRadius = 9; clip.layer?.masksToBounds = true
        for v in [header, scroll, empty] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; clip.addSubview(v) }
        clip.translatesAutoresizingMaskIntoConstraints = false; addSubview(clip)
        Kit.pin(clip, in: self, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: clip.topAnchor), header.leadingAnchor.constraint(equalTo: clip.leadingAnchor), header.trailingAnchor.constraint(equalTo: clip.trailingAnchor), header.heightAnchor.constraint(equalToConstant: 30),
            scroll.topAnchor.constraint(equalTo: header.bottomAnchor), scroll.leadingAnchor.constraint(equalTo: clip.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: clip.trailingAnchor), scroll.bottomAnchor.constraint(equalTo: clip.bottomAnchor),
            empty.topAnchor.constraint(equalTo: header.bottomAnchor), empty.leadingAnchor.constraint(equalTo: clip.leadingAnchor), empty.trailingAnchor.constraint(equalTo: clip.trailingAnchor), empty.bottomAnchor.constraint(equalTo: clip.bottomAnchor),
        ])
        empty.isHidden = true
    }
    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let focused = window?.firstResponder === table && window?.isKeyWindow == true && table.byKeyboard
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: focused ? 1 : 0.5, dy: focused ? 1 : 0.5), xRadius: 10, yRadius: 10)
        Theme.dynamic(focused ? .accent : .border).setStroke(); p.lineWidth = focused ? 2 : 1; p.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    /// The titles stand over the cells: the rows are as wide as the header, a scroller that takes room or not.
    @objc private func rowsResized() { header.contentWidth = scroll.contentView.bounds.width }

    // MARK: Rows

    /// New rows. Equal rows change nothing; rows with the same keys are redrawn where they differ; else the list is loaded again at the same place.
    func show(_ new: [McpTableRow]) {
        guard new != rows else { return }
        let t0 = CACurrentMediaTime(), offset = scroll.contentView.bounds.origin.y, old = rows
        rows = new
        if old.map(\.key) == new.map(\.key) {
            for (i, r) in new.enumerated() where r != old[i] { view(at: i)?.show(r, selected: r.key == selected) }
        } else {
            builds += 1
            let oldKeys = Set(old.map(\.key)), newKeys = Set(new.map(\.key))
            if requests != nil, old.filter({ newKeys.contains($0.key) }).map(\.key) == new.filter({ oldKeys.contains($0.key) }).map(\.key) {
                let removing = IndexSet(old.indices.filter { !newKeys.contains(old[$0].key) })
                let inserting = IndexSet(new.indices.filter { !oldKeys.contains(new[$0].key) })
                table.beginUpdates()
                table.removeRows(at: removing, withAnimation: [])
                table.insertRows(at: inserting, withAnimation: [])
                table.endUpdates()
                for (i, r) in new.enumerated() where oldKeys.contains(r.key) { view(at: i)?.show(r, selected: r.key == selected) }
            } else { table.reloadData() }
            layoutSubtreeIfNeeded()
            let y = McpPageLogic.restoredOffset(previous: offset, contentHeight: table.frame.height, visibleHeight: scroll.contentView.bounds.height)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: y)); scroll.reflectScrolledClipView(scroll.contentView)
        }
        let previous = Set(old.filter { $0.request != nil }.map(\.key))
        let resized = IndexSet(new.indices.filter { (new[$0].request != nil) != previous.contains(new[$0].key) })
        if !resized.isEmpty {
            // At once: rows that are still moving when the window changes keep the width they had.
            NSAnimationContext.runAnimationGroup { $0.duration = 0; $0.allowsImplicitAnimation = false; table.noteHeightOfRows(withIndexesChanged: resized) }
        }
        lastBuildMs = (CACurrentMediaTime() - t0) * 1000
    }

    func select(_ key: String?, reveal: Bool = false) {
        selected = key
        table.enumerateAvailableRowViews { _, i in self.view(at: i)?.selected = self.rows.indices.contains(i) && self.rows[i].key == key }
        if reveal, let i = rows.firstIndex(where: { $0.key == key }) { layoutSubtreeIfNeeded(); table.scrollRowToVisible(i) }
        NSAccessibility.post(element: table, notification: .selectedRowsChanged)
    }

    /// Draws the row's data again (a switch whose call was refused goes back).
    func redraw(_ key: String) { if let i = rows.firstIndex(where: { $0.key == key }) { view(at: i)?.show(rows[i], selected: key == selected, force: true) } }

    private func view(at i: Int) -> McpTableRowView? { table.view(atColumn: 0, row: i, makeIfNecessary: false) as? McpTableRowView }
    func rowRect(_ key: String) -> NSRect? { rows.firstIndex { $0.key == key }.map { table.rect(ofRow: $0) } }
    func isVisible(_ key: String) -> Bool {
        layoutSubtreeIfNeeded()
        let v = scroll.contentView.bounds
        return rowRect(key).map { $0.minY >= v.minY - 0.5 && $0.maxY <= v.maxY + 0.5 } ?? false
    }
    var fullyVisibleRows: Int { rows.filter { isVisible($0.key) }.count }
    func focus() { window?.makeFirstResponder(table) }

    func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        rowHeight + (rows.indices.contains(row) && rows[row].request != nil ? 88 : 0)
    }

    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }
    func tableView(_ t: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
        let id = NSUserInterfaceItemIdentifier("mcp-row")
        let v = t.makeView(withIdentifier: id, owner: nil) as? McpTableRowView ?? McpTableRowView(columns, table: self)
        v.identifier = id
        v.show(rows[row], selected: rows[row].key == selected)
        return v
    }
    func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool { false }

    #if MUYA_TEST_HOOKS
    /// The widths of the rows on screen, each beside that of the titles.
    var debugWidths: [[CGFloat]] { rows.indices.compactMap { view(at: $0).map { [$0.frame.width, $0.superview?.frame.width ?? 0, header.contentWidth] } } }
    func debugRequest(_ key: String) -> RequestCard? {
        guard let i = rows.firstIndex(where: { $0.key == key }) else { return nil }
        table.scrollRowToVisible(i); window?.layoutIfNeeded()
        return view(at: i)?.requestCard
    }
    func debugToggle(_ key: String) -> Bool {
        guard case let .toggle(on?, _, _)? = rows.first(where: { $0.key == key })?.cells["enabled"] else { return false }
        onToggle?(key, !on); return true
    }
    var debugCut: [String] {
        layoutSubtreeIfNeeded()
        return rows.indices.compactMap { view(at: $0) }.flatMap(\.debugCut)
    }
    func debugScroll(_ y: CGFloat) { layoutSubtreeIfNeeded(); scroll.contentView.scroll(to: NSPoint(x: 0, y: y)); scroll.reflectScrolledClipView(scroll.contentView) }
    #endif
}

/// The table that takes the keyboard. Clicks belong to the rows.
final class McpTableView: NSTableView {
    var onKey: ((McpTable.Key) -> Bool)?
    var onFocus: (() -> Void)?
    /// Focus came by Tab, not by a click: only then the ring is drawn.
    private(set) var byKeyboard = false
    override func becomeFirstResponder() -> Bool { byKeyboard = !Theme.clicking; onFocus?(); return super.becomeFirstResponder() }
    override func resignFirstResponder() -> Bool { DispatchQueue.main.async { [weak self] in self?.onFocus?() }; return super.resignFirstResponder() }
    override func validateProposedFirstResponder(_ responder: NSResponder, for event: NSEvent?) -> Bool { true }
    override func keyDown(with event: NSEvent) {
        let keys: [UInt16: McpTable.Key] = [126: .up, 125: .down, 115: .first, 119: .last, 36: .enter, 76: .enter, 49: .toggle]
        if let k = keys[event.keyCode] { if onKey?(k) == true { return } }
        if event.keyCode == 53 { cancelOperation(nil); return }
        if event.keyCode == 48 { if event.modifierFlags.contains(.shift) { window?.selectKeyView(preceding: self) } else { window?.selectKeyView(following: self) }; return }
        super.keyDown(with: event)
    }
    /// Escape closes the drawer when one is open; otherwise it goes on up to the page, which closes itself.
    override func cancelOperation(_ sender: Any?) {
        if onKey?(.escape) == true { return }
        nextResponder?.tryToPerform(#selector(NSResponder.cancelOperation(_:)), with: sender)
    }
}

/// The titles. Each one is a control: a click or Space sorts by it.
private final class McpTableHeader: NSView {
    var onSort: ((String) -> Void)?
    var sort: McpSort? { didSet { titles.forEach { $0.sort = sort } } }
    var contentWidth: CGFloat = 0 { didSet { if contentWidth != oldValue { needsLayout = true } } }
    private let columns: [McpColumn], titles: [Title]

    final class Title: NSControl {
        let column: McpColumn
        var sort: McpSort? { didSet { needsDisplay = true; setAccessibilityLabel(spoken) } }
        var onPress: (() -> Void)?
        init(_ c: McpColumn) {
            column = c
            super.init(frame: .zero)
            setAccessibilityElement(!c.title.isEmpty); setAccessibilityRole(.button); setAccessibilityLabel(spoken)
            if c.sortable { toolTip = "Sort by \(c.title)" }
        }
        required init?(coder: NSCoder) { fatalError() }
        private var mine: Bool { sort?.column == column.id }
        private var spoken: String { !column.sortable ? column.title : "Sort by \(column.title)" + (mine ? (sort!.ascending ? ", ascending" : ", descending") : "") }
        override var isFlipped: Bool { true }
        override var acceptsFirstResponder: Bool { column.sortable && !Theme.clicking }
        override var canBecomeKeyView: Bool { acceptsFirstResponder && !isHiddenOrHasHiddenAncestor }
        override var focusRingMaskBounds: NSRect { bounds.insetBy(dx: -4, dy: 4) }
        override func drawFocusRingMask() { NSBezierPath(roundedRect: focusRingMaskBounds, xRadius: 5, yRadius: 5).fill() }
        override func draw(_ dirtyRect: NSRect) {
            let cut = NSMutableParagraphStyle(); cut.lineBreakMode = .byTruncatingTail
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(11, .semibold), .foregroundColor: Theme.dynamic(mine ? .text : .textMuted), .paragraphStyle: cut]
            let s = (column.title as NSString).size(withAttributes: a), room = mine ? bounds.width - 14 : bounds.width
            (column.title as NSString).draw(in: NSRect(x: 0, y: (bounds.height - s.height) / 2, width: max(0, room), height: s.height), withAttributes: a)
            guard mine else { return }
            let x = min(ceil(s.width) + 8, bounds.width - 5), y = bounds.midY, d: CGFloat = sort!.ascending ? -1 : 1
            let p = NSBezierPath(); p.move(to: NSPoint(x: x - 3, y: y - d * 1.5)); p.line(to: NSPoint(x: x, y: y + d * 1.5)); p.line(to: NSPoint(x: x + 3, y: y - d * 1.5))
            p.lineWidth = 1.4; p.lineCapStyle = .round; p.lineJoinStyle = .round; Theme.dynamic(.accent).setStroke(); p.stroke()
        }
        override func mouseDown(with event: NSEvent) { if column.sortable, trackClick({ _ in }) { onPress?() } }
        override func keyDown(with event: NSEvent) { if event.keyCode == 49 || event.keyCode == 36 { onPress?() } else { super.keyDown(with: event) } }
        override func accessibilityPerformPress() -> Bool { onPress?(); return true }
        override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    }

    init(_ columns: [McpColumn]) {
        self.columns = columns; titles = columns.map(Title.init)
        super.init(frame: .zero)
        for t in titles { t.onPress = { [weak self] in self?.onSort?(t.column.id) }; addSubview(t) }
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func layout() {
        super.layout()
        let at = Dictionary(uniqueKeysWithValues: McpColumns.layout(columns, width: contentWidth > 0 ? contentWidth : bounds.width).map { ($0.id, $0) })
        let before = titles.map(\.frame)
        for t in titles {
            t.isHidden = at[t.column.id] == nil
            if let c = at[t.column.id] { t.frame = NSRect(x: c.x, y: 0, width: c.width, height: bounds.height) }
        }
        if titles.map(\.frame) != before { MainActor.assumeIsolated { McpUI.settleTabOrder(self) } }
    }
    override func draw(_ dirtyRect: NSRect) {
        Theme.dynamic(.bgTableHead).setFill(); bounds.fill()
        Theme.dynamic(.border).setFill(); NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// One row: its cells are laid out by hand from the same columns as the header.
private final class McpTableRowView: NSView {
    private let columns: [McpColumn]
    private weak var owner: McpTable?
    private var cells: [String: McpCellView] = [:]
    private var row: McpTableRow?
    private(set) var requestCard: RequestCard?
    var selected = false { didSet { if selected != oldValue { needsDisplay = true; setAccessibilitySelected(selected) } } }
    private var hover = false { didSet { if hover != oldValue { needsDisplay = true } } }

    init(_ columns: [McpColumn], table: McpTable) {
        self.columns = columns; owner = table
        super.init(frame: .zero)
        for c in columns { let v = McpCellView(); cells[c.id] = v; addSubview(v) }
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self))
        setAccessibilityElement(true); setAccessibilityRole(.row)
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ r: McpTableRow, selected s: Bool, force: Bool = false) {
        selected = s
        guard force || r != row else { return }
        if r.key != row?.key { hover = false }
        row = r
        if requestCard?.request != r.request {
            requestCard?.restoreFocus(); requestCard?.removeFromSuperview(); requestCard = nil
            if let request = r.request, let center = owner?.requests {
                let card = RequestCard(request, form: .row, center: center)
                requestCard = card; addSubview(card)
            }
            needsLayout = true
        }
        alphaValue = r.dimmed && r.request == nil ? 0.7 : 1
        for (id, v) in cells {
            v.show(r.cells[id])
            v.onToggle = { [weak self] on in self?.owner?.onToggle?(r.key, on) }
            v.onMenu = { [weak self] b in self?.owner?.onMenu?(r.key, b) }
        }
        setAccessibilityLabel(r.spoken)
    }

    override var isFlipped: Bool { true }
    override func layout() {
        super.layout()
        let top = owner?.rowHeight ?? McpPageLogic.rowHeight
        if let card = requestCard {
            card.setWidth(bounds.width - 24)
            card.frame = NSRect(x: 12, y: top, width: max(0, bounds.width - 24), height: card.intrinsicContentSize.height)
        }
        let at = Dictionary(uniqueKeysWithValues: McpColumns.layout(columns, width: bounds.width).map { ($0.id, $0) })
        for (id, v) in cells {
            v.isHidden = at[id] == nil
            if let c = at[id] { v.frame = NSRect(x: c.x, y: 0, width: c.width, height: top) }
        }
    }
    override func draw(_ dirtyRect: NSRect) {
        if selected || hover { Theme.dynamic(selected ? .bgSelected : .bgControl).withAlphaComponent(selected ? 1 : 0.5).setFill(); bounds.fill() }
        if selected { Theme.dynamic(.accent).setFill(); NSRect(x: 0, y: 0, width: 2, height: bounds.height).fill() }
        Theme.dynamic(.borderSubtle).setFill(); NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    #if MUYA_TEST_HOOKS
    var debugCut: [String] { layoutSubtreeIfNeeded(); return cells.values.compactMap(\.needlesslyCut) }
    #endif
    override func mouseEntered(with event: NSEvent) { hover = true }
    override func mouseExited(with event: NSEvent) { hover = false }
    override func mouseDown(with event: NSEvent) { owner?.focus(); if let row { owner?.onClick?(row.key) } }
    override func rightMouseDown(with event: NSEvent) { if let row { owner?.onMenu?(row.key, self) } }
    override func accessibilityPerformPress() -> Bool { if let row { owner?.onClick?(row.key) }; return true }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// One cell. The kind of a column never changes, so its parts are made once and filled again.
private final class McpCellView: NSView {
    var onToggle: ((Bool) -> Void)?
    var onMenu: ((NSView) -> Void)?
    private var glyph: McpGlyph?, main: NSTextField?, note: NSTextField?, toggle: ThemedSwitch?, button: ModalButton?, dot: McpStatusDot?

    override var isFlipped: Bool { true }

    private func field(_ f: inout NSTextField?) -> NSTextField {
        if let f { f.isHidden = false; return f }
        let l = NSTextField(labelWithString: ""); l.lineBreakMode = .byTruncatingTail; l.cell?.truncatesLastVisibleLine = true
        addSubview(l); f = l
        return l
    }
    private func icon(_ i: GlyphIcon, size: CGFloat, tile: Bool, color: NSColor) {
        if glyph == nil { let g = McpGlyph(i, size: size, tile: tile); addSubview(g); glyph = g }
        glyph!.icon = i; glyph!.color = color; glyph!.isHidden = false
    }

    func show(_ cell: McpCell?) {
        for v in subviews { v.isHidden = true }
        toolTip = nil
        switch cell {
        case nil: break
        case let .name(i, name, extra, help):
            icon(i, size: 15, tile: true, color: Theme.dynamic(.textSecondary))
            let l = field(&main); l.font = ThemeFont.sans(13, .medium); l.textColor = Theme.dynamic(.text); l.stringValue = name; l.toolTip = help.isEmpty ? name : help
            if !extra.isEmpty { let n = field(&note); n.font = ThemeFont.sans(11); n.textColor = Theme.dynamic(.warningText); n.stringValue = extra }
        case let .text(s, i, mono, strong, help):
            if let i { icon(i, size: 13, tile: false, color: Theme.dynamic(.textMuted)) }
            let l = field(&main); l.font = mono ? ThemeFont.mono(12) : ThemeFont.sans(12); l.textColor = Theme.dynamic(strong ? .text : .textMuted); l.stringValue = s; l.toolTip = help.isEmpty ? s : help
        case let .status(tone, s, help):
            if dot == nil { let d = McpStatusDot(tone); addSubview(d); dot = d }
            dot!.tone = tone; dot!.isHidden = false
            let l = field(&main); l.font = ThemeFont.sans(12); l.textColor = tone == .muted ? Theme.dynamic(.textMuted) : tone.color; l.stringValue = s; l.toolTip = help.isEmpty ? s : help
        case let .toggle(on, label, help):
            if let on {
                if toggle == nil { let t = ThemedSwitch(); addSubview(t); toggle = t; t.onChange = { [weak self] v in self?.onToggle?(v) } }
                toggle!.isOn = on; toggle!.isHidden = false; toggle!.setAccessibilityLabel(label); toggle!.toolTip = help
            } else {
                icon(.lock, size: 14, tile: false, color: Theme.dynamic(.textFaint))
                glyph!.toolTip = help
            }
        case let .menu(label):
            if button == nil { button = MainActor.assumeIsolated { McpUI.icon(.ellipsis, label) {} }; button!.translatesAutoresizingMaskIntoConstraints = true; addSubview(button!) }
            button!.isHidden = false; button!.setAccessibilityLabel(label); button!.toolTip = "Actions"
            button!.onClick = { [weak self] in guard let self, let b = self.button else { return }; self.onMenu?(b) }
        case .chevron: icon(.chevronRight, size: 13, tile: false, color: Theme.dynamic(.textFaint))
        }
        needsLayout = true
    }

    override func layout() {
        super.layout()
        let h = bounds.height
        var x: CGFloat = 0
        func place(_ v: NSView, _ size: NSSize) { v.frame = NSRect(x: x, y: ((h - size.height) / 2).rounded(), width: size.width, height: size.height) }
        if let g = glyph, !g.isHidden { place(g, g.intrinsicContentSize); x += g.frame.width + (g.frame.width > 20 ? 10 : 7) }
        if let d = dot, !d.isHidden { place(d, d.intrinsicContentSize); x += 15 }
        if let l = main, !l.isHidden {
            // A field draws its text 2 points inside its frame on each side and does not count them in its size.
            let n = note.flatMap { $0.isHidden ? nil : $0 }, extra = n.map { ceil($0.intrinsicContentSize.width) + 5 } ?? 0, own = ceil(l.intrinsicContentSize.width) + 5
            x -= 2
            let room = max(0, bounds.width - x), w = min(own, max(60, room - (extra > 0 ? extra + 8 : 0)), room)
            place(l, NSSize(width: w, height: l.intrinsicContentSize.height)); x += w + 8
            if let n { n.isHidden = bounds.width - x < 24; place(n, NSSize(width: max(0, min(extra, bounds.width - x)), height: n.intrinsicContentSize.height)) }
        }
        if let t = toggle, !t.isHidden { place(t, t.intrinsicContentSize) }
        if let b = button, !b.isHidden { place(b, NSSize(width: 28, height: 28)) }
    }
    override func isAccessibilityElement() -> Bool { false }

    #if MUYA_TEST_HOOKS
    /// The cell's text when it is cut although the cell has room for all of it.
    var needlesslyCut: String? {
        guard let l = main, !isHidden, !l.isHidden, let c = l.cell else { return nil }
        let need = ceil(c.cellSize(forBounds: NSRect(x: 0, y: 0, width: 10_000, height: 100)).width)
        let extra = note.map { $0.isHidden ? 0 : $0.frame.width + 8 } ?? 0
        return l.frame.width < need && l.frame.minX + need + extra <= bounds.width ? l.stringValue : nil
    }
    #endif
}
