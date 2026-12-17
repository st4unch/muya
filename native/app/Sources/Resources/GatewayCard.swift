// What the gateway tells the MCP page about itself (docs/prd-mcp-gateway-card.md §5, §8; docs/prd-mcp-layout.md): the
// Full | Compact tool mode and the newest calls through the gateway. One persistent instance owned by `ResourcesPage`.
// It is not drawn itself: it hands out two views, `modeContent` (the Gateway tab's Tool visibility row with its
// permission warning) and `callsContent` (the Activity tab's call table), and updates both in place. It loads only
// when the page tells it to (tab open, Refresh, daemon reconnect), never on a timer.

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
    /// Tells the page the mode or the call list changed (the Gateway tab shows the mode).
    var onChange: (() -> Void)?
    /// A local filter over the loaded calls; it never asks the daemon again.
    var errorsOnly = false { didSet { if oldValue != errorsOnly { refreshUI() } } }

    private let mode = ThemedSegmented(options: ["Full", "Compact"])
    private let appliesLine = GatewayCardView.note(GatewayCardLogic.appliesText)
    private let helper = GatewayCardView.note(GatewayCardLogic.helperText, color: Theme.dynamic(.warningText))
    private let errorLine = GatewayCardView.note("", color: Theme.dynamic(.dangerText))
    private(set) var modeContent: NSView = NSView()
    /// The call rows, one `McpCallRow` each, plus a note while there is nothing to show.
    let callsContent = NSStackView()
    private(set) var listNote = ""

    var currentMode: String { state.mode ?? "full" }
    /// The mode once the daemon has answered; nil while unknown.
    var knownMode: String? { state.mode }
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

    private static func note(_ text: String, color: NSColor = Theme.dynamic(.textFaint)) -> NSTextField {
        let l = ThemedText.helper("")
        l.textColor = color
        l.stringValue = text
        l.isSelectable = false
        l.maximumNumberOfLines = 0
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return l
    }

    private func build() {
        mode.setAccessibilityLabel("Tool mode")
        mode.onChange = { [weak self] i in self?.pick(GatewayCardLogic.modes[i]) }
        let row = ModalLayout.settingRow(title: "Tool visibility", helper: "Choose how many Muya tools agents see directly in a session.", control: mode)
        let stack = Kit.vstack([row, helper, appliesLine, errorLine], spacing: 8)
        for v in [row, helper, appliesLine, errorLine] { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
        modeContent = stack
        callsContent.orientation = .vertical; callsContent.alignment = .leading; callsContent.spacing = 0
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
        service.gatewayAudit(limit: McpPageLogic.activityRecords) { [weak self] r in
            guard let self, mine == self.seq else { return }
            self.state = self.state.applying(list: r, limit: McpPageLogic.activityRecords)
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
        // The permission warning stays visible before a person picks Compact, not only after.
        helper.isHidden = false
        let message = state.modeUnavailable ? GatewayCardLogic.modeUnavailableText : errorText
        errorLine.stringValue = message ?? ""; errorLine.isHidden = message == nil
        callsContent.arrangedSubviews.forEach { callsContent.removeArrangedSubview($0); $0.removeFromSuperview() }
        rowFields = []
        switch state.list {
        case nil: addNote("Loading…")
        case .unavailable?: addNote(GatewayCardLogic.unavailableText)
        case let .records(recs)?:
            let shown = errorsOnly ? recs.filter { McpPageLogic.isFailure(outcome: $0.outcome) } : recs
            if recs.isEmpty { addNote(GatewayCardLogic.emptyText) }
            else if shown.isEmpty { addNote("No failed calls among the latest \(recs.count).") }
            else {
                listNote = ""
                for (i, r) in shown.enumerated() { addRow(GatewayCardLogic.format(r, timeZone: .current), failed: McpPageLogic.isFailure(outcome: r.outcome), last: i == shown.count - 1) }
            }
        }
        onChange?()
    }

    private func addNote(_ text: String) {
        listNote = text
        let l = GatewayCardView.note(text, color: Theme.dynamic(.textMuted))
        let pad = NSView(); l.translatesAutoresizingMaskIntoConstraints = false; pad.addSubview(l)
        NSLayoutConstraint.activate([l.leadingAnchor.constraint(equalTo: pad.leadingAnchor, constant: 14), l.trailingAnchor.constraint(equalTo: pad.trailingAnchor, constant: -14), l.topAnchor.constraint(equalTo: pad.topAnchor, constant: 12), l.bottomAnchor.constraint(equalTo: pad.bottomAnchor, constant: -12)])
        callsContent.addArrangedSubview(pad)
        pad.translatesAutoresizingMaskIntoConstraints = false; pad.widthAnchor.constraint(equalTo: callsContent.widthAnchor).isActive = true
    }

    private func addRow(_ t: GatewayRowText, failed: Bool, last: Bool) {
        let row = McpCallRow(t, failed: failed, last: last)
        callsContent.addArrangedSubview(row)
        row.translatesAutoresizingMaskIntoConstraints = false; row.widthAnchor.constraint(equalTo: callsContent.widthAnchor).isActive = true
        rowFields.append(row.fields)
    }
}

/// One recorded call: time, session, result, how it was called and the tool, in fixed columns so rows line up.
final class McpCallRow: NSView {
    static let columns: [CGFloat] = [104, 88, 150, 96]
    let fields: GatewayRowText
    private let last: Bool

    init(_ t: GatewayRowText, failed: Bool, last: Bool) {
        fields = t; self.last = last
        super.init(frame: .zero)
        func field(_ s: String, mono: Bool, color: NSColor, width: CGFloat?) -> NSTextField {
            let l = NSTextField(labelWithString: s); l.font = mono ? ThemeFont.mono(11) : ThemeFont.sans(12); l.textColor = color
            l.lineBreakMode = .byTruncatingTail; l.toolTip = s
            l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            if let width { l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalToConstant: width).isActive = true }
            return l
        }
        let result = field(t.outcome, mono: false, color: Theme.dynamic(failed ? .dangerText : .successText), width: Self.columns[2])
        let views = [field(t.time, mono: true, color: Theme.dynamic(.textMuted), width: Self.columns[0]),
                     field(t.session, mono: true, color: Theme.dynamic(.textMuted), width: Self.columns[1]),
                     result,
                     field(t.via, mono: true, color: Theme.dynamic(.textMuted), width: Self.columns[3]),
                     field(t.tool, mono: true, color: Theme.dynamic(.text), width: nil)]
        let s = Kit.hstack(views, spacing: 10)
        s.translatesAutoresizingMaskIntoConstraints = false; addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14), s.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14), s.centerYAnchor.constraint(equalTo: centerYAnchor), heightAnchor.constraint(equalToConstant: 34)])
        setAccessibilityElement(true); setAccessibilityRole(.row)
        setAccessibilityLabel("\(t.time) \(t.outcome) \(t.via) \(t.tool)")
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        guard !last else { return }
        Theme.dynamic(.borderSubtle).setFill()
        NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}
