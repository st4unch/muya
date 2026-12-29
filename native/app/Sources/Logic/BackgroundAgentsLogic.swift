// The Agents page's data (docs/prd-background-agents.md, P3): what muyad's `background.*` calls answer, and the words the page uses for it.
// Pure, so it is unit-tested (Tests/BackgroundAgentsTests.swift).

import Foundation

/// One open permission question. `id` is the engine's own request id: an answer names it.
public struct BackgroundAsk: Equatable, Sendable {
    public let agentID: String, agentName: String, cwd: String
    public let id: String, tool: String, description: String
    /// What the tool would do: the command, or the file and the new text.
    public let detail: String

    init?(agentID: String, agentName: String, cwd: String, json: [String: Any]) {
        guard let id = json["id"] as? String, !id.isEmpty else { return nil }
        self.agentID = agentID; self.agentName = agentName; self.cwd = cwd; self.id = id
        tool = json["tool"] as? String ?? "a tool"
        description = json["description"] as? String ?? ""
        detail = Self.detail(json["input"] as? [String: Any] ?? [:])
    }

    /// Everything the tool would receive, never shortened here: the operator answers for all of it. The usual fields come first, as plain text.
    static func detail(_ input: [String: Any]) -> String {
        let first = ["command", "file_path", "path", "old_string", "new_string", "content"], quiet: Set = ["description"]
        func text(_ v: Any) -> String {
            if let s = v as? String { return s }
            guard JSONSerialization.isValidJSONObject([v]), let d = try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys, .fragmentsAllowed]) else { return "\(v)" }
            return String(decoding: d, as: UTF8.self)
        }
        let names: [String: String] = ["old_string": "Replace", "new_string": "With", "content": "Content"]
        var out: [String] = []
        // Pi's edit tool takes a list of changes.
        var input = input
        if let edits = input["edits"] as? [[String: Any]], !edits.isEmpty, edits.allSatisfy({ Set($0.keys) == ["oldText", "newText"] && $0.values.allSatisfy { $0 is String } }) {
            input["edits"] = nil
            if let p = input.removeValue(forKey: "path") { out.append(text(p)) }
            for e in edits { out.append("Replace:\n\(text(e["oldText"]!))\nWith:\n\(text(e["newText"]!))") }
        }
        for k in first { if let v = input[k] { out.append(names[k].map { "\($0):\n\(text(v))" } ?? text(v)) } }
        for k in input.keys.sorted() where !first.contains(k) && !quiet.contains(k) { out.append("\(k): \(text(input[k]!))") }
        return visible(out.joined(separator: "\n"))
    }

    /// Characters that do not show or that reorder the text around them (bidi overrides, zero-width) are written out: what is approved must be what is read.
    static func visible(_ s: String) -> String {
        var out = String.UnicodeScalarView()
        for c in s.unicodeScalars {
            let hidden = c != "\n" && c != "\t" && [.control, .format, .lineSeparator, .paragraphSeparator].contains(c.properties.generalCategory)
            if hidden { out.append(contentsOf: "\\u{\(String(c.value, radix: 16))}".unicodeScalars) } else { out.append(c) }
        }
        return String(out)
    }
}

struct BackgroundToolRequest: Equatable, Sendable {
    let id: String, agentID: String, agentName: String, group: String, reason: String, scope: String, hash: String

    init?(json: [String: Any], agentID: String) {
        guard json["agentId"] as? String == agentID, let id = json["id"] as? String, !id.isEmpty,
              let name = json["agentName"] as? String, let group = json["group"] as? String, !group.isEmpty,
              let reason = json["reason"] as? String, let scope = json["scope"] as? String, !scope.isEmpty,
              let hash = json["hash"] as? String, !hash.isEmpty else { return nil }
        self.id = id; self.agentID = agentID; agentName = name; self.group = group
        self.reason = reason; self.scope = scope; self.hash = hash
    }

    var answerParams: [String: String] { ["id": agentID, "group": group, "requestId": id, "hash": hash] }
}

