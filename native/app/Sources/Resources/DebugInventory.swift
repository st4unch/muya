#if MUYA_TEST_HOOKS
// Test-hook commands of the unified Resources inventory (PRD §5): they read the page's own model and rendered rows.
// A handler never waits for an RPC (the debug thread runs on the main queue): the fetching commands return at once.

import AppKit

extension DebugServer {
    /// The page the hooks without a tab act on (PRD ui5016 D6): Resources at start; `mcp-open` and the hooks that name the MCPs tab move it.
    nonisolated(unsafe) static var addressedMCP = false
    @MainActor var addressedPage: ResourcesPage { Self.addressedMCP ? controller.mcpPage : controller.resourcesPage }

    func runInventory(_ cmd: String, _ arg: String) -> String? {
        MainActor.assumeIsolated { runInventoryMain(cmd, arg) }
    }

    @MainActor
    private func pendingView(_ page: String) -> RequestsList? {
        switch page {
        case "control", "bar": return controller.requestsBar
        case "mcp": return controller.mcpPage.pendingApprovals
        default: return nil
        }
    }

    @MainActor
    private func runInventoryMain(_ cmd: String, _ arg: String) -> String? {
        let p = addressedPage
        func clean(_ s: String) -> String { s.replacingOccurrences(of: "\t", with: " ").replacingOccurrences(of: "\n", with: "⏎") }
        func tab(_ name: String) -> ResourceTab? { ResourceTab.allCases.first { $0.title.lowercased() == name.lowercased() } }
        switch cmd {
        case "ping": return "pong"
        case "inv-state":
            let s = p.model.inventory
            var out = ["mode=\(p.inventoryMode == .inventory ? "inventory" : "fallback") state=\(s?.state ?? "-") generation=\(s.map { String($0.generation) } ?? "-") refreshing=\(s?.refreshing ?? false) enabled=\(s?.enabled ?? false) roots=\(s?.roots.count ?? 0) items=\(s?.items.count ?? 0) warnings=\(s?.warnings.count ?? 0) loading=\(p.inventoryLoading) error=\(p.inventoryError ?? "-") tab=\(p.tab.title) workspace=\(p.workspace ?? "all") view=\(p.comparing ? "compare" : "list")"]
            for r in s?.roots ?? [] { out.append("root \(r)") }
            let lookup = Dictionary(uniqueKeysWithValues: (s?.tools ?? []).map { ($0.tool, $0.lookup) })
            for t in s?.tools ?? [] { out.append("tool \(t.tool) installed=\(t.installed ? "yes" : "no") version=\(t.version.isEmpty ? "-" : clean(t.version)) lookup=\(t.lookup)") }
            for x in s?.sources ?? [] { out.append("source \(x.id) root=\(x.root.isEmpty ? "-" : x.root) status=\(x.status) code=\(x.code.isEmpty ? "-" : x.code) label=\(InventoryLogic.sourceLabel(status: x.status, code: x.code, toolLookup: lookup[x.tool] ?? ""))") }
            for w in s?.warnings ?? [] { out.append("warning \(w.code) path=\(clean(w.path)) source=\(w.source)") }
            return out.joined(separator: "\n")
        case "inv-rows":
            // inv-rows <skills|agents|hooks|mcps|plugins>: the rows the page renders for that tab now
            guard let t = tab(arg) else { return "error: inv-rows skills|agents|hooks|mcps|plugins" }
            let p = t == .mcps ? controller.mcpPage : controller.resourcesPage
            Self.addressedMCP = t == .mcps
            if t == .plugins && p.inventoryMode == .fallback { return "count=0 tab=Plugins hidden=yes" }
            p.select(tab: t)
            let rows = p.renderedRows
            return (["count=\(rows.count) tab=\(t.title) mode=\(p.inventoryMode == .inventory ? "inventory" : "fallback")"] + rows.map { "tool=\($0.tool)\tkind=\($0.kind)\tname=\(clean($0.name))\torigin=\($0.origin)\tstate=\($0.state)\tkey=\(clean($0.key))" }).joined(separator: "\n")
        case "inv-workspace":
            p.setWorkspace(arg.isEmpty || arg == "all" ? nil : arg); return "ok workspace=\(p.workspace ?? "all")"
        case "inv-view":
            p.setComparing(arg == "compare"); return "ok"
        case "inv-heights":
            p.layoutSubtreeIfNeeded()
            return "bar=\(Int(p.barHeight)) detail=\(Int(p.detailHeight))"
        case "inv-compare":
            guard let t = tab(arg), let s = p.inventory else { return "error: no inventory or tab" }
            Self.addressedMCP = t == .mcps
            let roots = s.roots
            let m = InventoryLogic.compare(InventoryLogic.items(s, tab: t, root: nil, query: p.query), roots: roots)
            return (["roots " + roots.map { ($0 as NSString).lastPathComponent }.joined(separator: " ")] + m.map { "\(clean($0.item.name)) (\($0.item.origin)) | " + $0.cells.map { $0 ?? "-" }.joined(separator: " | ") }).joined(separator: "\n")
        case "inv-perf": return "listBuilds=\(p.listBuilds) lastListBuildMs=\(String(format: "%.1f", p.lastListBuildMs)) loads=\(p.model.loads) sameModel=\(controller.resourcesPage.model === controller.mcpPage.model ? "yes" : "no")"
        case "gw-card":
            // the gateway's mode and call list: the mode row lives on the Gateway tab, the call rows on the Activity tab
            controller.mcpPage.window?.layoutIfNeeded()
            let mp = controller.mcpPage
            guard let v = mp.activityView else { return "error: no activity" }
            let s = mp.gatewaySettings, rows = v.rowFields
            let error = s.unavailable ? GatewayCardLogic.modeUnavailableText : s.outcomeTone == .danger ? s.outcome : "-"
            var out = ["position=tabs mode=\(s.stored?.mode ?? "full") helper=visible rows=\(rows.count) switch=\(s.stored != nil && !s.saving && !s.unavailable ? "enabled" : "disabled") error=\(clean(error))"]
            out.append("note \(clean(v.note))"); out.append("helper \(clean(GatewayCardLogic.helperText))")
            for r in rows { out.append("row\ttime=\(clean(r.time))\tsession=\(clean(r.session))\tvia=\(clean(r.via))\ttool=\(clean(r.tool))\toutcome=\(clean(r.outcome))") }
            return out.joined(separator: "\n")
        case "gw-pending-rows":
            // gw-pending-rows <control|mcp>: one line per pending card on that page (name, network, error)
            guard let view = pendingView(arg) else { return "error: gw-pending-rows control|mcp" }
            return view.debugRows.joined(separator: "\n")
        case "gw-pending-size":
            // gw-pending-size <control|mcp>: the height the cards take on that page (0 = no space) and whether the view is hidden
            guard let view = pendingView(arg) else { return "error: gw-pending-size control|mcp" }
            view.window?.layoutIfNeeded()
            let c = controller
            // Window coordinates are y-up: the footer's top is its maxY, the bar's bottom is its minY.
            let bar = view.convert(view.bounds, to: nil), footer = c.frameView?.footer.convert(c.frameView!.footer.bounds, to: nil) ?? .zero
            let list = c.agentsPanel.frame
            return "height=\(Int(view.isHidden ? 0 : view.frame.height.rounded())) hidden=\(view.isHidden) cards=\(view.visibleRequests.filter { $0.kind == .server }.count) visible=\(!view.isHiddenOrHasHiddenAncestor && (arg != "control" || (c.currentPage == nil && !c.filesMode))) gapAboveFooter=\(Int((bar.minY - footer.maxY).rounded())) barWidth=\(Int(bar.width.rounded())) agentsList=\(Int(list.minX)),\(Int(list.minY)),\(Int(list.width)),\(Int(list.height)) agentsWanted=\(Int(c.agentsPanel.wantedHeight))"
        case "gw-pending-press":
            // gw-pending-press <control|mcp> <approve|reject> <name>: presses that card's real button
            let words = arg.split(separator: " ", maxSplits: 2).map(String.init)
            guard words.count == 3, let view = pendingView(words[0]), ["approve", "reject"].contains(words[1]) else {
                return "error: gw-pending-press <control|mcp> <approve|reject> <name>"
            }
            return view.debugPress(approve: words[1] == "approve", name: words[2]) ? "ok" : "error: no such card"
        case "gw-servers-add":
            controller.mcpPage.gatewayManager.edit(nil)
            return "ok"
        case "gw-servers-fill":
            guard let data = arg.data(using: .utf8), let payload = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
                  let editor = controller.mcpPage.gatewayManager.editor else { return "error: no editor" }
            editor.debugFill(payload)
            return "ok"
        case "gw-servers-editor": return controller.mcpPage.gatewayManager.editor?.debugState ?? "open=false"
        case "gw-servers-review":
            controller.mcpPage.gatewayManager.editor?.debugReview()
            return "ok"
        case "gw-servers-confirm":
            controller.mcpPage.gatewayManager.editor?.debugConfirm()
            return "ok"
        case "gw-servers-toggle":
            return controller.mcpPage.gatewayManager.debugToggle(arg) ? "ok" : "error: no server"
        case "gw-servers-notice": return controller.mcpPage.gatewayManager.debugNotice
        case "gw-servers-rows":
            return controller.mcpPage.gatewayManager.records.map {
                "\(($0["definition"] as? [String: Any])?["name"] ?? "") \($0["status"] ?? "")"
            }.joined(separator: "\n")
        case "gw-servers-audit":
            guard let data = arg.data(using: .utf8), let filters = (try? JSONSerialization.jsonObject(with: data)) as? [String: String] else { return "error: invalid filters" }
            controller.mcpPage.gatewayManager.openAudit()
            controller.mcpPage.gatewayManager.auditSheet?.debugFilter(filters)
            return "ok"
        case "gw-client-hooks-open":
            controller.mcpPage.gatewayManager.openHooks()
            return "ok"
        case "gw-client-hooks-close":
            controller.mcpPage.gatewayManager.hooksSheet?.close()
            return "ok"
        case "gw-client-hooks-change":
            guard let sheet = controller.mcpPage.gatewayManager.hooksSheet else { return "error: hook sheet not open" }
            let words = arg.split(separator: " ")
            guard words.count == 2 else { return "error: client and state required" }
            sheet.debugChange(String(words[0]), enabled: words[1] == "on")
            return "ok"
        case "gw-servers-client-rows": return controller.mcpPage.gatewayManager.debugClients
        case "gw-servers-client-refresh":
            controller.mcpPage.gatewayManager.load(refreshHealth: true)
            return "ok"
        case "gw-servers-audit-close":
            controller.mcpPage.gatewayManager.auditSheet?.close()
            return "ok"
        case "gw-servers-audit-state":
            return controller.mcpPage.gatewayManager.auditSheet?.records.map {
                "\($0["server"] ?? "") \($0["tool"] ?? "") \($0["outcome"] ?? "")"
            }.joined(separator: "\n") ?? ""
        case "gw-search-show": controller.mcpPage.revealModelSearch(); return "ok"
        case "gw-search-refresh": controller.mcpPage.gatewaySettings.load(refreshModels: true); return "ok"
        case "gw-search-off": controller.mcpPage.gatewayView?.debugOff(); controller.mcpPage.gatewaySettings.save(); return "ok"
        case "gw-search-card": return controller.mcpPage.gatewayView?.debugState ?? "error: no gateway"
        case "gw-search-test": controller.mcpPage.gatewaySettings.test(); return "ok"
        case "gw-search-pick":
            let parts = arg.split(separator: " ").map(String.init)
            guard parts.count == 3,
                  controller.mcpPage.gatewayView?.debugPick(cli: parts[0], model: parts[1], mode: parts[2]) == true else {
                return "error: gw-search-pick <cli> <model> <weak|always>"
            }
            controller.mcpPage.gatewaySettings.save()
            return "ok"
        case "gw-reply-format":
            guard ["toon", "json"].contains(arg) else { return "error: gw-reply-format toon|json" }
            controller.mcpPage.gatewaySettings.edit { $0.set(format: arg) }; controller.mcpPage.gatewaySettings.save(); return "ok"
        case "gw-reply-format-state": let s = controller.mcpPage.gatewaySettings; return s.saving ? "saving" : s.unavailable ? "unavailable" : s.stored?.format ?? "unavailable"
        case "gw-mode":
            // gw-mode <full|compact>: a pick on the switch, then Save Changes
            guard GatewayCardLogic.modes.contains(arg) else { return "error: gw-mode full|compact" }
            controller.mcpPage.gatewaySettings.edit { $0.set(mode: arg) }; controller.mcpPage.gatewaySettings.save(); return "ok"
        case "inv-click":
            // inv-click <n>: clicks the n-th rendered row the way a mouse does; answers the time the click took on the main thread
            guard let n = Int(arg), p.renderedRows.indices.contains(n) else { return "error: inv-click <row index>" }
            let row = p.renderedRows[n]; let t0 = CACurrentMediaTime(); p.select(key: row.key); p.window?.layoutIfNeeded(); p.window?.displayIfNeeded()
            return "ok ms=\(String(format: "%.1f", (CACurrentMediaTime() - t0) * 1000)) key=\(clean(row.key))"
        case "inv-detail-scroll":
            // the detail pane's scroll view: document and visible height, then whether scrolling to the end moves it
            func find(_ v: NSView) -> NSScrollView? { if let s = v as? NSScrollView { return s }; for c in v.subviews { if let s = find(c) { return s } }; return nil }
            p.window?.layoutIfNeeded()
            guard let sc = find(p.detailView), let doc = sc.documentView else { return "scroll=none" }
            let visible = sc.contentView.bounds.height, total = doc.frame.height
            sc.contentView.scroll(to: NSPoint(x: 0, y: max(0, total - visible))); sc.reflectScrolledClipView(sc.contentView)
            return "scroll=yes docH=\(Int(total)) visH=\(Int(visible)) offset=\(Int(sc.contentView.bounds.origin.y))"
        case "inv-refresh": p.refreshInventory(); return "ok"
        case "inv-focus": controller.resourcesPage.windowFocused(); controller.mcpPage.windowFocused(); return "ok"
        case "inv-dump":
            let s = p.model.inventory
            return (s?.items ?? []).map { i in
                ["id=\(i.id)", "tool=\(i.tool)", "kind=\(i.kind)", "name=\(clean(i.name))", "origin=\(i.origin)", "state=\(i.state)", "root=\(i.root)", "rootStates=\(i.rootStates.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }.joined(separator: ","))",
                 "stale=\(i.stale)", "diag=\(i.diagnostics.joined(separator: ","))", "file=\(i.file)", "desc=\(clean(i.description))", "pluginScope=\(i.pluginScope)", "pluginId=\(i.pluginId)", "command=\(clean(i.command))", "urlHost=\(i.urlHost)", "script=\(i.script)",
                 "originLabel=\(InventoryLogic.originLabel(i))", "stateLabel=\(InventoryLogic.stateLabel(i.state))"].joined(separator: "\t")
            }.joined(separator: "\n")
        case "inv-detail":
            guard let it = p.selectedItem, p.tab != .marketplace else { return "kind=none" }
            switch InventoryLogic.detail(for: it) {
            case let .file(path): return "kind=file\nkey=\(it.id)\npath=\(path)\ntext:\n\(p.fileText ?? p.fileError ?? "")"
            case .fields: return "kind=fields\nkey=\(it.id)\npath=-\ntext:\n\(InventoryLogic.fieldsText(it, root: p.workspace))"
            }
        case "inv-raw":
            // inv-raw inventory|list: asks the daemon; inv-raw-show returns the answer once it has arrived
            p.fetchRaw(arg == "list" ? "list" : "inventory"); return "ok"
        case "inv-raw-show": return p.rawReplies[arg == "list" ? "list" : "inventory"] ?? "pending"
        default: return nil
        }
    }
}
#endif
