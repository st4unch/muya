// McpPageTests: the pure rules of the MCP page's Servers tab (docs/prd-mcp-layout.md): row building from the two payloads,
// the same name under two project roots, unknown health, which rows get a switch, search and owner filtering with the
// count, the selection after a reload, arrow keys, the overlay threshold and the Activity filters.

import Foundation

private func managed(_ name: String, status: String = "idle", enabled: Bool = true, kind: String = "stdio", auth: String = "none",
                     pending: Bool = false, imported: Bool = false, tools: Int = 0) -> [String: Any] {
    var def: [String: Any] = ["name": name, "kind": kind]
    if imported { def["importedFrom"] = ["client": "claude", "name": name] }
    return ["definition": def, "status": status, "enabled": enabled, "auth": auth, "toolCount": tools, "pending": pending]
}

private func client(_ c: String, _ name: String, project: String? = nil, kind: String = "stdio", enabled: Bool? = nil) -> [String: Any] {
    var source: [String: Any] = ["client": c, "name": name]
    if let project { source["project"] = project }
    var item: [String: Any] = ["source": source, "kind": kind]
    if let enabled { item["enabled"] = enabled }
    return item
}

func runMcpPageTests() {
    test("nested gateway: recognition is separate from the opt-in") {
        func row(_ extra: [String: Any]) -> McpRow {
            McpPageLogic.rows(servers: [managed("nested").merging(extra) { $1 }], clients: [], health: [:])[1]
        }
        check(!row([:]).offersSearchInside && !row([:]).searchInside, "older daemon")
        check(row(["nested": true]).offersSearchInside && !row(["nested": true]).searchInside, "recognition alone is off")
        check(row(["searchInside": true]).offersSearchInside, "can turn off if pair disappears")
        check(!row(["pending": true, "nested": true]).offersSearchInside, "pending cannot opt in")
    }
    let servers = [managed("ElevenLabs", status: "idle", imported: true, tools: 3), managed("docs", status: "disabled", enabled: false, kind: "remote", auth: "oauth"),
                   managed("agent-added", pending: true)]
    let clients = [client("codex", "docs", kind: "http", enabled: false), client("claude", "tavily", kind: "http"),
                   client("claude", "workspace", project: "/work/alpha"), client("claude", "workspace", project: "/work/beta"),
                   client("opencode", "toggle-me", enabled: true), client("opencode", "fixed"), client("claude", "Muya-mcp")]
    let health: [McpHealthKey: String] = [McpHealthKey(name: "tavily", project: nil): "connected",
                                          McpHealthKey(name: "workspace", project: "/work/alpha"): "needs_login",
                                          McpHealthKey(name: "Muya-mcp", project: nil): "failed"]
    let rows = McpPageLogic.rows(servers: servers, clients: clients, health: health)

    test("McpPageTests: built-in first, managed in daemon order, clients by owner then name") {
        check(rows.map { $0.key } == ["builtin:muya", "muya:ElevenLabs", "muya:docs", "muya:agent-added",
                                  "client:claude:user:Muya-mcp", "client:claude:user:tavily", "client:claude:/work/alpha:workspace", "client:claude:/work/beta:workspace",
                                  "client:codex:user:docs", "client:opencode:user:fixed", "client:opencode:user:toggle-me"], "stable order and keys: \(rows.map { $0.key })")
        check(rows.map { $0.key } == McpPageLogic.rows(servers: servers, clients: clients.reversed(), health: health).map { $0.key }, "input order of clients does not change the list")
        check(Set(rows.map { $0.key }).count == rows.count, "every key is unique")
    }

    test("McpPageTests: one name under two project roots stays two rows") {
        let same = rows.filter { $0.name == "workspace" }
        check(same.count == 2 && same[0].key != same[1].key, "two rows")
        check(same[0].scope == "Project · alpha" && same[1].scope == "Project · beta", "scope names the project")
        check(same[0].scopePath == "/work/alpha" && same[1].scopePath == "/work/beta", "the full path is kept")
        // a second entry with the very same key must still get its own key
        let dup = McpPageLogic.rows(servers: [], clients: [client("codex", "x"), client("codex", "x")], health: [:])
        check(Set(dup.map { $0.key }).count == dup.count, "defensive suffix for identical keys")
    }

    test("McpPageTests: status — missing health is Unknown, reported health keeps its tone") {
        func row(_ key: String) -> McpRow { rows.first { $0.key == key }! }
        check(row("client:claude:user:tavily").status == McpStatus(text: "Connected", tone: .ok), "connected")
        check(row("client:claude:/work/alpha:workspace").status == McpStatus(text: "Needs Login", tone: .warn), "needs login")
        check(row("client:claude:user:Muya-mcp").status.tone == .danger, "failed is a danger")
        check(row("client:claude:/work/beta:workspace").status == McpStatus(text: "Unknown", tone: .neutral), "no health line: Unknown")
        check(row("client:opencode:user:fixed").status.text == "Unknown", "opencode has no health: Unknown")
        check(row("client:codex:user:docs").status == McpStatus(text: "Disabled", tone: .muted), "a disabled entry says so")
        check(row("muya:agent-added").status.text == "Pending approval" && row("muya:agent-added").pending, "pending")
        check(row("muya:ElevenLabs").status == McpStatus(text: "Idle", tone: .neutral), "managed idle is normal, not a warning")
        check(row("builtin:muya").status == McpStatus(text: "Built-in", tone: .neutral), "built-in")
    }

    test("McpPageTests: connection and owner") {
        func row(_ key: String) -> McpRow { rows.first { $0.key == key }! }
        check(row("builtin:muya").connection == "Built-in", "built-in")
        check(row("muya:docs").connection == "Remote" && row("muya:ElevenLabs").connection == "Local", "managed")
        check(row("client:claude:user:tavily").connection == "Remote" && row("client:claude:user:Muya-mcp").connection == "Local", "client")
        check(Set(rows.map { $0.owner }) == ["Muya", "Claude", "Codex", "OpenCode"], "owners: \(Set(rows.map { $0.owner }))")
        check(McpPageLogic.ownerName(client: "opencode") == "OpenCode", "OpenCode spelling")
    }

    test("McpPageTests: the switch is offered for managed servers, Codex and OpenCode with a Bool only") {
        func sw(_ key: String) -> McpSwitchState { rows.first { $0.key == key }!.switchState }
        check(sw("muya:ElevenLabs") == .on && sw("muya:docs") == .off, "managed on and off")
        check(sw("muya:agent-added") == .none, "a pending server has no switch")
        check(sw("builtin:muya") == .none, "built-in")
        check(sw("client:claude:user:tavily") == .none && sw("client:claude:/work/alpha:workspace") == .none, "Claude is read-only")
        check(sw("client:codex:user:docs") == .off, "Codex follows its enabled flag")
        check(McpPageLogic.rows(servers: [], clients: [client("codex", "c")], health: [:])[1].switchState == .on, "Codex without a flag is on")
        check(sw("client:opencode:user:toggle-me") == .on, "OpenCode with a Bool")
        check(sw("client:opencode:user:fixed") == .none, "OpenCode without a Bool")
        check(rows.first { $0.key == "muya:docs" }!.oauthEligible == false, "a disabled OAuth server offers no login")
        check(McpPageLogic.rows(servers: [managed("o", status: "needs_login", auth: "oauth")], clients: [], health: [:])[1].oauthEligible, "an enabled OAuth server does")
        check(rows.first { $0.key == "muya:ElevenLabs" }!.importedFrom, "imported servers can move back")
    }

    test("McpPageTests: search over name, owner and scope, the owner filter and the count") {
        func keys(_ q: String, _ owner: String = McpPageLogic.allOwners) -> [String] { McpPageLogic.filter(rows, query: q, owner: owner).map(\.key) }
        check(keys("").count == rows.count, "no query lists everything")
        check(keys("tavily") == ["client:claude:user:tavily"], "by name")
        check(keys("TAVILY") == ["client:claude:user:tavily"], "case does not matter")
        check(keys("codex") == ["client:codex:user:docs"], "by owner")
        check(keys("beta") == ["client:claude:/work/beta:workspace"], "by project name")
        check(keys("/work/alpha") == ["client:claude:/work/alpha:workspace"], "by full project path")
        check(keys("workspace claude").count == 2 && keys("workspace codex").isEmpty, "every word must match")
        check(keys("", "Codex") == ["client:codex:user:docs"], "owner filter")
        check(keys("docs", "Muya") == ["muya:docs"] && keys("docs").count == 2, "owner narrows a shared name")
        check(keys("zzz").isEmpty, "no match")
        check(McpPageLogic.countText(shown: 2, total: rows.count) == "2 of \(rows.count) servers", "count text includes the built-in row")
        check(McpPageLogic.countText(shown: 1, total: 1) == "1 of 1 server", "singular")
    }

    test("McpPageTests: the selection survives a reload while its row exists and is cleared when it is gone") {
        check(McpPageLogic.reconcile(selection: "muya:docs", rows: rows) == "muya:docs", "kept")
        check(McpPageLogic.reconcile(selection: nil, rows: rows) == nil, "none stays none")
        let after = McpPageLogic.rows(servers: [managed("ElevenLabs")], clients: [], health: [:])
        check(McpPageLogic.reconcile(selection: "muya:docs", rows: after) == nil, "cleared when the row vanished")
        check(McpPageLogic.reconcile(selection: "client:claude:/work/alpha:workspace", rows: rows) != nil, "a project row is kept by its path")
        var hidden = McpPageLogic.filter(rows, query: "tavily", owner: McpPageLogic.allOwners)
        check(McpPageLogic.reconcile(selection: "muya:docs", rows: rows) == "muya:docs" && !hidden.contains { $0.key == "muya:docs" }, "a filtered-out row stays selected")
        hidden.removeAll()
    }

    test("McpPageTests: arrow keys, Return and Escape (focus and selection restoration)") {
        let keys = ["a", "b", "c"]
        check(McpPageLogic.move(keys, from: nil, by: 1) == "a", "Down from nothing picks the first")
        check(McpPageLogic.move(keys, from: nil, by: -1) == "c", "Up from nothing picks the last")
        check(McpPageLogic.move(keys, from: "a", by: 1) == "b" && McpPageLogic.move(keys, from: "b", by: -1) == "a", "step")
        check(McpPageLogic.move(keys, from: "c", by: 1) == "c" && McpPageLogic.move(keys, from: "a", by: -1) == "a", "stops at both ends")
        check(McpPageLogic.move(keys, from: "gone", by: 1) == "a", "a vanished selection starts over")
        check(McpPageLogic.move([], from: "a", by: 1) == nil, "empty list")

        var docked = McpPageLogic.InspectorState()
        check(!docked.visible, "no selection initially")
        docked.select("a", open: false)
        check(docked.visible, "docked: a selection shows the inspector")
        check(docked.escape() && docked.selection == nil && !docked.visible, "Escape closes it and clears the selection")
        check(!docked.escape(), "Escape with nothing open goes on to the page")

        var overlay = McpPageLogic.InspectorState(); overlay.overlay = true
        overlay.select("a", open: false)
        check(!overlay.visible, "overlay: arrow-key selection does not cover the list")
        overlay.select("b", open: true)
        check(overlay.visible && overlay.selection == "b", "a click or Return opens it")
        check(overlay.escape() && !overlay.visible && overlay.selection == "b", "Escape is Back: the selection stays")
        overlay.select("b", open: true); overlay.select(nil, open: false)
        check(!overlay.visible && !overlay.overlayOpen, "losing the selection closes the overlay")
    }

    test("McpPageTests: overlay threshold, scroll restoration and tab titles") {
        check(McpPageLogic.usesOverlay(width: 1049.5) && !McpPageLogic.usesOverlay(width: 1050), "1050 pt is the line")
        check(McpPageLogic.restoredOffset(previous: 300, contentHeight: 1000, visibleHeight: 400) == 300, "kept")
        check(McpPageLogic.restoredOffset(previous: 900, contentHeight: 1000, visibleHeight: 400) == 600, "never past the new end")
        check(McpPageLogic.restoredOffset(previous: 50, contentHeight: 200, visibleHeight: 400) == 0, "short list")
        check(McpPageLogic.restoredOffset(previous: -4, contentHeight: 1000, visibleHeight: 400) == 0, "never negative")
        check(McpTab.title(.gateway, gatewayMode: "compact") == "Gateway · Compact" && McpTab.title(.gateway, gatewayMode: nil) == "Gateway", "mode in the Gateway tab")
        check(McpTab.title(.servers, gatewayMode: "compact") == "Servers", "other tabs keep their name")
        check(McpTab.title(.servers, gatewayMode: nil, count: 14) == "Servers  14" && McpTab.title(.gateway, gatewayMode: "full", unsaved: true) == "Gateway · Full •", "counts and the mark for unsaved changes")
        check(McpTab.allCases.map(\.title) == ["Servers", "Inventory", "Activity", "Gateway", "Always allowed"], "tab order")
        check(McpSubtab.allCases.map(\.title) == ["Overview", "Configuration", "Tools", "Diagnostics"] && McpSubtab.named("diagnostics") == .diagnostics, "sub-tabs")
    }

    test("McpPageTests: Activity filters are local") {
        let recs: [[String: Any]] = [["tool": "a", "outcome": "ok"], ["tool": "b", "outcome": "tool_error"], ["tool": "a", "outcome": "timeout"], ["tool": "", "outcome": "output_truncated"]]
        check(McpPageLogic.activity(recs, tool: nil, failuresOnly: false).count == 4, "everything")
        check(McpPageLogic.activity(recs, tool: nil, failuresOnly: true).map { $0["tool"] as! String } == ["b", "a"], "failures only")
        check(McpPageLogic.activity(recs, tool: "a", failuresOnly: true).count == 1, "tool and failures")
        check(McpPageLogic.toolsSeen(recs) == ["a", "b"], "tools seen, sorted, without blanks")
        check(McpPageLogic.isFailure(outcome: "server_disabled") && !McpPageLogic.isFailure(outcome: "ok") && !McpPageLogic.isFailure(outcome: ""), "what counts as a failure")
    }

    test("McpPageTests: a payload without tools or names does not break row building") {
        let odd = McpPageLogic.rows(servers: [["definition": ["kind": "stdio"]], ["nonsense": 1], managed("t", tools: 2)], clients: [["source": ["name": "x"]], ["kind": "stdio"]], health: [:])
        check(odd.map { $0.key } == ["builtin:muya", "muya:t"], "rows without a name are skipped: \(odd.map { $0.key })")
        check(odd[1].toolCount == 2 && odd[1].toolNames.isEmpty, "tool names are optional")
        let named = McpPageLogic.rows(servers: [["definition": ["name": "n", "kind": "stdio"], "tools": [["name": "x"], "y"], "toolCount": 2]], clients: [], health: [:])
        check(named[1].toolNames == ["x", "y"], "tools given as names or objects")
    }
}
