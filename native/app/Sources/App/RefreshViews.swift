// The two places that show a possible update (docs/prd-session-refresh.md §6): a small sign on the tab's row, and one line above the list
// that acts on all of them.

import AppKit

final class RefreshMark: NSView {
    private let icon: ThemeIcon, color: NSColor
    init(_ r: RefreshRow) {
        icon = r.state == .waiting ? .clock : .update
        color = Theme.dynamic(r.state == .failed ? .dangerText : r.state == .working ? .successText : r.state == .waiting ? .textMuted : .warningText)
        super.init(frame: .zero)
        toolTip = RefreshLogic.tooltip(r)
        setAccessibilityElement(true); setAccessibilityRole(.button); setAccessibilityLabel(RefreshLogic.mark(r))
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.translateBy(x: 2, y: 2)
        ThemeIcons.draw(icon, in: ctx, size: 14, color: color)
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

final class RefreshBarView: NSView {
    private(set) var shown: RefreshBar?
    let button = ThemedButton("")
    var onPress: (() -> Void)?
    var onHide: (() -> Void)?
    private var closeRect: NSRect { shown?.tone == .ready ? NSRect(x: bounds.width - 24, y: 8, width: 18, height: 18) : .zero }

    init() {
        super.init(frame: .zero)
        isHidden = true
        addSubview(button)
        button.onClick = { [weak self] in self?.onPress?() }
        setAccessibilityElement(true); setAccessibilityRole(.group)
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }

    /// True when the line came or went.
    @discardableResult func show(_ b: RefreshBar?) -> Bool {
        guard b != shown else { return false }
        let was = isHidden
        shown = b; isHidden = b == nil
        button.isHidden = b?.button == nil
        button.title = b?.buttonTitle ?? ""
        button.setAccessibilityLabel(button.title)
        setAccessibilityLabel(b?.text ?? "")
        needsLayout = true; needsDisplay = true
        return was != isHidden
    }
    override func layout() {
        super.layout()
        let w = button.intrinsicContentSize.width
        button.frame = NSRect(x: bounds.width - (closeRect == .zero ? 5 : 27) - w, y: 4, width: w, height: 26)
    }
    override func draw(_ dirtyRect: NSRect) {
        guard let b = shown, let ctx = NSGraphicsContext.current?.cgContext else { return }
        let failed = b.tone == .failed
        Theme.dynamic(failed ? .dangerPillBg : b.tone == .ready ? .warningBg : .bgControl).setFill()
        NSBezierPath(roundedRect: bounds, xRadius: 8, yRadius: 8).fill()
        let color = Theme.dynamic(failed ? .dangerText : b.tone == .ready ? .warningText : .textMuted)
        func icon(_ i: ThemeIcon, _ x: CGFloat, _ y: CGFloat, turned: Bool = false, _ size: CGFloat, _ c: NSColor) {
            ctx.saveGState(); ctx.translateBy(x: x, y: y)
            if turned { ctx.rotate(by: .pi / 4) }
            ctx.translateBy(x: -size / 2, y: -size / 2)
            ThemeIcons.draw(i, in: ctx, size: size, color: c); ctx.restoreGState()
        }
        icon(b.tone == .busy ? .clock : .update, 17, 17, 14, color)
        if closeRect != .zero { icon(.plus, closeRect.midX, closeRect.midY, turned: true, 10, Theme.dynamic(.textFaint)) }
        let ps = NSMutableParagraphStyle(); ps.lineBreakMode = .byTruncatingTail
        let right = button.isHidden ? bounds.width - 8 : button.frame.minX - 6
        (b.text as NSString).draw(in: NSRect(x: 30, y: 9, width: max(0, right - 30), height: 16), withAttributes: [.font: ThemeFont.sans(12, .semibold), .foregroundColor: Theme.dynamic(.text), .paragraphStyle: ps])
    }
    override func mouseDown(with event: NSEvent) { if closeRect.contains(convert(event.locationInWindow, from: nil)) { onHide?() } }
    override func resetCursorRects() { if closeRect != .zero { addCursorRect(closeRect, cursor: .pointingHand) } }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}
