// The pure rules of the MCP page's Activity tab (docs/prd-mcp-redesign.md): one list out of the two audit replies, its filters
// and sorting, and the words for a call's result. A failed call says nothing about the health of its server.

import Foundation

struct McpCall {
    var json: [String: Any]
    var date: Date?
    let key: String
    private func text(_ k: String) -> String { json[k] as? String ?? "" }
    var ts: String { text("ts") }
    var session: String { text("session") }
    var verified: Bool { json["sessionVerified"] as? Bool ?? false }
    var tool: String { text("tool") }
    var server: String { text("server") }
    var via: String { text("via") }
    var outcome: String { text("outcome") }
    var client: String { let c = text("client"); return c.isEmpty ? text("managed_by") : c }
    var durationMs: Int? { json["durationMs"] as? Int }
    var failed: Bool { McpPageLogic.isFailure(outcome: outcome) }
    var sessionTitle: String { verified ? String(session.prefix(8)) : "unverified" }
}

struct McpActivityFilter: Equatable {
    var query = "", outcome = "", session = "", minutes = 0, errorsOnly = false
    var isOn: Bool { self != McpActivityFilter() }
}

enum McpActivityLogic {
    static func date(_ ts: String) -> Date? {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = f.date(from: ts) { return d }
        f.formatOptions = [.withInternetDateTime]
        return f.date(from: ts)
    }

    /// `audit_query` knows more about a call and also holds what client hooks recorded; `audit_tail` holds gateway calls alone, so many hook
    /// records cannot push them out. A call in both is one row, with everything the query says. Newest first.
    static func join(query: [[String: Any]], tail: [[String: Any]]) -> [McpCall] {
        func id(_ r: [String: Any]) -> String {
            ["ts", "session", "via", "tool", "outcome"].map { r[$0] as? String ?? "" }.joined(separator: "\u{1f}")
        }
        var out: [McpCall] = [], count: [String: Int] = [:], left: [String: Int] = [:]
        func add(_ r: [String: Any], _ k: String) {
            count[k, default: 0] += 1
            out.append(McpCall(json: r, date: date(r["ts"] as? String ?? ""), key: k + "\u{1f}\(count[k]!)"))
        }
        for r in query where r["ts"] is String { let k = id(r); left[k, default: 0] += 1; add(r, k) }
        for r in tail where r["ts"] is String {
            let k = id(r)
            if left[k, default: 0] > 0 { left[k]! -= 1 } else { add(r, k) }
        }
        return out.enumerated().sorted { a, b in
            let (x, y) = (a.element.date ?? .distantPast, b.element.date ?? .distantPast)
            return x == y ? a.offset < b.offset : x > y
        }.map(\.element)
    }

    static let ranges = [(0, "Any time"), (15, "Last 15 minutes"), (60, "Last hour"), (24 * 60, "Last 24 hours")]

    static func filter(_ calls: [McpCall], _ f: McpActivityFilter, now: Date = Date()) -> [McpCall] {
        let words = f.query.lowercased().split(separator: " ").map(String.init)
        return calls.filter { c in
            if !f.outcome.isEmpty, c.outcome != f.outcome { return false }
            if !f.session.isEmpty, c.session != f.session { return false }
            if f.errorsOnly, !c.failed { return false }
            if f.minutes > 0, now.timeIntervalSince(c.date ?? .distantPast) > Double(f.minutes) * 60 { return false }
            let hay = [c.tool, McpPageLogic.originalTool(c.json), c.server, c.session, c.via].joined(separator: " ").lowercased()
            return words.allSatisfy { hay.contains($0) }
        }
    }

    static func sort(_ calls: [McpCall], _ s: McpSort?) -> [McpCall] {
        guard let s else { return calls }
        return McpTableLogic.sorted(calls, ascending: s.ascending) { c in
            switch s.column {
            case "tool": return c.tool
            case "session": return c.sessionTitle
            case "via": return c.via
            case "result": return title(c.outcome)
            case "duration": return String(format: "%012d", c.durationMs ?? -1)
            default: return c.ts
            }
        }
    }

