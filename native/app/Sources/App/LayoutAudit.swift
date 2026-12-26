// Does any text sit on top of other text, or get cut off? The accessibility audit proves every control
// has a NAME; it says nothing about where that name lands on screen. This walks the real view tree of a
// window and measures the text views themselves, so "two labels in the same place" and "this label needs
// more room than it was given" become numbers a script can fail on, instead of something only a human
// eye catches in a screenshot (and only when it happens to look at that window).
//
// What it cannot see: text the app draws itself with NSString.draw (session cards, the terminal chrome).
// Those surfaces are measured by their own verify scripts.

import AppKit

#if MUYA_TEST_HOOKS
enum LayoutAudit {
    struct Item {
        let text: String
        let rect: NSRect      // what is VISIBLE, in window coordinates — for "does this sit on other text"
        let own: NSSize       // the view's own size — for "does the text fit the box it was given"
        let view: NSView
        let wraps: Bool       // a multi-line label: too little HEIGHT is a bug, not a truncation
        let truncates: Bool   // single line, allowed to end in "…"
        let needed: NSSize    // what the text asks for at that width
    }

    /// Every piece of text a window is showing right now, clipped to what is actually visible.
    static func items(_ root: NSView) -> [Item] {
        var out: [Item] = []
        func visible(_ v: NSView) -> Bool { !v.isHidden && v.alphaValue > 0.05 && v.window != nil }
        func walk(_ v: NSView) {
            guard visible(v) else { return }
            if let item = item(of: v) { out.append(item) }
            for s in v.subviews { walk(s) }
        }
        walk(root)
        return out
    }

