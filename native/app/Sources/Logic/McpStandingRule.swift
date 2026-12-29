import Foundation

struct McpRuleScope: Equatable {
    let host: String, port: Int, entries: [String]
    var endpoint: String {
        let address = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
        return "https://\(RequestLogic.visibleFact(address)):\(port)"
    }
    var credentials: String { entries.isEmpty ? "no credential" : entries.map(Self.entry).joined(separator: ", ") }
    private static func entry(_ label: String) -> String {
        let text = RequestLogic.visibleFact(label.replacingOccurrences(of: "\\", with: "\\\\"))
        return text.contains(",") || text == "no credential" ? "“\(text)”" : text
    }
    var confirmation: String {
        "From now on, agent-added or changed MCP servers at \(endpoint) can be approved automatically.\n\nPassword Store: \(credentials)\(entries.isEmpty ? "" : " (or no credential)")"
    }
}

struct McpStandingRule: Equatable {
    let id: String, scope: McpRuleScope, since: Date?, servers: [String]
    var serverNames: String { servers.isEmpty ? "None" : servers.map(RequestLogic.named).joined(separator: ", ") }
    var removalMessage: String { "Remove the rule for \(scope.endpoint)?\n\nServers it approved: \(serverNames)." }

    static let importHelp = "Claude Code, Codex and OpenCode MCP servers are not read automatically; Import moves them into Muya."
    static let locked = "The Password Store is locked."
    static func approvalText(host: String) -> String { "Approved by your rule for \(RequestLogic.visibleFact(host))" }

    static func parse(_ reply: Any) -> [Self]? {
        guard let rows = (reply as? [String: Any])?["rules"] as? [[String: Any]] else { return nil }
        let clock = ISO8601DateFormatter(); clock.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return rows.compactMap { row in
            guard let id = row["id"] as? String, let host = row["host"] as? String, let port = row["port"] as? Int,
                  let entries = row["entries"] as? [[String: Any]], let servers = row["servers"] as? [String] else { return nil }
            let since = (row["createdAt"] as? String).flatMap { clock.date(from: $0) ?? ToolPolicyLogic.date($0) }
            return Self(id: id, scope: McpRuleScope(host: host, port: port, entries: entries.map { $0["label"] as? String ?? "Missing entry" }),
                        since: since, servers: servers.sorted())
        }
    }
}
