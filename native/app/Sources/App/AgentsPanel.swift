// WP2 — the agents panel of today's Muya (src/redesign/AgentList.tsx): "Agents N" + black "+ New agent" pill, a segmented
// filter, groups WAITING FOR YOU / WORKING / IDLE with one card per session (state dot, kind icon, name, status line,
// folder). Cards are drawn views; the list is rebuilt only when what it shows changed (event-driven, no timers).

import AppKit

/// The outline a row shows while something is dragged over it (AgentList.tsx dropStyle): dashed = reorder, solid + selected fill = group.
enum DropOutline {
    static func draw(_ mode: SplitLogic.DropMode, in r: NSRect, radius: CGFloat) {
        let p = NSBezierPath(roundedRect: r.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        p.lineWidth = 2
        if mode == .group { Theme.dynamic(.bgSelected).setFill(); p.fill() } else { p.setLineDash([4, 3], count: 2, phase: 0) }
        Theme.dynamic(.accent).setStroke(); p.stroke()
    }
}

final class AgentCard: NSView, NSDraggingSource {
    enum Group { case waiting, working, idle }
    /// Row heights, from classic (AgentList.tsx): a three-line card for a session that is
    /// working or waiting, and ONE line for an idle one — which is what made Muya 5's list
    /// look so much heavier than today's Muya, where a long IDLE section is a tidy column
    /// of single lines. `pitch` is the height plus classic's 4px gap.
    static let full: CGFloat = 76
    static let line: CGFloat = 38
    static func height(_ g: Group, compact: Bool) -> CGFloat { compact || g == .idle ? line : full }
    static func pitch(_ g: Group, compact: Bool) -> CGFloat { height(g, compact: compact) + 4 }
    /// Past this many sessions EVERY row is one line, so a long list stays scannable
    /// (classic COMPACT_AFTER = 20).
    static let compactAfter = 20
    let session: SessionModel
    let group: Group
    /// Draws as a single line: name on the left, folder right-aligned, no status line.
    let oneLine: Bool
    var selected: Bool { didSet { if selected != oldValue { needsDisplay = true } } }
    var onSelect: (() -> Void)?
    var onClose: (() -> Void)?
    var onMenu: ((NSEvent, NSView) -> Void)?
    /// Another session was dropped on this card: its middle half groups the two into a split, its top and bottom quarter reorder (AgentList.tsx dropModeAt).
    var onDropSession: ((UInt64, SplitLogic.DropMode) -> Void)?
    private var dropOver: SplitLogic.DropMode? { didSet { if dropOver != oldValue { needsDisplay = true } } }
    private var downAt: NSPoint?
    nonisolated static let dragType = NSPasteboard.PasteboardType("com.staunch.muya.session-id")
    private let home: String
    var pinned = false
    var onMark: (() -> Void)?
    private(set) var mark: RefreshMark?
    func show(_ r: RefreshRow?) {
        mark?.removeFromSuperview(); mark = nil
        guard let r else { return }
        let m = RefreshMark(r)
        m.frame = NSRect(x: bounds.width - (oneLine ? 32 : 9) - 18, y: oneLine ? 10 : 30, width: 18, height: 18)
        addSubview(m); mark = m
    }
    /// What the mark takes from the text on its line.
    private var markRoom: CGFloat { mark == nil ? 0 : 22 }

    init(session: SessionModel, group: Group, selected: Bool, home: String, oneLine: Bool = false) {
        self.session = session; self.group = group; self.selected = selected; self.home = home
        self.oneLine = oneLine
        super.init(frame: .zero)
        setAccessibilityRole(.button); setAccessibilityLabel("\(session.name), \(session.state.text)")
        registerForDraggedTypes([Self.dragType])
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }

    private var closeRect: NSRect { NSRect(x: bounds.width - 28, y: oneLine ? 7 : 10, width: 18, height: 18) }
    private var statusText: String {
        if let l = session.statusLine { return l }
        if session.exited != nil || session.screen == nil { return session.state.text == "Shell" ? "Idle" : session.state.text }
        return session.state.text
    }

