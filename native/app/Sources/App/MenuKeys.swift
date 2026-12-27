// Tab in an open menu (right-click menus, selects, the menu bar). macOS jumps to the last entry with it; here it goes to the next
// entry and Shift-Tab to the one before, as the arrows do. A menu reads its keys from NSApplication.nextEvent and neither a key monitor
// nor a view sees them, so the key is exchanged there, and only while a menu is open.

import AppKit

final class MuyaApplication: NSApplication {
    private var openMenus = 0

    func watchMenus() {
        let nc = NotificationCenter.default
        nc.addObserver(forName: NSMenu.didBeginTrackingNotification, object: nil, queue: nil) { [weak self] _ in self?.openMenus += 1 }
        nc.addObserver(forName: NSMenu.didEndTrackingNotification, object: nil, queue: nil) { [weak self] _ in self.map { $0.openMenus = max(0, $0.openMenus - 1) } }
    }

    override func nextEvent(matching mask: NSEvent.EventTypeMask, until expiration: Date?, inMode mode: RunLoop.Mode, dequeue: Bool) -> NSEvent? {
        let e = super.nextEvent(matching: mask, until: expiration, inMode: mode, dequeue: dequeue)
        guard openMenus > 0, let e, e.type == .keyDown || e.type == .keyUp, e.keyCode == 48,
              e.modifierFlags.intersection([.command, .control, .option]).isEmpty else { return e }
        let up = e.modifierFlags.contains(.shift), chars = String(UnicodeScalar(up ? 0xF700 : 0xF701)!)
        return NSEvent.keyEvent(with: e.type, location: e.locationInWindow, modifierFlags: [.function, .numericPad], timestamp: e.timestamp, windowNumber: e.windowNumber,
                                context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: e.isARepeat, keyCode: up ? 126 : 125)
    }
}
