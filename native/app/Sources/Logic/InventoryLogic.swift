// Logic of the unified Resources inventory (docs/prd-resources-inventory.md §5, §5.1), free of AppKit: the models of
// `resources.inventory`, the workspace filter, the Compare matrix, the wire value -> label table, the mode / reload /
// row-source / detail decisions. The page renders what these functions return.

import Foundation

// MARK: Models

struct InventoryItem: Equatable {
    var id = "", tool = "", kind = "", name = "", origin = "", pluginId = "", root = "", state = "", sourceId = "", sourcePath = ""
    var transport = "", command = "", urlHost = "", event = "", matcher = "", handlerType = "", script = "", mcpServer = "", mcpTool = ""
    var pluginScope = "", file = "", description = ""
    var rootStates: [String: String] = [:]
    var stale = false
    var diagnostics: [String] = []

    init() {}
    init?(json d: [String: Any]) {
        guard let id = d["id"] as? String, let kind = d["kind"] as? String else { return nil }
        func s(_ k: String) -> String { d[k] as? String ?? "" }
        self.id = id; self.kind = kind
        tool = s("tool"); name = s("name"); origin = s("origin"); pluginId = s("pluginId"); root = s("root"); state = s("state")
        sourceId = s("sourceId"); sourcePath = s("sourcePath"); transport = s("transport"); command = s("command"); urlHost = s("urlHost")
        event = s("event"); matcher = s("matcher"); handlerType = s("handlerType"); script = s("script"); mcpServer = s("mcpServer"); mcpTool = s("mcpTool")
        pluginScope = s("pluginScope"); file = s("file"); description = s("description")
        rootStates = (d["rootStates"] as? [String: String]) ?? [:]
        stale = d["stale"] as? Bool ?? false
        diagnostics = (d["diagnostics"] as? [String]) ?? []
    }
}

struct InventoryTool: Equatable {
    var tool: String, installed: Bool, version: String, lookup: String, path: String
    init?(json d: [String: Any]) {
        guard let t = d["tool"] as? String else { return nil }
        tool = t; installed = d["installed"] as? Bool ?? false; version = d["version"] as? String ?? ""; lookup = d["lookup"] as? String ?? ""; path = d["path"] as? String ?? ""
    }
}

struct InventorySource: Equatable {
    var id: String, tool: String, path: String, root: String, status: String, code: String, scannedAt: UInt64
    init?(json d: [String: Any]) {
        guard let i = d["id"] as? String else { return nil }
        id = i; tool = d["tool"] as? String ?? ""; path = d["path"] as? String ?? ""; root = d["root"] as? String ?? ""
        status = d["status"] as? String ?? ""; code = d["code"] as? String ?? ""; scannedAt = (d["scannedAt"] as? NSNumber)?.uint64Value ?? 0
    }
}

struct InventoryWarning: Equatable {
    var code: String, path: String, source: String
    init?(json d: [String: Any]) {
        guard let c = d["code"] as? String else { return nil }
        code = c; path = d["path"] as? String ?? ""; source = d["source"] as? String ?? ""
    }
}

struct InventorySnapshot: Equatable {
    var enabled = true, state = "never", refreshing = false
    var generation: UInt64 = 0, scannedAt: UInt64 = 0
    var roots: [String] = [], tools: [InventoryTool] = [], sources: [InventorySource] = [], items: [InventoryItem] = [], warnings: [InventoryWarning] = []

    init() {}
    init?(json v: Any) {
        guard let o = v as? [String: Any] else { return nil }
        func list<T>(_ k: String, _ make: ([String: Any]) -> T?) -> [T] { ((o[k] as? [[String: Any]]) ?? []).compactMap(make) }
        enabled = o["enabled"] as? Bool ?? true; state = o["state"] as? String ?? "never"; refreshing = o["refreshing"] as? Bool ?? false
        generation = (o["generation"] as? NSNumber)?.uint64Value ?? 0; scannedAt = (o["scannedAt"] as? NSNumber)?.uint64Value ?? 0
        roots = (o["roots"] as? [String]) ?? []
        tools = list("tools", InventoryTool.init(json:)); sources = list("sources", InventorySource.init(json:))
        items = list("items", InventoryItem.init(json:)); warnings = list("warnings", InventoryWarning.init(json:))
    }
}

// MARK: Decisions

enum InventoryMode: Equatable { case inventory, fallback }
enum InventoryRowSource: Equatable { case inventory, legacy }
enum InventoryDetail: Equatable { case file(String), fields }
enum CompareCell: Equatable { case filled, hollow(String), dash }

enum InventoryLogic {
    static let changedEvent = "resources.inventory_changed"
    static let connectedNotification = Notification.Name("MuyaDaemonConnected")