public struct BackgroundAgent: Equatable, Sendable {
    public enum State: String, Sendable { case starting, working, waiting, restarting, idle, closed, failed }
    public let id: String, name: String, engine: String, model: String, cwd: String, owner: String
    public let state: State, lastReply: String, error: String?, unread: Int, changedMs: Int64, ownerName: String, task: String, read: Int, cached: Int, written: Int, hasHistory: Bool, projectRules: Bool
    public let asks: [BackgroundAsk]
    public let storeWaitSinceMs: Int64?
    public let storeWaitMore: Int
    let toolWaitSinceMs: Int64?
    /// `tools` as people read them: an attached group by its name.
    let shownTools: [String]
    let toolRequest: BackgroundToolRequest?
    /// The list carries only the start of a long reply; an older `muyad` sends it whole and no length.
    public let replyLength: Int
    public var replyIsCut: Bool { replyLength > lastReply.unicodeScalars.count }
    /// Whom a session's agent answers: the operator is not its reader.
    public var resultLine: String? { owner.isEmpty || lastReply.isEmpty || body.isEmpty ? nil : "The result is for \(ownerName.isEmpty ? "the session that started it" : ownerName)." }
    public let role: String, note: String, touched: [String], tools: [String], usedServers: [String]
    /// The crew it works for; empty = none.
    public let crew: String
    /// Names of the Password Store entries it was given.
    public let secrets: [String]
    /// It was given single entries, also when those have ended since.
    public let limited: Bool
    /// "auto", "bypass" or "ask"; empty from an older `muyad`.
    public let permission: String
    public let createdMs: Int64
    public let message: String

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, let name = json["name"] as? String, let state = State(rawValue: json["state"] as? String ?? "") else { return nil }
        self.id = id; self.name = name; self.state = state
        engine = json["engine"] as? String ?? ""; model = json["model"] as? String ?? ""; cwd = json["cwd"] as? String ?? ""; owner = json["owner"] as? String ?? ""
        lastReply = json["lastReply"] as? String ?? ""; error = json["error"] as? String
        replyLength = (json["replyLength"] as? NSNumber)?.intValue ?? lastReply.unicodeScalars.count
        unread = json["unread"] as? Int ?? 0; changedMs = (json["changedMs"] as? NSNumber)?.int64Value ?? 0
        ownerName = json["ownerName"] as? String ?? ""; task = json["task"] as? String ?? ""; message = json["message"] as? String ?? ""
        let t = json["tokens"] as? [String: Any] ?? [:]
        read = t["read"] as? Int ?? 0; cached = t["cached"] as? Int ?? 0; written = t["written"] as? Int ?? 0
        hasHistory = json["hasHistory"] as? Bool ?? false; projectRules = json["projectRules"] as? Bool ?? false
        role = json["role"] as? String ?? ""; note = json["note"] as? String ?? ""; touched = json["touched"] as? [String] ?? []; tools = json["tools"] as? [String] ?? []
        shownTools = json["shownTools"] as? [String] ?? tools
        usedServers = json["usedServers"] as? [String] ?? []
        crew = (json["seat"] as? [String: Any])?["crew"] as? String ?? ""
        secrets = json["secrets"] as? [String] ?? []; limited = json["limited"] as? Bool ?? !secrets.isEmpty
        permission = json["permission"] as? String ?? ""; createdMs = (json["createdMs"] as? NSNumber)?.int64Value ?? changedMs
        let wait = json["waitsFor"] as? [String: Any]
        let waitsForStore = state == .waiting && wait?["kind"] as? String == "store"
        storeWaitSinceMs = waitsForStore ? (wait?["sinceMs"] as? NSNumber)?.int64Value ?? 0 : nil
        storeWaitMore = waitsForStore ? max(0, wait?["more"] as? Int ?? 0) : 0
        toolWaitSinceMs = state == .waiting && wait?["kind"] as? String == "tools" ? (wait?["sinceMs"] as? NSNumber)?.int64Value ?? 0 : nil
        toolRequest = state == .waiting ? (json["toolRequest"] as? [String: Any]).flatMap { BackgroundToolRequest(json: $0, agentID: id) } : nil
        let cwd = self.cwd
        asks = (json["asks"] as? [[String: Any]] ?? []).compactMap { BackgroundAsk(agentID: id, agentName: name, cwd: cwd, json: $0) }
    }

    public static func parse(_ reply: Any) -> [BackgroundAgent] {
        ((reply as? [String: Any])?["agents"] as? [[String: Any]] ?? []).compactMap(BackgroundAgent.init(json:))
    }

    public var startedBy: String { !crew.isEmpty ? "works for the crew \(crew)" : owner.isEmpty ? "started by you" : ownerName.isEmpty ? "started by session \(owner.prefix(8))" : "started by \(ownerName)" }
    /// What it used so far, or nil before the first answer.
    public var spent: String? { BackgroundAgentsLogic.spent(read: read, cached: cached, written: written) }

    public var isOpen: Bool { state != .closed && state != .failed }
    /// Stop ends a turn, so there must be one.
    public var canStop: Bool { state == .starting || state == .working || state == .waiting || state == .restarting }
    /// Claude's own words for "no login" (seen live: "Not logged in · Please run /login").
    public var signedOut: Bool { engine == "pi" ? (error ?? "").contains("No API key found for openai") : [error ?? "", state == .failed ? lastReply : ""].contains { $0.localizedCaseInsensitiveContains("not logged in") || $0.contains("/login") } }

    public var stateLabel: String {
        if toolWaitSinceMs != nil { return "Asks for tools" }
        if storeWaitSinceMs != nil {
            return "Waits for the Password Store" + (storeWaitMore > 0 ? " (+\(storeWaitMore) more call\(storeWaitMore == 1 ? "" : "s"))" : "")
        }
        if state != .restarting && signedOut { return "Not signed in" }
        switch state {
        case .starting: return "Starting"; case .working: return "Working"; case .restarting: return "Restarting with new tools"; case .waiting: return "Needs permission"
        case .idle: return error == nil ? "Ready" : "Failed"; case .closed: return "Closed"; case .failed: return "Failed"
        }
    }
    public var engineLabel: String { (role.isEmpty ? "" : role.capitalized + " · ") + (engine == "claude" ? "Claude" : engine == "pi" ? "Pi" : engine) + (model.isEmpty ? "" : " · \(model)") }
    /// What the user should know although nothing failed, or nil.
    public var hint: String? {
        let files = touched.isEmpty ? "" : "Files changed while it was only checking: " + touched.prefix(4).joined(separator: ", ") + (touched.count > 4 ? " and \(touched.count - 4) more" : "")
        let all = [note, files].filter { !$0.isEmpty }
        return all.isEmpty ? nil : all.joined(separator: " ")
    }
    /// The problem to show, or nil.
    public var problem: String? {
        if state == .restarting { return nil }
        if signedOut && engine == "pi" { return "Pi is not signed in. Sign in with ChatGPT under Agents › Configuration, then send a message here." }
        if signedOut { return "Claude is not signed in. Sign in under Agents › Configuration, then send a message here." }
        return (error?.isEmpty ?? true) ? nil : error
    }
    public var body: String {
        let isTheError = replyIsCut ? (error ?? "").hasPrefix(lastReply) : lastReply == error
        if problem != nil && (isTheError || signedOut) { return "" }
        if !lastReply.isEmpty { return lastReply }
        return isOpen && state != .idle ? "No answer yet." : problem == nil ? "No answer." : ""
    }
    public var sendHint: String {
        switch state {
        case .starting, .working, .waiting, .restarting: return "Message \(name). It reads this at its next step."
        case .idle: return "Message \(name)"
        case .closed, .failed: return hasHistory ? "Message \(name). It reopens and remembers the conversation." : "Message \(name). It starts again."
        }
    }
}