    override func draw(_ dirtyRect: NSRect) {
        let r = bounds.insetBy(dx: 0.5, dy: 0.5)
        let radius: CGFloat = oneLine ? 8 : 9
        let p = NSBezierPath(roundedRect: r, xRadius: radius, yRadius: radius)
        if group == .waiting { Theme.dynamic(.warningCardBg).setFill(); p.fill(); Theme.dynamic(.warningBorder).setStroke(); p.stroke() }
        else if selected { Theme.dynamic(.bgSelected).setFill(); p.fill(); Theme.dynamic(.borderSelected).setStroke(); p.stroke() }
        if let m = dropOver { DropOutline.draw(m, in: r, radius: radius) }
        let st = session.state
        let dot = NSBezierPath(ovalIn: NSRect(x: 14, y: 15.5, width: 7, height: 7))
        if oneLine, group == .idle {   // classic draws an idle dot hollow
            Theme.dynamic(.textFaint).setStroke(); dot.lineWidth = 1.5; dot.stroke()
        } else {
            st.color.setFill(); dot.fill()
        }
        let (kind, kindColor) = session.kindIconChoice
        toolTip = session.openedByTooltip
        if let ctx = NSGraphicsContext.current?.cgContext {
            ctx.saveGState(); ctx.translateBy(x: 28, y: 12)
            ThemeIcons.draw(kind, in: ctx, size: 14, color: kindColor); ctx.restoreGState()
            ctx.saveGState(); ctx.translateBy(x: closeRect.midX, y: closeRect.midY); ctx.rotate(by: .pi / 4)
            ctx.translateBy(x: -5, y: -5)
            ThemeIcons.draw(.plus, in: ctx, size: 10, color: Theme.dynamic(.textFaint))   // a plus turned 45° = ×
            ctx.restoreGState()
        }
        if pinned, !oneLine, let ctx = NSGraphicsContext.current?.cgContext {   // lucide pin
            ctx.saveGState(); ctx.translateBy(x: closeRect.minX - 30, y: 13); ctx.scaleBy(x: 12 / 24, y: 12 / 24)
            ctx.setStrokeColor(Theme.dynamic(.textFaint).cgColor); ctx.setLineWidth(2); ctx.setLineCap(.round); ctx.setLineJoin(.round)
            ctx.addPath(SVGPath.parse("M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z")); ctx.strokePath(); ctx.restoreGState()
        }
        if let e = session.elapsed, !oneLine {
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(11), .foregroundColor: Theme.dynamic(group == .waiting ? .warningText : .textMuted)]
            let w = (e as NSString).size(withAttributes: a).width
            (e as NSString).draw(at: NSPoint(x: closeRect.minX - w - 4, y: 11.5), withAttributes: a)
        }
        func text(_ s: String, _ x: CGFloat, _ y: CGFloat, _ f: NSFont, _ c: NSColor, maxW: CGFloat, head: Bool = false) {
            let ps = NSMutableParagraphStyle(); ps.lineBreakMode = head ? .byTruncatingHead : .byTruncatingTail
            (s as NSString).draw(in: NSRect(x: x, y: y, width: maxW, height: 16), withAttributes: [.font: f, .foregroundColor: c, .paragraphStyle: ps])
        }
        let w = bounds.width - 48 - 36
        let folder = session.cwd.abbreviatingHome(home)
        if oneLine {
            // One line, classic's IdleRow: the name keeps its own width up to 70% of the row
            // and only then truncates; the folder takes what is left, right-aligned, and is
            // the first thing to be cut (a long path used to eat the name — AgentList.tsx).
            let nf = ThemeFont.sans(13)
            let nameW = min((session.name as NSString).size(withAttributes: [.font: nf]).width + 1, (w - markRoom) * 0.7)
            text(session.name, 48, 11, nf, Theme.dynamic(.text), maxW: nameW)
            let px = 48 + nameW + 8
            let ps = NSMutableParagraphStyle(); ps.lineBreakMode = .byTruncatingHead; ps.alignment = .right
            (folder as NSString).draw(in: NSRect(x: px, y: 12, width: max(0, bounds.width - 32 - markRoom - px), height: 15),
                                      withAttributes: [.font: ThemeFont.mono(11), .foregroundColor: Theme.dynamic(.textMuted), .paragraphStyle: ps])
            return
        }
        text(session.name, 48, 11, ThemeFont.sans(13, .semibold), Theme.dynamic(.text), maxW: w)
        let sc: NSColor = group == .waiting ? Theme.dynamic(.warningText) : group == .working ? Theme.dynamic(.successText) : Theme.dynamic(.textMuted)
        text(statusText, 13, 31, ThemeFont.sans(12), sc, maxW: bounds.width - 26 - markRoom)
        text(folder, 13, 50, ThemeFont.mono(11), Theme.dynamic(.textFaint), maxW: bounds.width - 26, head: true)
    }
    override func mouseDown(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        downAt = p
        if closeRect.contains(p) { onClose?() } else { onSelect?() }
        if mark?.frame.contains(p) == true { downAt = nil; onMark?() }
    }
    override func mouseDragged(with event: NSEvent) {
        guard let d = downAt, !closeRect.contains(d) else { return }
        let p = convert(event.locationInWindow, from: nil)
        guard hypot(p.x - d.x, p.y - d.y) > 5 else { return }
        downAt = nil
        let item = NSPasteboardItem(); item.setString("\(session.id)", forType: Self.dragType)
        let di = NSDraggingItem(pasteboardWriter: item)
        di.setDraggingFrame(bounds, contents: bitmapImageRepForCachingDisplay(in: bounds).map { rep in cacheDisplay(in: bounds, to: rep); let img = NSImage(size: bounds.size); img.addRepresentation(rep); return img })
        beginDraggingSession(with: [di], event: event, source: self)
    }
    nonisolated func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation { .move }
    #if MUYA_TEST_HOOKS
    func debugDrop(_ m: SplitLogic.DropMode?) { dropOver = m }
    #endif
    private func mode(_ sender: NSDraggingInfo) -> SplitLogic.DropMode {
        SplitLogic.dropMode(y: Double(convert(sender.draggingLocation, from: nil).y), height: Double(bounds.height))
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        guard let id = draggedID(sender), id != session.id else { return [] }
        dropOver = mode(sender); return .move
    }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        guard let id = draggedID(sender), id != session.id else { return [] }
        dropOver = mode(sender); return .move
    }
    override func draggingExited(_ sender: NSDraggingInfo?) { dropOver = nil }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let m = mode(sender)
        dropOver = nil
        guard let id = draggedID(sender), id != session.id else { return false }
        onDropSession?(id, m); return true
    }
    private func draggedID(_ info: NSDraggingInfo) -> UInt64? { info.draggingPasteboard.string(forType: Self.dragType).flatMap { UInt64($0) } }
    override func rightMouseDown(with event: NSEvent) { onMenu?(event, self) }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