    /// An old daemon (`unknown method '...'`) or the off switch (`enabled` false) puts the page in fallback; any other outcome is inventory.
    static func mode(errorMessage: String?, enabled: Bool?) -> InventoryMode {
        if let m = errorMessage, m.hasPrefix("unknown method '") { return .fallback }
        if enabled == false { return .fallback }
        return .inventory
    }

    static func rowSource(_ m: InventoryMode) -> InventoryRowSource { m == .inventory ? .inventory : .legacy }

    /// D27: every event reloads, whatever generation it carries or the page holds.
    static func reloads(onEvent name: String) -> Bool { name == changedEvent }
    static func reloads(onReconnect held: UInt64?, read: UInt64) -> Bool { _ = (held, read); return true }
    /// Inside one connection a refresh reply that names the generation already held needs no reload.
    static func skipsReload(refreshReply generation: UInt64, held: UInt64?) -> Bool { held == generation }

    /// D25: only a non-empty scanner-set `file` is ever opened; every other row shows its fields.
    static func detail(for item: InventoryItem) -> InventoryDetail {
        item.file.isEmpty || item.diagnostics.contains("symlink-escape") ? .fields : .file(item.file)
    }

    // MARK: Filters

    static func tab(for item: InventoryItem) -> ResourceTab? {
        switch item.kind {
        case "skill", "command": return .skills
        case "agent": return .agents
        case "hook": return .hooks
        case "mcp": return .mcps
        case "plugin": return .plugins
        default: return nil
        }
    }

    /// The per-root rule: no `root` and a `pluginScope` that is not project or local, or `root` equal to X. `nil` = the All view.
    static func applies(_ item: InventoryItem, in root: String?) -> Bool {
        guard let root else { return true }
        if item.root.isEmpty { return item.pluginScope != "project" && item.pluginScope != "local" }
        return item.root == root
    }

    static func effectiveState(_ item: InventoryItem, in root: String?) -> String {
        guard let root, let s = item.rootStates[root] else { return item.state }
        return s
    }

    static func items(_ snap: InventorySnapshot, tab: ResourceTab, root: String?, query: String) -> [InventoryItem] {
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        return snap.items.filter { it in
            guard self.tab(for: it) == tab, applies(it, in: root) else { return false }
            if q.isEmpty { return true }
            return [it.name, it.description, it.command, it.urlHost, it.script, it.event, it.matcher].contains { $0.lowercased().contains(q) }
        }
    }

    /// Item x root: nil = the item does not apply in that root, else its effective state there.
    static func compare(_ items: [InventoryItem], roots: [String]) -> [(item: InventoryItem, cells: [String?])] {
        items.map { it in (it, roots.map { applies(it, in: $0) ? effectiveState(it, in: $0) : nil }) }
    }

    static func cell(_ state: String?) -> CompareCell {
        guard let state else { return .dash }
        return state == "active" ? .filled : .hollow(stateLabel(state))
    }

    // MARK: Labels (PRD §5.1)

    static func pluginName(_ it: InventoryItem) -> String {
        if let at = it.pluginId.firstIndex(of: "@") { return String(it.pluginId[..<at]) }
        return it.pluginId
    }

    static func originLabel(_ it: InventoryItem) -> String {
        switch it.origin {
        case "user": return "Global"
        case "local": return "Project (local)"
        case "project": return "Project file"
        case "plugin": let n = pluginName(it); return n.isEmpty ? "Plugin" : "Plugin: \(n)"
        case "managed": return "Managed"
        case "synced": return "claude.ai sync"
        case "unknown": return "Unknown (reported by codex)"
        default: return it.origin
        }
    }

    static func stateLabel(_ s: String) -> String {
        switch s {
        case "active": return "Active"
        case "disabled": return "Disabled"
        case "pending": return "Pending approval"
        case "overridden": return "Overridden"
        case "blocked": return "Blocked by managed policy"
        case "unreferenced": return "Not referenced by any scanned settings or plugin hook"
        case "unknown": return "Unknown"
        default: return s
        }
    }

    static func diagnosticLabel(_ d: String) -> String {
        switch d {
        case "missing-script": return "Script missing"
        case "skill-file-case": return "Skill file is not spelled SKILL.md"
        case "inline-mcp-servers": return "Defines its own MCP servers (not listed)"
        case "from-parent-folder": return "From a parent folder"
        case "marketplace-entry-components": return "Marketplace entry adds components (not listed)"
        case "symlink-escape": return "Links outside the project (not opened)"
        default: return d
        }
    }

    static func relativeTime(_ at: UInt64, now: UInt64) -> String {
        guard at > 0 else { return "never" }
        let d = now > at ? now - at : 0
        if d < 60 { return "just now" }
        if d < 3600 { return "\(d / 60) min ago" }
        if d < 86400 { return "\(d / 3600) h ago" }
        return "\(d / 86400) d ago"
    }

    static func staleLabel(scannedAt: UInt64, now: UInt64) -> String { "Last known, scanned \(relativeTime(scannedAt, now: now))" }