    static func outcomes(_ calls: [McpCall]) -> [McpOption] {
        [McpOption(value: "", title: "All results")] + Set(calls.map(\.outcome)).filter { !$0.isEmpty }.sorted().map { McpOption(value: $0, title: title($0)) }
    }
    static func sessions(_ calls: [McpCall]) -> [McpOption] {
        var seen = Set<String>()
        return [McpOption(value: "", title: "All sessions")] + calls.filter { !$0.session.isEmpty && seen.insert($0.session).inserted }
            .map { McpOption(value: $0.session, title: String($0.session.prefix(8))) }
    }

    /// The daemon's own code in words: "tool_error" is "Tool error", "ok" is "Success".
    static func title(_ outcome: String) -> String {
        if outcome == "ok" { return "Success" }
        let s = outcome.replacingOccurrences(of: "_", with: " ")
        return s.isEmpty ? "Not recorded" : s.prefix(1).uppercased() + s.dropFirst()
    }
    static func tone(_ outcome: String) -> McpTone {
        if outcome.isEmpty { return .neutral }
        if outcome == "output_truncated" { return .warn }
        return McpPageLogic.isFailure(outcome: outcome) ? .danger : .ok
    }

    static func explain(_ outcome: String) -> String {
        switch outcome {
        case "ok": return "The tool answered."
        case "output_truncated": return "The tool answered; the answer was too long and was cut."
        case "tool_error": return "The tool ran and reported an error of its own."
        case "protocol_error": return "The server's answer was not valid MCP."
        case "not_found": return "There is no tool or server with this name."
        case "invalid_arguments": return "The arguments do not fit the tool's schema, so it was not run."
        case "server_unavailable": return "The server could not be started or reached."
        case "server_disabled": return "The server is turned off in Muya."
        case "auth_required": return "The server wants you to log in."
        case "auth_expired": return "The login of this server has expired."
        case "oauth_client_required": return "The provider needs an OAuth client. Add one in the server's settings."
        case "vault_locked": return "The Password Store was locked, so the credential could not be read."
        case "timeout": return "The server did not answer in time."
        case "egress_blocked": return "Muya blocked the connection to this address."
        case "tool_disabled": return "This tool is turned off in Muya."
        case "approval_denied": return "The call was denied."
        case "approval_timeout": return "Nobody approved the call in time."
        default: return ""
        }
    }

    static func duration(_ ms: Int?) -> String {
        guard let ms else { return "—" }
        return ms < 1000 ? "\(ms) ms" : ms < 60_000 ? String(format: "%.1f s", Double(ms) / 1000) : "\(ms / 60_000) min \(ms % 60_000 / 1000) s"
    }

    /// What may be copied: the facts of a call, no argument value and no answer.
    static func safeJSON(_ c: McpCall) -> String {
        McpTableLogic.json(c.json.filter { ["ts", "session", "sessionVerified", "via", "tool", "outcome", "server", "client", "durationMs", "resultBytes", "decision", "canonicalTool", "managed_by", "schemaMismatch"].contains($0.key) })
    }

    static func request(_ c: McpCall) -> String? {
        guard let args = c.json["argsSummary"] as? [String: Any], !args.isEmpty else { return nil }
        return McpTableLogic.json(args)
    }
    /// The start of the answer, as the audit window shows it, with values that look like credentials hidden.
    static func response(_ c: McpCall) -> String? {
        guard let s = c.json["resultPreview"] as? String, !s.isEmpty else { return nil }
        if let d = s.data(using: .utf8), let v = try? JSONSerialization.jsonObject(with: d) { return McpTableLogic.json(ToolPolicyLogic.masked(v)) }
        return s.components(separatedBy: "\n").map(McpTableLogic.safeText).joined(separator: "\n")
    }
}
