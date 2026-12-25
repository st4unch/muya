// The frame of the MCP page and its two simple tabs (docs/prd-mcp-layout.md): `McpLayoutView` holds the pending requests,
// the tab strip and one view per tab; `McpActivityView` lists the recent gateway calls; `McpGatewayView` groups the gateway
// settings (tool visibility, reply format, model-assisted search) in native setting rows.

import AppKit

@MainActor
final class McpLayoutView: NSView {
    private let tabs = ThemedSegmented(options: McpTab.allCases.map(\.title))
    private let views: [McpTab: NSView]
    private(set) var tab = McpTab.servers
    private var gatewayMode: String?
    private var counts: [McpTab: Int] = [:]
    /// The Gateway tab holds changes that are not saved.
    var unsaved = false { didSet { if unsaved != oldValue { retitle() } } }
    static let icons: [GlyphIcon] = [.server, .boxes, .activity, .waypoints]
    /// Told after every tab change (the page refreshes what that tab shows).
    var onSelect: ((McpTab) -> Void)?

    init(pending: PendingApprovalsView, servers: NSView, inventory: NSView, activity: NSView, gateway: NSView) {
        views = [.servers: servers, .inventory: inventory, .activity: activity, .gateway: gateway]
        super.init(frame: .zero)
        tabs.setAccessibilityLabel("MCP sections"); tabs.keyboard = true
        tabs.drawIcon = { i, ctx, color in Self.icons[i].draw(in: ctx, size: 14, color: color, stroke: 1.75) }
        tabs.onChange = { [weak self] i in self?.select(McpTab(rawValue: i) ?? .servers) }
        let strip = NSView()
        tabs.translatesAutoresizingMaskIntoConstraints = false
        strip.addSubview(tabs)
        NSLayoutConstraint.activate([tabs.leadingAnchor.constraint(equalTo: strip.leadingAnchor, constant: 16), tabs.topAnchor.constraint(equalTo: strip.topAnchor, constant: 10), tabs.bottomAnchor.constraint(equalTo: strip.bottomAnchor, constant: -10)])
        let divider = Kit.divider()
        let top = NSStackView(views: [pending, strip, divider]); top.orientation = .vertical; top.alignment = .leading; top.spacing = 0
        for v in [pending, strip, divider] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: top.widthAnchor).isActive = true }
        top.translatesAutoresizingMaskIntoConstraints = false
        addSubview(top)
        NSLayoutConstraint.activate([top.topAnchor.constraint(equalTo: topAnchor), top.leadingAnchor.constraint(equalTo: leadingAnchor), top.trailingAnchor.constraint(equalTo: trailingAnchor)])
        for (_, v) in views {
            v.translatesAutoresizingMaskIntoConstraints = false
            addSubview(v)
            NSLayoutConstraint.activate([v.topAnchor.constraint(equalTo: top.bottomAnchor), v.leadingAnchor.constraint(equalTo: leadingAnchor), v.trailingAnchor.constraint(equalTo: trailingAnchor), v.bottomAnchor.constraint(equalTo: bottomAnchor)])
        }
        select(.servers)
    }
    required init?(coder: NSCoder) { fatalError() }

    func select(_ t: McpTab) {
        tab = t
        tabs.selected = t.rawValue
        for (k, v) in views { v.isHidden = k != t }
        onSelect?(t)
    }

    /// "Gateway · Compact" once the daemon told the tool mode.
    func setGatewayMode(_ mode: String?) {
        gatewayMode = mode; retitle()
    }
    /// How many rows a tab has without any filter.
    func setCount(_ t: McpTab, _ n: Int?) { if counts[t] != n { counts[t] = n; retitle() } }
    private func retitle() { tabs.options = McpTab.allCases.map { McpTab.title($0, gatewayMode: gatewayMode, count: counts[$0], unsaved: unsaved) } }
    var titles: [String] { tabs.options }

    var gatewayTabTitle: String { tabs.options[McpTab.gateway.rawValue] }
}

/// Column titles over the call table (the same widths as `McpCallRow`).
private final class McpCallHeader: NSView {
    init() {
        super.init(frame: .zero)
        func title(_ s: String, width: CGFloat?) -> NSTextField {
            let l = NSTextField(labelWithString: s); l.font = ThemeFont.sans(11, .semibold); l.textColor = Theme.dynamic(.textMuted)
            l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            if let width { l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalToConstant: width).isActive = true }
            return l
        }
        let c = McpCallRow.columns
        let line = Kit.hstack([title("Time", width: c[0]), title("Session", width: c[1]), title("Result", width: c[2]), title("Via", width: c[3]), title("Tool", width: nil)], spacing: 10)
        line.translatesAutoresizingMaskIntoConstraints = false; addSubview(line)
        NSLayoutConstraint.activate([line.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 14), line.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14), line.centerYAnchor.constraint(equalTo: centerYAnchor), heightAnchor.constraint(equalToConstant: 30)])
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        Theme.dynamic(.bgTableHead).setFill(); bounds.fill()
        Theme.dynamic(.border).setFill(); NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

private final class McpFlipped: NSView { override var isFlipped: Bool { true } }

/// Recent calls through the gateway, newest first, with a local "Errors only" filter. Gateway Audit and Client Audit open from here.
@MainActor
final class McpActivityView: NSView {
    private let card: GatewayCardView
    private let errorsSwitch = ThemedSwitch(isOn: false)
    let scroll = NSScrollView()

