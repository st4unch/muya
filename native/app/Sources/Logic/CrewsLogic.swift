// Crews as the app shows them (docs/prd-agent-crews.md): the definitions and the runs with their todo. The daemon decides everything; this only reads.

import Foundation

public struct Crew: Equatable, Sendable {
    public struct Step: Equatable, Sendable { public let id: String, title: String, member: String }
    public let name: String, description: String, builtIn: Bool, steps: [Step], members: Int, by: String, tools: [String]

    public init?(json: [String: Any]) {
        guard let name = json["name"] as? String else { return nil }
        self.name = name; description = json["description"] as? String ?? ""; builtIn = json["builtIn"] as? Bool ?? false
        by = json["by"] as? String ?? ""
        let who = json["members"] as? [Any] ?? []
        members = who.count
        tools = Set(who.flatMap { ($0 as? [String: Any])?["tools"] as? [String] ?? [] }).sorted()
        steps = (json["steps"] as? [[String: Any]] ?? []).compactMap { s in
            guard let id = s["id"] as? String, let title = s["title"] as? String else { return nil }
            return Step(id: id, title: title, member: s["member"] as? String ?? "")
        }
    }
    public static func parse(_ reply: Any) -> [Crew] { ((reply as? [String: Any])?["crews"] as? [[String: Any]] ?? []).compactMap(Crew.init(json:)) }

    public var line: String { "\(members) member\(members == 1 ? "" : "s")  ·  " + steps.map { "\($0.title) (\($0.member))" }.joined(separator: " → ") + (tools.isEmpty ? "" : "  ·  can use \(tools.joined(separator: ", "))") + (by.isEmpty ? "" : "  ·  \(CrewsLogic.author("written", by))") }
}

public struct CrewItem: Equatable, Sendable {
    public enum State: String, Sendable { case open, working, done, failed, blocked }
    public let id: String, title: String, member: String, state: State, tries: Int, reason: String, summary: String, proof: [String], agent: String

    init?(json: [String: Any]) {
        guard let id = json["id"] as? String, let state = State(rawValue: json["state"] as? String ?? "") else { return nil }
        self.id = id; self.state = state; title = json["title"] as? String ?? id; member = json["member"] as? String ?? ""; tries = json["tries"] as? Int ?? 0
        reason = json["reason"] as? String ?? ""; summary = json["summary"] as? String ?? ""; proof = json["proof"] as? [String] ?? []; agent = json["agent"] as? String ?? ""
    }

    public var mark: String { switch state { case .open: "○"; case .working: "●"; case .done: "✓"; case .failed: "✕"; case .blocked: "?" } }
    public var stateWord: String { switch state { case .open: tries > 0 ? "Again" : "Open"; case .working: "Working"; case .done: "Done"; case .failed: "Failed"; case .blocked: "Has a question" } }
    public var who: String { member + (tries > 1 ? "  ·  try \(tries)" : "") }
    /// What there is to say about it now.
    public var detail: String { state == .done ? summary : reason }
}

public struct CrewRun: Equatable, Sendable {
    public enum State: String, Sendable { case running, waiting, needsYou, done, stopped }
    public let id: String, crew: String, goal: String, cwd: String, owner: String, state: State, note: String, items: [CrewItem], createdMs: Int64, endedMs: Int64, read: Int, cached: Int, written: Int
    /// Names of the Password Store entries the run was given.
    public let secrets: [String]
    /// It was given single entries, also when those have ended since.
    public let limited: Bool
    /// Why its session has not been told of the end or the question yet; empty = nothing waits.
    public let message: String

    public init?(json: [String: Any]) {
        guard let id = json["id"] as? String, let state = State(rawValue: json["state"] as? String ?? "") else { return nil }
        self.id = id; self.state = state; secrets = json["secrets"] as? [String] ?? []; limited = json["limited"] as? Bool ?? !secrets.isEmpty
        func s(_ k: String) -> String { json[k] as? String ?? "" }
        crew = s("crew"); goal = s("goal"); cwd = s("cwd"); owner = s("owner"); note = s("note"); message = s("message")
        items = (json["items"] as? [[String: Any]] ?? []).compactMap(CrewItem.init(json:))
        createdMs = (json["createdMs"] as? NSNumber)?.int64Value ?? 0; endedMs = (json["endedMs"] as? NSNumber)?.int64Value ?? 0
        let t = json["tokens"] as? [String: Any] ?? [:]
        read = t["read"] as? Int ?? 0; cached = t["cached"] as? Int ?? 0; written = t["written"] as? Int ?? 0
    }
    public static func parse(_ reply: Any) -> [CrewRun] { ((reply as? [String: Any])?["runs"] as? [[String: Any]] ?? []).compactMap(CrewRun.init(json:)) }

    public var isActive: Bool { state == .running || state == .waiting }
    public var canStop: Bool { isActive || state == .needsYou }
    public var stateLabel: String { switch state { case .running: "Working"; case .waiting: "Waiting for the plan"; case .needsYou: "Needs you"; case .done: "Done"; case .stopped: "Stopped" } }
    public var progress: String { "\(items.filter { $0.state == .done }.count) of \(items.count) done" }
    public var startedBy: String { owner.isEmpty ? "started by you" : CrewsLogic.author("started", owner) }
    public var spent: String? { BackgroundAgentsLogic.spent(read: read, cached: cached, written: written) }
    /// The item that waits for a person, also while others still work.
    public var stuck: CrewItem? { stuck(keeping: "") }
    /// `keeping`: the item an answer is being written for. Another question that comes up meanwhile must not get that answer.
    public func stuck(keeping id: String) -> CrewItem? {
        if state == .done || state == .stopped { return nil }
        return items.first { $0.id == id && ($0.state == .blocked || $0.state == .failed) } ?? items.first { $0.state == .blocked } ?? items.first { $0.state == .failed }
    }
    /// What the field at the bottom is for; nil = there is nothing to say.
    public var ask: (item: String, hint: String, button: String)? { ask(keeping: "") }
    public func ask(keeping id: String) -> (item: String, hint: String, button: String)? {
        if let s = stuck(keeping: id) { return s.state == .blocked ? (s.id, "Answer the question of “\(s.title)”", "Answer") : (s.id, "What to do differently for “\(s.title)” (optional)", "Try again") }
        return state == .needsYou || state == .stopped ? ("", "Anything to add (optional)", "Go on") : nil
    }
    /// Text is needed only where something was asked.
    public func canSend(_ text: String, keeping id: String = "") -> Bool { stuck(keeping: id)?.state != .blocked || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
}

public enum CrewsLogic {
    static func author(_ did: String, _ session: String) -> String { session.contains("-tab-") ? "\(did) by \(session)" : "\(did) by session \(session.prefix(8))" }
    public static func startProblem(goal: String, folder: String, steps: Int) -> String? {
        func blank(_ s: String) -> Bool { s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if blank(goal) { return "Describe the goal." }
        if blank(folder) { return "Choose a folder." }
        return steps == 0 ? "Pick at least one step." : nil
    }
    /// An agent of a crew has its place in the todo of the run: a card of its own only while it works or asks.
    public static func shown(_ agents: [BackgroundAgent]) -> [BackgroundAgent] { agents.filter { $0.crew.isEmpty || $0.canStop } }
    /// Runs that ended or need the operator since `before`.
    public static func news(_ before: [CrewRun], _ now: [CrewRun]) -> [CrewRun] {
        now.filter { r in (r.state == .done || r.state == .needsYou) && before.contains { $0.id == r.id && $0.state != r.state } }
    }
}
