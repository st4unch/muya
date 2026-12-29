// What `background.config.*` answers (docs/prd-agent-model-providers.md §7.1) and the words the Configuration page uses for it.
// Pure, so it is unit-tested (Tests/AgentConfigTests.swift). No value of a key or a header is ever held here except in a draft.

import Foundation

/// One compatibility setting of §7.5: a yes/no or one of the listed words.
public enum CompatValue: Equatable, Sendable {
    case flag(Bool), word(String)
    init?(_ any: Any) {
        if let s = any as? String { self = .word(s) } else if let n = any as? NSNumber { self = .flag(n.boolValue) } else { return nil }
    }
    var json: Any { switch self { case let .flag(b): return b; case let .word(w): return w } }
    public var text: String { switch self { case let .flag(b): return b ? "On" : "Off"; case let .word(w): return w } }
}

public struct ProviderModel: Equatable, Sendable {
    public var id: String, name: String, contextWindow: Int, maxTokens: Int, reasoning: Bool, images: Bool

    /// Limits a file does not name are the defaults of §7.1.
    init?(json m: [String: Any]) {
        guard let id = m["id"] as? String else { return nil }
        self.id = id; name = m["name"] as? String ?? id
        contextWindow = (m["contextWindow"] as? NSNumber)?.intValue ?? 128_000; maxTokens = (m["maxTokens"] as? NSNumber)?.intValue ?? 16_384
        reasoning = m["reasoning"] as? Bool ?? false; images = m["images"] as? Bool ?? false
    }
}

public struct TestCheck: Equatable, Sendable {
    public var check: Int, outcome: String, text: String
}

public struct ModelProviderRecord: Equatable, Sendable {
    public let id: String, rev: String, name: String, state: String, approval: String, enabled: Bool, api: String, baseUrl: String, auth: String
    public let headerNames: [String], network: String, plainHttp: Bool, keepWhileLocked: Bool?, envNames: [String], models: [ProviderModel]
    public let compat: [String: CompatValue], source: String, proposedBy: String, note: String, lastTest: [TestCheck]?, usedBy: [String]
    /// The one field that is still coming from the engine: "never had a key" and "the vault entry is gone" look alike without it.
    public let keyLost: Bool
    public let proposedAt: Int64
    /// The tab or agent that added it, empty = the operator; until `shared` only that session and the operator can use it.
    public let addedBy: String, addedAt: Int64, shared: Bool
    /// The Password Store entry a proposing agent named: its id, and its name while the store is open.
    public let suggestedKey: String?, suggestedKeyName: String
    /// Its name before an agent renamed it.
    public let suggestedKeyWas: String?
    public var onlyForItsSession: Bool { !addedBy.isEmpty && !shared }

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, let name = json["name"] as? String else { return nil }
        func s(_ k: String) -> String { json[k] as? String ?? "" }
        self.id = id; self.name = name; rev = s("rev"); state = s("state"); approval = s("approval"); api = s("api"); baseUrl = s("baseUrl"); auth = s("auth"); source = s("source")
        enabled = json["enabled"] as? Bool ?? false
        headerNames = json["headerNames"] as? [String] ?? []; network = s("network").isEmpty ? "auto" : s("network"); plainHttp = json["plainHttp"] as? Bool ?? false
        keepWhileLocked = json["keepWhileLocked"] as? Bool; envNames = json["envNames"] as? [String] ?? []
        models = (json["models"] as? [[String: Any]] ?? []).compactMap(ProviderModel.init(json:))
        compat = (json["compat"] as? [String: Any] ?? [:]).compactMapValues(CompatValue.init)
        let by = json["proposedBy"] as? [String: Any] ?? [:]
        proposedBy = by["session"] as? String ?? ""; note = by["note"] as? String ?? ""
        proposedAt = (by["at"] as? NSNumber)?.int64Value ?? 0
        lastTest = ((json["lastTest"] as? [String: Any])?["checks"] as? [[String: Any]]).map { $0.compactMap { c in
            guard let n = (c["check"] as? NSNumber)?.intValue, let o = c["outcome"] as? String else { return nil }
            return TestCheck(check: n, outcome: o, text: c["text"] as? String ?? "")
        } }
        usedBy = json["usedBy"] as? [String] ?? []
        keyLost = json["keyLost"] as? Bool ?? false
        let added = json["addedBy"] as? [String: Any]
        let who = added?["session"] as? String ?? ""
        addedBy = added == nil ? "" : who.isEmpty ? "an agent" : who
        addedAt = (added?["at"] as? NSNumber)?.int64Value ?? 0; shared = json["shared"] as? Bool ?? false
        suggestedKey = json["suggestedSecret"] as? String; suggestedKeyName = json["suggestedSecretName"] as? String ?? ""
        suggestedKeyWas = json["suggestedSecretWas"] as? String
    }
}

public struct ClaudeSignInState: Equatable, Sendable {
    public let signedIn: Bool, source: String, host: String, useUserSignIn: Bool
}

