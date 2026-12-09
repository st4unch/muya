// The click-tracking loop of the custom controls. The loop runs a nested event loop (the run loop keeps servicing main-queue
// work), so a refresh may rebuild the view tree and pull the control out of its window while the button is held.

import AppKit

extension NSView {
    /// Tracks a held left click until mouse-up. Returns true only when released inside the control that is still in the window
    /// it was pressed in; a control that left the window (or whose window closed) ends the loop and never fires.
    func trackClick(_ setPressed: (Bool) -> Void) -> Bool {
        guard let win = window else { return false }
        while let e = win.nextEvent(matching: [.leftMouseUp, .leftMouseDragged]) {
            guard window === win else { setPressed(false); return false }
            let inside = bounds.contains(convert(e.locationInWindow, from: nil))
            setPressed(inside)
            if e.type == .leftMouseUp { return inside }
        }
        setPressed(false); return false
    }
}
