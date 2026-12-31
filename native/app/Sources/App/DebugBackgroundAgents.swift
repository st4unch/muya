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
        case "bg-store-wait":
            let v = c.requestsBar.card("store:all")
            let rows = page.runsView.rows.filter { !$0.unlock.isHidden }
            return json(["cards": c.requestsBar.visibleRequests.filter { $0.kind == .store }.count,
                         "title": v?.request.title ?? "", "names": v?.request.facts.map(\.value) ?? [],
                         "buttons": v?.debugButtons.keys.sorted() ?? [], "unlockSheet": VaultUnlock.sheet?.window.isVisible == true,
                         "rows": rows.map { ["name": $0.item.name, "state": $0.texts.state, "unlock": $0.unlock.isEnabled] as [String: Any] }])
        case "bg-store-strip":   // the strip at the bottom of the Control page; "press" presses its Unlock
            if arg == "press" { guard !c.statusStrip.unlock.isHiddenOrHasHiddenAncestor, let go = c.statusStrip.unlock.onClick else { return "error: no such button now" }; go(); return "ok" }
            c.window.contentView?.layoutSubtreeIfNeeded()
            let s = c.statusStrip, b = s.unlock.frame
            return json(["shown": !s.isHiddenOrHasHiddenAncestor && s.frame.height > 0, "locked": s.storeLocked, "button": !s.unlock.isHiddenOrHasHiddenAncestor,
                         "inside": s.bounds.contains(b), "store": c.storeLock.isLocked, "page": c.sshPage.window == nil ? "" : "ssh"])
        case "bg-store-type":   // the master password of the unlock sheet, and its button
            guard let sheet = VaultUnlock.sheet, sheet.window.isVisible else { return "error: no unlock sheet" }
            sheet.set("master", arg); sheet.submitTapped(); return "ok"
        case "bg-store-press":
            if arg == "notice" { return c.store.notifier.debugClickStoreWait() ? "ok" : "error: no store notice" }
            if let row = page.runsView.rows.first(where: { $0.item.name == arg }) { return press(row.unlock) }
            return press(c.requestsBar.card("store:all")?.debugButtons["unlock"])
        case "bg-store-cancel":
            guard let sheet = VaultUnlock.sheet, sheet.window.isVisible else { return "error: no unlock sheet" }
            sheet.close(); return "ok"
        case "bg-state":
            page.layoutSubtreeIfNeeded()
            return json(["claude": page.claudeStatus, "pi": page.piRow.text, "claudeStep": page.claudeStep.isHidden ? "" : page.claudeStep.title, "claudeUsage": page.claudeUsage.text, "piUsage": page.piRow.usage.text, "piWidth": Int(page.piRow.textWidth), "piButtons": page.piRow.buttons.keys.map(\.rawValue).sorted(), "message": page.messageText, "summary": page.summaryText, "runs": page.runsView.debugState, "form": page.form != nil, "cards": page.cards.map { k -> [String: Any] in
                ["name": k.agent.name, "id": k.agent.id, "engine": k.engineText, "state": k.agent.stateLabel, "body": k.agent.body, "facts": Dictionary(uniqueKeysWithValues: k.factsView.facts.map { ($0.label, $0.value) }), "factsCut": k.isOpened && k.factsView.isCut, "usage": k.usage.text, "whyNot": k.whyNotText, "task": k.taskText, "hint": k.agent.hint ?? "", "problem": k.agent.problem ?? "", "refusal": k.refusalText, "draft": k.field.stringValue, "height": Int(k.frame.height), "width": Int(k.frame.width),
                 "open": k.isOpened, "result": k.resultText, "boxHeight": Int(k.replyBoxHeight), "boxLength": k.replyBoxLength, "boxSelectable": k.replyIsSelectable, "held": k.agent.lastReply.unicodeScalars.count,
                 "asks": k.agent.asks.map { ["tool": $0.tool, "detail": $0.detail] }, "buttons": [("unlock", k.unlock), ("stop", k.stop), ("close", k.close), ("remove", k.remove), ("again", k.again), ("send", k.send)].filter { !$0.1.isHiddenOrHasHiddenAncestor && $0.1.isEnabled }.map(\.0)]
            }])
        case "bg-crews":
            page.layoutSubtreeIfNeeded()
            return json(["crews": page.crewRows.map { ["name": $0.crew.name, "line": $0.crew.line, "menu": $0.choices.map(\.title), "sub": $0.line.stringValue, "width": Int($0.frame.width)] as [String: Any] }, "form": page.crewForm != nil, "runs": page.runCards.map { k -> [String: Any] in
                ["crew": k.run.crew, "facts": Dictionary(uniqueKeysWithValues: k.factsView.facts.map { ($0.label, $0.value) }), "usage": k.usage.text, "open": k.superview != nil, "again": !k.again.isHidden, "whyNot": k.whyNotText, "state": k.run.stateLabel, "progress": k.run.progress, "lines": k.lines, "note": k.noteText, "error": k.errorText, "ask": k.run.ask?.hint ?? "", "width": Int(k.frame.width), "height": Int(k.frame.height), "goal": k.run.goal]
            }])
        case "bg-crew":   // bg-crew new | row <n> <start|change|delete> | run <n> <stop|remove|open|again|send> | type <n> <text> | text|folder <v> | step <n> | go | cancel | error
            let v = w.count > 1 ? arg.split(separator: " ", maxSplits: 1).map(String.init)[1] : "", n = w.count > 1 ? Int(w[1]) ?? 0 : 0, what = w.count > 2 ? w[2] : ""
            switch w.first {
            case "new": return press(page.newCrew)
            case "row": guard page.crewRows.indices.contains(n) else { return "error: no row" }; let r = page.crewRows[n]
                if what == "start" { return press(r.start) }
                guard let go = r.choices.first(where: { $0.title.lowercased().hasPrefix(what) || (what == "change" && $0.title.hasPrefix("New crew")) })?.run else { return "error: not in the menu" }
                go(); return "ok"
            case "run": guard page.runCards.indices.contains(n) else { return "error: no run" }; let k = page.runCards[n]; page.runsView.reveal("crew:" + k.run.id); return what == "open" ? "ok" : press(["stop": k.stop, "remove": k.remove, "again": k.again, "send": k.send][what])
            case "type": guard page.runCards.indices.contains(n) else { return "error: no run" }; let k = page.runCards[n]; k.field.stringValue = what; k.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: k.field)); return "ok"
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
            if w[1] == "start" { return press(r.start) }
            r.choices.first?.run(); return "ok"
        case "bg-bar":
            let b = c.requestsBar
            b.window?.layoutIfNeeded()
            let asks = c.store.background.asks.filter { b.card(RequestLogic.ask($0).id) != nil }
            return json(["hidden": b.isHidden, "height": Int(b.frame.height), "rows": asks.map { a in
                let buttons = b.card(RequestLogic.ask(a).id)?.debugButtons.keys.map { $0 == "approve" ? "allow" : $0 == "reject" ? "deny" : $0 }.sorted() ?? []
                return ["agent": a.agentName, "tool": a.tool, "buttons": buttons] as [String: Any]
            }])
        case "bg-bar-press":
            guard let a = c.requestsBar.visibleRequests.first(where: { $0.kind == .ask }) else { return "error: no question" }
            return press(c.requestsBar.card(a.id)?.debugButtons[arg == "allow" ? "approve" : arg == "deny" ? "reject" : arg])
        case "bg-claude-step": return press(page.claudeStep)
        case "bg-pi":   // bg-pi <install|installNode|updateNode|signIn|signOut|cancel|openLink>
            return press(BackgroundAgentsLogic.Pi.Action(rawValue: arg).flatMap { page.piRow.buttons[$0] })
        case "bg-press":   // bg-press <agent name> <open|shut|stop|close|remove|again|send|allow|deny>; its details open first, as a click on its row does
            guard w.count >= 2, let k = page.cards.first(where: { $0.agent.name == w[0] }) else { return "error: no such agent" }
            if w[1] == "shut" { return k.isOpened ? press(page.runsView.close) : "error: not open" }
            page.runsView.reveal("agent:" + k.agent.id)
            if w[1] == "open" { return "ok" }
            if w[1] == "allow" || w[1] == "deny" {
                return press(k.agent.asks.first.flatMap(k.askCard)?.debugButtons[w[1] == "allow" ? "approve" : "reject"])
            }
            return press(["unlock": k.unlock, "stop": k.stop, "close": k.close, "remove": k.remove, "again": k.again, "send": k.send][w[1]])
        case "bg-runs":   // bg-runs tab <running|history> | find [text] | kind <crews|agents> | menu
            let v = w.count > 1 ? arg.split(separator: " ", maxSplits: 1).map(String.init)[1] : "", r = page.runsView!
            switch w.first {
            case "tab": (v == "history" ? r.history : r.running).onClick?()
            case "find": r.search.stringValue = v; r.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: r.search))
            case "kind": page.showKind(v == "agents" ? 1 : 0)
            default: return "error: bg-runs"
            }
            return "ok"
        case "bg-copy":   // bg-copy <agent name>: its Copy button, into a pasteboard of the test; answers the length
            guard let k = page.cards.first(where: { $0.agent.name == arg }) else { return "error: no such agent" }
            BackgroundAgentCard.pasteboard = NSPasteboard(name: NSPasteboard.Name("muya.test.background"))
            defer { BackgroundAgentCard.pasteboard = .general }
            page.runsView.reveal("agent:" + k.agent.id)
            guard press(k.copy) == "ok" else { return "error: no Copy now" }
            return "\(NSPasteboard(name: NSPasteboard.Name("muya.test.background")).string(forType: .string)?.unicodeScalars.count ?? -1)"
        case "bg-type":   // bg-type <agent name> <text>: as if typed in its message field
            let p = arg.split(separator: " ", maxSplits: 1).map(String.init)
            guard p.count == 2, let k = page.cards.first(where: { $0.agent.name == p[0] }) else { return "error: no such agent" }
            k.field.stringValue = p[1]; k.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: k.field)); return "ok"
        case "bg-form":   // bg-form open | name|task|folder|model <text> | rules on | start | cancel | error
            let p = arg.split(separator: " ", maxSplits: 1).map(String.init), v = p.count > 1 ? p[1] : ""
            if p.first == "open" { page.openForm(); return page.form == nil ? "error: no form" : "ok" }
            if p.first == "sent" { return BackgroundAgentForm.debugSentTools.map { "[" + $0.joined(separator: ",") + "]" } ?? "nothing sent" }
            guard let f = page.form else { return "error: no form" }
            switch p.first {
            case "name": f.name.stringValue = v; case "task": f.task.string = v; case "folder": f.folder.stringValue = v; case "model": f.model.stringValue = v
            case "engine": f.choose(engine: v == "auto" ? "" : v)
            case "role": f.roleSelect.selected = max(0, f.roleSelect.titles.firstIndex(of: v) ?? 0); f.roleSelect.onChange?(f.roleSelect.selected)
            case "tools":
                f.toolButtons.filter { b in v.split(separator: ",").contains { b.title == $0 || b.title == "\($0) (default)" } }.forEach { $0.performClick(nil) }
                if let b = f.toolButtons.last { b.scrollToVisible(b.bounds.insetBy(dx: 0, dy: -40)) }
                return f.toolButtons.map { ($0.state == .on ? "+" : "") + $0.title }.joined(separator: ",")
            case "see-ticks": return f.toolButtons.map { ($0.state == .on ? "+" : "") + $0.title }.joined(separator: ",")
            case "task-help": return f.taskHelpText
            case "see-task": return f.task.string
            case "see-tools": return f.pickedTools.joined(separator: ",") + "|" + f.toolHelpText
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

private extension AgentRunsView {
    var debugState: [String: Any] {
        ["tab": tab == .running ? "running" : "history", "running": running.count, "history": history.count, "calls": running.calls, "listHidden": listIsHidden, "detailsHidden": detailsAreHidden, "empty": emptyText, "width": Int(bounds.width), "height": Int(bounds.height),
         "rows": rows.map { ["name": $0.texts.name, "line": $0.texts.line, "state": $0.texts.state, "time": $0.texts.time, "labels": $0.labels, "on": $0.isOn] as [String: Any] }]
    }
}
#endif
