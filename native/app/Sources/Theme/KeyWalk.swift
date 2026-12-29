// Tab in every dialog, card and page. macOS lets Tab stop only at text fields and lists unless the person has turned "Keyboard
// navigation" on in System Settings, which hardly anyone has: in a dialog Tab then seems dead. Muya walks its own controls instead.
// The terminal, the editor and the main window around the pages keep their own Tab.

import AppKit

/// A view that has a walk of its own inside the main window: a page, a card, an overlay. The highest visible one has the keyboard.
protocol KeyScope: NSView {
    var walksKeys: Bool { get }
    var keyLevel: Int { get }
}

/// One of many rows of a list: Tab stops once in the list, the arrows go on inside it.
protocol KeyListRow: NSView {
    var isKeyChoice: Bool { get }
}

/// A persistent control strip outside the page's keyboard scope.
protocol SupplementalKeyArea: NSView {}
protocol SupplementalKeyTarget: NSView {
    func prepareFocus(from responder: NSResponder?)
}

enum KeyWalk {
    /// The window with the terminals. In every other window (sheets, dialogs, Settings) Tab walks the whole window.
    nonisolated(unsafe) static weak var main: NSWindow?
    nonisolated(unsafe) static weak var nativeTabOrigin: NSResponder?

    /// Tab stops at the controls here.
    static func covers(_ v: NSView) -> Bool {
        guard let w = v.window else { return false }
        if w !== main { return true }
        var p = v.superview
        while let s = p { if let s = s as? KeyScope { return s.walksKeys }; p = s.superview }
        return false
    }

    /// Takes Tab, Shift-Tab and Return on a focused button; every other key comes back. nil = used.
    static func handle(_ e: NSEvent) -> NSEvent? {
        guard e.type == .keyDown, let w = e.window, w.attachedSheet == nil,
              e.modifierFlags.intersection([.command, .control, .option]).isEmpty else { return e }
        let back = e.modifierFlags.contains(.shift)
        if e.keyCode == 36, !back, let b = w.firstResponder as? NSButton, b.isEnabled, covers(b) { b.performClick(nil); return nil }
        guard e.keyCode == 48 else { return e }
        if !(w.firstResponder is SupplementalKeyTarget) {
            let field = (w.firstResponder as? NSTextView).flatMap { $0.isFieldEditor ? $0.delegate as? NSView : nil }
            nativeTabOrigin = field ?? w.firstResponder
        }
        let primary = scope(w)
        if primary == nil, w.autorecalculatesKeyViewLoop { return e }
        let strip = w === main && ((primary as? KeyScope)?.keyLevel ?? 0) == 0 ? supplemental(w.contentView) : nil
        guard let root = primary ?? strip, move(in: w, root: root, extra: primary == nil ? nil : strip, back: back) else { return e }
        return nil
    }

    static func scope(_ w: NSWindow) -> NSView? {
        guard let content = w.contentView, !(w is NSSavePanel), !(w is NSColorPanel), !(w is NSFontPanel) else { return nil }
        var best: KeyScope?
        func look(_ v: NSView) {
            if v.isHidden { return }
            if let s = v as? KeyScope, s.keyLevel >= (best?.keyLevel ?? 0) { best = s }
            v.subviews.forEach(look)
        }
        look(content)
        if let best { return best.walksKeys ? best : nil }
        return w === main ? nil : content
    }

    private static func supplemental(_ root: NSView?) -> NSView? {
        guard let root, !root.isHidden else { return nil }
        if root is SupplementalKeyArea { return root }
        for sub in root.subviews { if let found = supplemental(sub) { return found } }
        return nil
    }

    private static func move(in w: NSWindow, root: NSView, extra: NSView?, back: Bool) -> Bool {
        var at = w.firstResponder as? NSView
        if let t = at as? NSTextView {
            if t.hasMarkedText() { return false }
            if t.isFieldEditor { at = t.delegate as? NSView } else if t.isEditable, !(t is TabLeaves) { return false }
        } else if at is NSTextInputClient { return false }   // a terminal
        // Something outside the page or card has the keyboard: its Tab is not ours.
        if let at, at !== root, !at.isDescendant(of: root), extra.map({ at.isDescendant(of: $0) }) != true,
           !(root is SupplementalKeyArea) { return false }
        let stops = self.stops(root, current: at) + (extra.map { self.stops($0, current: at) } ?? [])
        let current = at.flatMap { a in stops.firstIndex { $0 === a } ?? stops.firstIndex { a.isDescendant(of: $0) } }
        // A stop that cannot take the keyboard after all is passed over.
        var i = current
        for _ in stops {
            guard let n = KeyOrder.next(i, count: stops.count, back: back) else { return false }
            (stops[n] as? SupplementalKeyTarget)?.prepareFocus(from: w.firstResponder)
            if stops[n] !== at, w.makeFirstResponder(stops[n]) { stops[n].scrollToVisible(stops[n].bounds.insetBy(dx: 0, dy: -8)); return true }
            i = n
        }
        return false
    }

