import Foundation

struct OperatorRequest: Equatable, Identifiable {
    enum Kind: String { case server, call, ask, provider, store, tools }
    struct Fact: Equatable {
        let label: String, value: String, danger: Bool
        init(_ label: String, _ value: String, danger: Bool = false) {
            self.label = label; self.value = value; self.danger = danger
        }
        var text: String { label.isEmpty ? value : "\(label): \(value)" }
    }
    struct Action: Equatable {
        let id: String, title: String
    }

    let kind: Kind, target: String, who: String, name: String, title: String
    let facts: [Fact], detail: String, hash: String
    var approveTitle: String? = "Approve", rejectTitle: String? = "Reject"
    var extra: [Action] = []
    var standingScope: McpRuleScope?
    var error: String?
    var owner: String?             // the background agent whose details show this question
    var created: Date?
    var expires: Date?
    var requiresReveal = false
    var toolRequest: BackgroundToolRequest?
    var id: String { "\(kind.rawValue):\(target)" }
    func actions(compact: Bool) -> [Action] { compact ? extra.filter { $0.id != "alwaysAllow" } : extra }
    func actionEnabled(_ id: String, reviewed: Bool, busy: Bool) -> Bool {
        !busy && (id == "approve" || id == "alwaysAllow" ? reviewed : true)
    }
    func hidesInCompact(_ action: String, full: Bool) -> Bool {
        !full && (action == "approve" || (kind == .tools && action == "reject"))
    }
    var fits: Bool {
        !requiresReveal && detail.count <= 140 && !detail.contains("\n") &&
            facts.allSatisfy { $0.value.count <= 140 && !$0.value.contains("\n") }
    }
}

enum RequestLogic {
    static let unknown = "An agent that is not in a Muya tab"
    typealias Name = (String) -> String?

    static func displayName(_ name: String) -> String {
        BackgroundAsk.visible(name).replacingOccurrences(of: "\n", with: "\\n").replacingOccurrences(of: "\t", with: "\\t")
    }

    /// A name somebody chose, beside facts: quoted when it could be read as one of them.
    static func named(_ name: String) -> String {
        let shown = displayName(name)
        return shown.contains(":") || shown.contains("\u{00B7}") ? "\u{201C}\(shown)\u{201D}" : shown
    }

    /// The number of the Muya tab in the caller name of an agent without a session of its own ("codex-tab-3").
    static func tab(_ session: String) -> String? {
        guard let at = session.range(of: "-tab-", options: .backwards), at.lowerBound > session.startIndex else { return nil }
        let number = session[at.upperBound...]
        return !number.isEmpty && number.allSatisfy { $0.isASCII && $0.isNumber } ? String(number) : nil
    }

    /// A list that just changed can put another request under the pointer.
    static func settled(changed: Date?, now: Date) -> Bool {
        guard let changed else { return true }
        let since = now.timeIntervalSince(changed)
        return since < 0 || since >= 0.6
    }

    static func visibleFact(_ value: String) -> String {
        McpConsent.visible(value).unicodeScalars.reduce(into: "") { out, scalar in
            if scalar.properties.isDefaultIgnorableCodePoint || scalar.value == 0x2800 {
                out += "\\u{\(String(scalar.value, radix: 16))}"
            } else { out.unicodeScalars.append(scalar) }
        }
    }

