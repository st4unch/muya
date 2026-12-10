// The "MCP Gateway" card pinned above the server rows on Resources → MCPs (docs/prd-mcp-gateway-card.md §5, §8): a
// Full | Compact switch for `mcpToolMode` and the newest calls through the gateway. One persistent instance owned
// by `ResourcesPage`, updated in place; it never asks the page to render, and it loads only when the page tells
// it to (tab open, Refresh, daemon reconnect), never on a timer.

import AppKit

@MainActor
final class GatewayCardView: NSView {
    private let service: ResourcesService
    private(set) var state = GatewayCardState()
    private var saving = false
    private var seq = 0
    private var errorText: String?
    /// The rows now listed, read back from the labels (live checks).
    private(set) var rowFields: [GatewayRowText] = []

    private let mode = ThemedSegmented(options: ["Full", "Compact"])
    private let appliesLine = GatewayCardView.label(GatewayCardLogic.appliesText)
    private let helper = GatewayCardView.label(GatewayCardLogic.helperText)
    private let errorLine = GatewayCardView.label("", color: Theme.dynamic(.dangerText))
    private let listArea = NSStackView()
    private(set) var listNote = ""

    var currentMode: String { state.mode ?? "full" }
    var helperVisible: Bool { !helper.isHidden }
    var errorShown: String { errorLine.isHidden ? "-" : errorLine.stringValue }
    var switchEnabled: Bool { !saving && state.mode != nil }

    init(service: ResourcesService) {
        self.service = service
        super.init(frame: .zero)
        build()
        refreshUI()
    }
    required init?(coder: NSCoder) { fatalError() }

    private static func label(_ text: String, size: CGFloat = 11, color: NSColor = Theme.dynamic(.textMuted)) -> NSTextField {
        let l = NSTextField(wrappingLabelWithString: text)
        l.font = .systemFont(ofSize: size); l.textColor = color; l.isSelectable = false
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return l
    }

    private func build() {
        let card = ThemedBox(.card)
        let title = NSTextField(labelWithString: "MCP Gateway"); title.font = .systemFont(ofSize: 12, weight: .semibold); title.textColor = Theme.dynamic(.text)
        let heading = NSTextField(labelWithString: "Calls through the gateway"); heading.font = .systemFont(ofSize: 11, weight: .semibold); heading.textColor = Theme.dynamic(.text)
        mode.setAccessibilityLabel("Tool mode")
        mode.onChange = { [weak self] i in self?.pick(GatewayCardLogic.modes[i]) }
        listArea.orientation = .vertical; listArea.alignment = .leading; listArea.spacing = 6
        let s = NSStackView(views: [title, mode, appliesLine, helper, errorLine, heading, listArea]); s.orientation = .vertical; s.alignment = .leading; s.spacing = 6
        s.setCustomSpacing(10, after: errorLine)
        s.translatesAutoresizingMaskIntoConstraints = false; card.addSubview(s)
        for v in [appliesLine, helper, errorLine, listArea] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: s.widthAnchor).isActive = true }
        card.translatesAutoresizingMaskIntoConstraints = false; addSubview(card)
        NSLayoutConstraint.activate([
            s.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 12), s.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -12), s.topAnchor.constraint(equalTo: card.topAnchor, constant: 10), s.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -10),
            card.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12), card.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12), card.topAnchor.constraint(equalTo: topAnchor, constant: 12), card.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -6),
        ])
    }

    // MARK: Loading (the page decides when)

    /// Asks the daemon for the mode and the newest records. A reply to an older request is dropped.
    func load() {
        seq += 1; let mine = seq
        service.gatewayMode { [weak self] r in
            guard let self, mine == self.seq, !self.saving else { return }
            if case let .success(v) = r, let m = GatewayCardLogic.mode(fromPrefs: v) { self.state.mode = m; self.state.modeUnavailable = false }
            else { self.state.mode = nil; self.state.modeUnavailable = true }
            self.refreshUI()
        }
        service.gatewayAudit(limit: GatewayCardLogic.shownRecords) { [weak self] r in
            guard let self, mine == self.seq else { return }
            self.state = self.state.applying(list: r)
            self.refreshUI()
        }
    }

    /// A click on the switch (and the `gw-mode` test hook): the switch waits for the daemon and reverts when the reply
    /// does not carry the requested mode.
    func pick(_ requested: String) {
        guard !saving, state.mode != nil, requested != state.mode else { refreshUI(); return }
        let previous = state.mode
        saving = true; errorText = nil
        state.mode = requested; refreshUI()
        service.setGatewayMode(requested) { [weak self] r in
            guard let self else { return }
            self.saving = false
            if GatewayCardLogic.apply(requested: requested, reply: r) == .saved { self.errorText = nil }
            else { self.state.mode = previous; self.errorText = GatewayCardLogic.saveErrorText }
            self.refreshUI()
        }
    }

    // MARK: Rendering (in place: only this view's own subviews change)

    private func refreshUI() {
        mode.selected = currentMode == "compact" ? 1 : 0
        mode.alphaValue = switchEnabled ? 1 : 0.5
        helper.isHidden = currentMode != "compact"
        let message = state.modeUnavailable ? GatewayCardLogic.modeUnavailableText : errorText
        errorLine.stringValue = message ?? ""; errorLine.isHidden = message == nil
        listArea.arrangedSubviews.forEach { listArea.removeArrangedSubview($0); $0.removeFromSuperview() }
        rowFields = []
        switch state.list {
        case nil: addNote("Loading…")
        case .unavailable?: addNote(GatewayCardLogic.unavailableText)
        case let .records(recs)?:
            if recs.isEmpty { addNote(GatewayCardLogic.emptyText) } else { listNote = ""; for r in recs { addRow(GatewayCardLogic.format(r, timeZone: .current)) } }
        }
    }

    private func addNote(_ text: String) {
        listNote = text
        let l = GatewayCardView.label(text); listArea.addArrangedSubview(l)
        l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalTo: listArea.widthAnchor).isActive = true
    }

    private func addRow(_ t: GatewayRowText) {
        func field(_ s: String, color: NSColor = Theme.dynamic(.text)) -> NSTextField {
            let l = NSTextField(labelWithString: s); l.font = .monospacedSystemFont(ofSize: 11, weight: .regular); l.textColor = color
            l.lineBreakMode = .byTruncatingTail; l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); return l
        }
        let time = field(t.time, color: Theme.dynamic(.textMuted)), outcome = field(t.outcome)
        let session = field(t.session, color: Theme.dynamic(.textMuted)), via = field(t.via), tool = field(t.tool)
        let top = NSStackView(views: [time, outcome]); top.orientation = .horizontal; top.spacing = 8
        let bottom = NSStackView(views: [session, via, tool]); bottom.orientation = .horizontal; bottom.spacing = 6
        let row = NSStackView(views: [top, bottom]); row.orientation = .vertical; row.alignment = .leading; row.spacing = 1
        row.setAccessibilityLabel("\(t.time) \(t.outcome) \(t.via) \(t.tool)")
        listArea.addArrangedSubview(row)
        rowFields.append(GatewayRowText(time: time.stringValue, session: session.stringValue, via: via.stringValue, tool: tool.stringValue, outcome: outcome.stringValue))
    }
}