public struct RoleWithModel: Equatable, Sendable { public let id: String, name: String, piModel: String }

public struct AgentConfig: Equatable, Sendable {
    public let readOnly: String?, vault: String, piDefaultModel: String, defaultState: String
    public let rolesWithBuiltinModel: [RoleWithModel]
    public let claude: ClaudeSignInState
    public let providers: [ModelProviderRecord]
    public let defaultTools: [String]?
    /// The operator has not answered whether new agents get tools.
    public let asksDefaultTools: Bool
    /// Whether agents add model providers on their own, and when the page last showed what they added.
    public let agentsAdd: Bool, agentsAddSeenAt: Int64

    public init?(reply: Any) {
        guard let j = reply as? [String: Any], let list = j["providers"] as? [[String: Any]] else { return nil }
        readOnly = j["readOnly"] as? String
        vault = j["vault"] as? String ?? "missing"
        piDefaultModel = j["piDefaultModel"] as? String ?? ""
        defaultState = j["defaultState"] as? String ?? "ok"
        rolesWithBuiltinModel = (j["rolesWithBuiltinModel"] as? [[String: Any]] ?? []).compactMap { r in
            guard let id = r["id"] as? String, let name = r["name"] as? String else { return nil }
            return RoleWithModel(id: id, name: name, piModel: r["piModel"] as? String ?? "")
        }
        let c = j["claude"] as? [String: Any] ?? [:]
        claude = ClaudeSignInState(signedIn: c["signedIn"] as? Bool ?? false, source: c["source"] as? String ?? "none", host: c["host"] as? String ?? "", useUserSignIn: c["useUserSignIn"] as? Bool ?? false)
        defaultTools = AgentToolDefaults.parse(j["defaultTools"]); asksDefaultTools = AgentToolDefaults.asks(j, readOnly: j["readOnly"] is String)
        providers = list.compactMap(ModelProviderRecord.init(json:))
        agentsAdd = j["agentsAdd"] as? Bool ?? false; agentsAddSeenAt = (j["agentsAddSeenAt"] as? NSNumber)?.int64Value ?? 0
    }

    public var vaultLocked: Bool { vault == "locked" }
    public func provider(_ id: String) -> ModelProviderRecord? { providers.first { $0.id == id } }
    /// Proposals and providers that need the operator's review before they work.
    public var waiting: [ModelProviderRecord] { providers.filter { AgentConfigLogic.needsReview($0) } }
    /// What agents added since the page was last open.
    public var newlyAdded: [ModelProviderRecord] { providers.filter { !$0.addedBy.isEmpty && $0.addedAt > agentsAddSeenAt } }
    public var customDefault: Bool { !piDefaultModel.isEmpty }
}

/// An error of `background.config.*`: `CODE: sentence for the operator`.
public struct ConfigFailure: Equatable, Sendable {
    public let code: String, sentence: String
    public init(_ text: String) {
        if let colon = text.range(of: ": "), !text[..<colon.lowerBound].isEmpty, text[..<colon.lowerBound].allSatisfy({ $0.isUppercase || $0 == "_" }) {
            code = String(text[..<colon.lowerBound]); sentence = String(text[colon.upperBound...])
        } else { code = ""; sentence = text }
    }
    /// The field of the form the sentence belongs to; empty = the form as a whole.
    public var field: String {
        switch code {
        case "KEY_REQUIRED", "SUBSCRIPTION_TOKEN": return "key"
        case "BAD_FIELD":
            let parts = sentence.split(separator: "\"", omittingEmptySubsequences: false)
            let name = parts.count > 2 && parts[0].isEmpty ? String(parts[1]) : ""
            return ["keyFrom": "key", "envNames": "", "params": "", "note": "", "headerNames": "headers", "api": "kind"][name] ?? name
        default: return ""
        }
    }
    /// The agents an `IN_USE` answer names.
    public var users: String {
        guard code == "IN_USE", sentence.hasPrefix("Still used by "), let end = sentence.range(of: ". Close them first.") else { return "" }
        return String(sentence[sentence.index(sentence.startIndex, offsetBy: 14)..<end.lowerBound])
    }
}

/// A provider read from another client's files (§7.8). It never holds a key or a header value.
public struct ImportDraft: Equatable, Sendable {
    public let client: String, name: String, api: String, baseUrl: String, auth: String
    public let headerNames: [String], models: [ProviderModel], envNames: [String], needsKey: Bool, keyHint: String

    public init?(json: [String: Any]) {
        guard let p = json["provider"] as? [String: Any], let name = p["name"] as? String else { return nil }
        func s(_ k: String) -> String { p[k] as? String ?? "" }
        self.name = name; client = json["client"] as? String ?? s("source"); api = s("api"); baseUrl = s("baseUrl"); auth = s("auth")
        headerNames = p["headerNames"] as? [String] ?? []; envNames = p["envNames"] as? [String] ?? []
        models = (p["models"] as? [[String: Any]] ?? []).compactMap(ProviderModel.init(json:))
        needsKey = json["needsKey"] as? Bool ?? false; keyHint = json["keyHint"] as? String ?? ""
    }
}

