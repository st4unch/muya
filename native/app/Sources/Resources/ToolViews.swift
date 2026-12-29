import AppKit

/// A short label with a tone ("Ask every time", "Disabled", "Invalid"). Words, never colour alone.
final class ToolBadge: NSView {
    private let text: String
    private let tone: McpTone
    init(_ text: String, tone: McpTone) {
        self.text = text; self.tone = tone
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        setAccessibilityElement(true); setAccessibilityRole(.staticText); setAccessibilityLabel(text)
    }
    required init?(coder: NSCoder) { fatalError() }
    private var attributes: [NSAttributedString.Key: Any] { [.font: ThemeFont.sans(11, .semibold), .foregroundColor: tone.color] }
    override var intrinsicContentSize: NSSize {
        let w = (text as NSString).size(withAttributes: attributes).width
        return NSSize(width: ceil(w) + 14, height: 18)
    }
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 5, yRadius: 5)
        tone.color.withAlphaComponent(0.14).setFill(); path.fill()
        tone.color.withAlphaComponent(0.4).setStroke(); path.lineWidth = 1; path.stroke()
        let size = (text as NSString).size(withAttributes: attributes)
        (text as NSString).draw(at: NSPoint(x: 7, y: (bounds.height - size.height) / 2), withAttributes: attributes)
    }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

/// A framed, scrollable text area (--bg-input look) for text that is long: an input schema, an arguments preview, a result.
enum ToolTextBox {
    @MainActor
    static func make(text: String, mono: Bool, height: CGFloat, editable: Bool, label: String) -> (box: InputFrame, view: NSTextView) {
        let tv = NSTextView()
        tv.isRichText = false; tv.drawsBackground = false
        tv.font = mono ? ThemeFont.mono(12) : ThemeFont.sans(13)
        tv.textColor = Theme.dynamic(.text); tv.insertionPointColor = Theme.dynamic(.text)
        tv.isEditable = editable; tv.isSelectable = true
        tv.textContainerInset = NSSize(width: 6, height: 6)
        tv.isVerticallyResizable = true; tv.isHorizontallyResizable = false
        tv.autoresizingMask = [.width]
        tv.textContainer?.widthTracksTextView = true
        tv.isAutomaticQuoteSubstitutionEnabled = false; tv.isAutomaticDashSubstitutionEnabled = false; tv.isAutomaticTextReplacementEnabled = false
        tv.string = text
        tv.setAccessibilityLabel(label)
        let scroll = NSScrollView()
        scroll.documentView = tv; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder
        scroll.scrollerStyle = .overlay
        let box = InputFrame()
        box.translatesAutoresizingMaskIntoConstraints = false
        scroll.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(scroll)
        NSLayoutConstraint.activate([scroll.topAnchor.constraint(equalTo: box.topAnchor, constant: 1), scroll.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -1),
                                     scroll.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 1), scroll.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -1),
                                     box.heightAnchor.constraint(equalToConstant: height)])
        return (box, tv)
    }
}

/// A wrapping label that follows its own width at any line limit (the 2-line description of a tool row).
final class FittingLabel: NSTextField {
    override func layout() {
        if bounds.width > 1, abs(preferredMaxLayoutWidth - bounds.width) > 0.5 {
            preferredMaxLayoutWidth = bounds.width
            invalidateIntrinsicContentSize()
        }
        super.layout()
    }
}
