#if MUYA_TEST_HOOKS
// Test-hook commands of docs/prd-session-refresh.md: the rows as the list marks them, the actions, and the confirmation as it is drawn.

import AppKit

extension DebugServer {
    func runRefresh(_ cmd: String, _ arg: String) -> String? { cmd.hasPrefix("refresh-") ? MainActor.assumeIsolated { runRefreshMain(cmd, arg) } : nil }

    @MainActor private func runRefreshMain(_ cmd: String, _ arg: String) -> String {
        let c = controller, store = c.store, w = arg.split(separator: " ").map(String.init)
        func session(_ uuid: String) -> SessionModel? { store.sessions.first { $0.uuid == uuid && store.refreshRow($0) != nil } }
        switch cmd {
        case "refresh-rows":   // uuid, state, mark, tooltip
            return store.refresh.rows.map { "\($0.uuid)\t\($0.state.rawValue)\t\(RefreshLogic.mark($0))\t\(RefreshLogic.tooltip($0))" }.joined(separator: "\n")
        case "refresh-now":   // <uuid> [idle]
            guard let u = w.first, session(u) != nil else { return "error: no such tab" }
            store.refreshAct(u, w.dropFirst().first == "idle" ? .whenIdle : .restartNow)
            return "ok"
        case "refresh-cancel":
            guard session(arg) != nil else { return "error: no such tab" }
            store.refreshAct(arg, .cancelWaiting)
            return "ok"
        case "refresh-click":   // <uuid>: a mouse click in the middle of the mark
            func cards(_ v: NSView) -> [AgentCard] { (v as? AgentCard).map { [$0] } ?? v.subviews.flatMap(cards) }
            let win = c.window
            guard let root = win.contentView, let k = cards(root).first(where: { $0.session.uuid == arg }), let m = k.mark else { return "error: no mark" }
            let at = m.convert(NSPoint(x: m.bounds.midX, y: m.bounds.midY), to: nil)
            // Given to the view under the pointer: a window that is not active takes a first click for itself.
            guard let hit = root.superview?.hitTest(at) ?? root.hitTest(at), let e = NSEvent.mouseEvent(with: .leftMouseDown, location: at, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: win.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { return "error: nothing there" }
            hit.mouseDown(with: e)
            return Dialogs.shared.isOpen ? "ok" : "no dialog; hit \(type(of: hit)) at \(at) key=\(win.isKeyWindow)"
        case "refresh-shot":   // <path>: the open dialog, which is then closed
            guard let d = Dialogs.shared.current else { return "error: no dialog" }
            defer { Dialogs.shared.dismiss() }
            return DebugSnap.snapshot(d, to: arg)
        case "refresh-dialog":   // opens it, reads it, closes it
            guard let s = session(arg) else { return "error: no such tab" }
            guard !Dialogs.shared.isOpen else { return "error: a dialog is open" }
            c.refreshDialog(s)
            guard let v = Dialogs.shared.current?.contentView else { return "none" }
            defer { Dialogs.shared.dismiss() }
            v.layoutSubtreeIfNeeded()
            func all(_ v: NSView) -> [NSView] { [v] + v.subviews.flatMap(all) }
            let texts = all(v).compactMap { ($0 as? NSTextField)?.stringValue }.filter { !$0.isEmpty }
            let buttons = all(v).compactMap { $0 as? ThemedButton }.sorted { $0.convert($0.bounds, to: v).minX < $1.convert($1.bounds, to: v).minX }.map(\.title)
            return "title=\(texts.first ?? "")\ntext=\(texts.dropFirst().joined(separator: "\n"))\nbuttons=\(buttons.joined(separator: "|"))"
        default: return "error: unknown \(cmd)"
        }
    }
}
#endif