/// What `import` found, client by client.
public struct ImportResult: Equatable, Sendable {
    public struct Skipped: Equatable, Sendable { public let client: String, name: String, reason: String }
    public struct Client: Equatable, Sendable { public let client: String, result: String }
    public let clients: [Client], drafts: [ImportDraft], skipped: [Skipped]

    public init?(reply: Any) {
        guard let j = reply as? [String: Any], let c = j["clients"] as? [[String: Any]] else { return nil }
        clients = c.map { Client(client: $0["client"] as? String ?? "", result: $0["result"] as? String ?? "") }
        drafts = (j["drafts"] as? [[String: Any]] ?? []).compactMap(ImportDraft.init(json:))
        skipped = (j["skipped"] as? [[String: Any]] ?? []).map { Skipped(client: $0["client"] as? String ?? "", name: $0["name"] as? String ?? "", reason: $0["reason"] as? String ?? "") }
    }

    public static func title(_ client: String) -> String { ["codex": "Codex", "opencode": "opencode", "claude": "Claude Code"][client] ?? client }
    public static func words(_ result: String) -> String { ["found": "Found", "nothing found": "Nothing found", "format not recognised": "Format not recognised"][result] ?? result }
}

/// What `background.config.check` answered: the check before a save or an approval.
public struct ProviderCheck: Equatable, Sendable {
    public let id: String, passed: Bool, run: ProviderTestRun
    public init?(reply: Any) {
        guard let j = reply as? [String: Any], let id = j["checkId"] as? String, let passed = j["passed"] as? Bool else { return nil }
        self.id = id; self.passed = passed
        var run = ProviderTestRun(testId: id)
        let checks = j["checks"] as? [[String: Any]] ?? []
        // A setting to try belongs to the check that failed.
        let failed = checks.lastIndex { $0["outcome"] as? String == "failed" }
        for (i, c) in checks.enumerated() {
            var e = c
            e["testId"] = id
            if i == failed, let s = j["suggestedCompat"] { e["suggestedCompat"] = s }
            run.apply(e)
        }
        run.done = true
        self.run = run
    }
    public var why: String { "\(AgentConfigLogic.checkFailed) \(run.lines.sorted { $0.key < $1.key }.last { $0.value.outcome == "failed" }?.value.text ?? "")".trimmed }
}

/// The progress of one test, from the `background-config-test` events.
public struct ProviderTestRun: Equatable, Sendable {
    public struct Suggestion: Equatable, Sendable { public let field: String, value: CompatValue }
    public struct Line: Equatable, Sendable { public var outcome: String, text: String, cached: Int?, suggested: Suggestion? }
    public var testId: String
    /// Check number to its latest state.
    public var lines: [Int: Line] = [:]
    public var done = false
    public init(testId: String) { self.testId = testId }

    public static let names = [1: "Model list", 2: "Streamed answer", 3: "Tool call", 4: "Agent turn with Pi"]

    /// False for an event of another test.
    @discardableResult
    public mutating func apply(_ e: [String: Any]) -> Bool {
        guard e["testId"] as? String == testId else { return false }
        if e["done"] as? Bool == true { done = true; return true }
        guard let n = (e["check"] as? NSNumber)?.intValue, let outcome = e["outcome"] as? String else { return false }
        let s = e["suggestedCompat"] as? [String: Any]
        let suggested: Suggestion? = (s?["field"] as? String).flatMap { f in s?["value"].flatMap(CompatValue.init).map { Suggestion(field: f, value: $0) } }
        lines[n] = Line(outcome: outcome, text: e["text"] as? String ?? "", cached: (e["cachedTokens"] as? NSNumber)?.intValue, suggested: suggested)
        return true
    }
    public var suggestion: Suggestion? { lines.values.compactMap(\.suggested).first }
    public var running: Bool { !done }
    public var failed: Bool { lines.contains { $0.key > 1 && $0.value.outcome == "failed" } }
}

/// The models a start or a role can pick for Pi.
public struct PiChoice: Equatable, Sendable {
    public let id: String, title: String
    /// Why it cannot be chosen now; nil = it can.
    public let unavailable: String?
    public var label: String { title + (unavailable.map { " (\($0))" } ?? "") }
}

public enum ProviderKind: Int, CaseIterable, Sendable {
    case openai, responses, anthropic, gateway
    public var title: String { ["OpenAI-compatible", "OpenAI Responses", "Anthropic API", "Anthropic-compatible gateway"][rawValue] }
    public var api: String { ["openai-completions", "openai-responses", "anthropic-messages", "anthropic-messages"][rawValue] }
    public var auth: String { self == .anthropic ? "x-api-key" : "bearer" }
    public static func of(api: String, baseUrl: String) -> ProviderKind {
        switch api {
        case "openai-responses": return .responses
        case "anthropic-messages": return URL(string: baseUrl)?.host?.lowercased() == "api.anthropic.com" ? .anthropic : .gateway
        default: return .openai
        }
    }
}

