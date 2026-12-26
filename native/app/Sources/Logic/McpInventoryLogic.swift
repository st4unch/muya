// The pure rules of the MCP page's Inventory tab (docs/prd-mcp-redesign.md): rows and filters, scan sources and warnings in groups,
// and two configurations side by side. Everything comes from `resources.inventory`; no value of a config file is in it.

import Foundation

struct McpInventoryFilter: Equatable {
    var query = "", workspace: String?, tool = "", origin = ""
    var isOn: Bool { self != McpInventoryFilter() }
}

struct McpWarningGroup: Equatable {
    struct Entry: Equatable { var severity: String, component: String, text: String, path: String }
    var title: String, entries: [Entry]
}

struct McpSourceGroup: Equatable {
    struct Entry: Equatable { var title: String, result: String, path: String, status: String }
    var tool: String, title: String, found: [Entry], missing: [Entry], warnings: Int
}

/// One side of the comparison. `nil`: this source does not say.
struct McpComparable: Equatable {
    var key: String, title: String, fields: [String: String]
    /// What a masked field really holds: two different credentials are a difference. Never shown.
    var raw: [String: String] = [:]
}

enum McpInventoryLogic {
    static func toolTitle(_ tool: String) -> String { tool.isEmpty ? "Other" : McpPageLogic.ownerName(client: tool) }

    // MARK: Rows

    static func items(_ s: InventorySnapshot, _ f: McpInventoryFilter) -> [InventoryItem] {
        InventoryLogic.items(s, tab: .mcps, root: f.workspace, query: f.query).filter {
            (f.tool.isEmpty || $0.tool == f.tool) && (f.origin.isEmpty || $0.origin == f.origin)
        }
    }

    static func workspaceTitle(_ it: InventoryItem, names: [String: String]) -> String {
        it.root.isEmpty ? "All workspaces" : names[it.root] ?? (it.root as NSString).lastPathComponent
    }

    /// Where it is reached: the host of a remote server, the program of a local one.
    static func endpoint(_ it: InventoryItem) -> String { it.urlHost.isEmpty ? it.command : it.urlHost }
    static func connection(_ it: InventoryItem) -> String {
        if !it.urlHost.isEmpty { return "Remote" }
        if !it.command.isEmpty { return "Local" }
        return it.transport.isEmpty ? "Unknown" : it.transport == "stdio" ? "Local" : "Remote"
    }

    static func tone(state: String) -> McpTone {
        switch state {
        case "active": return .ok
        case "pending": return .warn
        case "blocked": return .danger
        case "disabled", "overridden": return .muted
        default: return .neutral
        }
    }

    static func sort(_ items: [InventoryItem], _ s: McpSort?, root: String?) -> [InventoryItem] {
        guard let s else { return items }
        let names = McpTableLogic.projectNames(items.map(\.root))
        return McpTableLogic.sorted(items, ascending: s.ascending) { it in
            switch s.column {
            case "workspace": return workspaceTitle(it, names: names)
            case "source": return toolTitle(it.tool) + " " + InventoryLogic.originLabel(it)
            case "endpoint": return endpoint(it)
            case "status": return InventoryLogic.stateLabel(InventoryLogic.effectiveState(it, in: root))
            default: return it.name
            }
        }
    }

    static func tools(_ s: InventorySnapshot) -> [McpOption] {
        let present = Set(s.items.filter { $0.kind == "mcp" }.map(\.tool))
        return [McpOption(value: "", title: "All providers")] + ["claude", "codex", "opencode"].filter(present.contains).map { McpOption(value: $0, title: toolTitle($0)) }
            + present.subtracting(["claude", "codex", "opencode"]).sorted().map { McpOption(value: $0, title: toolTitle($0)) }
    }

    static func origins(_ s: InventorySnapshot) -> [McpOption] {
        let titles = ["user": "Global", "local": "Project (local)", "project": "Project file", "plugin": "Plugin", "managed": "Managed", "synced": "claude.ai sync", "unknown": "Unknown"]
        let present = Set(s.items.filter { $0.kind == "mcp" }.map(\.origin))
        return [McpOption(value: "", title: "All scopes")] + present.sorted().map { McpOption(value: $0, title: titles[$0] ?? $0) }
    }

