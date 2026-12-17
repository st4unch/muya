// One row of the MCP page's server list (48 pt): icon and name, who manages it, how it connects, its reported
// status (a dot AND words, never colour alone) and the Enabled switch where Muya may offer one. Drawn with Theme tokens.

import AppKit

enum McpColumns {
    static let managed: CGFloat = 112
    static let connection: CGFloat = 92
    static let status: CGFloat = 150
    static let enabled: CGFloat = 64
    static let gap: CGFloat = 12
    static let inset: CGFloat = 16
}

extension McpTone {
    var color: NSColor {
        switch self {
        case .ok: return Theme.dynamic(.successText)
        case .warn: return Theme.dynamic(.warningText)
        case .danger: return Theme.dynamic(.dangerText)
        case .neutral: return Theme.dynamic(.textMuted)
        case .muted: return Theme.dynamic(.textFaint)
        }
    }
}

/// A small filled circle in a tone's colour; it follows the appearance.
final class McpStatusDot: NSView {
    var tone: McpTone { didSet { needsDisplay = true } }
    init(_ tone: McpTone) {
        self.tone = tone
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        widthAnchor.constraint(equalToConstant: 8).isActive = true
        heightAnchor.constraint(equalToConstant: 8).isActive = true
    }
    required init?(coder: NSCoder) { fatalError() }
    override func draw(_ dirtyRect: NSRect) { tone.color.setFill(); NSBezierPath(ovalIn: bounds).fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    override func isAccessibilityElement() -> Bool { false }
}

/// The rounded square that carries a server's icon.
final class McpIconTile: NSView {
    private let image = NSImageView()
    init(size: CGFloat = 28) {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        widthAnchor.constraint(equalToConstant: size).isActive = true
        heightAnchor.constraint(equalToConstant: size).isActive = true
        image.translatesAutoresizingMaskIntoConstraints = false
        addSubview(image)
        NSLayoutConstraint.activate([image.centerXAnchor.constraint(equalTo: centerXAnchor), image.centerYAnchor.constraint(equalTo: centerYAnchor),
                                     image.widthAnchor.constraint(equalToConstant: size * 0.57), image.heightAnchor.constraint(equalToConstant: size * 0.57)])
        redraw()
    }
    required init?(coder: NSCoder) { fatalError() }
    private func redraw() { image.image = ThemeIcons.image(.mcpRail, size: 16, color: Theme.dynamic(.textSecondary)) }
    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 7, yRadius: 7)
        Theme.dynamic(.bgControl).setFill(); path.fill()
        Theme.dynamic(.border).setStroke(); path.lineWidth = 1; path.stroke()
    }
    override func viewDidChangeEffectiveAppearance() { redraw(); needsDisplay = true }
    override func isAccessibilityElement() -> Bool { false }
}

final class McpServerRow: NSView {
    let model: McpRow
    var selected = false { didSet { if oldValue != selected { needsDisplay = true; refreshAccessibility() } } }
    var onSelect: (() -> Void)?
    let toggle: ThemedSwitch?
    private let statusLabel: NSTextField

