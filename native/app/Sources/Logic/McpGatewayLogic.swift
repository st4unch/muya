// The pure rules of the MCP page's Gateway tab (docs/prd-mcp-redesign.md, AC-15): what is stored, what a person changed and has not
// saved, and what one save sends. A reload changes the stored values only; a field nobody touched follows them, a touched one keeps the draft.

import Foundation

struct McpSearchModel: Equatable {
    var cli: String, model: String, effort: String, mode: String
    init(cli: String, model: String, effort: String, mode: String) { self.cli = cli; self.model = model; self.effort = effort; self.mode = mode }
    init?(_ value: Any?) {
        guard let v = value as? [String: String], let cli = v["cli"], let model = v["model"], let effort = v["effort"], let mode = v["mode"] else { return nil }
        self.init(cli: cli, model: model, effort: effort, mode: mode)
    }
    var json: [String: String] { ["cli": cli, "model": model, "effort": effort, "mode": mode] }
    static let clis = ["claude", "codex", "opencode"]
    static func name(_ cli: String) -> String { ["claude": "Claude", "codex": "Codex", "opencode": "OpenCode"][cli] ?? cli }
}

struct McpGatewayValues: Equatable {
    var mode: String, format: String, model: McpSearchModel?

    /// nil: the reply is no settings object. A daemon without reply formats answers in TOON.
    init?(_ reply: Any) {
        guard let d = reply as? [String: Any], let m = GatewayCardLogic.mode(fromPrefs: d) else { return nil }
        mode = m; format = d["mcpReplyFormat"] as? String == "json" ? "json" : "toon"; model = McpSearchModel(d["mcpSearchModel"])
    }
}

struct McpGatewayDraft: Equatable {
    enum Field: String, CaseIterable { case mode, format, model }
    private(set) var stored: McpGatewayValues?
    private var draft: McpGatewayValues?
    /// Touched fields, with what was stored when the change began.
    private var touched: [Field: McpGatewayValues] = [:]

    /// What the controls show.
    var shown: McpGatewayValues? { draft ?? stored }
    var isChanged: Bool { !touched.isEmpty }
    func isTouched(_ f: Field) -> Bool { touched[f] != nil }

    mutating func load(_ v: McpGatewayValues) {
        stored = v
        guard var d = draft else { return }
        if touched[.mode] == nil { d.mode = v.mode }
        if touched[.format] == nil { d.format = v.format }
        if touched[.model] == nil { d.model = v.model }
        draft = d
        for f in Field.allCases where touched[f] != nil && Self.same(f, d, v) { touched[f] = nil }
        if touched.isEmpty { draft = nil }
    }

    mutating func set(mode: String) { change(.mode) { $0.mode = mode } }
    mutating func set(format: String) { change(.format) { $0.format = format } }
    mutating func set(model: McpSearchModel?) { change(.model) { $0.model = model } }
    mutating func reset() { draft = nil; touched = [:] }

    private mutating func change(_ f: Field, _ edit: (inout McpGatewayValues) -> Void) {
        guard let stored, var d = shown else { return }
        edit(&d); draft = d
        if Self.same(f, d, stored) { touched[f] = nil } else if touched[f] == nil { touched[f] = stored }
        if touched.isEmpty { draft = nil }
    }

    private static func same(_ f: Field, _ a: McpGatewayValues, _ b: McpGatewayValues) -> Bool {
        switch f { case .mode: return a.mode == b.mode; case .format: return a.format == b.format; case .model: return a.model == b.model }
    }

    /// The changed keys and nothing else: a setting changed elsewhere meanwhile is not written back.
    var parameters: [String: Any] {
        guard let d = draft else { return [:] }
        var out: [String: Any] = [:]
        if isTouched(.mode) { out["mcpToolMode"] = d.mode }
        if isTouched(.format) { out["mcpReplyFormat"] = d.format }
        if isTouched(.model) { out["mcpSearchModel"] = (d.model?.json as Any?) ?? NSNull() }
        return out
    }

    /// Takes the reply of a save of `sent`. Only what the reply carries is stored: an older daemon answers success for a key it does not know.
    /// Returns the fields that were not saved. A field changed again while the save ran stays a change.
    mutating func saved(_ sent: McpGatewayDraft, reply: Any) -> [Field] {
        guard let new = McpGatewayValues(reply), let wanted = sent.draft else { return Field.allCases.filter(sent.isTouched) }
        let keys: [Field: String] = [.mode: "mcpToolMode", .format: "mcpReplyFormat", .model: "mcpSearchModel"]
        let raw = reply as? [String: Any] ?? [:]
        let failed = Field.allCases.filter { f in
            sent.isTouched(f) && !(Self.same(f, wanted, new) && (raw[keys[f]!] != nil || (f == .model && wanted.model == nil)))
        }
        load(new)
        return failed
    }

    /// Said beside a touched field whose stored value moved under it.
    func changedElsewhere(_ f: Field) -> String? {
        guard let before = touched[f], let stored, !Self.same(f, before, stored) else { return nil }
        return "Changed elsewhere to \(Self.title(f, stored)). Saving replaces it with your choice."
    }
    static func title(_ f: Field, _ v: McpGatewayValues) -> String {
        switch f {
        case .mode: return v.mode == "compact" ? "Compact" : "Full"
        case .format: return v.format.uppercased()
        case .model: return v.model.map { "\(McpSearchModel.name($0.cli)) \($0.model)" } ?? "Off"
        }
    }
    static func names(_ f: [Field]) -> String { f.map { ["mode": "tool visibility", "format": "reply format", "model": "search model"][$0.rawValue]! }.joined(separator: " and ") }
}