/// One ready-made agent (muya-core `background/roles.rs`).
/// Tools of Muya that can be attached to a background agent together.
public struct BackgroundToolGroup: Equatable, Sendable {
    public let id: String, name: String
    public static func parse(_ reply: Any) -> [BackgroundToolGroup] {
        ((reply as? [String: Any])?["tools"] as? [[String: Any]] ?? []).compactMap { t in
            guard let id = t["id"] as? String, let name = t["name"] as? String else { return nil }
            return BackgroundToolGroup(id: id, name: name)
        }
    }
}

public struct BackgroundRole: Equatable, Sendable {
    /// In the order of the "Runs with" choice; empty = automatic.
    public static let engineIDs = ["", "claude", "pi"]
    public let id: String, name: String, description: String, engines: [String], engine: String, claudeDefault: String, claudeModel: String, piModel: String, text: String
    public let changed: Bool, readsOnly: Bool, started: Int, failed: Int

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, let name = json["name"] as? String else { return nil }
        func s(_ k: String) -> String { json[k] as? String ?? "" }
        self.id = id; self.name = name; description = s("description"); engines = json["engines"] as? [String] ?? []
        engine = s("engine"); claudeDefault = s("claudeDefault"); claudeModel = s("claudeModel"); piModel = s("piModel"); text = s("text")
        changed = json["changed"] as? Bool ?? false; readsOnly = s("files") == "read"
        let u = json["uses"] as? [String: Any] ?? [:]
        started = u["started"] as? Int ?? 0; failed = u["failed"] as? Int ?? 0
    }
    public static func parse(_ reply: Any) -> [BackgroundRole] { ((reply as? [String: Any])?["roles"] as? [[String: Any]] ?? []).compactMap(BackgroundRole.init(json:)) }

    private func label(_ e: String, _ pi: (String) -> String) -> String { e == "pi" ? "Pi" + (piModel.isEmpty ? "" : " · \(pi(piModel))") : "Claude · " + (claudeModel.isEmpty ? claudeDefault : claudeModel) }
    public var automatic: String {
        let n = engines.map { $0 == "pi" ? "Pi" : "Claude" }
        return n.count < 2 ? "" : "\(n[0]), or \(n[1]) when \(n[0]) is not ready or its plan is almost used up."
    }
    public var line: String { line { $0 } }
    /// `pi` names a saved Pi model for the reader: a custom one is stored by an id.
    public func line(_ pi: (String) -> String) -> String {
        let runs = engine.isEmpty ? engines.map { label($0, pi) }.joined(separator: ", else ") : label(engine, pi)
        let used = started == 0 ? "Not used yet" : "Used \(started) time\(started == 1 ? "" : "s")" + (failed > 0 ? ", \(failed) failed" : "")
        return "\(runs)  ·  \(used)" + (changed ? "  ·  changed by you" : "")
    }
}

