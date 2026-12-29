#if MUYA_TEST_HOOKS
// Test-hook commands of the Configuration area (verify-agent-configuration.sh): they read what is drawn and press the real
// buttons. A key or a header value is only ever reported as set or empty.

import AppKit

extension DebugServer {
    func runConfiguration(_ cmd: String, _ arg: String) -> String? { cmd.hasPrefix("cfg-") ? MainActor.assumeIsolated { runConfigurationMain(cmd, arg) } : nil }

    @MainActor private func runConfigurationMain(_ cmd: String, _ arg: String) -> String {
        let c = controller, page = c.backgroundPage
        let view: AgentConfigView = page.configView
        let p = arg.split(separator: " ", maxSplits: 1).map(String.init), first = p.first ?? "", rest = p.count > 1 ? p[1] : ""
        func press(_ b: ModalButton?) -> String {
            guard let b, b.isEnabled, !b.isHiddenOrHasHiddenAncestor, let go = b.onClick else { return "error: no such button now" }
            go(); return "ok"
        }
        func json(_ v: Any) -> String { (try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys])).map { String(decoding: $0, as: UTF8.self) } ?? "error: json" }
        /// Every text that is on screen under `root`, top to bottom.
        func texts(_ root: NSView) -> [String] {
            if root.isHidden { return [] }
            if let t = root as? NSTextField { return t is NSSecureTextField || t.stringValue.isEmpty ? [] : [t.stringValue] }
            return root.subviews.flatMap(texts)
        }
        func named(_ name: String) -> ProviderRow? { view.rows.first { $0.record.name == name } }
        switch cmd {
        case "cfg-view": page.showView(first == "config" ? 1 : 0); return "ok"
        case "cfg-state":
            page.layoutSubtreeIfNeeded()
            var out: [String: Any] = [
                "view": page.isConfig ? "config" : "agents", "hint": page.hintText, "banner": view.bannerText, "unlock": !view.unlock.isHiddenOrHasHiddenAncestor,
                "claude": page.claudeStatus, "claudeStep": page.claudeStep.isHidden ? "" : page.claudeStep.title, "claudeSwitch": view.claudeSwitch.isOn, "claudeSwitchEnabled": view.claudeSwitch.isEnabled,
                "default": view.defaultText, "defaults": view.defaultModel.titles, "empty": view.emptyText, "mode": view.mode.titleOfSelectedItem ?? "", "modeEnabled": view.mode.isEnabled, "news": view.newsText, "errors": view.errorTexts, "endEnabled": view.endAccess.isEnabled,
                "rows": view.rows.map { r in ["name": r.record.name, "id": r.record.id, "state": r.record.state, "text": r.text, "on": r.toggle.isOn,
                                             "buttons": [("review", r.review), ("share", r.share), ("test", r.test), ("edit", r.edit), ("remove", r.remove)].filter { !$0.1.isHiddenOrHasHiddenAncestor && $0.1.isEnabled }.map(\.0)] as [String: Any] },
                "waiting": view.waiting.map(\.text),
            ]
            if let s = view.importSheet { out["import"] = s.debugState }
            out["imported"] = view.importedText
            let defaults = view.toolDefaults
            out["toolDefaults"] = ["mcp": defaults.mcp.isOn, "skills": defaults.skills.isOn, "enabled": defaults.mcp.isEnabled, "error": defaults.errorText,
                                   "visible": !defaults.isHiddenOrHasHiddenAncestor] as [String: Any]
            out["toolQuestion"] = page.toolQuestion.isHiddenOrHasHiddenAncestor ? "" : page.toolQuestion.text
            out["toolQuestionFocused"] = (c.window.firstResponder as? NSView)?.isDescendant(of: page.toolQuestion) ?? false
            out["links"] = ProviderReview.links(view)
            out["revealed"] = view.waiting.filter { view.inView($0.id) }.map(\.id)
            out["rowsInView"] = view.rows.map(\.record).filter { view.inView($0.id) }.map(\.name)
            if let f = view.form { out["form"] = f.debugState }
            if let r = view.review { out["review"] = r.debugState }
            if let a = view.ask ?? (view.form?.childSheet as? AskSheet) ?? (view.review?.childSheet as? AskSheet) {
                out["ask"] = ["title": a.title, "message": a.message, "confirm": a.confirm.title]
            }
            if let s = VaultUnlock.sheet, s.window.isVisible { out["unlockSheet"] = s.window.title }
            return json(out)
        case "cfg-audit":   // the sheet that is open, or else the page: labels and layout
            guard let w = view.form?.panel ?? view.review?.panel ?? view.importSheet?.panel ?? Optional(c.window) else { return "error: no window" }
            var total = 0; var bad: [String] = []
            audit(w.contentView, &total, &bad)
            return "controls=\(total) unlabelled=\(bad.count) \(bad.joined(separator: "; "))\n" + LayoutAudit.report(w, name: "audited")
        case "cfg-texts": page.layoutSubtreeIfNeeded(); return texts(view).joined(separator: "\n")
        case "cfg-tool-question":   // cfg-tool-question <on|choose|off>: a button of the row on the Agents page
            let q = page.toolQuestion
            return press(first == "on" ? q.turnOn : first == "choose" ? q.choose : first == "off" ? q.keepOff : nil)
        case "cfg-tool-default":   // cfg-tool-default <mcp|skills> <on|off>: the switch under Configuration
            let s = first == "mcp" ? view.toolDefaults.mcp : view.toolDefaults.skills
            guard ["mcp", "skills"].contains(first), s.isEnabled, !s.isHiddenOrHasHiddenAncestor else { return "error: switch not available" }
            s.isOn = rest == "on"; s.onChange?(s.isOn); return "ok"
        case "cfg-add": return press(view.add)
        case "cfg-import":   // cfg-import [open] | use <name> | close | scroll bottom
            if first.isEmpty || first == "open" { return press(view.importButton) }
            guard let s = view.importSheet else { return "error: no import sheet" }
            switch first {
            case "use": return press(s.uses.first { $0.name == rest }?.button)
            case "close": return press(s.done)
            case "scroll": s.debugScroll(); return "ok"
            default: return "error: cfg-import"
            }
        case "cfg-notify-click": return c.store.notifier.debugClickProposal() ? "ok" : "error: no proposal"
        case "cfg-press":   // cfg-press <review|test|edit|remove|toggle|waiting> <provider name>
            if first == "waiting" { return press(view.waiting.first { $0.text.hasPrefix(rest + "|") }?.review) }
            guard let r = named(rest) else { return "error: no such provider" }
            switch first {
            case "review": return press(r.review); case "share": return press(r.share); case "test": return press(r.test); case "edit": return press(r.edit); case "remove": return press(r.remove)
            case "toggle": guard r.toggle.isEnabled else { return "error: switch disabled" }; r.toggle.isOn.toggle(); r.toggle.onChange?(r.toggle.isOn); return "ok"
            case "suggest": return press(r.tests.apply); case "cancel-test": return press(r.tests.cancel)
            default: return "error: cfg-press"
            }
        case "cfg-form":
            guard let f = view.form else { return "error: no form" }
            let q = rest.split(separator: " ", maxSplits: 1).map(String.init)
            switch first {
            case "kind": f.kind.selected = Int(rest) ?? 0; f.kind.onChange?(f.kind.selected)
            case "auth": f.auth.selected = Int(rest) ?? 0; f.auth.onChange?(f.auth.selected)
            case "network": f.network.selected = Int(rest) ?? 0
            case "name": f.name.stringValue = rest
            case "address": f.address.stringValue = rest; f.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: f.address))
            case "key": f.secrets.key.stringValue = rest
            case "plain": f.plain.isOn = rest == "on"
            case "keep": f.keep.isOn = rest == "on"
            case "header": f.debugAdd(header: (q.first ?? "", q.count > 1 ? q[1] : ""))
            case "model": guard q.count == 2, let row = Int(q[0]) else { return "error: cfg-form model <row> <name>" }; f.debugModel(row, q[1])
            case "load": return press(f.loadModels)
            case "tick": return f.debugTick(rest) ? "ok" : "error: no such model"
            case "advanced": return press(f.advancedToggle)
            case "test": return press(f.test)
            case "cancel-test": return press(f.tests.cancel)
            case "suggest": return press(f.tests.apply)
            case "save": return press(f.save)
            case "off": return press(f.saveOff)
            case "cancel": return press(f.cancel)
            case "unlock": return press(f.unlock)
            case "copy": return press(f.secrets.copy)
            case "scroll": f.debugScroll(rest)
            default: return "error: cfg-form"
            }
            return "ok"
        case "cfg-review":
            guard let r = view.review else { return "error: no review" }
            switch first {
            case "key": r.secrets.key.stringValue = rest; return "ok"
            case "headers": r.debugHeaders(rest); return "ok"
            case "plain": r.plain.isOn.toggle(); return "ok"
            case "scroll": r.debugScroll(rest); return "ok"
            case "approve": return press(r.approve); case "off": return press(r.saveOff); case "unlock": return press(r.unlock); case "reject": return press(r.reject); case "cancel": return press(r.cancel)
            default: return "error: cfg-review"
            }
        case "cfg-ask":   // cfg-ask <confirm|cancel>
            guard let a = view.ask ?? (view.form?.childSheet as? AskSheet) ?? (view.review?.childSheet as? AskSheet) else { return "error: no question" }
            if first == "cancel" { a.panel.onCancel?(); return "ok" }
            if first == "pick" { guard let s = a.accessory as? ThemedSelect, s.titles.indices.contains(Int(rest) ?? -1) else { return "error: nothing to pick" }; s.selected = Int(rest) ?? 0; return s.titles.joined(separator: "|") }
            return press(a.confirm)
        case "cfg-mode":   // cfg-mode <0|1>: ask me, on their own
            guard view.mode.isEnabled, let i = Int(first), view.mode.titles.indices.contains(i) else { return "error: not offered" }
            view.mode.selected = i; view.mode.onChange?(i); return "ok"
        case "cfg-default":   // cfg-default <title of the entry>
            guard let i = view.defaultModel.titles.firstIndex(of: arg), !view.defaultModel.disabled.contains(i), view.defaultModel.isEnabled else { return "error: not offered" }
            view.defaultModel.selected = i; view.defaultModel.onChange?(i); return "ok"
        case "cfg-claude":
            guard view.claudeSwitch.isEnabled else { return "error: switch disabled" }
            view.claudeSwitch.isOn = first == "on"; view.claudeSwitch.onChange?(view.claudeSwitch.isOn); return "ok"
        case "cfg-secret":   // cfg-secret <label> <value>: an entry of the Password Store (test builds only)
            c.store.call("vault.add", ["label": first, "secretKind": "api_key", "secret": rest]) { _ in }; return "ok"
        case "cfg-end": return press(view.endAccess)
        case "cfg-unlock": return press(view.unlock)
        case "cfg-lock": c.store.call("vault.lock") { _ in c.backgroundPage.configView.show(); c.store.background.loadConfig() }; return "ok"
        case "cfg-master":   // cfg-master <password>: typed into the unlock sheet and submitted
            guard let s = VaultUnlock.sheet, s.window.isVisible else { return "error: no unlock sheet" }
            s.set("master", arg); s.set("again", arg); s.submitTapped(); return "ok"
        case "cfg-scroll":   // cfg-scroll <top|bottom>: the page itself
            guard let scroll = page.configView.enclosingScrollView, let doc = scroll.documentView else { return "error: no scroll view" }
            doc.layoutSubtreeIfNeeded()
            doc.scroll(NSPoint(x: 0, y: first == "bottom" ? max(0, doc.bounds.height - scroll.contentView.bounds.height) : 0)); return "ok"
        default: return "error: unknown \(cmd)"
        }
    }
}
#endif
