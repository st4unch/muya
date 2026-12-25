#if MUYA_TEST_HOOKS
// Test-hook commands of the Agents page (verify-background-agents.sh): they read what is drawn and press the real buttons.

import AppKit

extension DebugServer {
    func runBackground(_ cmd: String, _ arg: String) -> String? { cmd.hasPrefix("bg-") ? MainActor.assumeIsolated { runBackgroundMain(cmd, arg) } : nil }

    @MainActor private func runBackgroundMain(_ cmd: String, _ arg: String) -> String {
        let c = controller, page = c.backgroundPage, w = arg.split(separator: " ", maxSplits: 2).map(String.init)
        func press(_ b: ModalButton?) -> String {
            guard let b, b.isEnabled, !b.isHiddenOrHasHiddenAncestor, let go = b.onClick else { return "error: no such button now" }
            go(); return "ok"
        }
        func json(_ v: Any) -> String { (try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys])).map { String(decoding: $0, as: UTF8.self) } ?? "error: json" }
        switch cmd {
        case "bg-state":
            page.layoutSubtreeIfNeeded()
            return json(["claude": page.claudeStatus, "pi": page.piRow.text, "claudeStep": page.claudeStep.isHidden ? "" : page.claudeStep.title, "claudeUsage": page.claudeUsage.text, "piUsage": page.piRow.usage.text, "piWidth": Int(page.piRow.textWidth), "piButtons": page.piRow.buttons.keys.map(\.rawValue).sorted(), "message": page.messageText, "summary": page.summaryText, "form": page.form != nil, "cards": page.cards.map { k -> [String: Any] in
                ["name": k.agent.name, "id": k.agent.id, "engine": k.engineText, "state": k.agent.stateLabel, "body": k.agent.body, "place": k.placeText, "placeCut": k.placeIsCut, "task": k.taskText, "hint": k.agent.hint ?? "", "problem": k.agent.problem ?? "", "refusal": k.refusalText, "draft": k.field.stringValue, "height": Int(k.frame.height), "width": Int(k.frame.width),
                 "open": k.isOpened, "result": k.resultText, "preview": k.previewText, "previewHeight": Int(k.previewHeight), "boxHeight": Int(k.replyBoxHeight), "boxLength": k.replyBoxLength, "boxSelectable": k.replyIsSelectable, "held": k.agent.lastReply.unicodeScalars.count,
                 "asks": k.askCards.map { ["tool": $0.ask.tool, "detail": $0.ask.detail] }, "buttons": [("stop", k.stop), ("close", k.close), ("remove", k.remove), ("send", k.send)].filter { !$0.1.isHiddenOrHasHiddenAncestor && $0.1.isEnabled }.map(\.0)]
            }])
        case "bg-crews":
            page.layoutSubtreeIfNeeded()
            return json(["crews": page.crewRows.map { ["name": $0.crew.name, "line": $0.crew.line, "delete": !$0.delete.isHidden] as [String: Any] }, "form": page.crewForm != nil, "runs": page.runCards.map { k -> [String: Any] in
                ["crew": k.run.crew, "place": k.placeText, "state": k.run.stateLabel, "progress": k.run.progress, "lines": k.lines, "note": k.noteText, "error": k.errorText, "ask": k.run.ask?.hint ?? "", "width": Int(k.frame.width), "height": Int(k.frame.height), "goal": k.run.goal]
            }])
        case "bg-crew":   // bg-crew new | row <n> <start|change|delete> | run <n> <stop|remove|fold|send> | type <n> <text> | text|folder <v> | step <n> | go | cancel | error
            let v = w.count > 1 ? arg.split(separator: " ", maxSplits: 1).map(String.init)[1] : "", n = w.count > 1 ? Int(w[1]) ?? 0 : 0, what = w.count > 2 ? w[2] : ""
            switch w.first {
            case "new": return press(page.newCrew)
            case "row": guard page.crewRows.indices.contains(n) else { return "error: no row" }; let r = page.crewRows[n]; return press(["start": r.start, "change": r.change, "delete": r.delete][what])
            case "run": guard page.runCards.indices.contains(n) else { return "error: no run" }; let k = page.runCards[n]; k.scrollToVisible(k.bounds); return press(["stop": k.stop, "remove": k.remove, "fold": k.fold, "send": k.send][what])
            case "type": guard page.runCards.indices.contains(n) else { return "error: no run" }; let k = page.runCards[n]; k.field.stringValue = what; k.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: k.field)); return "ok"
            case "see": page.crewRows.last?.scrollToVisible(page.crewRows.last!.bounds); return "ok"
            default: break
            }
            guard let f = page.crewForm else { return "error: no form" }
            switch w.first {
            case "text": f.text.string = v; case "folder": f.folder.stringValue = v; case "step": f.steps[n].performClick(nil); case "go": return press(f.go)
            case "cancel": f.close(); case "error": return f.error.isHidden ? "" : f.error.stringValue
            default: return "error: bg-crew"
            }
            return "ok"
        case "bg-roles": return page.roleRows.map(\.text).joined(separator: "\n")
        case "bg-role":   // bg-role <name> <start|edit>, or bg-role - <engine|claude|text|save|reset|cancel|error> [value]
            if w.first == "-", let f = page.roleForm {
                let v = w.count > 2 ? w[2] : ""
                switch w[1] {
                case "engine": f.engine.selected = Int(v) ?? 0; f.engine.onChange?(f.engine.selected)
                case "claude": f.claudeModel.stringValue = v; case "pi": f.piModel.stringValue = v; case "text": f.text.string = v; case "error": return f.error.stringValue
                case "save": return press(f.save); case "reset": return press(f.reset); case "cancel": f.close()
                default: return "error: bg-role"
                }
                return "ok"
            }
            guard w.count >= 2, let r = page.roleRows.first(where: { $0.role.name == w[0] }) else { return "error: no such role" }
            return press(w[1] == "start" ? r.start : r.edit)
        case "bg-bar":
            let b = c.backgroundBar
            b.superview?.layoutSubtreeIfNeeded()
            return json(["hidden": b.isHidden, "height": Int(b.frame.height), "rows": b.asks.map { a in ["agent": a.agentName, "tool": a.tool, "buttons": (b.buttons["\(a.agentID)/\(a.id)"] ?? [:]).keys.sorted()] as [String: Any] }])
        case "bg-bar-press":   // bg-bar-press <allow|deny|review>: on the first row
            guard let a = c.backgroundBar.asks.first else { return "error: no question" }
            return press(c.backgroundBar.buttons["\(a.agentID)/\(a.id)"]?[arg])
        case "bg-claude-step": return press(page.claudeStep)
        case "bg-pi":   // bg-pi <install|installNode|updateNode|signIn|signOut|cancel|openLink>
            return press(BackgroundAgentsLogic.Pi.Action(rawValue: arg).flatMap { page.piRow.buttons[$0] })
        case "bg-press":   // bg-press <agent name> <stop|close|remove|fold|send|allow|deny>
            guard w.count >= 2, let k = page.cards.first(where: { $0.agent.name == w[0] }) else { return "error: no such agent" }
            return press(["stop": k.stop, "close": k.close, "remove": k.remove, "fold": k.fold, "send": k.send, "allow": k.askCards.first?.allow, "deny": k.askCards.first?.deny][w[1]] ?? nil)
        case "bg-scroll":   // bg-scroll <agent name>: its card into view
            guard let k = page.cards.first(where: { $0.agent.name == arg }) else { return "error: no such agent" }
            k.debugScrollIntoView(); return "ok"
        case "bg-copy":   // bg-copy <agent name>: its Copy button, into a pasteboard of the test; answers the length
            guard let k = page.cards.first(where: { $0.agent.name == arg }) else { return "error: no such agent" }
            BackgroundAgentCard.pasteboard = NSPasteboard(name: NSPasteboard.Name("muya.test.background"))
            defer { BackgroundAgentCard.pasteboard = .general }
            guard press(k.copy) == "ok" else { return "error: no Copy now" }
            return "\(NSPasteboard(name: NSPasteboard.Name("muya.test.background")).string(forType: .string)?.unicodeScalars.count ?? -1)"
        case "bg-type":   // bg-type <agent name> <text>: as if typed in its message field
            let p = arg.split(separator: " ", maxSplits: 1).map(String.init)
            guard p.count == 2, let k = page.cards.first(where: { $0.agent.name == p[0] }) else { return "error: no such agent" }
            k.field.stringValue = p[1]; k.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: k.field)); return "ok"
        case "bg-form":   // bg-form open | name|task|folder|model <text> | rules on | start | cancel | error
            let p = arg.split(separator: " ", maxSplits: 1).map(String.init), v = p.count > 1 ? p[1] : ""
            if p.first == "open" { page.openForm(); return page.form == nil ? "error: no form" : "ok" }
            guard let f = page.form else { return "error: no form" }
            switch p.first {
            case "name": f.name.stringValue = v; case "task": f.task.string = v; case "folder": f.folder.stringValue = v; case "model": f.model.stringValue = v
            case "engine": f.choose(engine: v == "auto" ? "" : v)
            case "role": f.roleSelect.selected = max(0, f.roleSelect.titles.firstIndex(of: v) ?? 0); f.showRole()
            case "tools":
                f.toolButtons.filter { v.split(separator: ",").contains(Substring($0.title)) }.forEach { $0.performClick(nil) }
                if let b = f.toolButtons.last { b.scrollToVisible(b.bounds.insetBy(dx: 0, dy: -40)) }
                return f.toolButtons.map { ($0.state == .on ? "+" : "") + $0.title }.joined(separator: ",")
            case "see": return "\(f.role?.name ?? "None")|\(f.name.stringValue)|\(f.engine.options.joined(separator: ","))|\(f.engineID)|\(f.permission.isHiddenOrHasHiddenAncestor ? "fixed" : f.permission.titles.joined(separator: ","))"
            case "pi-model": if let i = f.piModel.titles.firstIndex(of: v), !f.piModel.disabled.contains(i) { f.piModel.selected = i; f.piModel.onChange?(i) }; return f.piModel.titles.joined(separator: ",")
            case "see-pi": return "\(f.piModel.titleOfSelectedItem ?? "")|\(f.engineHelpText)|\(f.rulesNoteText)|\(f.piModel.disabled.sorted().map { f.piModel.titles[$0] }.joined(separator: ","))"
            case "rules": f.rules.isOn = v == "on"; case "permission": f.permission.selected = Int(v) ?? 0; f.permission.onChange?(f.permission.selected); case "start": return press(f.start); case "cancel": f.close(); case "error": return f.error.stringValue; case "low": return f.lowPlanText
            default: return "error: bg-form"
            }
            return "ok"
        case "bg-rail":   // every rail item and the settings button, top to bottom: none may overlap
            let r = c.frameView.rail
            return (r.accessibilityChildren() ?? []).compactMap { $0 as? NSAccessibilityElement }.map { e in let f = e.accessibilityFrameInParentSpace(); return "\(e.accessibilityLabel() ?? "") \(Int(f.minY)) \(Int(f.maxY))" }.joined(separator: "\n")
        default: return "error: unknown \(cmd)"
        }
    }
}
#endif
