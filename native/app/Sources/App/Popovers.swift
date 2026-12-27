// WP9 — popovers of today's Muya as in-window cards (not NSPopover: no arrow, the card sits under/over its button with a
// 7px gap and the popover surface of the theme: --bg-panel, 1px --border, radius 12, shadow). A transparent catcher over the
// window closes the card on an outside click, Escape closes it too.
import AppKit

final class FlippedDocView: NSView { override var isFlipped: Bool { true } }

final class OverlayPopover: NSView, KeyScope {
    var walksKeys: Bool { true }
    var keyLevel: Int { 1 }
    enum Edge { case belowTrailing, belowLeading, aboveTrailing }
    private let card = ThemedBox(.popover)
    private let content: NSView
    private let width: CGFloat
    /// Opt-in (the Aa popover): the card is capped at the window's content height - 16 and its content scrolls inside it when taller.
    /// Other popovers keep a card that is exactly as tall as its content.
    private let scrolls: Bool
    private let scroll = NSScrollView()
    private let doc = FlippedDocView()
    var onClose: (() -> Void)?
    /// Keeps the owner of the content (section state, debug access) alive as long as the card.
    var owner: AnyObject?
    private(set) var isShown = false
    private var lastAnchor = NSRect.zero
    private var lastEdge = Edge.belowTrailing
    var cardFrame: NSRect { card.frame }
    var scrollView: NSScrollView? { scrolls ? scroll : nil }

    init(content: NSView, width: CGFloat, inset: NSEdgeInsets = NSEdgeInsets(top: 12, left: 16, bottom: 12, right: 16), scrolls: Bool = false) {
        self.content = content; self.width = width; self.scrolls = scrolls
        super.init(frame: .zero)
        card.translatesAutoresizingMaskIntoConstraints = false
        content.translatesAutoresizingMaskIntoConstraints = false
        if scrolls {
            doc.translatesAutoresizingMaskIntoConstraints = false
            doc.addSubview(content)
            scroll.translatesAutoresizingMaskIntoConstraints = false
            scroll.drawsBackground = false; scroll.borderType = .noBorder
            scroll.hasVerticalScroller = true; scroll.autohidesScrollers = true; scroll.scrollerStyle = .overlay
            scroll.documentView = doc
            card.addSubview(scroll)
            NSLayoutConstraint.activate([
                content.topAnchor.constraint(equalTo: doc.topAnchor, constant: inset.top), content.bottomAnchor.constraint(equalTo: doc.bottomAnchor, constant: -inset.bottom),
                content.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: inset.left), content.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -inset.right),
                doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
                doc.widthAnchor.constraint(equalToConstant: width),
                scroll.topAnchor.constraint(equalTo: card.topAnchor), scroll.bottomAnchor.constraint(equalTo: card.bottomAnchor),
                scroll.leadingAnchor.constraint(equalTo: card.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: card.trailingAnchor),
                card.widthAnchor.constraint(equalToConstant: width),
            ])
        } else {
            card.addSubview(content)
            NSLayoutConstraint.activate([
                content.topAnchor.constraint(equalTo: card.topAnchor, constant: inset.top), content.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -inset.bottom),
                content.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: inset.left), content.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -inset.right),
                card.widthAnchor.constraint(equalToConstant: width),
            ])
        }
        card.wantsLayer = true
        card.shadow = NSShadow()
        card.layer?.shadowColor = NSColor.black.cgColor; card.layer?.shadowOpacity = 0.35; card.layer?.shadowRadius = 14; card.layer?.shadowOffset = CGSize(width: 0, height: -6)
        addSubview(card)
        setAccessibilityElement(true); setAccessibilityRole(.group)
    }
    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override func mouseDown(with event: NSEvent) {
        if !card.frame.contains(convert(event.locationInWindow, from: nil)) { close() }
    }
    override func cancelOperation(_ sender: Any?) { close() }
    override var acceptsFirstResponder: Bool { true }

    func show(in window: NSWindow, anchor: NSView, anchorRect: NSRect? = nil, edge: Edge) {
        guard let root = window.contentView, !isShown else { return }
        frame = root.bounds; autoresizingMask = [.width, .height]
        root.addSubview(self)
        lastAnchor = convert(anchorRect ?? anchor.bounds, from: anchor)   // anchor rect in this (flipped) coordinate space
        lastEdge = edge
        place()
        isShown = true
        window.makeFirstResponder(self)
    }

    /// Recomputes the card's height after the content changed (a section opened or closed) and keeps the anchored edge.
    func relayout() { if isShown { place() } }

    /// The window was resized while the card is open: re-clamp a capped card to the new window.
    override func resizeSubviews(withOldSize oldSize: NSSize) {
        super.resizeSubviews(withOldSize: oldSize)
        if scrolls && isShown { place() }
    }

    private func place() {
        var h: CGFloat
        if scrolls {
            doc.layoutSubtreeIfNeeded()
            h = min(doc.fittingSize.height, max(80, bounds.height - 16))
        } else {
            card.translatesAutoresizingMaskIntoConstraints = false
            card.layoutSubtreeIfNeeded()
            h = card.fittingSize.height
        }
        let size = NSSize(width: width, height: h)
        let a = lastAnchor
        var x: CGFloat, y: CGFloat
        switch lastEdge {
        case .belowTrailing: x = a.maxX - size.width; y = a.maxY + 7
        case .belowLeading: x = a.minX; y = a.maxY + 7
        case .aboveTrailing: x = a.maxX - size.width; y = a.minY - 7 - size.height
        }
        x = max(8, min(x, bounds.width - size.width - 8)); y = max(8, y)
        if scrolls { y = min(y, max(8, bounds.height - 8 - size.height)) }
        card.translatesAutoresizingMaskIntoConstraints = true
        card.frame = NSRect(origin: NSPoint(x: x, y: y), size: size)
        if scrolls { scroll.layoutSubtreeIfNeeded() }
    }

    func close() {
        guard isShown else { return }
        isShown = false
        removeFromSuperview()
        onClose?()
    }
}

enum NotificationsPopover {
    /// "NOTIFICATIONS" heading + "No notifications." (the native app has no notification feed yet, like the web mock's empty state).
    static func make() -> OverlayPopover {
        let head = ThemedText.label("Notifications")
        let body = NSTextField(labelWithString: "No notifications.")
        body.font = ThemeFont.sans(13); body.textColor = Theme.dynamic(.textMuted)
        let col = Kit.vstack([head, body], spacing: 14)
        col.setAccessibilityLabel("Notifications. No notifications.")
        return OverlayPopover(content: col, width: 379, inset: NSEdgeInsets(top: 14, left: 16, bottom: 14, right: 16))
    }
}