public struct ModelDraft: Equatable, Sendable {
    public var id = "", context = "128000", output = "16384", reasoning = false, images = false
    /// Kept when a saved model is edited, so that it does not lose its display name.
    public var name = ""
    public init(id: String = "", context: Int = 128_000, output: Int = 16_384) { self.id = id; self.context = String(context); self.output = String(output) }
    public init(_ m: ProviderModel) { id = m.id; name = m.name == m.id ? "" : m.name; context = String(m.contextWindow); output = String(m.maxTokens); reasoning = m.reasoning; images = m.images }
    var json: [String: Any] {
        var j: [String: Any] = ["id": id.trimmed, "contextWindow": Int(context.trimmed) ?? 0, "maxTokens": Int(output.trimmed) ?? 0, "reasoning": reasoning, "images": images]
        if !name.isEmpty { j["name"] = name }
        return j
    }
    var same: [String] { [id.trimmed, context.trimmed, output.trimmed, String(reasoning), String(images)] }
}

public struct HeaderDraft: Equatable, Sendable {
    public var name: String, value: String
    public init(name: String = "", value: String = "") { self.name = name; self.value = value }
}

/// What the form holds. It is the only place where a typed key lives, and it goes with the form.
public struct ProviderDraft: Sendable {
    public var name = "", kind = ProviderKind.openai, auth = "bearer", baseUrl = "", network = "auto", plainHttp = false
    public var models: [ModelDraft] = [], headers: [HeaderDraft] = [], compat: [String: CompatValue] = [:]
    public var key = "", keyFrom: String?
    public var keepWhileLocked = false
    /// Where a new record came from, and the variable names its key is read from there. Both only go with a new one.
    public var source = "manual", envNames: [String] = []
    public init() {}
    public init(_ d: ImportDraft) {
        name = d.name; kind = .of(api: d.api, baseUrl: d.baseUrl); auth = d.auth; baseUrl = d.baseUrl
        models = d.models.map(ModelDraft.init); headers = d.headerNames.map { HeaderDraft(name: $0) }
        source = d.client; envNames = d.envNames
    }
    public init(_ p: ModelProviderRecord) {
        name = p.name; kind = .of(api: p.api, baseUrl: p.baseUrl); auth = p.auth; baseUrl = p.baseUrl; network = p.network; plainHttp = p.plainHttp
        models = p.models.map(ModelDraft.init); headers = p.headerNames.map { HeaderDraft(name: $0) }; compat = p.compat
        keepWhileLocked = p.keepWhileLocked ?? false
    }

    private var headerNames: [String] { Array(Set(headers.map { $0.name.trimmed.lowercased() }.filter { !$0.isEmpty })).sorted() }
    private var typedHeaders: [String: String] {
        Dictionary(headers.filter { !$0.name.trimmed.isEmpty && !$0.value.isEmpty }.map { ($0.name.trimmed.lowercased(), $0.value) }, uniquingKeysWith: { $1 })
    }
    private var usesKey: Bool { auth != "none" }
    private var isHttp: Bool { baseUrl.trimmed.lowercased().hasPrefix("http://") }

    /// The record fields: all of them for a new provider, only the changed ones for an edit.
    public func patch(_ old: ModelProviderRecord?) -> [String: Any] {
        var j: [String: Any] = [:]
        let was = old.map(ProviderDraft.init)
        func put(_ k: String, _ v: Any, changed: Bool) { if old == nil || changed { j[k] = v } }
        put("name", name.trimmed, changed: name.trimmed != old?.name)
        put("api", kind.api, changed: kind.api != old?.api)
        put("baseUrl", baseUrl.trimmed, changed: baseUrl.trimmed != old?.baseUrl)
        put("auth", auth, changed: auth != old?.auth)
        put("network", network, changed: network != old?.network)
        let plain = isHttp && plainHttp
        put("plainHttp", plain, changed: plain != old?.plainHttp)
        put("headerNames", headerNames, changed: headerNames != was?.headerNames)
        put("models", models.map(\.json), changed: models.map(\.same) != was?.models.map(\.same))
        let kept = compat.filter { AgentConfigLogic.compatFits($0.key, api: kind.api) }
        put("compat", kept.mapValues(\.json), changed: kept != old?.compat)
        if old == nil { j["enabled"] = true; j["source"] = source; if !envNames.isEmpty { j["envNames"] = envNames } }
        return j
    }

    private func secrets(into p: inout [String: Any]) {
        if usesKey, let keyFrom { p["keyFrom"] = keyFrom } else if usesKey, !key.isEmpty { p["key"] = key }
        let h = typedHeaders
        if !h.isEmpty { p["headers"] = h }
    }

