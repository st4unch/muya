// The order Tab goes over a dialog (Sources/Logic/KeyOrder.swift) and what it stops at (Sources/Theme/KeyWalk.swift).

import AppKit

func runKeyWalkTests() {
    test("tab: rows from the top, inside a row from the left") {
        let r = [CGRect(x: 200, y: 52, width: 80, height: 24), CGRect(x: 0, y: 100, width: 300, height: 30), CGRect(x: 0, y: 50, width: 90, height: 30)]
        check(KeyOrder.sorted(r) == [2, 0, 1], "\(KeyOrder.sorted(r))")
    }
    test("tab: the left one of two columns comes first, whatever starts higher") {
        let r = [CGRect(x: 300, y: 0, width: 200, height: 400), CGRect(x: 0, y: 10, width: 200, height: 300)]
        check(KeyOrder.sorted(r) == [1, 0], "\(KeyOrder.sorted(r))")
    }
    test("tab: goes round at both ends") {
        check(KeyOrder.next(2, count: 3, back: false) == 0, "round")
        check(KeyOrder.next(0, count: 3, back: true) == 2, "round")
        check(KeyOrder.next(nil, count: 3, back: false) == 0, "round")
        check(KeyOrder.next(nil, count: 0, back: false) == nil, "round")
    }
    test("tab: a dialog's drawn controls are stops, a disabled or hidden one is not") {
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300), styleMask: [.titled], backing: .buffered, defer: true)
        w.isReleasedWhenClosed = false
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 400, height: 300)); w.contentView = root
        let field = NSTextField(frame: NSRect(x: 10, y: 250, width: 200, height: 24)), sw = ThemedSwitch(isOn: false), seg = ThemedSegmented(options: ["A", "B"])
        let cancel = ThemedButton("Cancel"), save = ThemedButton("Save", style: .primary), off = ThemedButton("Off"), gone = ThemedButton("Gone")
        sw.frame = NSRect(x: 10, y: 200, width: 32, height: 18); seg.frame = NSRect(x: 10, y: 150, width: 200, height: 36)
        cancel.frame = NSRect(x: 200, y: 10, width: 80, height: 32); save.frame = NSRect(x: 300, y: 10, width: 80, height: 32)
        off.frame = NSRect(x: 10, y: 10, width: 80, height: 32); off.isEnabled = false
        gone.frame = NSRect(x: 100, y: 10, width: 80, height: 32); gone.isHidden = true
        for v in [save, cancel, off, gone, seg, sw, field] as [NSView] { root.addSubview(v) }
        let stops = KeyWalk.stops(root)
        check(stops.map { ObjectIdentifier($0) } == [field, sw, seg, cancel, save].map { ObjectIdentifier($0) }, "\(stops)")
    }
    test("tab: in the main window only a page or a card is walked") {
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300), styleMask: [.titled], backing: .buffered, defer: true)
        w.isReleasedWhenClosed = false
        let sw = ThemedSwitch(isOn: false); w.contentView?.addSubview(sw)
        KeyWalk.main = w; defer { KeyWalk.main = nil }
        check(KeyWalk.scope(w) == nil && !KeyWalk.covers(sw), "the terminals keep their Tab")
    }
}