    static func stops(_ root: NSView, current: NSView? = nil) -> [NSView] {
        var out: [NSView] = []
        func visit(_ v: NSView) {
            if v.isHidden || v.alphaValue == 0 { return }
            if v !== root, isStop(v) { out.append(v) }
            if v !== root, v is NSControl || v is NSTextView { return }
            let subs = v.subviews.filter { !$0.isHidden }
            let rects = subs.map { s in v.isFlipped ? s.frame : NSRect(x: s.frame.minX, y: v.bounds.height - s.frame.maxY, width: s.frame.width, height: s.frame.height) }
            for i in KeyOrder.sorted(rects) { visit(subs[i]) }
        }
        visit(root)
        // One stop for the rows of a list: the one in use, else the chosen one, else the first.
        var lists: [ObjectIdentifier: NSView] = [:]
        for case let r as KeyListRow in out {
            guard let list = r.superview.map(ObjectIdentifier.init) else { continue }
            if r === current || lists[list] == nil || (r.isKeyChoice && lists[list] !== current) { lists[list] = r }
        }
        return out.filter { v in !(v is KeyListRow) || v.superview.flatMap { lists[ObjectIdentifier($0)] } === v }
    }

    private static func isStop(_ v: NSView) -> Bool {
        if v.bounds.isEmpty || v is NSScroller || v is NSImageView || v is KeyScope { return false }
        if let t = v as? NSTextField { return t.isEditable && t.isEnabled }
        if let t = v as? NSTextView { return !t.isFieldEditor && (t.isEditable || t.bounds.height > (t.enclosingScrollView?.contentSize.height ?? .infinity) + 1) }
        if let t = v as? NSTableView { return t.isEnabled && t.numberOfRows > 0 && t.acceptsFirstResponder }
        if let c = v as? NSControl { return c.isEnabled && !c.refusesFirstResponder && c.acceptsFirstResponder }
        return v.acceptsFirstResponder && v.canBecomeKeyView
    }

    /// The next row of the list `row` is in, for the arrows.
    static func neighbour(of row: KeyListRow, by d: Int) -> NSView? {
        guard let rows = row.superview?.subviews.filter({ $0 is KeyListRow && !$0.isHidden }), let i = rows.firstIndex(where: { $0 === row }) else { return nil }
        let flipped = row.superview?.isFlipped ?? true, order = rows.sorted { flipped ? $0.frame.minY < $1.frame.minY : $0.frame.minY > $1.frame.minY }
        guard let at = order.firstIndex(where: { $0 === rows[i] }), order.indices.contains(at + d) else { return nil }
        return order[at + d]
    }
}

/// A text view that gives Tab away (a multi-line field of a dialog).
protocol TabLeaves {}

/// A drawn control that Tab reaches inside a dialog, card or page: focus ring, Space and Return press it, the arrows change a choice.
/// A click does not take the keyboard. Anywhere else it stays the mouse control it was.
class WalkControl: NSControl {
    var ringRadius: CGFloat { 7 }
    /// The arrows on a control with a choice: -1 / +1. true = used.
    func step(_ d: Int) -> Bool { false }
    func press() { _ = accessibilityPerformPress() }

    override var acceptsFirstResponder: Bool { KeyWalk.covers(self) ? isEnabled && !Theme.clicking : super.acceptsFirstResponder }
    override var focusRingMaskBounds: NSRect { bounds }
    override func drawFocusRingMask() { NSBezierPath(roundedRect: bounds, xRadius: ringRadius, yRadius: ringRadius).fill() }
    override func keyDown(with event: NSEvent) {
        guard isEnabled else { super.keyDown(with: event); return }
        switch event.keyCode {
        case 36, 49: press()
        case 123, 126, 124, 125:
            let d = event.keyCode == 123 || event.keyCode == 126 ? -1 : 1
            if step(d) { return }
            if let row = self as? KeyListRow { if let n = KeyWalk.neighbour(of: row, by: d) { window?.makeFirstResponder(n); n.scrollToVisible(n.bounds) }; return }
            super.keyDown(with: event)
        default: super.keyDown(with: event)
        }
    }
}
