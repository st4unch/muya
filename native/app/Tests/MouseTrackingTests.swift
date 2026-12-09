// A control pulled out of its window while a click is held (a refresh rebuilt the cards) must end the tracking loop without a
// trap and without firing (Sources/Theme/MouseTracking.swift; crash report 2026-12-09, CardButton.mouseDown).

import AppKit

@MainActor private func trackedClick(removeWhileHeld: Bool, releaseAt: NSPoint) -> Bool {
    _ = NSApplication.shared
    let win = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200), styleMask: [.titled], backing: .buffered, defer: false)
    let host = NSView(frame: NSRect(x: 0, y: 0, width: 300, height: 200))
    win.contentView = host
    let b = ThemedButton("Go")
    b.frame = NSRect(x: 10, y: 10, width: 80, height: 22)
    host.addSubview(b)
    var fired = false
    b.onClick = { fired = true }
    let down = NSEvent.mouseEvent(with: .leftMouseDown, location: NSPoint(x: 20, y: 20), modifierFlags: [], timestamp: 0, windowNumber: win.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    // Fires inside the nested loop of the real mouseDown: the rebuild lands first, the mouse-up arrives after it.
    let t = Timer(timeInterval: 0.05, repeats: false) { _ in
        if removeWhileHeld { b.removeFromSuperview() }
        let up = NSEvent.mouseEvent(with: .leftMouseUp, location: releaseAt, modifierFlags: [], timestamp: 1, windowNumber: win.windowNumber, context: nil, eventNumber: 2, clickCount: 1, pressure: 0)!
        NSApp.postEvent(up, atStart: false)
    }
    RunLoop.main.add(t, forMode: .common)
    b.mouseDown(with: down)
    win.close()
    return fired
}

@MainActor func runMouseTrackingTests() {
    test("click tracking: control rebuilt away while held, released over its old spot -> no trap, no action") {
        check(!trackedClick(removeWhileHeld: true, releaseAt: NSPoint(x: 20, y: 20)), "a control that left the window never fires")
    }
    test("click tracking: a normal click released inside still fires") {
        check(trackedClick(removeWhileHeld: false, releaseAt: NSPoint(x: 20, y: 20)), "fires")
    }
    test("click tracking: released outside the control does not fire") {
        check(!trackedClick(removeWhileHeld: false, releaseAt: NSPoint(x: 250, y: 150)), "no fire")
    }
}