    /// `save`. The lock option is named only when it changes: naming it at all needs an unlocked Password Store.
    public func saveParams(_ old: ModelProviderRecord?, closeAgents: Bool = false) -> [String: Any] {
        var p: [String: Any] = ["provider": patch(old)]
        if let old { p["id"] = old.id; p["shown"] = old.rev }
        secrets(into: &p)
        let needs = usesKey || !headerNames.isEmpty
        if needs, keepWhileLocked != (old?.keepWhileLocked ?? false) { p["keepWhileLocked"] = keepWhileLocked }
        if closeAgents { p["closeAgents"] = true }
        return p
    }

    /// `test` and `models`: the saved record when nothing differs, else a draft.
    public func testParams(_ old: ModelProviderRecord?) -> [String: Any] {
        var p: [String: Any] = [:]
        secrets(into: &p)
        let changes = patch(old)
        if let old { p["id"] = old.id; if !changes.isEmpty || p.count > 1 { p["provider"] = changes } } else { p["provider"] = changes }
        return p
    }

    /// Whether a save has to ask the server first: only when where, how or what it asks may differ from what is stored.
    public func needsCheck(_ old: ModelProviderRecord?) -> Bool {
        // Without a key there is nothing to ask the server with: it is saved, and the review asks for the key.
        guard let old else { return !(usesKey && key.isEmpty && keyFrom == nil) }
        guard old.enabled, old.state != "needs_key" else { return false }
        var p: [String: Any] = [:]
        secrets(into: &p)
        return !p.isEmpty || !Set(patch(old).keys).isDisjoint(with: ["api", "baseUrl", "auth", "network", "plainHttp", "headerNames", "models", "compat"])
    }
    /// An imported provider saved without its key waits for the review, which asks for the header values with it.
    private var waitsForKey: Bool { source != "manual" && usesKey && key.isEmpty && keyFrom == nil }

    /// What can be told before asking the daemon, by form field.
    public func problems(_ old: ModelProviderRecord?, needModels: Bool = true) -> [String: String] {
        var out: [String: String] = [:]
        let n = name.trimmed
        if needModels && (n.isEmpty || n.count > 64) { out["name"] = "Give it a name of 1 to 64 characters." }
        let url = baseUrl.trimmed
        let low = url.lowercased()
        if !(low.hasPrefix("https://") || low.hasPrefix("http://")) { out["baseUrl"] = "Enter an address that starts with https:// or http://." }
        else if url.utf8.count > 4096 { out["baseUrl"] = "The address is too long." }
        let names = headers.map { $0.name.trimmed.lowercased() }
        if names.contains("") { out["headers"] = "Give every header a name, or remove it." }
        else if names.count != Set(names).count { out["headers"] = "Each header name can be used once." }
        else if names.count > 16 { out["headers"] = "There can be at most 16 headers." }
        else if old == nil && headers.contains(where: { $0.value.isEmpty }) && !waitsForKey { out["headers"] = "Enter a value for every header." }
        if needModels { if let why = modelProblem() { out["models"] = why } }
        return out
    }
    private func modelProblem() -> String? {
        if models.isEmpty { return "Add at least one model." }
        if models.count > 64 { return "A provider has at most 64 models." }
        let allowed = Set("-_.:/[]@")
        var seen: Set<String> = []
        for m in models {
            let id = m.id.trimmed
            if id.isEmpty || id.count > 80 || id.hasPrefix("-") { return "A model name has 1 to 80 characters and does not start with \"-\"." }
            if let c = id.first(where: { !($0.isASCII && ($0.isLetter || $0.isNumber)) && !allowed.contains($0) }) { return "A model name cannot hold the character \"\(c)\"." }
            if !seen.insert(id).inserted { return "A model is named twice." }
            for v in [m.context, m.output] {
                guard let i = Int(v.trimmed), i > 0, i <= 10_000_000 else { return "Limits are whole numbers from 1 to 10000000." }
            }
        }
        return nil
    }
}

extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

public enum AgentConfigLogic {
    public enum Tone: Sendable { case good, busy, bad, quiet }