    // MARK: Scan

    /// "Claude 2.1.0", with whether it was found.
    static func chip(_ t: InventoryTool) -> (text: String, found: Bool, help: String) {
        let name = toolTitle(t.tool)
        if t.installed { return (t.version.isEmpty ? name : "\(name) \(t.version)", true, t.version.isEmpty ? "\(name) is installed; it did not report a version" : "\(name) is installed") }
        return (name, false, t.lookup == "timed-out" ? "Looking for \(name) took too long" : "\(name) is not installed")
    }

    private static func sourceTitle(_ s: InventorySource) -> String {
        let file = (s.path as NSString).lastPathComponent
        let folder = s.root.isEmpty ? "" : " · " + (s.root as NSString).lastPathComponent
        return (file.isEmpty ? s.id : file) + folder
    }

    static func sources(_ s: InventorySnapshot) -> [McpSourceGroup] {
        let lookup = Dictionary(s.tools.map { ($0.tool, $0.lookup) }, uniquingKeysWith: { a, _ in a })
        let order = ["claude", "codex", "opencode"]
        let keys = order.filter { t in s.sources.contains { $0.tool == t } } + Set(s.sources.map(\.tool)).subtracting(order).sorted()
        return keys.map { tool in
            let mine = s.sources.filter { $0.tool == tool }, ids = Set(mine.map(\.id))
            func entry(_ x: InventorySource) -> McpSourceGroup.Entry {
                .init(title: sourceTitle(x), result: InventoryLogic.sourceLabel(status: x.status, code: x.code, toolLookup: lookup[x.tool] ?? ""), path: x.path, status: x.status)
            }
            return McpSourceGroup(tool: tool, title: toolTitle(tool), found: mine.filter { $0.status != "missing" }.map(entry),
                                  missing: mine.filter { $0.status == "missing" }.map(entry), warnings: s.warnings.filter { ids.contains($0.source) }.count)
        }
    }

    /// Group and severity of a warning code. The scanner sends the code alone, so this table is the only place that judges it.
    static func judge(_ code: String) -> (group: String, severity: String, text: String) {
        switch code {
        case "container-missing": return ("Missing configuration sections", "Info", "The file is there, but the section that lists servers is not.")
        case "install-missing": return ("Missing plugin files", "Warning", "The plugin is switched on, but its files are gone. Install it again or switch it off in its client.")
        case "wrong-type": return ("Invalid configuration", "Error", "A part of the file has a shape Muya does not know, so it was left out.")
        case "unknown-format-version": return ("Invalid configuration", "Warning", "The file names a version Muya does not know. It was read with the rules it knows.")
        case "path-escape": return ("Invalid configuration", "Error", "The plugin points outside the plugins folder, so it was not opened.")
        case "skills-dir-plugin-not-scanned": return ("Invalid configuration", "Info", "A plugin folder lies inside a skills folder and was not scanned.")
        case "unreadable": return ("Files that could not be read", "Error", "Muya could not open the file. Check that your account may read it.")
        case "parse-error": return ("Parsing errors", "Error", "The file is not valid, so nothing in it was read.")
        case "catalog-unreadable": return ("Parsing errors", "Warning", "The marketplace catalog could not be read, so default states are unknown.")
        case "too-large": return ("Limits", "Warning", "The file is larger than Muya reads.")
        case "walk-truncated": return ("Limits", "Warning", "The folder holds more than Muya lists; the rest is missing here.")
        case "roots-truncated": return ("Limits", "Warning", "There are more workspaces than Muya scans at once.")
        case "items-truncated": return ("Limits", "Warning", "There are more items than Muya lists; the rest is missing here.")
        default: return ("Other", "Warning", InventoryLogic.warningLabel(code))
        }
    }

    static let warningOrder = ["Missing configuration sections", "Missing plugin files", "Invalid configuration", "Files that could not be read", "Parsing errors", "Limits", "Other"]
    static func tone(severity: String) -> McpTone { severity == "Error" ? .danger : severity == "Warning" ? .warn : .neutral }

