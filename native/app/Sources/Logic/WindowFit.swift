// Where a window goes when the display it is on is smaller than the window (the 14-inch screen after a large display, a
// scaled resolution), and how high a sheet may be. Pure, so the clamps are unit-tested; UI.swift and SheetFit.swift apply it.

import CoreGraphics
import Foundation

public enum WindowFit {
    /// The frame that brings all of `frame` into `visible` (the screen without menu bar and Dock): moved first, made smaller
    /// only when it does not fit, never below `least`. nil = nothing to do. `onlyTooLarge`: leave a window that would fit
    /// where it is; after a drag it hangs over an edge because it was put there.
    public static func frame(_ frame: NSRect, in visible: NSRect, least: NSSize = .zero, onlyTooLarge: Bool = false) -> NSRect? {
        guard visible.width > 0, visible.height > 0 else { return nil }
        if onlyTooLarge, frame.width <= visible.width, frame.height <= visible.height { return nil }
        var f = frame
        f.size.width = max(least.width, min(f.width, visible.width))
        f.size.height = max(least.height, min(f.height, visible.height))
        f.origin.x = max(visible.minX, min(f.minX, visible.maxX - f.width))
        // The title bar wins when even the smallest size is too high.
        f.origin.y = min(visible.maxY - f.height, max(frame.maxY - f.height, visible.minY))
        return f == frame ? nil : f
    }

    /// A sheet is no higher than the window it hangs on, whose body then scrolls; 420 on a very low window.
    public static func sheetHeight(_ wanted: CGFloat, window: CGFloat) -> CGFloat { min(wanted, max(420, window)) }
}