    private static func item(of v: NSView) -> Item? {
        var text = ""
        var wraps = false, truncates = false
        var needed = NSSize.zero
        switch v {
        case let f as NSTextField:
            text = f.stringValue.isEmpty ? f.attributedStringValue.string : f.stringValue
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            wraps = f.maximumNumberOfLines == 0 || f.maximumNumberOfLines > 1
            truncates = [.byTruncatingTail, .byTruncatingHead, .byTruncatingMiddle].contains(f.lineBreakMode)
            // Measure the text ITSELF the way it is laid out — the attributed value at the width the
            // label really has. (A cell measured with an unbounded box answers a different question.)
            let big = CGFloat.greatestFiniteMagnitude
            let a = f.attributedStringValue
            let w = wraps ? max(1, f.bounds.width) : big
            let r = a.boundingRect(with: NSSize(width: w, height: big), options: [.usesLineFragmentOrigin, .usesFontLeading])
            needed = NSSize(width: ceil(r.width), height: ceil(r.height))
        case let t as NSTextView:
            text = t.string
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            wraps = true
            needed = t.bounds.size   // a text view scrolls; its own size is what it needs
        case let b as NSButton:
            text = b.title
            // The magnifier of a search field has a title of its own that is never drawn.
            guard b.imagePosition != .imageOnly, !(b.superview is NSSearchField), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            truncates = [.byTruncatingTail, .byTruncatingHead, .byTruncatingMiddle].contains(b.lineBreakMode)
            let big = CGFloat.greatestFiniteMagnitude
            needed = b.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: big, height: big)) ?? .zero
        default:
            return nil
        }
        // Only the part that is really on screen: a row scrolled out of a list is not a layout fault.
        var r = v.convert(v.bounds, to: nil)
        var clip: NSView? = v.superview
        while let c = clip {
            if c is NSClipView || c.className.contains("ClipView") { r = r.intersection(c.convert(c.bounds, to: nil)) }
            clip = c.superview
        }
        guard r.width > 1, r.height > 1 else { return nil }
        // `own` is the box the layout gave the label; `r` is only the part on screen. A row scrolled
        // half out of a list is not a layout fault, so "does it fit" is always asked of `own`.
        return Item(text: text, rect: r, own: v.bounds.size, view: v, wraps: wraps, truncates: truncates, needed: needed)
    }

    private static func related(_ a: NSView, _ b: NSView) -> Bool {
        a.isDescendant(of: b) || b.isDescendant(of: a)
    }

    /// The floating card a label lives in, if any. A toast is MEANT to cover the page under it, so
    /// text inside one is only ever compared with other text in the same card.
    private static func floatingHost(_ v: NSView) -> NSView? {
        var cur: NSView? = v
        while let c = cur {
            let n = c.className
            if n.contains("Toast") || n.contains("Popover") || n.contains("Overlay") { return c }
            if c.wantsLayer, (c.layer?.shadowOpacity ?? 0) > 0.01 { return c }
            cur = c.superview
        }
        return nil
    }

    private static func one(_ s: String) -> String {
        let t = s.replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespaces)
        return t.count > 40 ? String(t.prefix(40)) + "…" : t
    }
    /// Where a label lives, as a short path of view classes — enough to find it in the sources.
    private static func place(_ v: NSView) -> String {
        var names: [String] = [v.className]
        var cur = v.superview
        var hops = 0
        while let c = cur, hops < 4 { names.append(c.className); cur = c.superview; hops += 1 }
        return names.joined(separator: "<")
    }
    private static func box(_ r: NSRect) -> String {
        "[\(Int(r.minX)),\(Int(r.minY)) \(Int(r.width))×\(Int(r.height))]"
    }

    /// A pop-up asks for the width of its longest choice; what has to fit is the one it shows.
    private static func needed(_ v: NSView) -> CGFloat {
        guard let s = v as? ThemedSelect else { return v.intrinsicContentSize.width }
        let font: [NSAttributedString.Key: Any] = [.font: ThemeFont.sans(13)]
        return ceil(((s.titleOfSelectedItem ?? "") as NSString).size(withAttributes: font).width) + 40
    }

    /// Buttons and pop-ups that draw their own title, narrower than it: the title runs over the neighbour or is cut.
    private static func drawn(_ v: NSView) -> [String] {
        guard !v.isHidden, v.alphaValue > 0.05 else { return [] }
        var out: [String] = []
        if v is ThemedButton || v is ModalButton || (v as? ThemedSelect)?.plain == false, v.bounds.width > 1, needed(v) > v.bounds.width + (v is ThemedSelect ? 1 : 16) {   // 16 of a button's 24 are air
            let title = (v as? ThemedButton)?.title ?? (v as? ModalButton)?.title ?? (v as? ThemedSelect)?.titleOfSelectedItem ?? ""
            out.append("CLIPPED '\(one(title))' needs \(Int(v.intrinsicContentSize.width))pt of width, has \(Int(v.bounds.width)) in \(place(v))")
        }
        return out + v.subviews.flatMap(drawn)
    }

    /// Labels and controls that reach over the edge of the window, and a sheet higher or wider than the window it hangs on
    /// (420 is the height a sheet keeps on a very low window): on a display of the window's size they are out of reach.
    private static func outside(_ win: NSWindow, _ root: NSView) -> [String] {
        var out: [String] = []
        let edge = root.convert(root.bounds, to: nil).insetBy(dx: -1, dy: -1)
        func walk(_ v: NSView) {
            guard !v.isHidden, v.alphaValue > 0.05 else { return }
            if v is NSControl, !(v is NSScroller), v.bounds.width > 1, v.bounds.height > 1 {
                var r = v.convert(v.bounds, to: nil), clip = v.superview
                while let c = clip {
                    if c is NSClipView { r = r.intersection(c.convert(c.bounds, to: nil)) }
                    clip = c.superview
                }
                if r.width > 1, r.height > 1, !edge.contains(r) { out.append("OUTSIDE '\(one((v as? NSTextField)?.stringValue ?? v.accessibilityLabel() ?? ""))' \(box(r)) of \(box(edge)) in \(place(v))") }
            }
            v.subviews.forEach(walk)
        }
        walk(root)
        if let host = win.sheetParent, win.frame.height > max(420, host.frame.height) + 1 || win.frame.width > host.frame.width + 1 {
            out.append("OUTSIDE sheet \(box(win.frame)) on a window of \(box(host.frame))")
        }
        return out
    }

    /// `text-audit` for one window: a count line, then one line per fault.
    /// overlap = two labels sharing more than a hairline of space; clipped = a wrapping label
    /// that is not tall enough for its own text; cut = a single-line label that has to truncate;
    /// outside = a label or control over the window's edge.
    static func report(_ win: NSWindow, name: String) -> String {
        guard let root = win.contentView else { return "window=\(name) items=0" }
        root.layoutSubtreeIfNeeded()   // measure what is on screen now, not a layout that is still pending
        let all = items(root)
        var overlaps: [String] = [], clipped: [String] = [], cut: [String] = []
        for (i, a) in all.enumerated() {
            for b in all[(i + 1)...] where !related(a.view, b.view) && floatingHost(a.view) === floatingHost(b.view) {
                let r = a.rect.intersection(b.rect)
                // 2pt of slack: neighbouring baselines may share a pixel row without reading as overlap.
                guard r.width > 2, r.height > 2 else { continue }
                overlaps.append("OVERLAP '\(one(a.text))' \(box(a.rect)) in \(place(a.view)) × '\(one(b.text))' \(box(b.rect)) in \(place(b.view)) shared \(Int(r.width))×\(Int(r.height))")
            }
            if a.wraps, a.needed.height > a.own.height + 1, !(a.view is NSTextView) {
                clipped.append("CLIPPED '\(one(a.text))' needs \(Int(a.needed.height))pt of height, has \(Int(a.own.height))")
            }
            if !a.wraps, a.needed.width > a.own.width + 1 {
                let how = a.truncates ? "truncated" : "CLIPPED"
                let line = "\(how) '\(one(a.text))' needs \(Int(a.needed.width))pt of width, has \(Int(a.own.width))"
                if a.truncates { cut.append(line) } else { clipped.append(line) }
            }
        }
        clipped += drawn(root)
        let outside = self.outside(win, root)
        var lines = ["window=\(name) items=\(all.count) overlaps=\(overlaps.count) clipped=\(clipped.count) cut=\(cut.count) outside=\(outside.count)"]
        lines += overlaps + clipped + outside + cut
        return lines.joined(separator: "\n")
    }
}
#endif
