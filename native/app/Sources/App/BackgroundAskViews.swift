import AppKit

@MainActor
enum BackgroundAskParts {
    /// A plain text area in the frame of the other fields.
    @MainActor static func textArea(_ t: DialogTextView, label: String, height: CGFloat) -> NSView {
        t.isRichText = false; t.font = ThemeFont.sans(13); t.textColor = Theme.dynamic(.text)
        t.drawsBackground = false; t.insertionPointColor = Theme.dynamic(.text)
        t.isAutomaticQuoteSubstitutionEnabled = false; t.isAutomaticDashSubstitutionEnabled = false
        t.textContainerInset = NSSize(width: 6, height: 8); t.isVerticallyResizable = true; t.autoresizingMask = [.width]
        t.setAccessibilityLabel(label)
        let scroll = NSScrollView(), frame = InputFrame()
        scroll.documentView = t; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder; scroll.scrollerStyle = .overlay
        Kit.pin(scroll, in: frame, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        frame.heightAnchor.constraint(equalToConstant: height).isActive = true
        return frame
    }

    static func text(_ s: String, _ font: NSFont = ThemeFont.sans(12), _ token: Theme.Token = .textMuted) -> NSTextField {
        let t = ThemedText.plainHelper(s)
        t.font = font; t.textColor = Theme.dynamic(token); t.maximumNumberOfLines = 0
        t.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return t
    }

    /// `body` in a frame as tall as the text, up to `limit`; then it scrolls.
    static func box(_ body: String, limit: CGFloat, label: String) -> NSView {
        let t = text(body, ThemeFont.mono(12), .text)
        t.isSelectable = true; t.translatesAutoresizingMaskIntoConstraints = false
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        Kit.pin(t, in: doc, insets: NSEdgeInsets(top: 8, left: 10, bottom: 8, right: 10))
        let scroll = Kit.scroll(doc, label: label)
        scroll.scrollerStyle = .overlay
        let frame = InputFrame()
        Kit.pin(scroll, in: frame, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        let fit = scroll.heightAnchor.constraint(equalTo: doc.heightAnchor); fit.priority = .defaultHigh
        NSLayoutConstraint.activate([doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor), fit, scroll.heightAnchor.constraint(lessThanOrEqualToConstant: limit)])
        return frame
    }

    static func fill(_ views: [NSView], spacing: CGFloat) -> NSStackView {
        let s = Kit.vstack(views, spacing: spacing)
        for v in views { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: s.widthAnchor).isActive = true }
        return s
    }

    static func spacer() -> NSView { let v = NSView(); v.setContentHuggingPriority(.init(1), for: .horizontal); return v }
}