public enum BackgroundAgentsLogic {
    static func spent(read: Int, cached: Int, written: Int) -> String? {
        guard read + written > 0 else { return nil }
        func n(_ v: Int) -> String { v < 1000 ? "\(v)" : v < 999_950 ? String(format: "%.1fk", Double(v) / 1000) : String(format: "%.1fM", Double(v) / 1_000_000) }
        return "\(n(read)) tokens read" + (cached > 0 ? " (\(n(cached)) from cache)" : "") + ", \(n(written)) written"
    }

    public struct PermissionChoice: Equatable, Sendable { public let id: String, title: String, helper: String }
    /// The first one is what an agent gets when nothing is chosen (muya-core background `Permission`).
    public static func permissions(engine: String) -> [PermissionChoice] {
        if engine.isEmpty { return [PermissionChoice(id: "auto", title: "Work without asking", helper: "Claude with its permission checks bypassed, Pi in a sandbox."), permissions(pi: false)[1]] }
        return permissions(pi: engine == "pi")
    }
    static func permissions(pi: Bool) -> [PermissionChoice] {
        let ask = PermissionChoice(id: "ask", title: "Ask before each change", helper: "It waits for your answer every time.")
        let onControl = "Its questions appear on Control, and Auto-allow answers them too."
        guard pi else { return [PermissionChoice(id: "auto", title: "Bypass permissions", helper: "It works without asking. Claude still asks about a few dangerous commands. " + onControl), ask] }
        return [PermissionChoice(id: "auto", title: "Sandbox", helper: "It works without asking. Commands write only in the folder and have no network; one that needs more asks. " + onControl),
                PermissionChoice(id: "bypass", title: "Bypass permissions", helper: "No sandbox and no questions. Its commands can do everything you can."), ask]
    }

    /// Agents that wait for an answer come first; otherwise the daemon's order (newest first).
    public static func ordered(_ agents: [BackgroundAgent]) -> [BackgroundAgent] { agents.filter { !$0.asks.isEmpty } + agents.filter { $0.asks.isEmpty } }

    /// "2 working · 1 needs permission · 3 closed". Counts by the label on each card, so the header and the cards cannot disagree.
    public static func summary(_ agents: [BackgroundAgent]) -> String {
        func n(_ labels: String...) -> Int { agents.filter { labels.contains($0.stateLabel) }.count }
        let waiting = n("Needs permission", "Asks for tools")
        return [(n("Working", "Starting", "Restarting with new tools"), "working"), (waiting, waiting == 1 ? "needs permission" : "need permission"), (n("Ready"), "ready"), (n("Not signed in"), "not signed in"), (n("Failed"), "failed"), (n("Closed"), "closed")]
            .filter { $0.0 > 0 }.map { "\($0.0) \($0.1)" }.joined(separator: " · ")
    }