    static func snapshotLabel(_ snap: InventorySnapshot, now: UInt64) -> String {
        switch snap.state {
        case "never": return "Not scanned yet"
        case "scanning": return "Scanning…"
        default: return "Scanned \(relativeTime(snap.scannedAt, now: now))"
        }
    }

    static func sourceLabel(status: String, code: String, toolLookup: String = "") -> String {
        switch (status, code) {
        case ("stale", "cli-missing"): return "Showing last known rows (tool not runnable)"
        case ("stale", "cli-failed"): return "Showing last known rows (failed)"
        case ("stale", "timeout"): return "Showing last known rows (timed out)"
        case ("stale", "wrong-type"): return "Showing last known rows (unreadable answer)"
        case ("stale", "budget-exhausted"): return "Showing last known rows (skipped)"
        case ("partial", "synced-layout-unknown"): return "claude.ai sync folder has an unrecognized layout — states unknown"
        case ("missing", "config-not-found"): return "Not installed or no config found"
        case ("missing", "cli-missing"): return toolLookup == "timed-out" ? "lookup timed out" : "Tool not installed — names from its config file only"
        case ("partial", "codex-config-headers-only"): return "Names only (config.toml is not fully read)"
        case ("partial", "mcp-policy-not-evaluated"): return "Allow / deny policy present — states may differ"
        case ("timeout", _): return "Timed out"
        case ("skipped", _): return "Skipped (budget)"
        case ("ok", _): return "Scanned"
        case ("missing", _): return "Not present"
        default: return code.isEmpty ? status : "\(status): \(code)"
        }
    }

    static func warningLabel(_ code: String) -> String {
        switch code {
        case "catalog-unreadable": return "Marketplace catalog unreadable — default state unknown"
        case "skills-dir-plugin-not-scanned": return "Plugin folder inside a skills folder — not scanned"
        case "install-missing": return "Plugin files missing"
        case "path-escape": return "Plugin path outside the plugins folder"
        case "unknown-format-version": return "Unrecognized file version — read with the known rules"
        case "parse-error": return "File could not be parsed"
        case "wrong-type": return "File has an unexpected shape"
        case "too-large": return "File too large — not read"
        case "unreadable": return "File could not be read"
        case "container-missing": return "Expected section missing"
        case "walk-truncated": return "Folder too large — partly listed"
        case "roots-truncated": return "Too many workspaces — some not scanned"
        case "items-truncated": return "Too many items — list cut"
        default: return code
        }
    }

    // MARK: Detail text (no value of any config file: the item type holds none)

    static func fields(_ it: InventoryItem, root: String?) -> [(String, String)] {
        var out: [(String, String)] = [("Name", it.name), ("Tool", it.tool), ("Kind", it.kind), ("Origin", originLabel(it)), ("State", stateLabel(effectiveState(it, in: root)))]
        func add(_ k: String, _ v: String) { if !v.isEmpty { out.append((k, v)) } }
        add("Workspace", it.root); add("Plugin", it.pluginId); add("Plugin scope", it.pluginScope); add("Transport", it.transport)
        add("Command", it.command); add("URL host", it.urlHost); add("Event", it.event); add("Matcher", it.matcher); add("Handler", it.handlerType)
        add("Script", it.script); add("MCP server", it.mcpServer); add("MCP tool", it.mcpTool); add("Description", it.description); add("Defined in", it.sourcePath)
        if it.stale { out.append(("Last known", "yes")) }
        if !it.diagnostics.isEmpty { out.append(("Notes", it.diagnostics.map(diagnosticLabel).joined(separator: "; "))) }
        return out
    }

    static func fieldsText(_ it: InventoryItem, root: String?) -> String { fields(it, root: root).map { "\($0.0): \($0.1)" }.joined(separator: "\n") }

    // MARK: Row text

    static func title(_ it: InventoryItem) -> String {
        guard it.kind == "hook" else { return it.name }
        return it.matcher.isEmpty ? it.name : "\(it.name)  · \(it.matcher)"
    }

    static func subtitle(_ it: InventoryItem, root: String?) -> String {
        var parts = [originLabel(it), stateLabel(effectiveState(it, in: root))]
        if root == nil, !it.root.isEmpty { parts.append((it.root as NSString).lastPathComponent) }
        parts += it.diagnostics.map(diagnosticLabel)
        if it.stale { parts.append("Last known") }
        return parts.joined(separator: " · ")
    }

    static func detailLine(_ it: InventoryItem) -> String {
        if it.kind == "hook", !it.command.isEmpty { return it.command }
        for v in [it.script, it.command, it.urlHost, it.mcpServer.isEmpty ? "" : "\(it.mcpServer)/\(it.mcpTool)", it.description] where !v.isEmpty { return v }
        return it.handlerType
    }
}
