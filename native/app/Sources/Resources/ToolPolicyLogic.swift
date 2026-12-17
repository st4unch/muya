// The pure rules of the per-server Tools UI (docs/prd-mcp-layout.md, "Approved extension · per-server tools"): reading the
// `gateway.tool_policies` payload, which state the Tools tab is in, the local (advisory) alias check, how parameter defaults
// become a policy, the effective-arguments preview with sensitive values masked, what a reset changes, and the pending
// call rows. No AppKit. The daemon stays the authority: everything checked here is checked again there.

import Foundation

/// One discovered tool with the policy stored for it (`gateway.tool_policies`, `gateway.tool_policy_save`).
struct ToolPolicyEntry {
    var name: String
    var description: String
    var inputSchema: [String: Any]
    var readOnly: Bool
    var destructive: Bool
    var alias: String?
    var effectiveName: String
    var effectiveDescription: String
    var descriptionOverride: String?
    var enabled: Bool
    var ask: Bool
    var defaults: [String: Any]
    var state: String
    var problems: [String]

    init?(json d: [String: Any]) {
        guard let name = d["name"] as? String, !name.isEmpty else { return nil }
        self.name = name
        description = d["description"] as? String ?? ""
        inputSchema = d["inputSchema"] as? [String: Any] ?? [:]
        readOnly = d["readOnly"] as? Bool ?? false
        destructive = d["destructive"] as? Bool ?? false
        alias = (d["alias"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        effectiveName = d["effectiveName"] as? String ?? alias ?? name
        effectiveDescription = d["effectiveDescription"] as? String ?? description
        descriptionOverride = (d["descriptionOverride"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        enabled = d["enabled"] as? Bool ?? true
        ask = d["ask"] as? Bool ?? false
        defaults = d["defaults"] as? [String: Any] ?? [:]
        state = d["state"] as? String ?? "ok"
        problems = d["problems"] as? [String] ?? []
    }

    var invalid: Bool { state == "invalid" || !problems.isEmpty }
    /// Anything the operator changed for this tool.
    var hasOverrides: Bool { alias != nil || descriptionOverride != nil || !enabled || ask || !defaults.isEmpty }
}

/// The reply of `gateway.tool_policies`.
struct ToolPolicyListing {
    var server: String
    var identity: String
    var stale: Bool
    var relay: Bool
    var discovered: Bool
    var tools: [ToolPolicyEntry]
    var orphaned: [String]

    init?(json value: Any?) {
        guard let d = value as? [String: Any], let server = d["server"] as? String else { return nil }
        self.server = server
        identity = d["identity"] as? String ?? ""
        stale = d["stale"] as? Bool ?? false
        relay = d["relay"] as? Bool ?? false
        discovered = d["discovered"] as? Bool ?? false
        tools = (d["tools"] as? [[String: Any]] ?? []).compactMap(ToolPolicyEntry.init(json:))
        orphaned = d["orphaned"] as? [String] ?? []
    }
}

/// What the Tools tab of a managed server is showing.
enum ToolsPanelState: Equatable {
    case loading, error(String), undiscovered, empty, stale, ready
}

enum ToolPolicyLogic {
    static let note = "Muya settings apply only to calls routed through Muya. Changes to tool names and descriptions reach agents in new sessions; disabling and approvals apply immediately."
    static let directNote = "Muya settings apply only to calls routed through Muya. This server is not routed through Muya, so none of them apply here."
    static let aliasRule = "1 to 64 letters, digits, underscores or hyphens."

    // MARK: State

    /// `discoveryRan`: this view already asked the server for its tools and it answered with none.
    static func classify(listing: ToolPolicyListing?, loading: Bool, error: String?, discoveryRan: Bool) -> ToolsPanelState {
        if let error { return .error(error) }
        guard let listing else { return loading ? .loading : .undiscovered }
        if listing.stale { return .stale }
        if !listing.discovered { return discoveryRan ? .empty : .undiscovered }
        return .ready
    }

    /// Words of `query` must all appear in the original name or the alias.
    static func filter(_ tools: [ToolPolicyEntry], query: String) -> [ToolPolicyEntry] {
        let words = query.lowercased().split(whereSeparator: { $0 == " " || $0 == "\t" }).map(String.init)
        guard !words.isEmpty else { return tools }
        return tools.filter { t in
            let hay = (t.name + " " + (t.alias ?? "")).lowercased()
            return words.allSatisfy { hay.contains($0) }
        }
    }

    /// Why Refresh is not available (nil: it is).
    static func refreshBlocked(enabled: Bool, pending: Bool) -> String? {
        if pending { return "This server waits for your approval. Nothing is started, so its tools cannot be discovered yet." }
        if !enabled { return "This server is turned off. Turn it on in Settings to discover its tools." }
        return nil
    }

    // MARK: Alias

    static let sensitiveWords = ["password", "secret", "token", "apikey", "api_key", "key", "auth", "credential", "cookie", "passphrase"]
    static func sensitiveName(_ name: String) -> Bool {
        let lower = name.lowercased()
        return sensitiveWords.contains { lower.contains($0) }
    }

    static func aliasSyntaxOK(_ alias: String) -> Bool {
        let bytes = Array(alias.utf8)
        guard (1...64).contains(bytes.count) else { return false }
        return bytes.allSatisfy { ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) || $0 == 95 || $0 == 45 }
    }

    /// The local check of an alias typed for `tool`: nil when it is acceptable (or empty, or the tool's own name, which is no alias).
    /// The daemon repeats the check; this one only saves a round trip and explains early.
    static func aliasProblem(_ raw: String, tool: String, among tools: [ToolPolicyEntry]) -> String? {
        let alias = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if alias.isEmpty || alias == tool { return nil }
        if !aliasSyntaxOK(alias) { return "An alias uses " + aliasRule }
        if tools.contains(where: { $0.name == alias }) { return "\"\(alias)\" is already the name of a tool of this server." }
        if tools.contains(where: { $0.name != tool && $0.alias == alias }) { return "\"\(alias)\" is already used by another tool of this server." }
        return nil
    }

    // MARK: Parameters

    enum ParamKind: Equatable {
        case string, number, integer, boolean
        case enumeration([String])
    }

    struct ParamField: Equatable {
        var name: String
        var kind: ParamKind
        var required: Bool
        var sensitive: Bool
        var summary: String
        var typeLabel: String {
            switch kind {
            case .string: return "text"
            case .number: return "number"
            case .integer: return "whole number"
            case .boolean: return "true / false"
            case .enumeration: return "one of the options"
            }
        }
    }

    /// The parameters of a schema, split into the simple ones a form can edit and the names of the rest.
    static func parameters(of schema: [String: Any]) -> (fields: [ParamField], complex: [String]) {
        let properties = schema["properties"] as? [String: Any] ?? [:]
        let required = Set(schema["required"] as? [String] ?? [])
        var fields: [ParamField] = [], complex: [String] = []
        for (name, raw) in properties {
            guard let p = raw as? [String: Any] else { complex.append(name); continue }
            let summary = (p["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let sensitive = sensitiveName(name) || p["writeOnly"] as? Bool == true || p["format"] as? String == "password"
            let kind: ParamKind?
            if let options = p["enum"] as? [Any] {
                let texts = options.compactMap { $0 as? String }
                kind = texts.count == options.count && !texts.isEmpty ? .enumeration(texts) : nil
            } else {
                switch p["type"] as? String {
                case "string": kind = .string
                case "number": kind = .number
                case "integer": kind = .integer
                case "boolean": kind = .boolean
                default: kind = nil
                }
            }
            guard let kind else { complex.append(name); continue }
            fields.append(ParamField(name: name, kind: kind, required: required.contains(name), sensitive: sensitive, summary: summary))
        }
        fields.sort { a, b in a.required != b.required ? a.required : a.name < b.name }
        return (fields, complex.sorted())
    }

    /// The text an editor field shows for a stored value.
    static func text(for value: Any?) -> String {
        switch value {
        case let s as String: return s
        case let n as NSNumber: return CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : n.stringValue
        default: return ""
        }
    }

    /// One typed value (empty text is no value). nil + message when the text does not fit the parameter.
    static func value(_ text: String, for field: ParamField) -> (value: Any?, error: String?) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        switch field.kind {
        case .string:
            return (text.trimmingCharacters(in: .whitespaces).isEmpty ? nil : text, nil)
        case .boolean:
            if t.isEmpty { return (nil, nil) }
            if t == "true" { return (true, nil) }
            if t == "false" { return (false, nil) }
            return (nil, "\(field.name) is true or false.")
        case .integer:
            if t.isEmpty { return (nil, nil) }
            guard let n = Int(t) else { return (nil, "\(field.name) is a whole number.") }
            return (n, nil)
        case .number:
            if t.isEmpty { return (nil, nil) }
            if let n = Int(t) { return (n, nil) }
            guard let d = Double(t), d.isFinite else { return (nil, "\(field.name) is a number.") }
            return (d, nil)
        case .enumeration(let options):
            if t.isEmpty { return (nil, nil) }
            guard options.contains(t) else { return (nil, "\(field.name) is one of: \(options.joined(separator: ", ")).") }
            return (t, nil)
        }
    }

    /// The `defaults` object of a policy from the editor's texts. Empty means no default; `false`, `0` and `""` typed on purpose stay
    /// (a boolean picks "false" explicitly, a number "0"). Sensitive-looking parameters never get one.
    static func defaults(fields: [ParamField], texts: [String: String]) -> (defaults: [String: Any], error: String?) {
        var out: [String: Any] = [:]
        for f in fields where !f.sensitive {
            let (v, error) = value(texts[f.name] ?? "", for: f)
            if let error { return ([:], error) }
            if let v { out[f.name] = v }
        }
        return (out, nil)
    }

    /// The body of `gateway.tool_policy_save`. Empty alias and an unchanged description are sent as null (no override).
    static func policyBody(alias: String, description: String, original: String, enabled: Bool, ask: Bool, defaults: [String: Any]) -> [String: Any] {
        let a = alias.trimmingCharacters(in: .whitespacesAndNewlines)
        let blank = description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let same = description.trimmingCharacters(in: .whitespacesAndNewlines) == original.trimmingCharacters(in: .whitespacesAndNewlines)
        let aliasValue: Any = a.isEmpty ? NSNull() : a
        let descriptionValue: Any = blank || same ? NSNull() : description
        return ["alias": aliasValue, "description": descriptionValue, "enabled": enabled, "ask": ask, "defaults": defaults]
    }

    // MARK: Effective arguments

    static let mask = "••••••"

    /// The arguments a call would carry: only absent keys take the default, so an explicit `false`, `0` or `""` wins.
    static func effectiveArguments(explicit: [String: Any], defaults: [String: Any]) -> [String: Any] {
        var merged = explicit
        for (k, v) in defaults where merged[k] == nil { merged[k] = v }
        return merged
    }

    static func looksSecret(_ text: String) -> Bool {
        if text.contains("{{muya-secret:") { return true }
        if ["sk-", "ghp_", "gho_", "github_pat_", "xox", "AKIA", "eyJ", "Bearer ", "-----BEGIN"].contains(where: { text.hasPrefix($0) }) { return true }
        let b = Array(text.utf8)
        return b.count >= 32 && b.allSatisfy { ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) || $0 == 95 || $0 == 45 }
            && b.contains { $0 >= 48 && $0 <= 57 } && b.contains { ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) }
    }

    /// For the operator's eyes: values under credential-like names and secret-looking text are hidden, long text is cut.
    static func masked(_ value: Any, hide: Bool = false, depth: Int = 0) -> Any {
        if hide, !(value is NSNull) { return mask }
        if depth > 6 { return "…" }
        switch value {
        case let d as [String: Any]: return d.reduce(into: [String: Any]()) { $0[$1.key] = masked($1.value, hide: sensitiveName($1.key), depth: depth + 1) }
        case let a as [Any]: return a.prefix(32).map { masked($0, depth: depth + 1) }
        case let s as String:
            if looksSecret(s) { return mask }
            return s.count > 200 ? String(s.prefix(200)) + "…" : s
        default: return value
        }
    }

    static func prettyJSON(_ value: Any) -> String {
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]) else {
            if let s = value as? String { return s }
            return "\(value)"
        }
        return String(decoding: data, as: UTF8.self)
    }