    static func server(_ row: [String: Any], who resolve: Name) -> OperatorRequest? {
        guard row["pending"] as? Bool == true, let d = row["definition"] as? [String: Any],
              let name = d["name"] as? String, !name.isEmpty else { return nil }
        let wants = row["wants"] as? [String: Any] ?? [:], by = row["addedBy"] as? [String: Any]
        let consent = row["consent"] as? [String: Any], hash = consent?["definitionHash"] as? String ?? ""
        let at = (by?["at"] as? String).flatMap { value -> Date? in
            let clock = ISO8601DateFormatter(); clock.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            return clock.date(from: value) ?? ToolPolicyLogic.date(value)
        }
        let changed = by?["at"] as? String != nil && consent?["at"] as? String != nil && by?["at"] as? String != consent?["at"] as? String
        let shownName = visibleFact(name)
        var facts: [OperatorRequest.Fact] = [], reveal = shownName != name
        func safe(_ raw: String) -> String {
            reveal = reveal || visibleFact(raw) != raw
            return visibleFact(raw.replacingOccurrences(of: "\\", with: "\\\\"))
        }
        var complete = false
        if let host = wants["host"] as? String, !host.isEmpty {
            let network = wants["network"] as? String ?? "Unknown"
            let local = network == "this Mac"
            let address = wants["address"] as? String ?? ""
            facts += [address.isEmpty ? .init("Host", safe(host)) : .init("Address", safe(address)), .init("Network", safe(network) + (local ? ". An agent could be listening here." : ""), danger: local)]
            complete = ["this Mac", "internal network", "internet"].contains(network)
        } else if let program = wants["program"] as? String, !program.isEmpty {
            facts.append(.init("Program", safe(program)))
            let args = wants["args"] as? [String]
            if let args, !args.isEmpty {
                facts.append(.init("Arguments", args.map { "\"\(safe($0).replacingOccurrences(of: "\"", with: "\\\""))\"" }.joined(separator: " ")))
            }
            if row["unsandboxed"] as? Bool == true {
                facts.append(.init("Sandbox", "Disabled. This process can read and write files accessible to your account.", danger: true))
            }
            let paths = wants["sandboxPaths"] as? [String]
            for path in paths ?? [] { facts.append(.init("May read", safe(path))) }
            let saved = (d["sandbox"] as? [String: Any])?["paths"]
            let savedPaths = saved as? [String]
            complete = args != nil && (wants["sandboxPaths"] == nil || paths != nil)
                && (saved == nil || savedPaths != nil) && (paths ?? []) == (savedPaths ?? [])
        }
        if let secrets = wants["secrets"] as? [[String: Any]] {
            if secrets.isEmpty { facts.append(.init("Password Store", "No entry requested.")) }
            for secret in secrets {
                guard let entry = secret["name"] as? String, let how = secret["sendAs"] as? String else { complete = false; continue }
                let delivery: String
                switch how {
                case "bearer": delivery = "sent as a bearer token"
                case "basic user": delivery = "sent as the Basic authentication username"
                case "basic password": delivery = "sent as the Basic authentication password"
                default:
                    if how.hasPrefix("header ") { delivery = "sent in \(safe(how))" }
                    else if how.hasPrefix("query ") { delivery = "sent in query parameter \(safe(String(how.dropFirst(6))))" }
                    else if how.hasPrefix("env ") { delivery = "passed in environment variable \(safe(String(how.dropFirst(4))))" }
                    else { delivery = "sent as \(safe(how))" }
                }
                let was = renamed((secret["was"] as? String).map(safe))
                facts.append(.init("Password Store", "\(safe(entry)) — \(delivery).\(was)", danger: !was.isEmpty))
            }
        } else { complete = false }
        let who = named(resolve(by?["session"] as? String ?? "") ?? unknown)
        var request = OperatorRequest(kind: .server, target: name, who: who, name: shownName,
            title: "\(who) wants to \(changed ? "change" : "add") \(shownName)", facts: facts, detail: "", hash: hash,
            approveTitle: complete && !hash.isEmpty ? "Approve" : nil, error: !complete ? "Some request details are unavailable." : hash.isEmpty ? "Approval proof is unavailable." : nil,
            created: at, requiresReveal: reveal)
        // The daemon already canonicalized wants.host and checked that this is a rule-eligible HTTPS definition.
        if request.approveTitle != nil, row["canAllow"] as? Bool == true,
           let target = wants["host"] as? String, let url = URLComponents(string: "https://" + target),
           let host = url.encodedHost, !host.isEmpty, url.path.isEmpty, url.user == nil, url.password == nil,
           let secrets = wants["secrets"] as? [[String: Any]] {
            let entries = Set(secrets.compactMap { s in (s["name"] as? String).map { n in (s["was"] as? String).map { "\(n) (before: \($0))" } ?? n } }).sorted()
            request.standingScope = McpRuleScope(host: host, port: url.port ?? 443, entries: entries)
            request.extra = [.init(id: "alwaysAllow", title: "Approve and always allow")]
        }
        return request
    }

    /// A name alone does not say which value would be sent: agents can rename entries.
    private static func renamed(_ was: String?) -> String { was.map { " An agent renamed this entry. Before, it was \"\($0)\"." } ?? "" }

    static func storeWaitTitle(_ count: Int) -> String {
        count == 1 ? "1 agent waits for the Password Store" : "\(count) agents wait for the Password Store"
    }

    static func storeWait(_ agents: [BackgroundAgent]) -> OperatorRequest? {
        let waiting = agents.filter { $0.storeWaitSinceMs != nil }.sorted { ($0.name, $0.id) < ($1.name, $1.id) }
        guard !waiting.isEmpty else { return nil }
        let since = waiting.compactMap(\.storeWaitSinceMs).min() ?? 0
        return OperatorRequest(kind: .store, target: "all", who: "", name: "Password Store", title: storeWaitTitle(waiting.count),
            facts: waiting.map { .init("", named($0.name)) }, detail: "", hash: String(since), approveTitle: nil, rejectTitle: nil,
            extra: [.init(id: "unlock", title: "Unlock")], created: Date(timeIntervalSince1970: Double(since) / 1000))
    }

    static func serverChangeNotice(name: String, added: Bool, approvalNeeded: Bool) -> String {
        if approvalNeeded { return "An agent wants to \(added ? "add" : "change") \(name). Approve or reject it in the request card, or open the server on the MCP page." }
        return "An agent \(added ? "added" : "changed") \(name). Open the server on the MCP page to review it."
    }

    static func call(_ call: ToolPolicyLogic.PendingCall, who resolve: Name) -> OperatorRequest {
        let who = call.session == "muya-app" ? "Test Tool" : named(resolve(call.session) ?? unknown), name = displayName(call.title)
        return OperatorRequest(kind: .call, target: call.id, who: who, name: name, title: "\(who) wants to call \(name)",
            facts: [.init("Arguments", "Sensitive values are hidden.")], detail: BackgroundAsk.visible(call.arguments), hash: call.hash,
            approveTitle: call.hash.isEmpty ? nil : "Approve", rejectTitle: "Deny", expires: call.expiresAt)
    }

    static func ask(_ ask: BackgroundAsk) -> OperatorRequest {
        let who = named(ask.agentName), tool = displayName(ask.tool)
        let facts: [OperatorRequest.Fact] = ask.description.isEmpty ? [] : [.init("Purpose", displayName(ask.description))]
        return OperatorRequest(kind: .ask, target: "\(ask.agentID)/\(ask.id)", who: who, name: tool,
            title: "\(who) wants to use \(tool)", facts: facts, detail: ask.detail, hash: ask.id,
            approveTitle: "Allow", rejectTitle: "Deny", owner: ask.agentID)
    }

    static func tools(_ ask: BackgroundToolRequest, sinceMs: Int64? = nil) -> OperatorRequest {
        let who = named(ask.agentName), group = visibleFact(AgentRunsLogic.toolLabels([ask.group])[0])
        let reason = ask.reason.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
        let facts: [OperatorRequest.Fact] = [.init("Reason", "\"\(visibleFact(reason))\""), .init("Allows", visibleFact(ask.scope)),
            .init("", "Muya restarts the agent with these tools."), .init("", "Refusing this group is final for this agent.")]
        return OperatorRequest(kind: .tools, target: "\(ask.agentID)/\(ask.id)/\(ask.hash)", who: who, name: group,
            title: "\(who) asks for \(group)", facts: facts, detail: "", hash: ask.hash,
            approveTitle: "Attach", rejectTitle: "Refuse", owner: ask.agentID,
            created: sinceMs.map { Date(timeIntervalSince1970: Double($0) / 1000) },
            requiresReveal: visibleFact(ask.reason) != ask.reason, toolRequest: ask)
    }

    /// `place`: where the host is, as the daemon found it for this version of the proposal. Nil until the operator acts:
    /// a proposal alone must not make Muya look a name up.
    static func provider(_ p: ModelProviderRecord, place: String?, who resolve: Name) -> OperatorRequest {
        let who = named(resolve(p.proposedBy) ?? (p.proposedBy.isEmpty ? unknown : p.proposedBy)), name = named(p.name)
        let unasked = place == nil, place = AgentConfigLogic.place(place ?? "unknown"), local = place == "this Mac"
        let entry = p.auth == "none" ? "No entry requested." : p.suggestedKeyName.isEmpty ? "No entry available"
            : "\(displayName(p.suggestedKeyName)) \u{2014} sent as \(p.auth == "bearer" ? "a bearer token" : displayName(p.auth))."
        var facts: [OperatorRequest.Fact] = [.init("Address", displayName(p.baseUrl)),
            .init("Network", unasked ? "Not looked up yet. Approve looks it up and stops if it is not on the internet." : place + (local ? ". An agent could be listening here." : ""), danger: local),
            .init("Models", p.models.isEmpty ? "None listed" : p.models.map { displayName($0.id) }.joined(separator: ", ")),
            .init("Password Store", entry + renamed(p.suggestedKeyWas.map(displayName)), danger: p.suggestedKeyWas != nil)]
        if !p.headerNames.isEmpty { facts.append(.init("Headers", p.headerNames.map(displayName).joined(separator: ", "))) }
        // What the form would still have to ask for.
        let ready = (unasked || ["internal network", "internet"].contains(place)) && !p.rev.isEmpty && p.headerNames.isEmpty && !p.models.isEmpty
            && !AgentConfigLogic.needsPlainTick(p, place: place) && !p.baseUrl.lowercased().hasPrefix("http://")
            && (p.auth == "none" || (p.suggestedKey != nil && !p.suggestedKeyName.isEmpty))
        return OperatorRequest(kind: .provider, target: p.id, who: who, name: name, title: "\(who) wants to add the model provider \(name)",
            facts: facts, detail: "", hash: p.rev, approveTitle: ready ? "Approve" : nil,
            created: p.proposedAt > 0 ? Date(timeIntervalSince1970: Double(p.proposedAt) / 1000) : nil)
    }

    /// "consent_required: The server changed." without the code.
    static func sentence(_ error: String) -> String {
        guard let colon = error.range(of: ": "), !error[..<colon.lowerBound].isEmpty,
              error[..<colon.lowerBound].allSatisfy({ $0.isLetter && $0.isASCII || $0 == "_" }), error[..<colon.lowerBound].contains("_") else { return error }
        return String(error[colon.upperBound...])
    }

    struct Order {
        private var ids: [String] = []
        mutating func update(_ arrivals: [(String, Date?)]) -> [String] {
            let live = Set(arrivals.map(\.0))
            ids.removeAll { !live.contains($0) }
            var seen = Set(ids)
            let next = arrivals.enumerated().sorted {
                let a = $0.element.1 ?? .distantFuture, b = $1.element.1 ?? .distantFuture
                return a != b ? a < b : $0.offset < $1.offset
            }
            for (_, arrival) in next where seen.insert(arrival.0).inserted { ids.append(arrival.0) }
            return ids
        }
    }
}
