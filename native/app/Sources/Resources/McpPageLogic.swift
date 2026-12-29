// The pure rules of the MCP page (docs/prd-mcp-layout.md): which rows the Servers tab lists, how a server is
// owned, connected and switched, how a query and an owner filter narrow the list, which row stays selected after a
// reload and how the arrow keys move. No AppKit; the views only draw what this returns.

import Foundation

enum McpTab: Int, CaseIterable {
    case servers, inventory, activity, gateway, rules

    var title: String { ["Servers", "Inventory", "Activity", "Gateway", "Always allowed"][rawValue] }

    /// The Gateway tab carries the current tool mode ("Gateway · Compact") once it is known.
    static func title(_ tab: McpTab, gatewayMode: String?, count: Int? = nil, unsaved: Bool = false) -> String {
        guard tab == .gateway else { return tab.title + (count.map { "  \($0)" } ?? "") }
        let mode = gatewayMode ?? ""
        return tab.title + (mode.isEmpty ? "" : " · " + mode.prefix(1).uppercased() + mode.dropFirst()) + (unsaved ? " •" : "")
    }
}

enum McpRowKind: String { case builtin, managed, client }

/// The inspector's own tabs for the selected server.
enum McpSubtab: Int, CaseIterable {
    case overview, configuration, tools, diagnostics
    var title: String { ["Overview", "Configuration", "Tools", "Diagnostics"][rawValue] }
    static func named(_ name: String) -> McpSubtab? { allCases.first { $0.title.lowercased() == name.lowercased() } }
}

enum McpTone { case ok, warn, danger, neutral, muted }

struct McpStatus: Equatable {
    var text: String
    var tone: McpTone
}

/// What the Enabled column offers: nothing ("—") or a switch that is on or off.
enum McpSwitchState: Equatable {
    case none, on, off
    var offered: Bool { self != .none }
    var isOn: Bool { self == .on }
}

/// A Claude health line belongs to a name in one project (nil: the user's own config).
struct McpHealthKey: Hashable {
    let name: String
    let project: String?
}

struct McpRow {
    var key: String
    var kind: McpRowKind
    var name: String
    var owner: String
    var scope: String
    /// The full project path (tooltip, search); empty when the scope is not a project.
    var scopePath = ""
    var connection: String
    var status: McpStatus
    var switchState: McpSwitchState
    var pending = false
    var auth = ""
    var toolCount: Int?
    var toolNames: [String] = []
    var nested = false
    var searchInside = false
    static let searchInsideTitle = "Search inside this gateway"
    static let searchInsideHelp = "What agents search for is sent to this server."
    static let searchInsideHint = "This server has its own search and run tools. Turn this on so agents can find what is behind it."
    var offersSearchInside: Bool { kind == .managed && !pending && (nested || searchInside) }
    var source = ""
    /// The client id of a client row (`claude`, `codex`, `opencode`).
    var client = ""
    var definition: [String: Any]?
    var clientSource: [String: Any]?
    var importedFrom = false
    var oauthEligible = false
    var unsandboxed = false
    var addedBy: String?
    var ruleHost: String?
    var expiry: String?
    var lastCall: String?

    /// Everything the list draws for this row: equal signatures mean the row view can stay as it is.
    var signature: String {
        [key, name, owner, scope, connection, status.text, "\(status.tone)", "\(switchState)", "\(pending)"].joined(separator: "\u{1f}")
    }
}

enum McpPageLogic {
    static let allOwners = "All owners"
    static let ownerFilters = [allOwners, "Muya", "Claude", "Codex", "OpenCode"]
    /// Below this content width the inspector becomes an overlay with a Back button.
    static let overlayWidth: CGFloat = 1050
    /// The drawer beside the table while the Tools of a server Muya runs are open: wide enough for names, badges and a 2-line description.
    static let toolsDrawerWidth: CGFloat = 560
    static let rowHeight: CGFloat = 44
    static let activityRecords = 80

    // MARK: Rows

    static func ownerName(client: String) -> String {
        switch client.lowercased() {
        case "claude": return "Claude"
        case "codex": return "Codex"
        case "opencode": return "OpenCode"
        default: return client.isEmpty ? "Client" : client.prefix(1).uppercased() + client.dropFirst()
        }
    }

    static func builtinRow() -> McpRow {
        McpRow(key: "builtin:muya", kind: .builtin, name: "Muya", owner: "Muya", scope: "Muya", connection: "Built-in",
               status: McpStatus(text: "Built-in", tone: .neutral), switchState: .none, auth: "None", source: "Built-in Muya tools")
    }

    private static func pretty(_ raw: String) -> String { raw.replacingOccurrences(of: "_", with: " ").capitalized }