    init(card: GatewayCardView, manager: GatewayManager) {
        self.card = card
        super.init(frame: .zero)
        let heading = ThemedText.title("Recent gateway calls")
        let sub = ThemedText.plainHelper("The latest calls agents made through the gateway. A failed call says nothing about whether the server is healthy.")
        let errorsLabel = NSTextField(labelWithString: "Errors only")
        errorsLabel.font = ThemeFont.sans(12); errorsLabel.textColor = Theme.dynamic(.textMuted)
        errorsSwitch.setAccessibilityLabel("Errors only")
        errorsSwitch.onChange = { [weak card] on in card?.errorsOnly = on }
        let refresh = ThemedButton("Refresh", style: .ghost); refresh.onClick = { [weak card] in card?.load() }
        refresh.setAccessibilityLabel("Refresh recent calls")
        let audit = ThemedButton("Audit", style: .ghost); audit.onClick = { [weak manager] in manager?.openAudit() }
        audit.setAccessibilityLabel("Open the gateway audit")
        let hooks = ThemedButton("Client Audit", style: .ghost); hooks.onClick = { [weak manager] in manager?.openHooks() }
        hooks.setAccessibilityLabel("Open the client audit hooks")
        let titles = Kit.vstack([heading, sub], spacing: 2)
        let toolbar = Kit.hstack([titles, errorsLabel, errorsSwitch, refresh, audit, hooks], spacing: 10)
        toolbar.distribution = .fill
        titles.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        heading.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        sub.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        toolbar.translatesAutoresizingMaskIntoConstraints = false
        addSubview(toolbar)

        let header = McpCallHeader()
        let calls = card.callsContent
        let doc = McpFlipped(); calls.translatesAutoresizingMaskIntoConstraints = false; doc.addSubview(calls)
        NSLayoutConstraint.activate([calls.leadingAnchor.constraint(equalTo: doc.leadingAnchor), calls.trailingAnchor.constraint(equalTo: doc.trailingAnchor), calls.topAnchor.constraint(equalTo: doc.topAnchor), calls.bottomAnchor.constraint(equalTo: doc.bottomAnchor)])
        scroll.documentView = doc; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.setAccessibilityLabel("Recent gateway calls")
        doc.translatesAutoresizingMaskIntoConstraints = false
        let clip = NSView(); clip.wantsLayer = true; clip.layer?.cornerRadius = 9; clip.layer?.masksToBounds = true
        for v in [header, scroll] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; clip.addSubview(v) }
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: clip.topAnchor), header.leadingAnchor.constraint(equalTo: clip.leadingAnchor), header.trailingAnchor.constraint(equalTo: clip.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: header.bottomAnchor), scroll.leadingAnchor.constraint(equalTo: clip.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: clip.trailingAnchor), scroll.bottomAnchor.constraint(equalTo: clip.bottomAnchor),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
        ])
        let box = ThemedBox(.rows); box.translatesAutoresizingMaskIntoConstraints = false
        addSubview(box)
        Kit.pin(clip, in: box, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        NSLayoutConstraint.activate([
            toolbar.topAnchor.constraint(equalTo: topAnchor, constant: 14), toolbar.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), toolbar.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            box.topAnchor.constraint(equalTo: toolbar.bottomAnchor, constant: 12), box.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), box.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16), box.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -16),
        ])
        errorsSwitch.isOn = card.errorsOnly
    }
    required init?(coder: NSCoder) { fatalError() }

    var errorsOnly: Bool { errorsSwitch.isOn }
    func setErrorsOnly(_ on: Bool) { errorsSwitch.isOn = on; card.errorsOnly = on }
}

/// Tool visibility, reply format and model-assisted search as setting rows, in the order a person decides them.
@MainActor
final class McpGatewayView: NSView {
    let scroll = NSScrollView()
    private let modelSearch: ModelSearchCard
    private let doc = McpFlipped()

    init(card: GatewayCardView, manager: GatewayManager, modelSearch: ModelSearchCard) {
        self.modelSearch = modelSearch
        super.init(frame: .zero)
        let settings = ModalLayout.rowsBox([card.modeContent, manager.replyFormatContent])
        for v in [settings, modelSearch] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; doc.addSubview(v) }
        doc.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = doc; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.setAccessibilityLabel("Gateway settings")
        scroll.translatesAutoresizingMaskIntoConstraints = false
        addSubview(scroll)
        let maxWidth = settings.widthAnchor.constraint(lessThanOrEqualToConstant: 760)
        let fill = settings.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -16)
        fill.priority = .defaultHigh
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor), scroll.leadingAnchor.constraint(equalTo: leadingAnchor), scroll.trailingAnchor.constraint(equalTo: trailingAnchor), scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            settings.topAnchor.constraint(equalTo: doc.topAnchor, constant: 16), settings.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: 16), maxWidth, fill,
            // The model search card keeps its own 12 pt margin: pull it out so its edge lines up with the rows above.
            modelSearch.topAnchor.constraint(equalTo: settings.bottomAnchor, constant: 10), modelSearch.leadingAnchor.constraint(equalTo: settings.leadingAnchor, constant: -12),
            modelSearch.trailingAnchor.constraint(equalTo: settings.trailingAnchor, constant: 12), modelSearch.bottomAnchor.constraint(equalTo: doc.bottomAnchor, constant: -12),
        ])
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Scrolls the model search card into view (live checks).
    func revealModelSearch() {
        window?.layoutIfNeeded()
        doc.scrollToVisible(modelSearch.frame)
    }
}
