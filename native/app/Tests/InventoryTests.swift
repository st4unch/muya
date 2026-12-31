// InventoryLogicTests: the app-side rules of the unified Resources inventory (PRD AC22).

import Foundation

private func mk(_ id: String, kind: String = "mcp", name: String? = nil, origin: String = "user", state: String = "active", root: String = "", rootStates: [String: String] = [:],
                pluginScope: String = "", pluginId: String = "", file: String = "", diagnostics: [String] = [], stale: Bool = false) -> InventoryItem {
    var i = InventoryItem()
    i.id = id; i.kind = kind; i.name = name ?? id; i.origin = origin; i.state = state; i.root = root; i.rootStates = rootStates
    i.pluginScope = pluginScope; i.pluginId = pluginId; i.file = file; i.diagnostics = diagnostics; i.stale = stale; i.tool = "claude"
    return i
}

func runInventoryLogicTests() {
    let X = "/w/x", Y = "/w/y"

    test("InventoryLogicTests: the All filter keeps every item of the tab, with the item's own state") {
        var s = InventorySnapshot()
        s.items = [mk("a", rootStates: [X: "overridden"]), mk("b", root: X), mk("c", kind: "skill"), mk("d", kind: "command"), mk("e", kind: "plugin"), mk("f", kind: "agent"), mk("g", kind: "hook")]
        check(InventoryLogic.items(s, tab: .mcps, root: nil, query: "").map(\.id) == ["a", "b"], "all mcps")
        check(InventoryLogic.items(s, tab: .skills, root: nil, query: "").map(\.id) == ["c", "d"], "skills tab holds skills and commands")
        check(InventoryLogic.items(s, tab: .plugins, root: nil, query: "").count == 1 && InventoryLogic.items(s, tab: .agents, root: nil, query: "").count == 1 && InventoryLogic.items(s, tab: .hooks, root: nil, query: "").count == 1, "one each")
        check(InventoryLogic.effectiveState(s.items[0], in: nil) == "active", "All shows state, not rootStates")
        check(InventoryLogic.items(s, tab: .mcps, root: nil, query: "B").map(\.id) == ["b"], "query is case-insensitive")
    }

    test("InventoryLogicTests: the per-root filter is one rule: no root and not project/local scope, or root equals X") {
        let plugX = mk("px", kind: "plugin", origin: "user", root: X, pluginScope: "project")
        let plugXc = mk("pxc", kind: "mcp", origin: "plugin", root: X, pluginScope: "project")
        let plugY = mk("py", kind: "plugin", root: Y, pluginScope: "project")
        let plugNone = mk("pn", kind: "plugin", root: "", pluginScope: "project")
        let plugLocalNone = mk("pl", kind: "plugin", root: "", pluginScope: "local")
        let plugUser = mk("pu", kind: "plugin", pluginScope: "user")
        let plugEmpty = mk("pe", kind: "plugin", pluginScope: "")
        let global = mk("g", rootStates: [X: "disabled"])
        let rooted = mk("r", root: X)
        for (it, inX, inY) in [(plugX, true, false), (plugXc, true, false), (plugY, false, true), (plugNone, false, false), (plugLocalNone, false, false), (plugUser, true, true), (plugEmpty, true, true), (global, true, true), (rooted, true, false)] {
            check(InventoryLogic.applies(it, in: X) == inX, "\(it.id) in X")
            check(InventoryLogic.applies(it, in: Y) == inY, "\(it.id) in Y")
            check(InventoryLogic.applies(it, in: nil), "\(it.id) in All")
        }
        check(InventoryLogic.effectiveState(global, in: X) == "disabled" && InventoryLogic.effectiveState(global, in: Y) == "active", "effective state from rootStates")
        var s = InventorySnapshot(); s.items = [plugX, plugY, plugNone, plugUser, global]
        check(InventoryLogic.items(s, tab: .plugins, root: X, query: "").map(\.id) == ["px", "pu"], "plugins in X")
        check(InventoryLogic.items(s, tab: .plugins, root: nil, query: "").count == 4, "plugins in All")
    }

    test("InventoryLogicTests: the Compare matrix is absent where the item does not apply, else the effective state") {
        let items = [mk("u1"), mk("shared-u", name: "shared", rootStates: [X: "overridden"]), mk("shared-l", name: "shared", origin: "local", root: X), mk("u2", rootStates: [X: "disabled"]), mk("p1", origin: "project", state: "pending", root: X)]
        let m = InventoryLogic.compare(items, roots: [X, Y])
        check(m.map(\.cells) == [["active", "active"], ["overridden", "active"], ["active", nil], ["disabled", "active"], ["pending", nil]], "matrix \(m.map(\.cells))")
        check(InventoryLogic.cell("active") == .filled, "filled dot")
        check(InventoryLogic.cell("overridden") == .hollow("Overridden"), "hollow dot with the state label")
        check(InventoryLogic.cell(nil) == .dash, "dash")
    }

    test("InventoryLogicTests: every wire value of the label table maps to its label") {
        func o(_ origin: String, _ pid: String = "") -> String { InventoryLogic.originLabel(mk("x", origin: origin, pluginId: pid)) }
        check(o("user") == "Global" && o("local") == "Project (local)" && o("project") == "Project file", "origins 1")
        check(o("plugin", "plug@mkt") == "Plugin: plug" && o("plugin", "bare") == "Plugin: bare", "plugin origin names the plugin")
        check(o("managed") == "Managed" && o("synced") == "claude.ai sync" && o("unknown") == "Unknown (reported by codex)", "origins 2")
        let st = ["active": "Active", "disabled": "Disabled", "pending": "Pending approval", "overridden": "Overridden", "blocked": "Blocked by managed policy",
                  "unreferenced": "Not referenced by any scanned settings or plugin hook", "unknown": "Unknown"]
        for (k, v) in st { check(InventoryLogic.stateLabel(k) == v, "state \(k)") }
        let dg = ["missing-script": "Script missing", "skill-file-case": "Skill file is not spelled SKILL.md", "inline-mcp-servers": "Defines its own MCP servers (not listed)",
                  "from-parent-folder": "From a parent folder", "marketplace-entry-components": "Marketplace entry adds components (not listed)", "symlink-escape": "Links outside the project (not opened)"]
        for (k, v) in dg { check(InventoryLogic.diagnosticLabel(k) == v, "diagnostic \(k)") }
        check(InventoryLogic.diagnosticLabel("symlink-escape") == "Links outside the project (not opened)", "symlink-escape label")
        check(InventoryLogic.staleLabel(scannedAt: 1000, now: 1000 + 600) == "Last known, scanned 10 min ago", "stale mark with relative time")
        check(InventoryLogic.subtitle(mk("x", stale: true), root: nil).hasSuffix("Last known"), "stale mark on the row")
        let src: [(String, String, String, String)] = [
            ("stale", "cli-missing", "", "Showing last known rows (tool not runnable)"), ("stale", "cli-failed", "", "Showing last known rows (failed)"),
            ("stale", "timeout", "", "Showing last known rows (timed out)"), ("stale", "wrong-type", "", "Showing last known rows (unreadable answer)"),
            ("stale", "budget-exhausted", "", "Showing last known rows (skipped)"),
            ("partial", "synced-layout-unknown", "", "claude.ai sync folder has an unrecognized layout — states unknown"),
            ("missing", "config-not-found", "", "Not installed or no config found"),
            ("missing", "cli-missing", "absent", "Tool not installed — names from its config file only"), ("missing", "cli-missing", "timed-out", "lookup timed out"),
            ("partial", "codex-config-headers-only", "", "Names only (config.toml is not fully read)"),
            ("partial", "mcp-policy-not-evaluated", "", "Allow / deny policy present — states may differ"),
            ("timeout", "timeout", "", "Timed out"), ("skipped", "budget-exhausted", "", "Skipped (budget)"),
        ]
        for (a, b, c, want) in src { check(InventoryLogic.sourceLabel(status: a, code: b, toolLookup: c) == want, "source \(a)/\(b)/\(c)") }
        check(InventoryLogic.warningLabel("catalog-unreadable") == "Marketplace catalog unreadable — default state unknown", "catalog-unreadable")
        check(InventoryLogic.warningLabel("skills-dir-plugin-not-scanned") == "Plugin folder inside a skills folder — not scanned", "skills-dir")
        check(InventoryLogic.warningLabel("install-missing") == "Plugin files missing" && InventoryLogic.warningLabel("path-escape") == "Plugin path outside the plugins folder", "plugin warnings")
        check(InventoryLogic.warningLabel("unknown-format-version") == "Unrecognized file version — read with the known rules", "format version")
        var snap = InventorySnapshot(); snap.state = "never"
        check(InventoryLogic.snapshotLabel(snap, now: 0) == "Not scanned yet", "never")
        snap.state = "scanning"; check(InventoryLogic.snapshotLabel(snap, now: 0) == "Scanning…", "scanning")
        snap.state = "ready"; snap.scannedAt = 100; check(InventoryLogic.snapshotLabel(snap, now: 100 + 7200) == "Scanned 2 h ago", "ready with relative time")
    }

    test("InventoryLogicTests: the mode decision follows the error text and the enabled flag") {
        check(InventoryLogic.mode(errorMessage: "unknown method 'resources.inventory'", enabled: nil) == .fallback, "old daemon")
        check(InventoryLogic.mode(errorMessage: nil, enabled: false) == .fallback, "off switch")
        check(InventoryLogic.mode(errorMessage: nil, enabled: true) == .inventory, "inventory")
        check(InventoryLogic.mode(errorMessage: "BadRequest: resources.inventory is app-only", enabled: nil) == .inventory, "another error stays inventory")
        check(InventoryLogic.mode(errorMessage: "the unknown method 'x'", enabled: nil) == .inventory, "prefix match only")
    }

    test("InventoryLogicTests: every event and every reconnect reloads, whatever the generation") {
        check(InventoryLogic.reloads(onEvent: "resources.inventory_changed"), "event reloads")
        check(!InventoryLogic.reloads(onEvent: "muya://other"), "other events do not")
        check(InventoryLogic.reloads(onReconnect: 5, read: 5) && InventoryLogic.reloads(onReconnect: 5, read: 2) && InventoryLogic.reloads(onReconnect: nil, read: 1), "reconnect reloads, equal or lower generation too")
        check(InventoryLogic.skipsReload(refreshReply: 3, held: 3) && !InventoryLogic.skipsReload(refreshReply: 4, held: 3) && !InventoryLogic.skipsReload(refreshReply: 1, held: nil), "number only saves a reload inside a connection")
    }

    test("InventoryLogicTests: inventory mode renders inventory rows only, fallback the legacy model only") {
        check(InventoryLogic.rowSource(.inventory) == .inventory && InventoryLogic.rowSource(.fallback) == .legacy, "row source")
    }

    test("InventoryLogicTests: the detail decision of D25 opens only the scanner-set file") {
        check(InventoryLogic.detail(for: mk("s", kind: "skill", file: "/h/.claude/skills/s/SKILL.md")) == .file("/h/.claude/skills/s/SKILL.md"), "skill")
        check(InventoryLogic.detail(for: mk("a", kind: "agent", file: "/h/a.md")) == .file("/h/a.md"), "agent")
        check(InventoryLogic.detail(for: mk("c", kind: "command", file: "/h/c.md")) == .file("/h/c.md"), "command")
        check(InventoryLogic.detail(for: mk("o", kind: "hook", name: "orphan.sh", state: "unreferenced", file: "/h/hooks/orphan.sh")) == .file("/h/hooks/orphan.sh"), "unreferenced script")
        check(InventoryLogic.detail(for: mk("h", kind: "hook")) == .fields, "hook handler: no file")
        check(InventoryLogic.detail(for: mk("m")) == .fields && InventoryLogic.detail(for: mk("p", kind: "plugin")) == .fields, "mcp and plugin: fields")
        check(InventoryLogic.detail(for: mk("ic", kind: "command", file: "")) == .fields, "inline command: empty file")
        check(InventoryLogic.detail(for: mk("e", kind: "agent", file: "/x", diagnostics: ["symlink-escape"])) == .fields, "an escaping row opens nothing")
        let text = InventoryLogic.fieldsText(mk("h", kind: "hook", name: "PreToolUse"), root: nil)
        check(text.contains("Name: PreToolUse") && text.contains("State: Active"), "fields text")
    }

    test("InventoryLogicTests: hook rows show the matcher and safe script path") {
        var hook = mk("h", kind: "hook", name: "PreToolUse")
        hook.matcher = "Bash"; hook.command = "~/scripts/check.sh"; hook.script = "check.sh"
        var snapshot = InventorySnapshot(); snapshot.items = [hook]
        check(InventoryLogic.title(hook).contains("Bash") && InventoryLogic.detailLine(hook) == hook.command, "show the matcher and path")
        check(InventoryLogic.items(snapshot, tab: .hooks, root: nil, query: "Bash") == [hook], "find a hook by matcher")
    }

    test("InventoryLogicTests: the snapshot parses from the daemon's JSON; the row key is the item id") {
        let json: [String: Any] = ["enabled": true, "state": "ready", "generation": 3, "scannedAt": 10, "roots": [X], "refreshing": true,
            "tools": [["tool": "codex", "installed": true, "version": "1", "lookup": "found", "path": "/p"]],
            "sources": [["id": "claude:config", "tool": "claude", "path": "/p", "root": "", "status": "ok", "code": "", "scannedAt": 10]],
            "warnings": [["code": "parse-error", "path": "/f", "source": "claude:mcp:project"]],
            "items": [["id": "i1", "kind": "mcp", "name": "n", "origin": "user", "state": "active", "rootStates": [X: "disabled"], "diagnostics": ["from-parent-folder"], "file": ""], ["name": "no id"]]]
        let s = InventorySnapshot(json: json)
        check(s?.generation == 3 && s?.refreshing == true && s?.roots == [X] && s?.items.count == 1, "fields")
        check(s?.items.first?.id == "i1" && s?.items.first?.rootStates[X] == "disabled" && s?.tools.first?.installed == true && s?.warnings.first?.code == "parse-error", "nested")
        check(InventorySnapshot(json: "x") == nil, "garbage refused")
    }
}