    /// The reported state of a Claude server: green when connected, red when it failed, amber when it waits for a person.
    static func healthStatus(_ raw: String) -> McpStatus {
        let text = pretty(raw)
        let low = raw.lowercased()
        if low.contains("fail") || low.contains("error") { return McpStatus(text: text, tone: .danger) }
        if low.contains("need") || low.contains("auth") || low.contains("login") || low.contains("pending") { return McpStatus(text: text, tone: .warn) }
        if low.contains("connect") || low.contains("running") || low.contains("ok") { return McpStatus(text: text, tone: .ok) }
        return McpStatus(text: text, tone: .neutral)
    }

    static func managedStatus(_ raw: String) -> McpStatus {
        switch raw {
        case "running": return McpStatus(text: "Running", tone: .ok)
        case "idle": return McpStatus(text: "Idle", tone: .neutral)
        case "disabled": return McpStatus(text: "Disabled", tone: .muted)
        case "needs_login": return McpStatus(text: "Needs login", tone: .warn)
        case "error": return McpStatus(text: "Error", tone: .danger)
        case "pending_approval": return McpStatus(text: "Pending approval", tone: .warn)
        default: return McpStatus(text: pretty(raw), tone: .neutral)
        }
    }

    private static func toolNames(_ value: Any?) -> [String] {
        guard let list = value as? [Any] else { return [] }
        return list.compactMap { ($0 as? String) ?? ($0 as? [String: Any])?["name"] as? String }
    }

    /// The managed servers (`gateway.servers`), the other clients' entries (`gateway.client_entries`) and the health lines
    /// as one stable list: the built-in entry, the managed servers in the order the daemon keeps them, then clients by owner,
    /// name and project. A name that appears under two project roots stays two rows because the key carries the full path.
    static func rows(servers: [[String: Any]], clients: [[String: Any]], health: [McpHealthKey: String]) -> [McpRow] {
        var out = [builtinRow()]
        for entry in servers {
            guard let definition = entry["definition"] as? [String: Any], let name = definition["name"] as? String else { continue }
            let pending = entry["pending"] as? Bool == true
            let raw = entry["status"] as? String ?? "idle"
            let enabled = entry["enabled"] as? Bool == true
            let auth = entry["auth"] as? String ?? "none"
            var row = McpRow(key: "muya:" + name, kind: .managed, name: name, owner: "Muya", scope: "Muya",
                             connection: definition["kind"] as? String == "remote" ? "Remote" : "Local",
                             status: managedStatus(pending ? "pending_approval" : raw),
                             switchState: pending ? .none : (enabled ? .on : .off), pending: pending,
                             auth: auth == "none" ? "None" : pretty(auth))
            row.nested = entry["nested"] as? Bool == true
            row.searchInside = entry["searchInside"] as? Bool == true
            row.toolCount = entry["toolCount"] as? Int ?? 0
            row.toolNames = toolNames(entry["tools"] ?? definition["tools"])
            row.source = definition["importedFrom"] != nil ? "Moved into Muya from a client" : "Muya gateway"
            row.definition = definition
            row.importedFrom = definition["importedFrom"] != nil
            row.oauthEligible = auth == "oauth" && raw != "disabled" && !pending
            row.unsandboxed = entry["unsandboxed"] as? Bool == true
            row.ruleHost = (entry["rule"] as? [String: Any])?["host"] as? String
            row.addedBy = (entry["addedBy"] as? [String: Any])?["session"] as? String
            row.expiry = entry["tokenExpiry"] as? String
            row.lastCall = entry["lastCall"] as? String
            out.append(row)
        }
        var clientRows: [McpRow] = []
        for item in clients {
            guard let source = item["source"] as? [String: Any], let name = source["name"] as? String,
                  let client = source["client"] as? String else { continue }
            let project = source["project"] as? String
            let enabledValue = item["enabled"] as? Bool
            let eligible = client == "codex" || (client == "opencode" && enabledValue != nil)
            let status: McpStatus
            if enabledValue == false { status = McpStatus(text: "Disabled", tone: .muted) }
            else if client == "claude", let raw = health[McpHealthKey(name: name, project: project)] { status = healthStatus(raw) }
            else { status = McpStatus(text: "Unknown", tone: .neutral) }
            let owner = ownerName(client: client)
            var row = McpRow(key: "client:\(client):\(project ?? "user"):\(name)", kind: .client, name: name, owner: owner,
                             scope: project.map { "Project · " + URL(fileURLWithPath: $0).lastPathComponent } ?? "User",
                             scopePath: project ?? "", connection: item["kind"] as? String == "stdio" ? "Local" : "Remote",
                             status: status, switchState: eligible ? ((enabledValue ?? true) ? .on : .off) : .none)
            row.auth = "Not reported"
            row.source = owner + (project == nil ? " user configuration" : " project configuration")
            row.client = client
            row.clientSource = source
            row.toolNames = toolNames(item["tools"])
            if !row.toolNames.isEmpty { row.toolCount = row.toolNames.count }
            clientRows.append(row)
        }
        func rank(_ c: String) -> Int { ["claude": 0, "codex": 1, "opencode": 2][c] ?? 3 }
        clientRows.sort { a, b in
            if rank(a.client) != rank(b.client) { return rank(a.client) < rank(b.client) }
            let (x, y) = (a.name.lowercased(), b.name.lowercased())
            if x != y { return x < y }
            return a.scopePath < b.scopePath
        }
        out += clientRows
        var seen: [String: Int] = [:]
        for i in out.indices {
            seen[out[i].key, default: 0] += 1
            if seen[out[i].key]! > 1 { out[i].key += "#\(seen[out[i].key]!)" }
        }
        return out
    }