final class AgentsPanel: FillView {
    var sessions: () -> [SessionModel] = { [] }
    var selected: () -> SessionModel? = { nil }
    var home = ""
    var onSelect: ((SessionModel) -> Void)?
    var onClose: ((SessionModel) -> Void)?
    var onNew: (() -> Void)?
    var onRename: ((SessionModel) -> Void)?
    /// Builds the context menu of a session (shared with the header's "…" button); nil = the built-in Rename / Close pair.
    var isPinned: (SessionModel) -> Bool = { _ in false }
    var refreshOf: (SessionModel) -> RefreshRow? = { _ in nil }
    var onRefreshMark: ((SessionModel) -> Void)?
    var refreshBar: () -> RefreshBar? = { nil }
    let bar = RefreshBarView()
    var menuFor: ((SessionModel) -> NSMenu)?
    /// Split Control: the groups, the collapsed ones, and the actions on them.
    var splitGroups: () -> [SplitGroup] = { [] }
    var splitCollapsed: () -> Set<String> = { [] }
    var onToggleGroup: ((String) -> Void)?
    /// Terminal groups (PRD terminal-groups): the stored groups, the header press, and the header's context menu.
    var tgroups: () -> [TerminalGroup] = { [] }
    var onToggleTGroup: ((String) -> Void)?
    var tgroupMenu: ((String) -> NSMenu)?
    var onSelectGroup: ((String) -> Void)?
    var onGroup: ((UInt64, UInt64) -> Void)?   // dragged session id, target session id (middle of a row)
    var onReorder: ((UInt64, UInt64) -> Void)?   // dragged session id, target session id (top / bottom quarter)
    var onGroupInto: ((UInt64, String) -> Void)?   // dragged session id, split group id (the group's header row)
    var onUngroup: ((UInt64) -> Void)?   // a split member dropped on the list's empty space
    var placeholders: () -> [RestorePlaceholder] = { [] }
    var restoreLine: () -> String? = { nil }
    var restoreOffered: () -> Bool = { false }
    var onRestoreNow: (() -> Void)?
    var onClosePlaceholder: ((String) -> Void)?
    // Kept so the debug socket presses the real button, not a stand-in for it.
    private(set) weak var restoreNowButton: ThemedButton?
    private(set) var placeholderRows: [RestoreRow] = []
    /// The sessions as listed on screen, top to bottom (open splits first, then the sections): what ⌘1–9 pick from.
    private(set) var onScreenSessions: [SessionModel] = []
    private enum Filter: Int { case all, waiting, working, recent }
    /// "Recent" = working/waiting now, or active within the last 6 hours (src/redesign/recentActivity.ts). Kept in memory only: after a
    /// restart an idle terminal starts un-recent, like today's launch grace.
    private var lastActive: [UInt64: Date] = [:]
    static let recentWindow: TimeInterval = 6 * 3600
    private var filter = Filter.all
    private let segmented = FilterTabs(["All", "Waiting", "Working", "Recent"])
    private let newButton = ThemedButton("+ New agent", style: .primary)
    private let scroll = NSScrollView()
    let doc = AgentsDocView()
    private var signature = ""
    /// How many times the cards were rebuilt: a session switch must not add to it (verify-switch-guard.sh; the regression came back twice).
    private(set) var rebuilds = 0
    private var selectedID: UInt64?
    private var lastSelectedY: CGFloat?
    /// The height of the rows as built; with the header and filter rows above them it is what the panel would like to have.
    private(set) var contentHeight: CGFloat = 0
    var wantedHeight: CGFloat { listTop + contentHeight + 8 }
    private var listTop: CGFloat { bar.isHidden ? 100 : 139 }
    var onWantedChange: (() -> Void)?
    var onSynced: (() -> Void)?

    init() {
        super.init(.bgPanel)
        trailing = true
        doc.canUngroup = { [weak self] id in
            guard let self, let s = self.sessions().first(where: { $0.id == id }) else { return false }
            return self.splitGroups().contains { $0.keys.contains(SplitModel.key(s)) }
        }
        doc.onUngroup = { [weak self] id in self?.onUngroup?(id) }
        scroll.documentView = doc; scroll.drawsBackground = false; scroll.hasVerticalScroller = true; scroll.autohidesScrollers = true
        scroll.scrollerStyle = .overlay
        [segmented, newButton, bar, scroll].forEach(addSubview)
        segmented.onChange = { [weak self] i in self?.filter = Filter(rawValue: i) ?? .all; self?.reloadNow(force: true) }
        newButton.onClick = { [weak self] in self?.onNew?() }
        setAccessibilityRole(.list); setAccessibilityLabel("Agents")
    }
    required init?(coder: NSCoder) { fatalError() }

