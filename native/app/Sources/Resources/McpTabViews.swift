// The frame of the MCP page (docs/prd-mcp-layout.md, docs/prd-mcp-redesign.md): the pending requests, the tab strip and one view per tab.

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
    static let icons: [GlyphIcon] = [.server, .boxes, .activity, .waypoints, .shieldCheck]
    /// Told after every tab change (the page refreshes what that tab shows).
    var onSelect: ((McpTab) -> Void)?

    init(pending: RequestsList, servers: NSView, inventory: NSView, activity: NSView, gateway: NSView, rules: NSView) {
        views = [.servers: servers, .inventory: inventory, .activity: activity, .gateway: gateway, .rules: rules]
        super.init(frame: .zero)
        tabs.setAccessibilityLabel("MCP sections"); tabs.keyboard = true
        tabs.drawIcon = { i, ctx, color in Self.icons[i].draw(in: ctx, size: 14, color: color, stroke: 1.75) }
        tabs.onChange = { [weak self] i in self?.select(McpTab(rawValue: i) ?? .servers) }
        let strip = NSView()
        tabs.translatesAutoresizingMaskIntoConstraints = false
        strip.addSubview(tabs)
        // In a narrow window the tabs share what there is.
        tabs.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        tabs.trailingAnchor.constraint(lessThanOrEqualTo: strip.trailingAnchor, constant: -16).isActive = true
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
        // Focus inside the view that goes away would fall back to the terminal behind the page.
        let old = window?.firstResponder as? NSView, lost = old.map { f in views.contains { $0.key != t && f.isDescendant(of: $0.value) } } ?? false
        for (k, v) in views { v.isHidden = k != t }
        if lost { window?.makeFirstResponder(sequence(first: self as NSView, next: \.superview).first { $0 is PageView }) }
        onSelect?(t)
        McpUI.settleTabOrder(self)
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