    // MARK: Filtering

    /// Every word of `query` must appear in the name, owner or scope (the full project path counts as scope).
    static func filter(_ rows: [McpRow], query: String, owner: String) -> [McpRow] {
        let words = query.lowercased().split(whereSeparator: { $0 == " " || $0 == "\t" }).map(String.init)
        return rows.filter { row in
            if owner != allOwners, row.owner != owner { return false }
            if words.isEmpty { return true }
            let hay = [row.name, row.owner, row.scope, row.scopePath].joined(separator: " ").lowercased()
            return words.allSatisfy { hay.contains($0) }
        }
    }

    static func countText(shown: Int, total: Int) -> String { "\(shown) of \(total) server\(total == 1 ? "" : "s")" }

    // MARK: Selection and keys

    /// The selection after a reload: kept while its row still exists (even when the query hides it), cleared once it is gone.
    static func reconcile(selection: String?, rows: [McpRow]) -> String? {
        guard let selection, rows.contains(where: { $0.key == selection }) else { return nil }
        return selection
    }

    /// Up / down over the listed keys. Nothing selected: Down picks the first row, Up the last. At either end it stays.
    static func move(_ keys: [String], from current: String?, by delta: Int) -> String? {
        guard !keys.isEmpty else { return nil }
        guard let current, let at = keys.firstIndex(of: current) else { return delta >= 0 ? keys.first : keys.last }
        return keys[min(max(at + delta, 0), keys.count - 1)]
    }

    static func usesOverlay(width: CGFloat) -> Bool { width < overlayWidth }

    /// 380 to 480 points; over a table narrower than 700 points it takes the whole width.
    static func drawerWidth(available w: CGFloat, overlay: Bool, wide: Bool) -> CGFloat {
        if overlay { return w < 700 ? w : min(max(w * 0.45, 380), 480) }
        return wide ? toolsDrawerWidth : min(max(w * 0.3, 380), 480)
    }

    /// The list's scroll offset after its rows were rebuilt: the old offset, but never past the new end.
    static func restoredOffset(previous: CGFloat, contentHeight: CGFloat, visibleHeight: CGFloat) -> CGFloat {
        min(max(previous, 0), max(0, contentHeight - visibleHeight))
    }

    // MARK: Inspector visibility (docked or overlay)

    struct InspectorState: Equatable {
        var selection: String?
        var overlay = false
        /// A click or Return opened the overlay; the arrow keys alone do not.
        var overlayOpen = false
        var visible: Bool { selection != nil && (!overlay || overlayOpen) }

        mutating func select(_ key: String?, open: Bool) {
            selection = key
            if key == nil { overlayOpen = false } else if open { overlayOpen = true }
        }
        /// Escape: closes what is visible. Returns false when nothing was open (the key goes on to the page).
        mutating func escape() -> Bool {
            guard visible else { return false }
            if overlay { overlayOpen = false } else { selection = nil }
            return true
        }
    }

    // MARK: Activity

    static let failureFreeOutcomes: Set<String> = ["ok", "output_truncated"]
    static func isFailure(outcome: String) -> Bool { !outcome.isEmpty && !failureFreeOutcomes.contains(outcome) }

    /// The original tool name of a record: the canonical tool the audit noted (bare, or with the server in front), else the name it was called by.
    static func originalTool(_ r: [String: Any]) -> String {
        let server = r["server"] as? String ?? ""
        if let canonical = r["canonicalTool"] as? String, !canonical.isEmpty {
            return !server.isEmpty && canonical.hasPrefix(server + ".") ? String(canonical.dropFirst(server.count + 1)) : canonical
        }
        return r["tool"] as? String ?? ""
    }

    static func activity(_ records: [[String: Any]], tool: String?, failuresOnly: Bool) -> [[String: Any]] {
        records.filter { r in
            if let tool, !tool.isEmpty, r["tool"] as? String != tool, originalTool(r) != tool { return false }
            if failuresOnly, !isFailure(outcome: r["outcome"] as? String ?? "") { return false }
            return true
        }
    }

    static func toolsSeen(_ records: [[String: Any]]) -> [String] {
        Array(Set(records.compactMap { $0["tool"] as? String }.filter { !$0.isEmpty })).sorted()
    }
}