    public static let emptyText = "No model providers yet. Add one, or import what Codex, opencode or Claude Code already use."
    public static let claudeSentence = "Claude plans work through Claude Code. Pi can use Claude only with an API key."
    public static let claudeSwitch = "Use the sign-in from my Claude Code settings"
    public static let claudeSwitchHelp = "Needed when your organization's gateway or key is set there. Hooks and permissions from there stay off."
    public static let rulesRefusal = "The project's rules cannot be combined with the sign-in from your Claude Code settings. Start without them, or sign in to Claude."
    public static let endAccessAsk = "Agents that use a model provider lose access at once. Providers with a key need an unlock before they work again."
    public static let keepHelp = "For agents that work while you are away. The key then stays in Muya's memory until you press Lock or End all model access now."
    public static let keyLostText = "The key is no longer in the Password Store. An older Muya may have removed it."
    public static let importedText = "Muya now has its own copy. Remove the old one if you no longer need it."
    public static let changedText = "This changed after it was shown. Review it again."
    public static let agentText = "An agent wrote the name, address, models and note. Muya has not checked them."
    /// A key to an address over http needs the operator's tick, except on this Mac itself.
    public static func needsPlainTick(_ p: ModelProviderRecord, place: String) -> Bool { p.baseUrl.lowercased().hasPrefix("http://") && !p.plainHttp && place != "this Mac" }
    /// The notification of a proposal (§8). The name is the agent's: one line, cleaned, short.
    public static func proposalNotice(_ name: String) -> String {
        let one = BackgroundAsk.visible(String(name.prefix(64))).split(whereSeparator: \.isNewline).joined(separator: " ")
        return "An agent proposed the model provider \(one). Review it under Agents › Configuration; it does nothing until you approve."
    }
    // Providers that agents add on their own (docs/prd-autonomous-model-providers.md §8).
    public static let agentsAddTitle = "Agents may add model providers"
    public static let agentsAddChoices = ["Ask me each time", "On their own"]
    public static let agentsAddHelp = "They name an entry of the Password Store and never see its value. Muya tests the model first and tells you. A background agent can use the entries it was given for up to a day, also after the store locked itself; Lock ends that at once."
    public static let checkFailed = "The server did not pass the check, so nothing was saved."
    public static let offConfirm = "Switch them off"
    /// After the operator took the permission back: what agents added and still works, or nil.
    public static func offQuestion(_ c: AgentConfig) -> (ids: [String], text: String)? {
        let all = c.providers.filter { !$0.addedBy.isEmpty && $0.enabled }
        guard !all.isEmpty else { return nil }
        return (all.map(\.id), "Agents no longer add providers. These they added still work: \(all.map(\.name).joined(separator: ", ")).")
    }
    public static func addedLine(_ p: ModelProviderRecord) -> String? {
        p.addedBy.isEmpty ? nil : "Added by \(oneLine(p.addedBy))" + (p.shared ? "" : ", only for that session")
    }
    public static func newlyAddedLine(_ c: AgentConfig) -> String? {
        let all = c.newlyAdded
        return all.isEmpty ? nil : "Added by agents since you last looked: \(all.map { oneLine($0.name) }.joined(separator: ", "))."
    }
    /// The review: which entry the agent named. The name is unknown while the store is locked.
    public static func suggestedKeyLine(_ p: ModelProviderRecord) -> String? {
        guard p.suggestedKey != nil else { return nil }
        return p.suggestedKeyName.isEmpty ? "The agent chose an entry of the Password Store. Unlock it to see which one." : "Key: entry “\(oneLine(p.suggestedKeyName))”, chosen by the agent"
            + (p.suggestedKeyWas.map { ". An agent renamed it, before it was “\(oneLine($0))”" } ?? "")
    }
    public static func addedNotice(name: String, session: String, server: String) -> String {
        "\(oneLine(session)) added the model provider \(oneLine(name)) (\(oneLine(server))). Only that session can use it until you release it under Agents › Configuration."
    }
    public static func attemptNotice(name: String, session: String, server: String) -> String {
        "\(oneLine(session)) tried to add the model provider \(oneLine(name)) (\(oneLine(server))). The check failed and nothing was stored."
    }
    /// An agent's text for one line of Muya's own.
    private static func oneLine(_ s: String) -> String { BackgroundAsk.visible(String(s.prefix(128))).split(whereSeparator: \.isNewline).joined(separator: " ") }
    public static let keyStoredHint = "Leave empty to keep the stored key"
    public static let thisMacWarning = "This address is this Mac itself. Anything that listens on that port gets the key and your work."

    public static func needsReview(_ p: ModelProviderRecord) -> Bool { ["pending", "needs_key", "changed_outside"].contains(p.state) }

    public static func host(_ p: ModelProviderRecord) -> String {
        guard let u = URL(string: p.baseUrl), let h = u.host else { return p.baseUrl }
        return h + (u.port.map { ":\($0)" } ?? "")
    }

    public static func detailLine(_ p: ModelProviderRecord) -> String {
        "\(host(p))  ·  \(ProviderKind.of(api: p.api, baseUrl: p.baseUrl).title)  ·  \(p.models.count) model\(p.models.count == 1 ? "" : "s")"
    }