    static func warnings(_ s: InventorySnapshot) -> [McpWarningGroup] {
        let tools = Dictionary(s.sources.map { ($0.id, $0.tool) }, uniquingKeysWith: { a, _ in a })
        var groups: [String: [McpWarningGroup.Entry]] = [:]
        for w in s.warnings {
            let j = judge(w.code), file = (w.path as NSString).lastPathComponent
            let component = [tools[w.source].map(toolTitle) ?? "", file].filter { !$0.isEmpty }.joined(separator: " · ")
            groups[j.group, default: []].append(.init(severity: j.severity, component: component.isEmpty ? w.source : component, text: j.text, path: w.path))
        }
        return warningOrder.compactMap { t in groups[t].map { McpWarningGroup(title: t, entries: $0) } }
    }

    // MARK: Compare

    static let fields = ["Server name", "Workspace", "Provider", "Scope", "Transport", "Endpoint", "Command", "Arguments", "Environment variables", "Tools", "Status", "Configuration source"]
    static let notReported = "Not reported"

    static func comparable(_ it: InventoryItem, names: [String: String]) -> McpComparable {
        var f = ["Server name": it.name, "Workspace": workspaceTitle(it, names: names), "Provider": toolTitle(it.tool), "Scope": InventoryLogic.originLabel(it),
                 "Transport": connection(it), "Status": InventoryLogic.stateLabel(it.state), "Configuration source": it.sourcePath]
        if !it.urlHost.isEmpty { f["Endpoint"] = it.urlHost } else if connection(it) == "Local" { f["Endpoint"] = "None" }
        if !it.command.isEmpty { f["Command"] = it.command } else if connection(it) == "Remote" { f["Command"] = "None" }
        return McpComparable(key: "scan:" + it.id, title: "\(it.name) · \(toolTitle(it.tool)) · \(workspaceTitle(it, names: names))", fields: f.filter { !$0.value.isEmpty })
    }

    /// A server Muya runs: its definition is known, so arguments, variable names and tools can be compared too.
    static func comparable(_ r: McpRow) -> McpComparable? {
        guard r.kind == .managed, let raw = r.definition else { return nil }
        let d = McpTableLogic.safeDefinition(raw), remote = d["kind"] as? String == "remote"
        let args = d["args"] as? [String] ?? [], env = (d["envRefs"] as? [[String: String]] ?? []).compactMap { $0["name"] }.sorted()
        return McpComparable(key: r.key, title: "\(r.name) · Muya", fields: [
            "Server name": r.name, "Workspace": "Global", "Provider": "Muya", "Scope": "Global", "Transport": r.connection, "Status": r.status.text,
            "Endpoint": remote ? d["url"] as? String ?? "" : "None", "Command": remote ? "None" : d["command"] as? String ?? "",
            "Arguments": args.isEmpty ? "None" : args.joined(separator: "\n"), "Environment variables": env.isEmpty ? "None" : env.joined(separator: "\n"),
            "Tools": r.toolNames.isEmpty ? (r.toolCount.map { $0 == 0 ? notReported : "\($0)" } ?? notReported) : r.toolNames.sorted().joined(separator: "\n"),
            "Configuration source": r.source],
            raw: ["Endpoint": raw["url"] as? String ?? "", "Command": raw["command"] as? String ?? "", "Arguments": (raw["args"] as? [String] ?? []).joined(separator: "\u{1f}")])
    }

    struct Difference: Equatable { var field: String, a: String, b: String, differs: Bool }

    static func compare(_ a: McpComparable, _ b: McpComparable, differencesOnly: Bool) -> [Difference] {
        fields.map { f in
            let x = a.fields[f] ?? notReported, y = b.fields[f] ?? notReported
            // What one side does not report is not a difference: nothing is known about it.
            return Difference(field: f, a: x, b: y, differs: x != notReported && y != notReported && (x != y || (a.raw[f] != nil && b.raw[f] != nil && a.raw[f] != b.raw[f])))
        }.filter { !differencesOnly || $0.differs }
    }
}
