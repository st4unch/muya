#if MUYA_TEST_HOOKS
import AppKit

extension DebugServer {
    func runRequests(_ command: String, _ argument: String) -> String? {
        guard command.hasPrefix("gw-request-") || command == "gw-notify-click" else { return nil }
        return MainActor.assumeIsolated { requestCommand(command, argument) }
    }

    @MainActor private func requestCommand(_ command: String, _ argument: String) -> String {
        let c = controller
        let bar = c.requestsBar
        let args = argument.split(separator: " ", maxSplits: 2).map(String.init)
        func json(_ value: Any) -> String {
            guard let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) else { return "error: json" }
            return String(decoding: data, as: UTF8.self)
        }
        func card(_ whereShown: String, _ name: String) -> RequestCard? {
            c.window.layoutIfNeeded()
            switch whereShown {
            case "bar": return bar.card("server:" + name)
            case "mcp": return c.mcpPage.pendingApprovals.card("server:" + name)
            case "tools-bar":
                return bar.visibleRequests.first { $0.toolRequest?.agentName == name }.flatMap { bar.card($0.id) }
            case "tools-details":
                return c.backgroundPage.cards.first { $0.agent.name == name && $0.isOpened }?.toolCard
            case "row": return c.mcpPage.serversView?.debugRequestRow(name)
            case "details":
                guard let v = c.mcpPage.serversView?.inspector.requestCard, v.request.target == name else { return nil }
                return v
            default: return nil
            }
        }
        switch command {
        case "gw-notify-click": return c.store.notifier.debugClickGatewayRequest() ? "ok" : "error: no gateway request"
        case "gw-request-confirm":
            guard let sheet = c.store.background.requests.standingConfirmation else { return "error: no confirmation" }
            if argument == "cancel" { sheet.close(); return "ok" }
            if argument == "approve" { return sheet.confirm.accessibilityPerformPress() ? "ok" : "error: button refused" }
            return json(["title": sheet.title, "message": sheet.message])
        case "gw-request-focus-control":
            let view: NSView = argument == "composer" ? c.composer.text : c.terminal
            return c.window.makeFirstResponder(view) ? "ok" : "error: focus"
        case "gw-request-focus": return c.window.firstResponder.map { String(describing: ObjectIdentifier($0)) } ?? "none"
        case "gw-request-bar":
            c.window.layoutIfNeeded()
            let guide = c.pageBottom.frame
            let coordinates = bar.frame
            return json(["visible": !bar.isHiddenOrHasHiddenAncestor, "width": Int(c.window.frame.width),
                         "pageBottom": Int(guide.minY.rounded()), "barTop": Int(coordinates.maxY.rounded()),
                         "rows": bar.visibleRequests.map(\.id), "buttonsFit": bar.visibleRequests.allSatisfy { bar.card($0.id)?.debugButtonsFit == true }])
        case "gw-request-card":
            guard args.count == 2, let v = card(args[0], args[1]) else { return "error: no card" }
            let r = v.request
            return json(["id": r.id, "hash": r.hash, "title": r.title, "who": r.who, "facts": r.facts.map(\.text), "error": r.error ?? "",
                         "buttons": v.debugButtons.mapValues(\.isEnabled), "buttonsFit": v.debugButtonsFit,
                         "settled": (v.debugButtons["alwaysAllow"] as? RequestButton)?.settled() ?? false])
        case "gw-request-press", "gw-request-tab-target", "gw-request-click":
            guard args.count == 3, let v = card(args[0], args[2]), let button = v.debugButtons[args[1]], button.isEnabled else { return "error: no enabled button" }
            if command == "gw-request-press" { return v.debugPress(args[1]) ? "ok" : "error: button refused" }
            if command == "gw-request-click" {
                let point = button.convert(NSPoint(x: button.bounds.midX, y: button.bounds.midY), to: nil)
                func event(_ type: NSEvent.EventType) -> NSEvent? {
                    NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                        windowNumber: c.window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
                }
                guard !button.isHiddenOrHasHiddenAncestor, c.window.contentView?.superview?.hitTest(point) === button,
                      let down = event(.leftMouseDown), let up = event(.leftMouseUp), (button as? RequestButton)?.settled() == true else { return "error: button not ready" }
                NSApp.postEvent(up, atStart: true)
                button.mouseDown(with: down)
                return "ok"
            }
            (button as? RequestButton)?.prepareFocus(from: c.window.firstResponder)
            return c.window.makeFirstResponder(button) ? "ok" : "error: focus"
        case "gw-request-widths": return json(c.mcpPage.serversView?.debugWidths ?? [])
        case "gw-request-scroll":   // the list or drawer around the card, not the box of the request
            guard args.count == 2, let v = card(args[0], args[1]) else { return "error: no card" }
            let end = NSRect(x: 0, y: v.isFlipped ? v.bounds.maxY - 1 : 0, width: 1, height: 1)
            return v.scrollToVisible(end) ? "ok" : "error: nothing to scroll"
        case "gw-request-key":
            let key: UInt16 = argument == "space" ? 49 : argument == "tab" ? 48 : 36
            let chars = key == 49 ? " " : key == 48 ? "\t" : "\r"
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: c.window.windowNumber, context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: argument == "repeat", keyCode: key) else { return "error: key" }
            // The key monitor sees a typed key first.
            if let rest = KeyWalk.handle(event) { c.window.sendEvent(rest) }
            return "ok"
        case "gw-request-hold":
            guard args.count == 2, let v = card(args[0], args[1]), v.debugButtons["approve"]?.isEnabled == true else { return "error: no approval to hold" }
            heldRequestCard = v
            return "ok"
        case "gw-request-press-held":
            let held = heldRequestCard; heldRequestCard = nil
            return held?.debugPress("approve") == true ? "ok" : "error: no held approval"
        default: return "error: unknown request command"
        }
    }
}
#endif