    /// The masked effective arguments as the preview shows them.
    static func preview(explicit: [String: Any], defaults: [String: Any]) -> String {
        prettyJSON(masked(effectiveArguments(explicit: explicit, defaults: defaults)))
    }

    // MARK: Reset

    /// What "Reset to Original" removes, one line each (empty when there is nothing to reset).
    static func resetChanges(_ e: ToolPolicyEntry) -> [String] {
        var out: [String] = []
        if let a = e.alias { out.append("Alias \"\(a)\" is removed; agents see \"\(e.name)\" again.") }
        if e.descriptionOverride != nil { out.append("The model-facing description goes back to the server's own text.") }
        if !e.enabled { out.append("The tool is enabled again.") }
        if e.ask { out.append("\"Ask every time\" is turned off.") }
        for key in e.defaults.keys.sorted() { out.append("The default for \"\(key)\" (\(text(for: e.defaults[key]))) is removed.") }
        return out
    }

    // MARK: Tool test

    /// The fields of the Test form, or nil when the schema has parameters a form cannot show (the raw JSON box is used then).
    static func testForm(schema: [String: Any]) -> [ParamField]? {
        let (fields, complex) = parameters(of: schema)
        return complex.isEmpty && !fields.isEmpty ? fields : nil
    }

    /// The explicit arguments typed in the form (empty text is left out so a default can fill it).
    static func testArguments(fields: [ParamField], texts: [String: String]) -> (arguments: [String: Any], error: String?) {
        var out: [String: Any] = [:]
        for f in fields {
            let (v, error) = value(texts[f.name] ?? "", for: f)
            if let error { return ([:], error) }
            if let v { out[f.name] = v }
        }
        return (out, nil)
    }

