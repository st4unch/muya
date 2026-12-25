#if MUYA_TEST_HOOKS
// Test-hook commands of the MCP page's tabs, server list and inspector (docs/prd-mcp-layout.md). They act on the real
// views through the same methods a click or a key press uses, and answer plain text or JSON. Like the other hooks they exist
// only while MUYA_DEBUG_SOCKET is set.

import AppKit

extension DebugServer {
    func runMcpLayout(_ cmd: String, _ arg: String) -> String? {
        MainActor.assumeIsolated { runMcpLayoutMain(cmd, arg) }
    }

    private func json(_ value: Any) -> String {
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) else { return "error: not json" }
        return String(decoding: data, as: UTF8.self)
    }

    @MainActor
    private func runMcpLayoutMain(_ cmd: String, _ arg: String) -> String? {
        guard cmd.hasPrefix("mcp-"), cmd != "mcp-open" else { return nil }
        let page = controller.mcpPage
        guard let layout = page.mcpLayout, let servers = page.serversView else { return "error: no MCP layout" }
        Self.addressedMCP = true
        page.window?.layoutIfNeeded()
        servers.refreshMode()
        switch cmd {
        case "mcp-tab":
            // mcp-tab <servers|inventory|activity|gateway>
            guard let t = McpTab.allCases.first(where: { $0.title.lowercased() == arg.lowercased() }) else { return "error: mcp-tab servers|inventory|activity|gateway" }
            layout.select(t)
            return "ok"
        case "mcp-rows":
            return json(servers.visibleRows.map { r in
                ["key": r.key, "name": r.name, "owner": r.owner, "scope": r.scope, "connection": r.connection, "status": r.status.text,
                 "switch": r.switchState == .none ? "none" : (r.switchState.isOn ? "on" : "off"), "pending": r.pending ? "yes" : "no"]
            })
        case "mcp-select":
            // mcp-select <key>; a key is "muya:<name>", "builtin:muya" or "client:<client>:<project|user>:<name>"
            guard servers.allRows.contains(where: { $0.key == arg }) else { return "error: no such row" }
            servers.select(key: arg, open: true)
            return "ok"
        case "mcp-key":
            let keys: [String: McpTable.Key] = ["up": .up, "down": .down, "return": .enter, "enter": .enter, "escape": .escape, "home": .first, "end": .last, "space": .toggle]
            guard let k = keys[arg] else { return "error: mcp-key up|down|return|escape|home|end|space" }
            let handled = servers.handleKey(k)
            return "ok handled=\(handled)"
        case "mcp-inspector":
            let i = servers.inspector
            return json(["visible": servers.inspectorVisible, "key": servers.selectedKey ?? "", "subtab": i.subtab.title.lowercased(), "width": Int(i.drawer.frame.width.rounded()),
                         "overlay": servers.inspectorState.overlay, "overlayOpen": servers.inspectorState.overlayOpen])
        case "mcp-subtab":
            guard let t = McpSubtab.named(arg) else { return "error: mcp-subtab overview|configuration|tools|diagnostics" }
            servers.select(subtab: t)
            return "ok"
        case "mcp-inventory":
            // mcp-inventory [sources|warnings|none] opens a panel; compare <a> <b>, only on|off; answers what the tab shows
            guard let v = page.inventoryView else { return "error: no inventory" }
            let w = arg.split(separator: " ").map(String.init)
            switch w.first {
            case "sources", "warnings", "none": v.debugPanel(w[0])
            case "compare" where w.count == 3: v.debugCompare.debugPick(w[1], w[2])
            case "only": v.debugCompare.debugOnly(w.last == "on")
            default: break
            }
            v.window?.layoutIfNeeded()
            return json(["drawer": v.debugDrawer, "rows": v.list.rows.count, "cut": v.list.debugCut, "empty": v.emptyText, "compare": v.debugCompare.debugLines])
        case "mcp-activity":
            // mcp-activity [open <n>|close|query <text>|outcome <code>|minutes <n>|sort <column>|clear]; answers what the tab shows
            guard let v = page.activityView else { return "error: no activity" }
            let w = arg.split(separator: " ", maxSplits: 1).map(String.init), x = w.count > 1 ? w[1] : ""
            switch w.first {
            case "open": v.debugOpen(Int(x))
            case "close": v.debugOpen(nil)
            case "query": v.debugFilter { $0.query = x }
            case "outcome": v.debugFilter { $0.outcome = x }; v.load()
            case "minutes": v.debugFilter { $0.minutes = Int(x) ?? 0 }
            case "sort": v.list.onSort?(x)
            case "clear": v.clearFilters()
            default: break
            }
            v.window?.layoutIfNeeded()
            return json(v.debugInfo)
        case "mcp-gateway":
            // mcp-gateway [mode <m>|format <f>|pick <cli> <model> <when>|off|reset|save|test|reload]: changes stay a draft until save
            guard let v = page.gatewayView else { return "error: no gateway" }
            let w = arg.split(separator: " ").map(String.init), s = page.gatewaySettings
            switch w.first {
            case "mode" where w.count == 2: s.edit { $0.set(mode: w[1]) }
            case "format" where w.count == 2: s.edit { $0.set(format: w[1]) }
            case "pick" where w.count == 4: if !v.debugPick(cli: w[1], model: w[2], mode: w[3]) { return "error: not offered" }
            case "off": v.debugOff()
            case "reset": s.reset()
            case "save": s.save()
            case "test": s.test()
            case "reload": s.load()
            default: break
            }
            return json(v.debugInfo)
        case "mcp-query": servers.setQuery(arg); return "ok"
        case "mcp-sort":
            // mcp-sort <server|workspace|owner|connection|status|enabled>: a click on that title
            servers.debugSort(arg); return "ok " + (servers.sort.map { "\($0.column) \($0.ascending ? "up" : "down")" } ?? "none")
        case "mcp-filter":
            // mcp-filter <workspace|status|connection|enabled> <value>, or clear
            let w = arg.split(separator: " ", maxSplits: 1).map(String.init), v = w.count > 1 ? w[1] : ""
            switch w.first {
            case "workspace": servers.debugSet { $0.workspace = v }
            case "status": servers.debugSet { $0.status = v }
            case "connection": servers.debugSet { $0.connection = v }
            case "enabled": servers.debugSet { $0.enabled = v }
            case "clear": servers.clearFilters()
            default: return "error: mcp-filter workspace|status|connection|enabled <value> | clear"
            }
            return "ok"
        case "mcp-action":
            // mcp-action <action> <key>: the entry of the row's menu
            let w = arg.split(separator: " ", maxSplits: 1).map(String.init)
            guard w.count == 2, let r = servers.allRows.first(where: { $0.key == w[1] }) else { return "error: no such row" }
            guard let a = McpTableLogic.actions(r).first(where: { $0.rawValue == w[0] }) else { return "error: offered are " + McpTableLogic.actions(r).map(\.rawValue).joined(separator: " ") }
            servers.run(a, r); return "ok"
        case "mcp-owner":
            guard McpPageLogic.ownerFilters.contains(arg) else { return "error: mcp-owner " + McpPageLogic.ownerFilters.joined(separator: "|") }
            servers.setOwner(arg); return "ok"
        case "mcp-toggle":
            // mcp-toggle <key>: presses the switch of a listed row
            return servers.debugToggle(key: arg) ? "ok" : "error: no switch on that row"
        case "mcp-scroll":
            guard let y = Double(arg) else { return "error: mcp-scroll <points>" }
            servers.debugScroll(CGFloat(y)); return "ok"
        case "mcp-errors":
            page.activityView?.setErrorsOnly(arg == "on"); return "ok"
        case "mcp-inspector-detail":
            // what the drawer's Diagnostics and Tools show now
            let i = servers.inspector
            return json(["activity": i.debugActivity?.shownLines ?? [], "tools": i.debugTools?.summary ?? "", "toolFilter": i.debugActivity?.debugToolFilter ?? []])
        case "mcp-activity-tool":
            // mcp-activity-tool <name>: picks that tool in the filter of Diagnostics ("All tools" clears it)
            guard let a = servers.inspector.debugActivity else { return "error: Diagnostics is not open" }
            return a.debugFilter(arg.isEmpty ? "All tools" : arg) ? "ok" : "error: not offered"
        case "mcp-state":
            let c = servers.countText
            return json(["tab": layout.tab.title.lowercased(), "tabTitle": layout.gatewayTabTitle, "query": servers.query, "owner": servers.owner, "count": c,
                         "selection": servers.selectedKey ?? "", "scroll": Int(servers.scrollOffset.rounded()), "listed": servers.visibleRows.count,
                         "selectionVisible": servers.selectionVisible, "fullyVisibleRows": servers.fullyVisibleRowCount, "listBuilds": servers.listBuilds, "width": Int(servers.bounds.width.rounded()),
                         "banner": servers.bannerText, "empty": servers.emptyText, "cut": servers.debugCut, "workspaceFilter": page.workspaceFilterVisible, "pendingHeight": Int((page.pendingApprovals.isHidden ? 0 : page.pendingApprovals.frame.height).rounded())])
        case "mcp-tools", "mcp-tools-refresh", "mcp-tools-query", "mcp-tool-edit", "mcp-tool-editor", "mcp-tool-field", "mcp-tool-save", "mcp-tool-reset",
             "mcp-tool-reset-confirm", "mcp-tool-editor-close", "mcp-tool-editor-scroll", "mcp-tool-test", "mcp-tool-test-run", "mcp-tool-test-state", "mcp-tool-test-card", "mcp-tool-test-close":
            return runToolCommand(cmd, arg, servers: servers)
        case "mcp-calls":
            return json(page.pendingApprovals.debugCalls)
        case "mcp-call-press":
            // mcp-call-press <approve|deny> <index>
            let parts = arg.split(separator: " ").map(String.init)
            guard parts.count == 2, ["approve", "deny"].contains(parts[0]), let i = Int(parts[1]) else { return "error: mcp-call-press approve|deny <index>" }
            return page.pendingApprovals.debugPressCall(approve: parts[0] == "approve", index: i) ? "ok" : "error: no such call"
        default: return nil
        }
    }

    /// The Tools sub-tab of the selected server, its tool editor and its Test Tool sheet.
    @MainActor
    private func runToolCommand(_ cmd: String, _ arg: String, servers: McpServersView) -> String {
        guard let tools = servers.inspector.debugTools else { return "error: the Tools sub-tab is not open (mcp-select <key>, mcp-subtab tools)" }
        let words = arg.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: true).map(String.init)
        switch cmd {
        case "mcp-tools":
            var info = tools.debugInfo
            info["rows"] = tools.debugRows
            return json(info)
        case "mcp-tools-refresh": return tools.debugRefresh() ? "ok" : "error: refresh is not available"
        case "mcp-tools-query": tools.debugSetQuery(arg); return "ok"
        case "mcp-tool-edit":
            tools.edit(arg)
            return tools.editor != nil ? "ok" : "error: could not open the editor for \(arg)"
        case "mcp-tool-editor":
            guard let e = tools.editor else { return "error: no editor open" }
            return json(e.debugState)
        case "mcp-tool-field":
            guard let e = tools.editor, let field = words.first else { return "error: no editor open or no field" }
            return e.debugSet(field: field, value: words.count > 1 ? words[1] : "")
        case "mcp-tool-save":
            guard let e = tools.editor else { return "error: no editor open" }
            e.debugSave(); return "ok"
        case "mcp-tool-reset":
            guard let e = tools.editor else { return "error: no editor open" }
            e.debugReset(); return e.confirmingReset ? "ok" : "error: nothing to reset"
        case "mcp-tool-reset-confirm":
            guard let e = tools.editor, e.confirmingReset else { return "error: the reset was not asked for (mcp-tool-reset)" }
            e.debugResetConfirm(); return "ok"
        case "mcp-tool-editor-scroll":
            guard let e = tools.editor else { return "error: no editor open" }
            e.debugScroll(end: arg == "end"); return "ok"
        case "mcp-tool-editor-close":
            guard let e = tools.editor else { return "error: no editor open" }
            e.close(); return "ok"
        case "mcp-tool-test":
            // mcp-tool-test <tool> <json arguments>
            guard let tool = words.first else { return "error: mcp-tool-test <tool> <json>" }
            let fromEditor = tools.editor != nil
            tools.editor?.close()
            tools.test(tool, queued: fromEditor)
            guard let t = tools.tester else { return "error: could not open the test sheet for \(tool)" }
            let text = words.count > 1 ? words[1] : "{}"
            guard let data = text.data(using: .utf8), let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return "error: arguments must be a JSON object" }
            return t.debugSetArguments(object)
        case "mcp-tool-test-run":
            guard let t = tools.tester else { return "error: no test sheet open" }
            t.debugRun(); return "ok"
        case "mcp-tool-test-state":
            guard let t = tools.tester else { return "error: no test sheet open" }
            return json(t.debugState)
        case "mcp-tool-test-card":
            guard let t = tools.tester, ["approve", "deny"].contains(arg) else { return "error: mcp-tool-test-card approve|deny (with a test sheet open)" }
            return t.debugPressCard(approve: arg == "approve") ? "ok" : "error: no approval card is shown"
        case "mcp-tool-test-close":
            guard let t = tools.tester else { return "error: no test sheet open" }
            t.dismiss(); return "ok"
        default: return "error: unknown"
        }
    }
}
#endif