    override func layout() {
        super.layout()
        newButton.frame = NSRect(x: bounds.width - 17 - 89, y: 17, width: 89, height: 30)
        segmented.frame = NSRect(x: 16, y: 57, width: bounds.width - 33, height: 34)
        bar.show(refreshBar())
        placeList()
        reloadNow(force: true)
    }
    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        let t = ("Agents" as NSString)
        t.draw(at: NSPoint(x: 16, y: 23), withAttributes: [.font: ThemeFont.sans(14, .semibold), .foregroundColor: Theme.dynamic(.text)])
        let w = t.size(withAttributes: [.font: ThemeFont.sans(14, .semibold)]).width
        ("\(sessions().count + placeholders().count)" as NSString).draw(at: NSPoint(x: 16 + w + 5, y: 23), withAttributes: [.font: ThemeFont.sans(14), .foregroundColor: Theme.dynamic(.textMuted)])
    }

    func group(of s: SessionModel) -> AgentCard.Group {
        if s.exited == nil, s.screen?.permission == true { return .waiting }
        if s.exited == nil, s.screen?.working == true { return .working }
        return .idle
    }

    private var reloadScheduled = false
    /// Bursts of session updates (every streamed screen change) collapse into one pass per run-loop turn.
    func reload() {
        guard !reloadScheduled else { return }
        reloadScheduled = true
        DispatchQueue.main.async { [weak self] in self?.reloadScheduled = false; self?.reloadNow() }
    }

    private func placeList() {
        bar.frame = NSRect(x: 10, y: 98, width: bounds.width - 21, height: 34)
        scroll.frame = NSRect(x: 0, y: listTop, width: bounds.width - 1, height: max(0, bounds.height - listTop))
    }

    /// Rebuilds the cards when what they show changed (or `force`).
    func reloadNow(force: Bool = false) {
        defer { onSynced?() }   // the sessions rail follows the list (SessionsRail.swift)
        if bar.show(refreshBar()) { placeList(); DispatchQueue.main.async { [weak self] in self?.onWantedChange?() } }
        let all = sessions(), sel = selected()
        let groups = all.map { group(of: $0) }
        let now = Date()
        for (i, s) in all.enumerated() where groups[i] != .idle { lastActive[s.id] = now }
        let live = Set(all.map(\.id)); for k in lastActive.keys where !live.contains(k) { lastActive[k] = nil }
        let recent = Set(all.indices.filter { groups[$0] != .idle || (lastActive[all[$0].id].map { now.timeIntervalSince($0) < Self.recentWindow } ?? false) })
        let nWait = groups.filter { $0 == .waiting }.count, nWork = groups.filter { $0 == .working }.count
        let opts = ["All", "Waiting \(nWait)", "Working \(nWork)", "Recent \(recent.count)"]
        if segmented.options != opts { segmented.options = opts }
        if segmented.selected != filter.rawValue { segmented.selected = filter.rawValue }
        // Selection is not part of the structure: a switch only repaints the old and the new card.
        let held = placeholders(), line = restoreLine(), offered = restoreOffered()
        let sig = all.enumerated().map { i, s in "\(s.id)|\(s.name)|\(s.cwd)|\(s.state.text)|\(groups[i])|\(isPinned(s))|\(recent.contains(i))|\(refreshOf(s).map { "\($0)" } ?? "")" }.joined(separator: "\n")
            + "|r:\(line ?? "-")|\(offered)|" + held.map { "\($0.uuid)|\($0.state)" }.joined(separator: ",") + "|\(filter)|\(Int(bounds.width))|" + splitGroups().map { "\($0.id):\($0.keys.joined(separator: ","))" }.joined(separator: ";") + "|\(splitCollapsed().sorted())|" + tgroups().map { "\($0.id):\($0.name):\($0.collapsed):\($0.keys.joined(separator: ","))" }.joined(separator: ";")
        guard sig != signature else {
            if selectedID != sel?.id {
                selectedID = sel?.id
                defer { revealSelected() }
                for case let c as AgentCard in doc.subviews { c.selected = c.session === sel }
                let groups = splitGroups()
                for case let r as SplitGroupRow in doc.subviews { r.selected = sel.map { s in groups.first { $0.id == r.groupID }?.keys.contains(SplitModel.key(s)) ?? false } ?? false }
                let tg = tgroups()
                for case let r as TerminalGroupRow in doc.subviews { r.selected = sel.map { s in tg.first { $0.id == r.groupID }?.keys.contains(SplitModel.key(s)) ?? false } ?? false }
            }
            return
        }
        let selectionMoved = selectedID != sel?.id
        selectedID = sel?.id
        signature = sig
        rebuilds += 1
        needsDisplay = true
        doc.subviews.forEach { $0.removeFromSuperview() }
        var y: CGFloat = 5
        var first = true
        var onScreen: [SessionModel] = []
        let width = bounds.width
        // Over 20 sessions every row collapses to one line, as in classic (COMPACT_AFTER).
        let compactAll = all.count > AgentCard.compactAfter
        func card(_ s: SessionModel, _ g: AgentCard.Group, x: CGFloat, w: CGFloat) -> AgentCard {
            let c = AgentCard(session: s, group: g, selected: s === sel, home: home, oneLine: compactAll || g == .idle)
            c.pinned = isPinned(s)
            c.frame = NSRect(x: x, y: y, width: w, height: AgentCard.height(g, compact: compactAll))
            c.show(refreshOf(s))
            c.onMark = { [weak self] in self?.onRefreshMark?(s) }
            c.onSelect = { [weak self] in self?.onSelect?(s) }
            c.onClose = { [weak self] in self?.onClose?(s) }
            c.onMenu = { [weak self] e, v in self?.menu(for: s, event: e, in: v) }
            c.onDropSession = { [weak self] from, mode in if mode == .group { self?.onGroup?(from, s.id) } else { self?.onReorder?(from, s.id) } }
            return c
        }
        func section(_ title: String, _ color: Theme.Token, _ items: [(SessionModel, AgentCard.Group)]) {
            guard !items.isEmpty else { return }
            if !first { y += 6 }
            first = false
            let l = FrameText(title.uppercased(), font: ThemeFont.sans(11, .semibold), color: color)
            l.frame = NSRect(x: 16, y: y + 2, width: width - 32, height: 16); doc.addSubview(l); y += 26
            for (s, g) in items {
                doc.addSubview(card(s, g, x: 10, w: width - 21)); y += AgentCard.pitch(g, compact: compactAll)
                onScreen.append(s)
            }
        }
        placeholderRows = []
        if line != nil || !held.isEmpty {
            first = false
            let l = FrameText("RESTORING", font: ThemeFont.sans(11, .semibold), color: .textStrong)
            l.frame = NSRect(x: 16, y: y + 2, width: width - 32, height: 16); doc.addSubview(l); y += 22
            if let line {
                let t = FrameText(line, font: ThemeFont.sans(12), color: .textMuted)
                t.setAccessibilityElement(true); t.setAccessibilityRole(.staticText); t.setAccessibilityLabel(line)
                t.frame = NSRect(x: 16, y: y, width: width - 32, height: 16); doc.addSubview(t)
                y += 22
                if offered {
                    let b = ThemedButton("Restore now", style: .primary)
                    b.onClick = { [weak self] in self?.onRestoreNow?() }
                    b.frame = NSRect(x: 16, y: y, width: max(96, b.intrinsicContentSize.width), height: 28); doc.addSubview(b)
                    restoreNowButton = b
                    y += 36
                }
            }
            for p in held {
                let row = RestoreRow(p, home: home, paused: offered)
                row.frame = NSRect(x: 10, y: y, width: width - 21, height: AgentCard.line)
                row.onClose = { [weak self] in self?.onClosePlaceholder?(p.uuid) }
                doc.addSubview(row); placeholderRows.append(row); y += AgentCard.line + 4
            }
        }
        let groupsNow = splitGroups(), collapsedNow = splitCollapsed()
        let tgroupsNow = tgroups()
        let tgroupKeys = Set(tgroupsNow.flatMap(\.keys))
        let groupedKeys = Set(groupsNow.flatMap(\.keys)).union(tgroupKeys)
        let matches = { (i: Int) in self.filter == .all || (self.filter == .recent ? recent.contains(i) : groups[i] == (self.filter == .waiting ? .waiting : .working)) }
        let items = Array(zip(all, groups).enumerated().filter { matches($0.offset) && !groupedKeys.contains(SplitModel.key($0.element.0)) }.map { ($0.element.0, $0.element.1) })
        // GROUPS: a group shows when any member in the scope passes the filter; it then lists all its in-scope members (units, list order).
        let liveKeys = all.map { SplitModel.key($0) }
        let shownTGroups: [(TerminalGroup, [SessionModel])] = tgroupsNow.compactMap { g in
            let members = TerminalGroupLogic.units(g, live: liveKeys, splits: groupsNow).flatMap { u -> [String] in
                switch u { case .session(let k): return [k]; case .split(_, let ks): return ks }
            }.compactMap { k in all.first { SplitModel.key($0) == k } }
            guard !members.isEmpty, members.contains(where: { m in all.firstIndex { $0 === m }.map(matches) ?? false }) else { return nil }
            return (g, members)
        }
        if !shownTGroups.isEmpty {
            first = false
            let l = FrameText("GROUPS", font: ThemeFont.sans(11, .semibold), color: .textStrong)
            l.frame = NSRect(x: 16, y: y + 2, width: width - 32, height: 16); doc.addSubview(l); y += 26
            for (g, members) in shownTGroups {
                let unitCount = TerminalGroupLogic.units(g, live: liveKeys, splits: groupsNow).count
                let row = TerminalGroupRow(group: g, members: members, unitCount: unitCount, selected: sel.map { s in g.keys.contains(SplitModel.key(s)) } ?? false)
                row.frame = NSRect(x: 10, y: y, width: width - 21, height: TerminalGroupRow.height)
                row.onToggle = { [weak self] in self?.onToggleTGroup?(g.id) }
                row.onMenu = { [weak self] e, v in if let m = self?.tgroupMenu?(g.id) { NSMenu.popUpContextMenu(m, with: e, for: v) } }
                doc.addSubview(row); y += TerminalGroupRow.height + 2
                if !g.collapsed {
                    var ruleH: CGFloat = 0
                    for u in TerminalGroupLogic.units(g, live: liveKeys, splits: groupsNow) {
                        switch u {
                        case .session(let k):
                            guard let s = all.first(where: { SplitModel.key($0) == k }) else { continue }
                            let gr = group(of: s)
                            doc.addSubview(card(s, gr, x: 24, w: width - 35))
                            let step = AgentCard.pitch(gr, compact: compactAll)
                            y += step; ruleH += step
                            onScreen.append(s)
                        case .split(let sid, let ks):
                            // A split inside a group: its header at depth 1, its panes at depth 2 (one place, never again under SPLITS).
                            let panes = ks.compactMap { k in all.first { SplitModel.key($0) == k } }
                            let sCollapsed = collapsedNow.contains(sid)
                            let srow = SplitGroupRow(id: sid, members: panes, collapsed: sCollapsed, selected: sel.map { s in ks.contains(SplitModel.key(s)) } ?? false)
                            srow.frame = NSRect(x: 24, y: y, width: width - 35, height: SplitGroupRow.height)
                            srow.onToggle = { [weak self] in self?.onToggleGroup?(sid) }
                            srow.onSelect = { [weak self] in self?.onSelectGroup?(sid) }
                            srow.onDropSession = { [weak self] from in self?.onGroupInto?(from, sid) }
                            doc.addSubview(srow); y += SplitGroupRow.height + 2; ruleH += SplitGroupRow.height + 2
                            if !sCollapsed {
                                for s in panes {
                                    let gr = group(of: s)
                                    doc.addSubview(card(s, gr, x: 38, w: width - 49))
                                    let step = AgentCard.pitch(gr, compact: compactAll)
                                    y += step; ruleH += step
                                    onScreen.append(s)
                                }
                            }
                        }
                    }
                    let rule = FillView(.border); rule.frame = NSRect(x: 17, y: y - ruleH - 2, width: 1, height: ruleH); doc.addSubview(rule)
                }
            }
        }
        // A split shows when any of its sessions matches the filter (AgentList.tsx groupsShown); all its sessions are listed under it.
        let shownGroups = groupsNow.filter { g in
            guard !g.keys.contains(where: { tgroupKeys.contains($0) }) else { return false }   // a split inside a terminal group renders under its group (PRD §5)
            let idx = g.keys.compactMap { k in all.firstIndex { SplitModel.key($0) == k } }
            return !idx.isEmpty && idx.contains(where: matches)
        }
        if !shownGroups.isEmpty {
            first = false
            let l = FrameText("SPLITS", font: ThemeFont.sans(11, .semibold), color: .textStrong)
            l.frame = NSRect(x: 16, y: y + 2, width: width - 32, height: 16); doc.addSubview(l); y += 26
            for g in shownGroups {
                let members = g.keys.compactMap { k in all.first { SplitModel.key($0) == k } }
                let collapsed = collapsedNow.contains(g.id)
                let row = SplitGroupRow(id: g.id, members: members, collapsed: collapsed, selected: sel.map { s in g.keys.contains(SplitModel.key(s)) } ?? false)
                row.frame = NSRect(x: 10, y: y, width: width - 21, height: SplitGroupRow.height)
                row.onToggle = { [weak self] in self?.onToggleGroup?(g.id) }
                row.onSelect = { [weak self] in self?.onSelectGroup?(g.id) }
                row.onDropSession = { [weak self] from in self?.onGroupInto?(from, g.id) }
                doc.addSubview(row); y += SplitGroupRow.height + 2
                if !collapsed {
                    var ruleH: CGFloat = 0
                    for s in members {
                        let g = group(of: s)
                        doc.addSubview(card(s, g, x: 24, w: width - 35))
                        let step = AgentCard.pitch(g, compact: compactAll)
                        y += step; ruleH += step
                        onScreen.append(s)
                    }
                    let rule = FillView(.border); rule.frame = NSRect(x: 17, y: y - ruleH - 2, width: 1, height: ruleH); doc.addSubview(rule)
                }
            }
        }
        // PINNED first, then the status sections (AgentList.tsx sections).
        let pinnedItems = items.filter { isPinned($0.0) }
        section("Pinned", .textStrong, pinnedItems)
        let rest = items.filter { !isPinned($0.0) }
        if filter != .working { section("Waiting for you", .warningLabel, rest.filter { $0.1 == .waiting }) }
        if filter != .waiting { section("Working", .success, rest.filter { $0.1 == .working }) }
        if filter == .all || filter == .recent { section("Idle", .textFaint, rest.filter { $0.1 == .idle }) }
        onScreenSessions = onScreen
        let selY = doc.subviews.compactMap { $0 as? AgentCard }.first(where: { $0.selected })?.frame.minY
        defer { if selectionMoved || selY != lastSelectedY { revealSelected() }; lastSelectedY = selY }   // a streaming rebuild that moves nothing must not undo the operator's scrolling
        doc.frame = NSRect(x: 0, y: 0, width: width, height: max(y, scroll.contentSize.height))
        if contentHeight != y { contentHeight = y; DispatchQueue.main.async { [weak self] in self?.onWantedChange?() } }   // the open FILES section shares the column (classic: the list takes only what its rows need)
    }

    /// The selected session's card scrolls into view when the list is longer than the column.
    private func revealSelected() {
        guard let c = doc.subviews.compactMap({ $0 as? AgentCard }).first(where: { $0.selected }) else { return }
        doc.scrollToVisible(c.frame.insetBy(dx: 0, dy: -4))
    }

    #if MUYA_TEST_HOOKS
    /// tgroup-rows: one line per list row, top to bottom (section titles, group headers, split headers, cards with their depth).
    func debugRows() -> [String] {
        reloadNow()
        func depth(_ v: NSView) -> Int { v.frame.minX < 20 ? 0 : v.frame.minX < 34 ? 1 : 2 }
        return doc.subviews.sorted { $0.frame.minY < $1.frame.minY }.compactMap { v in
            if let t = v as? FrameText, t.frame.minX == 16, t.frame.height == 16, t.text == t.text.uppercased(), t.text.count < 20 { return "section \(t.text)" }
            if let r = v as? TerminalGroupRow { return "group \(r.groupID) count=\(r.units) waiting=\(r.waiting) \(r.collapsed ? "collapsed" : "expanded") sel=\(r.selected ? 1 : 0) icon=terminalGroup" }
            if let r = v as? SplitGroupRow { return "split \(r.groupID) depth=\(depth(r))" }
            if let c = v as? AgentCard { return "card \(c.session.id) depth=\(depth(c))" }
            return nil
        }
    }
    /// tgroup-filter N: leave filter tab N selected (agents-filter puts the selection back).
    func debugSetFilter(_ i: Int) { guard segmented.options.indices.contains(i) else { return }; segmented.selected = i; segmented.onChange?(i) }
    func debugAX(_ gid: String) -> String? {
        for case let r as TerminalGroupRow in doc.subviews where r.groupID == gid {
            return "role=\(r.accessibilityRole()?.rawValue ?? "-") label=\(r.accessibilityLabel() ?? "-") expanded=\(r.collapsed ? 0 : 1)"
        }
        return nil
    }
    /// agents-scroll [y]: scroll the list to y (when given); "scrollY docHeight viewportHeight".
    func debugScroll(_ y: CGFloat?) -> String {
        if let y { scroll.contentView.scroll(to: NSPoint(x: 0, y: y)); scroll.reflectScrolledClipView(scroll.contentView) }
        return "\(Int(scroll.contentView.bounds.origin.y)) \(Int(doc.frame.height)) \(Int(scroll.contentSize.height))"
    }
    /// agents-filter [index]: select a filter tab (when given); "width= right= stable= tip=" — the tabs stay inside the track and the
    /// layout does not move when the selection changes.
    func debugFilter(_ pick: Int?) -> String {
        if let pick, segmented.options.indices.contains(pick) { segmented.selected = pick }
        segmented.displayIfNeeded()
        let before = segmented.rects(), keep = segmented.selected
        segmented.selected = (keep + 1) % max(1, segmented.options.count)
        let after = segmented.rects(); segmented.selected = keep
        let right = before.map(\.maxX).max() ?? 0
        return "width=\(Int(segmented.bounds.width)) right=\(Int(ceil(right))) stable=\(before == after) tip=\(segmented.toolTip == nil ? "none" : "set")"
    }
    #endif

    private func menu(for s: SessionModel, event: NSEvent, in view: NSView) {
        if let build = menuFor { NSMenu.popUpContextMenu(build(s), with: event, for: view); return }
        let m = NSMenu()
        let r = m.addItem(withTitle: "Rename…", action: #selector(menuRename(_:)), keyEquivalent: ""); r.target = self; r.representedObject = s
        let c = m.addItem(withTitle: "Close agent", action: #selector(menuClose(_:)), keyEquivalent: ""); c.target = self; c.representedObject = s
        NSMenu.popUpContextMenu(m, with: event, for: view)
    }
    @objc private func menuRename(_ i: NSMenuItem) { if let s = i.representedObject as? SessionModel { onRename?(s) } }
    @objc private func menuClose(_ i: NSMenuItem) { if let s = i.representedObject as? SessionModel { onClose?(s) } }
}

/// The list's document view. It is the drop target of "empty space": a split member dropped here leaves its split (AgentList.tsx UNGROUP).
final class AgentsDocView: NSView {
    override var isFlipped: Bool { true }
    var canUngroup: (UInt64) -> Bool = { _ in false }
    var onUngroup: ((UInt64) -> Void)?
    private var hover = false { didSet { if hover != oldValue { needsDisplay = true } } }
    #if MUYA_TEST_HOOKS
    func debugHover(_ on: Bool) { hover = on }
    #endif
    override init(frame: NSRect) { super.init(frame: frame); registerForDraggedTypes([AgentCard.dragType]) }
    required init?(coder: NSCoder) { fatalError() }
    private func id(_ i: NSDraggingInfo) -> UInt64? { i.draggingPasteboard.string(forType: AgentCard.dragType).flatMap { UInt64($0) } }
    override func draggingEntered(_ s: NSDraggingInfo) -> NSDragOperation { guard let i = id(s), canUngroup(i) else { return [] }; hover = true; return .move }
    override func draggingUpdated(_ s: NSDraggingInfo) -> NSDragOperation { guard let i = id(s), canUngroup(i) else { return [] }; hover = true; return .move }
    override func draggingExited(_ s: NSDraggingInfo?) { hover = false }
    override func performDragOperation(_ s: NSDraggingInfo) -> Bool { hover = false; guard let i = id(s), canUngroup(i) else { return false }; onUngroup?(i); return true }
    override func draw(_ dirtyRect: NSRect) { if hover { DropOutline.draw(.reorder, in: bounds.insetBy(dx: 4, dy: 4), radius: 8) } }
}


/// Today's filter strip (AgentList.tsx): a --bg-segment track, 3 px padding, one 28 px tab per filter that grows with its label
/// (flex-grow 1), 12 px text, the active tab on --bg-segment-active. Same accessibility as a segmented control.
final class FilterTabs: WalkControl {
    var options: [String] { didSet { needsDisplay = true } }
    var selected = 0 { didSet { needsDisplay = true } }
    var onChange: ((Int) -> Void)?
    init(_ options: [String]) {
        self.options = options
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.radioGroup); setAccessibilityLabel("Filter")
    }
    required init?(coder: NSCoder) { fatalError() }
    override func step(_ d: Int) -> Bool { if options.indices.contains(selected + d) { selected += d; onChange?(selected) }; return true }
    override func press() {}
    override var isFlipped: Bool { true }
    override func accessibilityValue() -> Any? { options.indices.contains(selected) ? options[selected] : nil }
    private func font(_ active: Bool) -> NSFont { ThemeFont.sans(12, active ? .medium : .regular) }
    /// Every tab is measured in the active weight, so changing the selection never moves the others; when the column is narrower than the
    /// labels, the tabs shrink in proportion and draw truncated instead of running past the track.
    func rects() -> [NSRect] {
        let inner = NSRect(x: 3, y: 3, width: max(0, bounds.width - 6), height: bounds.height - 6)
        let gaps = 4 * CGFloat(max(0, options.count - 1))
        let natural = options.map { ceil(($0 as NSString).size(withAttributes: [.font: font(true)]).width) + 8 }
        let sum = natural.reduce(0, +), room = max(0, inner.width - gaps)
        let widths = sum <= room ? natural.map { $0 + (room - sum) / CGFloat(max(1, options.count)) } : natural.map { floor($0 * room / max(1, sum)) }
        var x = inner.minX
        return widths.map { w in defer { x += w + 4 }; return NSRect(x: x, y: inner.minY, width: w, height: inner.height) }
    }
    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        needsDisplay = true
    }
    override func draw(_ dirtyRect: NSRect) {
        let track = NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8)
        Theme.dynamic(.bgSegment).setFill(); track.fill()
        let para = NSMutableParagraphStyle(); para.lineBreakMode = .byTruncatingTail; para.alignment = .center
        var truncated = false
        for (i, r) in rects().enumerated() {
            let active = i == selected
            if active { Theme.dynamic(.bgSegmentActive).setFill(); NSBezierPath(roundedRect: r, xRadius: 6, yRadius: 6).fill() }
            let a: [NSAttributedString.Key: Any] = [.font: font(active), .foregroundColor: Theme.dynamic(active ? .textStrong : .textTertiary), .paragraphStyle: para]
            let t = options[i] as NSString, sz = t.size(withAttributes: a)
            let box = r.insetBy(dx: 4, dy: 0)
            if sz.width > box.width { truncated = true }
            t.draw(with: NSRect(x: box.minX, y: r.midY - sz.height / 2, width: box.width, height: sz.height),
                   options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine], attributes: a)
        }
        let tip = truncated ? options.joined(separator: " · ") : nil
        if toolTip != tip { toolTip = tip }
    }
    override func mouseDown(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        if let i = rects().firstIndex(where: { $0.insetBy(dx: -2, dy: 0).contains(p) }), i != selected { selected = i; onChange?(i) }
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}