    /// The state in words (never by colour alone).
    public static func state(_ p: ModelProviderRecord) -> (String, Tone) {
        switch p.state {
        case "ready": return testFailed(p) ? ("Test failed", .busy) : ("Ready", .good)
        case "disabled": return ("Switched off", .quiet)
        case "pending": return ("Waits for approval", .busy)
        case "needs_key": return ("Needs a key", .bad)
        case "changed_outside": return ("Changed outside Muya", .bad)
        case "locked": return ("Password Store locked", .busy)
        default: return (p.state, .quiet)
        }
    }
    public static func testFailed(_ p: ModelProviderRecord) -> Bool { p.lastTest?.contains { $0.check > 1 && $0.outcome == "failed" } ?? false }
    /// What the row says about the last test, or nil before the first.
    public static func lastTestLine(_ p: ModelProviderRecord) -> String? {
        guard let checks = p.lastTest, !checks.isEmpty else { return nil }
        if let f = checks.first(where: { $0.check > 1 && $0.outcome == "failed" }) { return "Test failed at \"\(ProviderTestRun.names[f.check] ?? "check \(f.check)")\": \(f.text)" }
        return checks.contains { $0.check == 4 && $0.outcome == "passed" } ? "Test passed." : checks.contains { $0.check == 3 && $0.outcome == "passed" } ? "Test passed, without a turn of Pi." : "The test was stopped."
    }

    public static func waitingText(_ p: ModelProviderRecord) -> String {
        switch p.state {
        case "needs_key": return p.keyLost ? keyLostText : "Needs a key."
        case "changed_outside": return "Changed outside Muya. Check where it sends its work."
        default: return p.proposedBy.isEmpty ? "Proposed. Review it before it is used." : "Proposed by \(p.proposedBy). Review it before it is used."
        }
    }

    public static func place(_ place: String) -> String { ["this Mac", "internal network", "internet"].contains(place) ? place : "unknown" }

    // MARK: Compatibility settings (§7.5)

    public struct Compat: Sendable { public let field: String, apis: [String], words: [String], start: String }
    public static let compats: [Compat] = {
        let c = "openai-completions", r = "openai-responses", a = "anthropic-messages"
        func f(_ field: String, _ apis: [String], _ on: Bool) -> Compat { Compat(field: field, apis: apis, words: [], start: on ? "On" : "Off") }
        return [f("supportsStore", [c], false), f("supportsDeveloperRole", [c], false), f("supportsDeveloperRole", [r], true), f("supportsReasoningEffort", [c], false),
                Compat(field: "maxTokensField", apis: [c], words: ["max_tokens", "max_completion_tokens"], start: "max_tokens"),
                f("supportsUsageInStreaming", [c], true), f("supportsFinishReason", [c], true), f("supportsStrictMode", [c], false),
                Compat(field: "cacheControlFormat", apis: [c], words: ["anthropic"], start: "not set"),
                f("requiresToolResultName", [c], false), f("requiresAssistantAfterToolResult", [c], false), f("requiresNonNullAssistantContent", [c], false),
                f("requiresToolsWithToolHistory", [c], false), f("requiresThinkingAsText", [c], false), f("requiresReasoningContentOnAssistantMessages", [c], false),
                Compat(field: "thinkingFormat", apis: [c], words: ["openai", "openrouter", "deepseek", "zai", "qwen", "qwen-chat-template"], start: "openai"),
                f("supportsLongCacheRetention", [r, a], false), f("supportsMaxOutputTokens", [r], true), Compat(field: "promptCacheKeyMode", apis: [r], words: ["auto"], start: "auto"),
                f("supportsEagerToolInputStreaming", [a], false), f("supportsTemperature", [a], true), f("supportsCacheControlOnTools", [a], true), f("forceAdaptiveThinking", [a], false)]
    }()
    public static func compats(api: String) -> [Compat] { compats.filter { $0.apis.contains(api) } }
    public static func compatFits(_ field: String, api: String) -> Bool { compats(api: api).contains { $0.field == field } }

    // MARK: Models for Pi

    /// Why this provider cannot start an agent now, or nil.
    public static func unavailable(_ p: ModelProviderRecord, piInstalled: Bool) -> String? {
        switch p.state {
        case "ready": return piInstalled ? nil : "Pi is not installed"
        case "disabled": return "switched off"
        case "pending": return "waits for approval"
        case "needs_key": return "needs a key"
        case "changed_outside": return "changed outside Muya"
        case "locked": return "Password Store locked"
        default: return p.state
        }
    }
    public static func choices(_ c: AgentConfig?, piInstalled: Bool) -> [PiChoice] {
        (c?.providers ?? []).flatMap { p in p.models.map { PiChoice(id: "\(p.id)/\($0.id)", title: "\(p.name) · \($0.name)", unavailable: unavailable(p, piInstalled: piInstalled)) } }
    }
    /// "Provider name · model" for a `muya-` model name; nil for a built-in one.
    public static func modelLabel(_ model: String, _ c: AgentConfig?) -> String? {
        guard model.hasPrefix("muya-"), let slash = model.firstIndex(of: "/") else { return nil }
        let id = String(model[..<slash]), name = String(model[model.index(after: slash)...])
        guard let c else { return name }
        return "\(c.provider(id)?.name ?? "removed provider") · \(name)"
    }
    /// The engine line of a card: "Recheck · Pi · Example proxy · example-model".
    public static func engineLabel(_ a: BackgroundAgent, _ c: AgentConfig?) -> String {
        guard a.engine == "pi", let label = modelLabel(a.model, c) else { return a.engineLabel }
        return (a.role.isEmpty ? "" : a.role.capitalized + " · ") + "Pi · " + label
    }
    /// What a role row says instead of the raw name of a custom model.
    public static func roleModel(_ model: String, _ c: AgentConfig?) -> String {
        guard model.hasPrefix("muya-"), let c else { return model }
        if !choices(c, piInstalled: true).contains(where: { $0.id == model }) { return "model missing" }
        return modelLabel(model, c) ?? model
    }

