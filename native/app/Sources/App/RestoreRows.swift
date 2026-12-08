// Drawn like an idle one-line AgentCard so a waiting session reads as part of the same list, not as an error.

import AppKit

final class RestoreRow: NSView {
    let placeholder: RestorePlaceholder
    private let home: String
    private let paused: Bool
    var onClose: (() -> Void)?

    init(_ p: RestorePlaceholder, home: String, paused: Bool) {
        placeholder = p; self.home = home; self.paused = paused
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.row); setAccessibilityLabel("\(p.name), \(stateText)")
        toolTip = paused ? "Waiting for Restore now" : "Muya is starting this session again"
    }
    required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }

    var stateText: String { paused ? "Paused" : placeholder.state == "spawning" ? "Starting…" : "Restoring…" }
    private var closeRect: NSRect { NSRect(x: bounds.width - 28, y: 10, width: 18, height: 18) }

    override func draw(_ dirtyRect: NSRect) {
        let dot = NSBezierPath(ovalIn: NSRect(x: 14, y: 15.5, width: 7, height: 7))
        Theme.dynamic(.textFaint).setStroke(); dot.lineWidth = 1.5; dot.stroke()
        let icon: ThemeIcon = placeholder.kind == "claude" ? .claudeKind : placeholder.kind == "codex" ? .codexKind : .terminalKind
        if let ctx = NSGraphicsContext.current?.cgContext {
            ctx.saveGState(); ctx.translateBy(x: 28, y: 12)
            ThemeIcons.draw(icon, in: ctx, size: 14, color: Theme.dynamic(.textMuted)); ctx.restoreGState()
            ctx.saveGState(); ctx.translateBy(x: closeRect.midX, y: closeRect.midY); ctx.rotate(by: .pi / 4)
            ctx.translateBy(x: -5, y: -5)
            ThemeIcons.draw(.plus, in: ctx, size: 10, color: Theme.dynamic(.textFaint))
            ctx.restoreGState()
        }
        let nf = ThemeFont.sans(13)
        let w = bounds.width - 48 - 36
        let nameW = min((placeholder.name as NSString).size(withAttributes: [.font: nf]).width + 1, w * 0.45)
        let ps = NSMutableParagraphStyle(); ps.lineBreakMode = .byTruncatingTail
        (placeholder.name as NSString).draw(in: NSRect(x: 48, y: 11, width: nameW, height: 16), withAttributes: [.font: nf, .foregroundColor: Theme.dynamic(.textMuted), .paragraphStyle: ps])
        let sf = ThemeFont.sans(12)
        let sw = (stateText as NSString).size(withAttributes: [.font: sf]).width + 1
        (stateText as NSString).draw(at: NSPoint(x: 48 + nameW + 8, y: 12), withAttributes: [.font: sf, .foregroundColor: Theme.dynamic(.textFaint)])
        let px = 48 + nameW + 8 + sw + 8
        let rp = NSMutableParagraphStyle(); rp.lineBreakMode = .byTruncatingHead; rp.alignment = .right
        (placeholder.cwd.abbreviatingHome(home) as NSString).draw(in: NSRect(x: px, y: 12, width: max(0, bounds.width - 32 - px), height: 15),
                                                               withAttributes: [.font: ThemeFont.mono(11), .foregroundColor: Theme.dynamic(.textFaint), .paragraphStyle: rp])
    }

    override func mouseDown(with event: NSEvent) {
        if closeRect.insetBy(dx: -4, dy: -4).contains(convert(event.locationInWindow, from: nil)) { onClose?() }
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}