/// The one collapsible row of a split group in the agent list (today's GroupRow): chevron, a dot for the most urgent member state, the split icon,
/// the first pane's name and "· N panes". A session dropped on it joins the split.
/// The header of a terminal group (PRD terminal-groups): chevron, state dot, folder icon, name, "N members · W waiting". Same 34 pt geometry
/// as `SplitGroupRow`; a click anywhere toggles the group (it has no view of its own to select).
final class TerminalGroupRow: NSView {
    static let height: CGFloat = 34
    let groupID: String, name: String, collapsed: Bool, waiting: Int, units: Int
    private let dot: Theme.Token
    var selected: Bool { didSet { if selected != oldValue { needsDisplay = true } } }
    var onToggle: (() -> Void)?
    var onMenu: ((NSEvent, NSView) -> Void)?
    init(group: TerminalGroup, members: [SessionModel], unitCount: Int, selected: Bool) {
        groupID = group.id; name = group.name; collapsed = group.collapsed; units = unitCount; self.selected = selected
        waiting = members.filter { $0.exited == nil && $0.screen?.permission == true }.count
        let working = members.contains { $0.exited == nil && $0.screen?.working == true }
        dot = waiting > 0 ? .warning : working ? .success : .textFaint
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.button)
        setAccessibilityLabel("Group \(name), \(TerminalGroupLogic.tailText(units: units, waiting: waiting).replacingOccurrences(of: " · ", with: ", ")), \(collapsed ? "collapsed" : "expanded")")
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        if selected { Theme.dynamic(.bgSelected).setFill(); p.fill(); Theme.dynamic(.borderSelected).setStroke(); p.stroke() }
        if let ctx = NSGraphicsContext.current?.cgContext {
            ctx.saveGState(); ctx.translateBy(x: 12 + 5, y: bounds.midY); ctx.rotate(by: collapsed ? 0 : .pi / 2); ctx.translateBy(x: -5, y: -5)
            ThemeIcons.draw(.chevronRight, in: ctx, size: 10, color: Theme.dynamic(.textMuted)); ctx.restoreGState()
            ctx.saveGState(); ctx.translateBy(x: 49, y: bounds.midY - 7); ThemeIcons.draw(.terminalGroup, in: ctx, size: 14, color: Theme.dynamic(.textMuted)); ctx.restoreGState()
        }
        Theme.dynamic(dot).setFill(); NSBezierPath(ovalIn: NSRect(x: 32, y: bounds.midY - 4, width: 8, height: 8)).fill()
        let ps = NSMutableParagraphStyle(); ps.lineBreakMode = .byTruncatingTail
        let tail = "· \(TerminalGroupLogic.tailText(units: units, waiting: waiting))" as NSString, tf = ThemeFont.sans(11)
        let tw = tail.size(withAttributes: [.font: tf]).width
        tail.draw(at: NSPoint(x: bounds.width - 10 - tw, y: bounds.midY - 7), withAttributes: [.font: tf, .foregroundColor: Theme.dynamic(.textMuted)])
        (name as NSString).draw(in: NSRect(x: 69, y: bounds.midY - 8, width: max(0, bounds.width - 69 - 16 - tw), height: 16), withAttributes: [.font: ThemeFont.sans(13, .semibold), .foregroundColor: Theme.dynamic(.text), .paragraphStyle: ps])
    }
    override func mouseDown(with event: NSEvent) { onToggle?() }
    override func rightMouseDown(with event: NSEvent) { onMenu?(event, self) }
    override func accessibilityPerformPress() -> Bool { onToggle?(); return true }
    override func isAccessibilityExpanded() -> Bool { !collapsed }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