    init(_ row: McpRow, onToggle: @escaping (McpRow, Bool, ThemedSwitch) -> Void) {
        model = row
        func label(_ s: String, size: CGFloat, weight: NSFont.Weight = .regular, color: NSColor, width: CGFloat? = nil) -> NSTextField {
            let l = NSTextField(labelWithString: s)
            l.font = ThemeFont.sans(size, weight); l.textColor = color; l.lineBreakMode = .byTruncatingTail; l.toolTip = s
            l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            if let width { l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalToConstant: width).isActive = true }
            return l
        }
        let name = label(row.name, size: 13, weight: .semibold, color: Theme.dynamic(.text))
        name.toolTip = row.scopePath.isEmpty ? row.name : "\(row.name)\n\(row.scopePath)"
        var nameViews: [NSView] = [name]
        if row.scope != "Muya", row.scope != "User" {
            // A project server shows the project beside its name, so two servers of one name in two roots are told apart.
            let project = label(row.scope, size: 11, color: Theme.dynamic(.textFaint)); project.toolTip = row.scopePath
            project.setContentCompressionResistancePriority(NSLayoutConstraint.Priority(240), for: .horizontal)
            nameViews.append(project)
        }
        let nameStack = Kit.hstack(nameViews, spacing: 8)
        let identity = Kit.hstack([McpIconTile(), nameStack], spacing: 12)
        let status = label(row.status.text, size: 12, color: row.status.tone == .muted ? Theme.dynamic(.textMuted) : row.status.tone.color)
        statusLabel = status
        status.setAccessibilityLabel("Status: \(row.status.text)")
        let dot = McpStatusDot(row.status.tone)
        let statusCell = Kit.hstack([dot, status], spacing: 7)
        statusCell.translatesAutoresizingMaskIntoConstraints = false
        statusCell.widthAnchor.constraint(equalToConstant: McpColumns.status).isActive = true
        let enabledCell = NSView(); enabledCell.translatesAutoresizingMaskIntoConstraints = false
        enabledCell.widthAnchor.constraint(equalToConstant: McpColumns.enabled).isActive = true
        var sw: ThemedSwitch?
        if row.switchState.offered {
            let t = ThemedSwitch(isOn: row.switchState.isOn)
            t.setAccessibilityLabel("Enable \(row.name)")
            t.translatesAutoresizingMaskIntoConstraints = false
            enabledCell.addSubview(t)
            NSLayoutConstraint.activate([t.centerYAnchor.constraint(equalTo: enabledCell.centerYAnchor), t.leadingAnchor.constraint(equalTo: enabledCell.leadingAnchor)])
            sw = t
        } else {
            let dash = label("—", size: 12, color: Theme.dynamic(.textFaint))
            dash.setAccessibilityLabel("Not switchable here")
            dash.translatesAutoresizingMaskIntoConstraints = false
            enabledCell.addSubview(dash)
            NSLayoutConstraint.activate([dash.centerYAnchor.constraint(equalTo: enabledCell.centerYAnchor), dash.leadingAnchor.constraint(equalTo: enabledCell.leadingAnchor)])
        }
        toggle = sw
        let cells: [NSView] = [identity, label(row.owner, size: 13, color: Theme.dynamic(.text), width: McpColumns.managed),
                               label(row.connection, size: 12, color: Theme.dynamic(.textMuted), width: McpColumns.connection), statusCell, enabledCell]
        let line = Kit.hstack(cells, spacing: McpColumns.gap)
        // The name column takes whatever the fixed columns leave, so every row's columns line up with the header's.
        line.distribution = .fill
        identity.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        nameStack.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        super.init(frame: .zero)
        line.translatesAutoresizingMaskIntoConstraints = false
        addSubview(line)
        NSLayoutConstraint.activate([
            line.leadingAnchor.constraint(equalTo: leadingAnchor, constant: McpColumns.inset), line.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -McpColumns.inset),
            line.centerYAnchor.constraint(equalTo: centerYAnchor), heightAnchor.constraint(equalToConstant: McpPageLogic.rowHeight),
        ])
        sw?.onChange = { [weak self, weak sw] on in
            guard let self, let sw else { return }
            onToggle(self.model, on, sw)
        }
        if row.pending { alphaValue = 0.6 }
        setAccessibilityElement(true); setAccessibilityRole(.row)
        refreshAccessibility()
    }
    required init?(coder: NSCoder) { fatalError() }

    private func refreshAccessibility() {
        let on = model.switchState.offered ? (model.switchState.isOn ? ", enabled" : ", disabled") : ""
        setAccessibilityLabel("\(model.name), managed by \(model.owner), \(model.connection), status \(model.status.text)\(on)")
        setAccessibilitySelected(selected)
    }

    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        if selected {
            Theme.dynamic(.bgSelected).setFill(); bounds.fill()
            Theme.dynamic(.accent).setFill(); NSRect(x: 0, y: 0, width: 2, height: bounds.height).fill()
        }
        Theme.dynamic(.borderSubtle).setFill()
        NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
    override func mouseDown(with event: NSEvent) { onSelect?() }
    override func accessibilityPerformPress() -> Bool { onSelect?(); return true }
}

/// The column titles above the list.
final class McpListHeader: NSView {
    init() {
        super.init(frame: .zero)
        func title(_ s: String, width: CGFloat?) -> NSTextField {
            let l = NSTextField(labelWithString: s)
            l.font = ThemeFont.sans(11, .semibold); l.textColor = Theme.dynamic(.textMuted)
            l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            if let width { l.translatesAutoresizingMaskIntoConstraints = false; l.widthAnchor.constraint(equalToConstant: width).isActive = true }
            return l
        }
        // The first title lines up with the name, after the 28 pt icon and its 12 pt gap.
        let first = title("Server", width: nil)
        let lead = NSView(); lead.translatesAutoresizingMaskIntoConstraints = false; lead.widthAnchor.constraint(equalToConstant: 28).isActive = true
        let identity = Kit.hstack([lead, first], spacing: 12)
        let line = Kit.hstack([identity, title("Managed by", width: McpColumns.managed), title("Connection", width: McpColumns.connection),
                               title("Status", width: McpColumns.status), title("Enabled", width: McpColumns.enabled)], spacing: McpColumns.gap)
        line.distribution = .fill
        identity.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        first.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        line.translatesAutoresizingMaskIntoConstraints = false; addSubview(line)
        NSLayoutConstraint.activate([line.leadingAnchor.constraint(equalTo: leadingAnchor, constant: McpColumns.inset), line.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -McpColumns.inset),
                                     line.centerYAnchor.constraint(equalTo: centerYAnchor), heightAnchor.constraint(equalToConstant: 30)])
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

/// The document view of the list: it takes the keyboard (arrows, Return, Escape) and hands each key to its owner.
final class McpListDocument: NSView {
    enum Key { case up, down, enter, escape }
    var onKey: ((Key) -> Bool)?
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 125: if onKey?(.down) == true { return }
        case 126: if onKey?(.up) == true { return }
        case 36, 76: if onKey?(.enter) == true { return }
        case 53: interpretKeyEvents([event]); return
        default: break
        }
        super.keyDown(with: event)
    }
    /// Escape closes the inspector when one is open; otherwise it goes on up to the page (which closes itself).
    override func cancelOperation(_ sender: Any?) {
        if onKey?(.escape) == true { return }
        nextResponder?.tryToPerform(#selector(NSResponder.cancelOperation(_:)), with: sender)
    }
    override func drawFocusRingMask() { }
    override var focusRingMaskBounds: NSRect { .zero }
}