    /// The choices of "Default model for Pi": "" is the ChatGPT default. `placeholder` when the saved one is gone or unknown.
    public static func defaultChoices(_ c: AgentConfig) -> (choices: [PiChoice], selected: Int) {
        var all = [PiChoice(id: "", title: "ChatGPT default", unavailable: nil)]
        all += c.providers.filter { $0.approval != "pending" }.flatMap { p in
            p.models.map { PiChoice(id: "\(p.id)/\($0.id)", title: "\(p.name) · \($0.name)", unavailable: unavailable(p, piInstalled: true)) }
        }
        if c.defaultState == "ok", let i = all.firstIndex(where: { $0.id == c.piDefaultModel }) { return (all, i) }
        let gone = c.defaultState == "missing" ? (modelLabel(c.piDefaultModel, c) ?? c.piDefaultModel) + " (model missing)" : "Choose a model…"
        all.insert(PiChoice(id: c.piDefaultModel.isEmpty ? "lost" : c.piDefaultModel, title: gone, unavailable: nil), at: 0)
        return (all, 0)
    }
    public static func defaultHelp(_ c: AgentConfig) -> String {
        switch c.defaultState {
        case "missing": return "The default model no longer exists. Automatic agents are refused until you choose another one."
        case "lost": return "Muya could not read what the default was. Choose a default model."
        default: return c.customDefault ? "Agents on automatic use Pi with this model." : "Pi uses your ChatGPT plan unless a start names another model."
        }
    }
    /// Asked before a custom default is set (§7.7).
    public static func defaultQuestion(_ c: AgentConfig) -> String {
        let first = "Agents on automatic then use Pi with this model, never Claude, except roles with their own custom model."
        let roles = c.rolesWithBuiltinModel.map(\.name)
        return roles.isEmpty ? first : "\(first)\nThis also replaces the model saved in: \(roles.joined(separator: ", "))."
    }

    public static func isDefault(_ p: ModelProviderRecord, _ c: AgentConfig) -> Bool { c.piDefaultModel.hasPrefix(p.id + "/") }
    public static func removeQuestion(_ p: ModelProviderRecord, _ c: AgentConfig) -> String {
        var lines = ["Muya removes \(p.name) and its key from the Password Store."]
        if isDefault(p, c) { lines.append("Its model is the default for Pi. Automatic agents are refused until you choose another default.") }
        return lines.joined(separator: "\n")
    }

    // MARK: Claude

    /// The Claude row when the sign-in lives in the user's Claude Code settings; nil = the row says what the connection says.
    public static func claudeFromSettings(_ c: AgentConfig?) -> (status: String, helper: String, tone: Tone)? {
        guard let s = c?.claude, s.source == "userSettings" else { return nil }
        let host = s.host.isEmpty ? "" : " (\(s.host))"
        return s.useUserSignIn ? ("Signed in", "Signed in through your Claude Code settings\(host).", .good)
            : ("Not used yet", "Signed in through your Claude Code settings\(host). Turn the switch below on so that background agents use it.", .bad)
    }

    // MARK: The line on the Agents view

    /// One line when an engine that is needed is not ready, else nil. `claudeBad`: not installed or signed out.
    public static func engineHint(claudeBad: Bool, pi: BackgroundAgentsLogic.Pi?, config: AgentConfig?, roles: [BackgroundRole], agents: [BackgroundAgent]) -> String? {
        let custom = config?.customDefault ?? false
        let open = agents.filter(\.isOpen)
        let needsClaude = !custom || roles.contains { $0.engine == "claude" } || open.contains { $0.engine == "claude" }
        let needsPi = custom || roles.contains { $0.engine == "pi" } || open.contains { $0.engine == "pi" }
        var out: [String] = []
        if claudeBad && needsClaude { out.append("Claude is not ready.") }
        if needsPi, let pi {
            // A custom model needs Pi installed, not the ChatGPT sign-in.
            let needsSignIn = !custom || open.contains { $0.engine == "pi" && !$0.model.hasPrefix("muya-") }
            if pi.row.status == "Not installed" { out.append("Pi is not installed.") } else if pi.row.status == "Node.js is missing" { out.append("Pi needs Node.js.") } else if pi.row.tone == .bad && needsSignIn { out.append("Pi is not signed in.") }
        }
        return out.isEmpty ? nil : out.joined(separator: " ")
    }
}
