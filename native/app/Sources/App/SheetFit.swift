// Applies WindowFit: sheets and dialogs that a 14-inch display can hold, and windows brought fully onto a smaller one.

import AppKit

extension NSWindow {
    /// beginSheet for every sheet of the app: first no higher than this window (the body of a ModalFrame scrolls).
    func beginFittedSheet(_ sheet: NSWindow) {
        sheet.fitHeight(over: self)
        beginSheet(sheet) { _ in }
    }

    func fitHeight(over host: NSWindow) {
        guard let root = contentView else { return }
        let wanted = max(root.frame.height, root.constraints.first { $0.firstItem === root && $0.firstAttribute == .height && $0.secondItem == nil }?.constant ?? 0)
        var window = host   // a sheet on a sheet has the room of the window under both
        while let below = window.sheetParent { window = below }
        let height = WindowFit.sheetHeight(wanted, window: window.contentLayoutRect.height)
        guard height < wanted else { return }
        for c in root.constraints where c.firstItem === root && c.firstAttribute == .height && c.secondItem == nil && c.relation == .equal { c.constant = height }
        setContentSize(NSSize(width: root.frame.width, height: height))
    }

    /// Brings the window fully onto `visible`, by default the free part of its screen.
    func fitOntoScreen(_ visible: NSRect? = nil, onlyTooLarge: Bool = false) {
        guard sheetParent == nil, !styleMask.contains(.fullScreen), let visible = visible ?? (screen ?? NSScreen.main)?.visibleFrame,
              let f = WindowFit.frame(frame, in: visible, least: minSize, onlyTooLarge: onlyTooLarge) else { return }
        setFrame(f, display: true)
    }
}

/// Watches the displays: a window that was on a larger one (unplugged, scaled, or the window dragged over) is fitted when things have settled.
final class ScreenFit {
    private let windows: () -> [NSWindow]
    private var all = false, pending = false
    private var observers: [NSObjectProtocol] = []

    init(_ windows: @escaping () -> [NSWindow]) {
        self.windows = windows
        let nc = NotificationCenter.default
        observers = [
            nc.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in self?.changed(all: true) },
            nc.addObserver(forName: NSWindow.didChangeScreenNotification, object: nil, queue: .main) { [weak self] n in
                guard let self, let w = n.object as? NSWindow, self.windows().contains(w) else { return }
                self.changed(all: false)
            },
        ]
    }
    deinit { observers.forEach { NotificationCenter.default.removeObserver($0) } }

    private func changed(all: Bool) {
        self.all = self.all || all
        guard !pending else { return }
        pending = true
        settle()
    }

    /// macOS moves windows itself for a moment after a display change, and a dragged window must not be taken out of the hand.
    private func settle() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak self] in
            guard let self else { return }
            if NSEvent.pressedMouseButtons & 1 != 0 { return self.settle() }
            let tooLarge = !self.all
            self.pending = false; self.all = false
            for w in self.windows() { w.fitOntoScreen(onlyTooLarge: tooLarge) }
        }
    }
}
