// WP2 — the strip above the message box (src/redesign/ProgressStrip.tsx): "● <verb>" in success green, the mono progress line
// ("4m 15s · ↓ 16.9k tokens · thought for 3s") and, on the right, "Update ready" + Restart (the dev mock mode only: the native
// app has no updater yet). Hidden when there is nothing to say.

import AppKit

final class StatusStrip: FillView {
    static let height: CGFloat = 34
    private var heightC: NSLayoutConstraint!
    private var verb = "", progress = "", update = false
    private(set) var storeLocked = false
    private let restart = ThemedButton("Restart")
    let unlock = ThemedButton("Unlock")
    /// Opens the Password Store. The words and the button stand on the right, before the update notice.
    var onUnlock: (() -> Void)? { didSet { unlock.onClick = { [weak self] in self?.onUnlock?() } } }
    private let lockIcon = GlyphView(.lock, size: 14, token: .warningText)
    private static let lockedText = "Password Store locked", unlockWidth: CGFloat = 70
    var onRestart: (() -> Void)? { didSet { restart.onClick = { [weak self] in self?.onRestart?() } } }
    private var sig = ""

    init() {
        super.init(.bgTerminal)
        top = true
        translatesAutoresizingMaskIntoConstraints = false
        heightC = heightAnchor.constraint(equalToConstant: 0); heightC.isActive = true
        isHidden = true
        addSubview(restart); restart.isHidden = true
        addSubview(unlock); unlock.isHidden = true; addSubview(lockIcon); lockIcon.isHidden = true; lockIcon.translatesAutoresizingMaskIntoConstraints = true; unlock.setAccessibilityLabel("Unlock the Password Store")
        setAccessibilityRole(.group); setAccessibilityLabel("Progress")
    }
    required init?(coder: NSCoder) { fatalError() }

    func configure(_ s: SessionModel?, updateReady: Bool, composerOpen: Bool = true, storeLocked: Bool = false) {
        let working = s?.exited == nil && (s?.screen?.busy == true || s?.screen?.activity != nil)
        let shown = StripVisibility.showsProgress(working: working, composerOpen: composerOpen)
        let v = shown ? (s?.screen?.activity ?? "Working…") : ""
        let p = shown ? (s?.progress ?? "") : ""
        let n = "\(v)|\(p)|\(updateReady)|\(storeLocked)"
        guard n != sig else { return }; sig = n
        verb = v; progress = p; update = updateReady; self.storeLocked = storeLocked
        let show = StripVisibility.shows(working: working, updateReady: updateReady, composerOpen: composerOpen, storeLocked: storeLocked)
        heightC.constant = show ? Self.height : 0; isHidden = !show
        restart.isHidden = !updateReady; unlock.isHidden = !storeLocked; lockIcon.isHidden = !storeLocked
        setAccessibilityLabel(storeLocked ? "Progress. \(Self.lockedText)" : "Progress")
        needsLayout = true; needsDisplay = true
    }
    override func layout() {
        super.layout()
        restart.frame = NSRect(x: bounds.width - 16 - 70, y: 4, width: 70, height: 26)
        unlock.frame = NSRect(x: rightEdge - Self.unlockWidth, y: 4, width: Self.unlockWidth, height: 26)
        lockIcon.frame = NSRect(x: unlock.frame.minX - 12 - width(Self.lockedText) - 20, y: bounds.midY - 7, width: 14, height: 14)
    }
    private static let updateText = "Update ready"
    private func width(_ s: String) -> CGFloat { (s as NSString).size(withAttributes: [.font: ThemeFont.sans(12)]).width }
    /// Where the part about the Password Store ends: at the margin, or before the update notice.
    private var rightEdge: CGFloat { bounds.width - 16 - (update ? 70 + 12 + width(Self.updateText) + 20 : 0) }
    override func draw(_ dirtyRect: NSRect) {
        Theme.dynamic(.bgTerminal).setFill(); bounds.fill()
        Theme.dynamic(.borderSubtle).setFill(); NSRect(x: 0, y: 0, width: bounds.width, height: 1).fill()
        let locked: CGFloat = storeLocked ? Self.unlockWidth + 12 + width(Self.lockedText) + 20 : 0
        // The words on the left give way: they are cut before the notices on the right.
        let end = rightEdge - locked - (storeLocked || update ? 16 : 0)
        func cut(_ s: String, at x: CGFloat, _ a: [NSAttributedString.Key: Any]) {
            let h = (s as NSString).size(withAttributes: a).height, p = NSMutableParagraphStyle(); p.lineBreakMode = .byTruncatingTail
            guard end > x else { return }
            (s as NSString).draw(in: NSRect(x: x, y: bounds.midY - h / 2, width: end - x, height: h), withAttributes: a.merging([.paragraphStyle: p]) { $1 })
        }
        var x: CGFloat = 28
        if !verb.isEmpty {
            Theme.dynamic(.success).setFill(); NSBezierPath(ovalIn: NSRect(x: x, y: bounds.midY - 3, width: 6, height: 6)).fill(); x += 14
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(12), .foregroundColor: Theme.dynamic(.successText)]
            cut(verb, at: x, a); x += (verb as NSString).size(withAttributes: a).width + 12
        }
        if !progress.isEmpty {
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.mono(12), .foregroundColor: Theme.dynamic(.textMuted)]
            cut(progress, at: x, a)
        }
        if storeLocked {
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(12), .foregroundColor: Theme.dynamic(.warningText)]
            let s = Self.lockedText as NSString, left = rightEdge - Self.unlockWidth - 12 - s.size(withAttributes: a).width
            s.draw(at: NSPoint(x: left, y: bounds.midY - s.size(withAttributes: a).height / 2), withAttributes: a)
        }
        if update {
            let a: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(12), .foregroundColor: Theme.dynamic(.textMuted)]
            let s = Self.updateText as NSString
            s.draw(at: NSPoint(x: bounds.width - 16 - 70 - 12 - s.size(withAttributes: a).width, y: bounds.midY - s.size(withAttributes: a).height / 2), withAttributes: a)
        }
    }
}