    /// The Claude row under Connections.
    public struct Connection: Equatable, Sendable {
        public enum Tone: Sendable { case good, bad, unknown }
        public let status: String, helper: String, tone: Tone
        /// The next step, as a command that runs in a terminal tab where the user sees it.
        public let step: Step?
        public init(status: String, helper: String, tone: Tone, step: Step? = nil) { self.status = status; self.helper = helper; self.tone = tone; self.step = step }
    }
    public struct Step: Equatable, Sendable {
        public let title: String, command: String
        public init(title: String, command: String) { self.title = title; self.command = command }
        /// Anthropic's documented installer (code.claude.com/docs/en/setup).
        static let install = Step(title: "Install Claude Code", command: "curl -fsSL https://claude.ai/install.sh | bash")
    }
    public static func claude(_ reply: Any) -> Connection {
        guard let c = (reply as? [String: Any])?["claude"] as? [String: Any] else { return Connection(status: "Unknown", helper: "The background service gave no answer about Claude.", tone: .unknown) }
        let bin = (c["bin"] as? String).map { "'" + $0.replacingOccurrences(of: "'", with: "'\\''") + "'" }
        if c["found"] as? Bool != true {
            if let bin { return Connection(status: "Too old", helper: "This version of Claude Code cannot work in the background. The update runs in a terminal tab.", tone: .bad, step: Step(title: "Update Claude Code", command: bin + " update")) }
            return Connection(status: "Not installed", helper: "Installs Claude Code with Anthropic's own installer, in a terminal tab.", tone: .bad, step: .install)
        }
        guard let on = c["signedIn"] as? Bool else { return Connection(status: "Unknown", helper: c["error"] as? String ?? "The sign-in could not be checked.", tone: .unknown) }
        if !on { return Connection(status: "Not signed in", helper: "Signs in through your browser, from a terminal tab. Muya uses that sign-in and never stores it.", tone: .bad, step: Step(title: "Sign in to Claude", command: (bin ?? "claude") + " auth login")) }
        if c["method"] as? String == "claude.ai" {
            let plan = (c["plan"] as? String).map { " " + $0.prefix(1).uppercased() + $0.dropFirst() } ?? ""
            return Connection(status: "Signed in", helper: "Uses your Claude\(plan) plan through the installed Claude Code. Muya never stores the sign-in.", tone: .good)
        }
        return Connection(status: "Signed in", helper: "Claude Code is not using a Claude plan here, so work may be billed to an API account.", tone: .good)
    }