    static func rawArguments(_ text: String) -> (arguments: [String: Any], error: String?) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty { return ([:], nil) }
        guard let data = t.data(using: .utf8), let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return ([:], "The arguments must be one JSON object, like {\"name\": \"value\"}.")
        }
        return (object, nil)
    }

    static func sideEffectWarning(_ e: ToolPolicyEntry) -> String {
        if e.destructive { return "This tool is marked destructive. Running it really calls the server and may change or delete data." }
        if !e.readOnly { return "This tool is not marked read-only. Running it really calls the server and may change data." }
        return "Running it really calls the server. The tool is marked read-only."
    }

    static let resultLimit = 4000

    /// The text of a tool result for a small view (`content` text parts, else `structuredContent`), cut at `resultLimit`.
    static func resultText(_ result: Any?) -> String {
        guard let r = result as? [String: Any] else { return result.map { prettyJSON($0) } ?? "" }
        var parts: [String] = []
        for item in r["content"] as? [[String: Any]] ?? [] {
            if let t = item["text"] as? String { parts.append(t) } else if let type = item["type"] as? String { parts.append("[\(type)]") }
        }
        if let s = r["structuredContent"], parts.joined().trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { parts = [prettyJSON(s)] }
        let text = parts.joined(separator: "\n")
        return text.count > resultLimit ? String(text.prefix(resultLimit)) + "\n… \(text.count - resultLimit) more characters not shown" : text
    }

    static func resultFailed(_ result: Any?) -> Bool { (result as? [String: Any])?["isError"] as? Bool == true }

    static func durationText(_ ms: Any?) -> String {
        guard let n = (ms as? NSNumber)?.doubleValue else { return "" }
        return n >= 1000 ? String(format: "%.1f s", n / 1000) : "\(Int(n)) ms"
    }

    /// "<kind>: <message>" from the daemon as a sentence with the next step.
    static func testErrorText(_ raw: String) -> String {
        let parts = raw.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
        let kind = parts.count == 2 ? parts[0] : "", message = parts.count == 2 ? parts[1] : raw
        switch kind {
        case "tool_disabled": return "This tool is turned off in Muya, so it was not called. Turn Enabled on and save, then run the test again."
        case "approval_denied": return "The call was denied, so the server was not called. \(message)"
        case "approval_timeout": return "Nobody answered the approval request in time, so the server was not called. Run the test again and answer the request at the top of this page."
        case "timeout": return "The server did not answer in time. Check that it is running, then try again. \(message)"
        case "bad": return message
        default: return message.isEmpty ? raw : message
        }
    }

    // MARK: Pending calls

    struct PendingCall: Equatable {
        var id: String
        var server: String
        var tool: String
        var alias: String
        var session: String
        var arguments: String
        var hash: String
        var expiresAt: Date?

        var title: String { alias.isEmpty || alias == tool ? "\(server).\(tool)" : "\(server).\(alias) (\(tool))" }
    }

    static func parseCalls(_ value: Any?) -> [PendingCall] {
        let list = (value as? [String: Any])?["calls"] as? [[String: Any]] ?? []
        return list.compactMap { c in
            guard let id = c["id"] as? String, let hash = c["hash"] as? String else { return nil }
            return PendingCall(id: id, server: c["server"] as? String ?? "", tool: c["tool"] as? String ?? "", alias: c["alias"] as? String ?? "",
                               session: c["session"] as? String ?? "", arguments: prettyJSON(c["arguments"] ?? [String: Any]()), hash: hash,
                               expiresAt: date(c["expiresAt"] as? String))
        }
    }

    /// RFC 3339 with any number of fractional digits.
    static func date(_ text: String?) -> Date? {
        guard var t = text else { return nil }
        if let dot = t.firstIndex(of: ".") {
            let rest = t[t.index(after: dot)...]
            if let end = rest.firstIndex(where: { !$0.isNumber }) { t = String(t[..<dot]) + String(rest[end...]) } else { t = String(t[..<dot]) + "Z" }
        }
        return ISO8601DateFormatter().date(from: t)
    }

    static func live(_ calls: [PendingCall], now: Date) -> [PendingCall] { calls.filter { ($0.expiresAt ?? .distantFuture) > now } }

    static func expiryText(_ call: PendingCall, now: Date) -> String {
        guard let at = call.expiresAt else { return "" }
        let s = Int(at.timeIntervalSince(now).rounded(.up))
        if s <= 0 { return "Expired" }
        return s >= 60 ? "Expires in \(s / 60) min \(s % 60) s" : "Expires in \(s) s"
    }

    static func sessionText(_ session: String) -> String { session.isEmpty ? "An unidentified caller" : "Session \(session.prefix(12))" }

    /// One line of the audit detail: the tool an alias stands for and a decision that was not a plain allow.
    static func activityDetail(_ record: [String: Any]) -> String {
        var parts: [String] = []
        let tool = record["tool"] as? String ?? ""
        if let canonical = record["canonicalTool"] as? String, !canonical.isEmpty {
            let name = McpPageLogic.originalTool(record)
            if name != tool { parts.append("alias for \(name)") }
        }
        if let d = record["decision"] as? String, !d.isEmpty, d != "allow" { parts.append("decision: \(d)") }
        return parts.joined(separator: " · ")
    }
}