final class SplitGroupRow: NSView {
    static let height: CGFloat = 34
    let groupID: String, names: [String], collapsed: Bool
    private let dot: Theme.Token
    var selected: Bool { didSet { if selected != oldValue { needsDisplay = true } } }
    var onToggle: (() -> Void)?, onSelect: (() -> Void)?
    var onDropSession: ((UInt64) -> Void)?
    private var dropOver = false { didSet { if dropOver != oldValue { needsDisplay = true } } }
    #if MUYA_TEST_HOOKS
    func debugDrop(_ on: Bool) { dropOver = on }
    #endif
    init(id: String, members: [SessionModel], collapsed: Bool, selected: Bool) {
        self.groupID = id; self.names = members.map(\.name); self.collapsed = collapsed; self.selected = selected
        let waiting = members.contains { $0.exited == nil && $0.screen?.permission == true }
        let working = members.contains { $0.exited == nil && $0.screen?.working == true }   // background agents count, as on the cards
        dot = waiting ? .warning : working ? .success : .textFaint
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.button)
        setAccessibilityLabel("Split, \(names.count) panes: \(names.joined(separator: ", ")), \(collapsed ? "collapsed" : "expanded")")
        registerForDraggedTypes([AgentCard.dragType])
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let p = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 8, yRadius: 8)
        if selected { Theme.dynamic(.bgSelected).setFill(); p.fill(); Theme.dynamic(.borderSelected).setStroke(); p.stroke() }
        if dropOver { DropOutline.draw(.group, in: bounds, radius: 8) }
        if let ctx = NSGraphicsContext.current?.cgContext {
            ctx.saveGState(); ctx.translateBy(x: 12 + 5, y: bounds.midY); ctx.rotate(by: collapsed ? 0 : .pi / 2); ctx.translateBy(x: -5, y: -5)
            ThemeIcons.draw(.chevronRight, in: ctx, size: 10, color: Theme.dynamic(.textMuted)); ctx.restoreGState()
            ctx.saveGState(); ctx.translateBy(x: 49, y: bounds.midY - 7); ThemeIcons.draw(.splitPane, in: ctx, size: 14, color: Theme.dynamic(.textMuted)); ctx.restoreGState()
        }
        Theme.dynamic(dot).setFill(); NSBezierPath(ovalIn: NSRect(x: 32, y: bounds.midY - 4, width: 8, height: 8)).fill()
        let ps = NSMutableParagraphStyle(); ps.lineBreakMode = .byTruncatingTail
        let tail = "· \(names.count) panes" as NSString, tf = ThemeFont.sans(11)
        let tw = tail.size(withAttributes: [.font: tf]).width
        tail.draw(at: NSPoint(x: bounds.width - 10 - tw, y: bounds.midY - 7), withAttributes: [.font: tf, .foregroundColor: Theme.dynamic(.textMuted)])
        ((names.first ?? "Split") as NSString).draw(in: NSRect(x: 69, y: bounds.midY - 8, width: max(0, bounds.width - 69 - 16 - tw), height: 16), withAttributes: [.font: ThemeFont.sans(13, .semibold), .foregroundColor: Theme.dynamic(.text), .paragraphStyle: ps])
    }
    override func mouseDown(with event: NSEvent) {
        if convert(event.locationInWindow, from: nil).x < 28 { onToggle?() } else { onSelect?() }
    }
    private func id(_ i: NSDraggingInfo) -> UInt64? { i.draggingPasteboard.string(forType: AgentCard.dragType).flatMap { UInt64($0) } }
    override func draggingEntered(_ s: NSDraggingInfo) -> NSDragOperation { dropOver = true; return .move }
    override func draggingUpdated(_ s: NSDraggingInfo) -> NSDragOperation { .move }
    override func draggingExited(_ s: NSDraggingInfo?) { dropOver = false }
    override func performDragOperation(_ s: NSDraggingInfo) -> Bool { dropOver = false; guard let i = id(s) else { return false }; onDropSession?(i); return true }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}