    /// The Pi row under Connections: what it says, and the buttons that fit now, the main one last.
    public struct Pi: Equatable, Sendable {
        public enum Action: String, Sendable {
            case install, installNode, updateNode, signIn, signOut, cancel, openLink
            /// What the service is asked: its `install` does whatever is missing.
            public var method: String { self == .installNode || self == .updateNode ? "install" : rawValue }
        }
        public let row: Connection, problem: String?, actions: [Action], link: URL?
        public var isBusy: Bool { actions.contains(.cancel) }
        public static func title(_ a: Action) -> String {
            switch a { case .install: return "Install Pi"; case .installNode: return "Install Node.js"; case .updateNode: return "Update Node.js"; case .signIn: return "Sign in with ChatGPT"; case .signOut: return "Sign out"; case .cancel: return "Cancel"; case .openLink: return "Open the page" }
        }
    }
    public static func pi(_ reply: Any) -> Pi {
        guard let p = reply as? [String: Any], let installed = p["installed"] as? Bool else {
            return Pi(row: Connection(status: "Unknown", helper: "The background service gave no answer about Pi.", tone: .unknown), problem: nil, actions: [], link: nil)
        }
        func row(_ status: String, _ helper: String, _ tone: Connection.Tone, _ actions: [Pi.Action], link: URL? = nil) -> Pi {
            Pi(row: Connection(status: status, helper: helper, tone: tone), problem: (p["error"] as? String).flatMap { $0.isEmpty ? nil : $0 }, actions: actions, link: link)
        }
        let version = p["version"] as? String ?? ""
        // What Install would download besides Pi: no Node.js was found, or Muya's own copy is an old one.
        let download = p["nodeDownload"] as? [String: Any]
        let node = download.map { "Node.js \($0["version"] as? String ?? "") (about \($0["mb"] as? Int ?? 0) MB)" }
        switch p["busy"] as? String {
        case "installing": return row("Installing", "Downloading \(p["fetchingNode"] as? Bool == true ? "Node.js" : "Pi"). This can take a few minutes.", .unknown, [.cancel])
        case "signingIn":
            let link = (p["link"] as? String).flatMap(URL.init(string:)).flatMap { $0.scheme == "https" ? $0 : nil }
            return row("Signing in", "Finish the sign-in in your browser. If no page opened, use the button.", .unknown, link == nil ? [.cancel] : [.cancel, .openLink], link: link)
        default: break
        }
        if !installed {
            let what = node.map { "Pi \(version) (about 170 MB) from npm and, because it needs Node.js and none was found that fits, \($0) from nodejs.org. Both go into Muya's own folder." } ?? "Pi \(version) (about 170 MB) from npm into Muya's own folder."
            return row("Not installed", "Pi runs OpenAI models with your ChatGPT plan. Installing downloads \(what)", .unknown, [.install])
        }
        if p["node"] as? Bool == false {
            return row("Node.js is missing", "The Node.js that Pi ran on is no longer on this Mac. Installing downloads \(node ?? "Node.js") from nodejs.org into Muya's own folder.", .bad, [.installNode])
        }
        let update = node.map { " A newer Node.js for Pi is ready: updating downloads \($0) from nodejs.org." } ?? "", more: [Pi.Action] = node == nil ? [] : [.updateNode]
        if p["signedIn"] as? Bool != true { return row("Not signed in", "Sign in once in your browser. The sign-in stays in Muya's own folder on this Mac. Codex keeps its own." + update, .bad, more + [.signIn]) }
        return row("Signed in", "Uses OpenAI models with your ChatGPT plan, through Pi \(version)." + update, .good, more + [.signOut])
    }
    /// The models the form offers for Pi; the ones of the ChatGPT plan come first.
    public static func piModels(_ reply: Any) -> [String] {
        let all = ((reply as? [String: Any])?["models"] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String }
        return all.filter { $0.hasPrefix("openai/") } + all.filter { !$0.hasPrefix("openai/") }
    }

    /// What is left of a plan: one line for the page, and whether an agent may run into the limit soon.
    public struct PlanUsage: Equatable, Sendable { public let text: String, isLow: Bool }
    /// `plan` is `claude` or `chatgpt` in the `background.usage` reply; nil when nothing is known.
    public static func usage(_ reply: Any, _ plan: String, now: Date = Date(), zone: TimeZone = .current) -> PlanUsage? {
        let windows = ((reply as? [String: Any])?[plan] as? [[String: Any]] ?? []).compactMap { w -> (String, Int, Date)? in
            guard let used = (w["used"] as? NSNumber)?.doubleValue, let at = (w["resetsAt"] as? NSNumber)?.doubleValue, let minutes = w["minutes"] as? Int else { return nil }
            let name = minutes == 10080 ? "Weekly" : minutes % 1440 == 0 ? "\(minutes / 1440)-day" : minutes % 60 == 0 ? "\(minutes / 60)-hour" : "\(minutes)-minute"
            return (name, Int(used.rounded()), Date(timeIntervalSince1970: at))
        }
        guard !windows.isEmpty else { return nil }
        let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX"); f.timeZone = zone
        let parts = windows.map { name, used, at -> String in
            f.dateFormat = at.timeIntervalSince(now) < 86400 ? "HH:mm" : "d MMM HH:mm"
            return "\(name) limit \(used)% used, resets \(f.string(from: at))"
        }
        return PlanUsage(text: parts.joined(separator: "  ·  ") + (plan == "chatgpt" ? "  ·  as Codex reports it" : ""), isLow: windows.contains { $0.1 >= 90 })
    }

    /// What is wrong with the New agent form, or nil. The daemon checks again.
    public static func formProblem(name: String, folder: String, task: String) -> String? {
        func blank(_ s: String) -> Bool { s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if blank(name) { return "Give the agent a name." }
        if blank(folder) { return "Choose a folder." }
        if blank(task) { return "Describe the task." }
        return nil
    }
}
