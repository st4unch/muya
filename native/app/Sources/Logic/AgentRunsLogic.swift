// The runs on the Agents page (docs/prd-agents-page.md): agents and crew runs in one list under "Running" and "History", what the search
// finds, which one is open, and what "Run again" may fill in. Pure, so it is unit-tested (Tests/AgentRunsTests.swift).

import Foundation

public enum AgentRunsLogic {
    public enum Tab: Int, Sendable { case running, history }

    public enum Item: Equatable, Sendable {
        case agent(BackgroundAgent), crew(CrewRun)

        public var id: String { switch self { case let .agent(a): "agent:" + a.id; case let .crew(r): "crew:" + r.id } }
        public var name: String { switch self { case let .agent(a): a.name; case let .crew(r): r.crew } }
        /// History is what neither works nor can be stopped or closed.
        public var tab: Tab { switch self { case let .agent(a): a.isOpen ? .running : .history; case let .crew(r): r.canStop ? .running : .history } }
        public var asks: Bool { switch self { case let .agent(a): !a.asks.isEmpty || a.toolRequest != nil; case let .crew(r): r.state == .needsYou } }
        public var stateLabel: String { switch self { case let .agent(a): a.stateLabel; case let .crew(r): r.stateLabel } }
        /// The time a row shows.
        public var changedMs: Int64 { switch self { case let .agent(a): a.changedMs; case let .crew(r): r.endedMs > 0 ? r.endedMs : r.createdMs } }
        var createdMs: Int64 { switch self { case let .agent(a): a.createdMs; case let .crew(r): r.createdMs } }
    }

    /// Of one tab. Running: who waits for an answer first, then the newest; a working agent changes all the time, so its last change does not
    /// move it. History: what ended last first.
    public static func items(_ all: [Item], _ tab: Tab) -> [Item] {
        let mine = all.filter { $0.tab == tab }.enumerated()
        func key(_ i: Item) -> (Int, Int64) { tab == .running ? (i.asks ? 1 : 0, i.createdMs) : (0, i.changedMs) }
        return mine.sorted { a, b in let x = key(a.element), y = key(b.element); return x == y ? a.offset < b.offset : x > y }.map(\.element)
    }

    /// Every word of the search is somewhere in what the run says about itself. `engine`: the label with the provider's name.
    public static func matches(_ i: Item, _ query: String, engine: String = "") -> Bool {
        let text: [String] = switch i {
        case let .agent(a): [a.name, engine.isEmpty ? a.engineLabel : engine, a.cwd, a.task, a.stateLabel, a.startedBy]
        case let .crew(r): [r.crew, "crew", r.cwd, r.goal, r.stateLabel, r.startedBy] + r.items.map(\.title)
        }
        let hay = text.joined(separator: "\n")
        return query.split(whereSeparator: \.isWhitespace).allSatisfy { hay.localizedCaseInsensitiveContains($0) }
    }

    /// Whose details are open. Nothing takes the place of a run that is gone: another agent's Allow would then appear under the pointer.
    /// On a narrow page, or after the user closed the details, the list stays alone.
    public static func selection(_ current: String?, all: [Item], listed: [Item], closed: Bool, wide: Bool) -> String? {
        if let current { return all.contains { $0.id == current } ? current : nil }
        return closed || !wide ? nil : listed.first?.id
    }

    /// "842", "11.3K", "1.2M".
    public static func short(_ n: Int) -> String {
        n < 1000 ? "\(n)" : n < 999_950 ? String(format: "%.1fK", locale: Locale(identifier: "en_US_POSIX"), Double(n) / 1000) : String(format: "%.1fM", locale: Locale(identifier: "en_US_POSIX"), Double(n) / 1_000_000)
    }
    public struct Usage: Equatable, Sendable {
        public let read: Int, cached: Int, written: Int
        public init?(read: Int, cached: Int, written: Int) { guard read + written > 0 else { return nil }; self.read = read; self.cached = cached; self.written = written }
        public var total: String { AgentRunsLogic.short(read + written) }
        public var readText: String { "\(AgentRunsLogic.short(read)) read" + (cached > 0 ? " (\(AgentRunsLogic.short(cached)) from cache)" : "") }
        public var writtenText: String { "\(AgentRunsLogic.short(written)) written" }
        public var readShare: Double { Double(read) / Double(read + written) }
    }

    public struct Fact: Equatable, Sendable {
        public let label: String, value: String
        public init(_ label: String, _ value: String) { self.label = label; self.value = value }
    }
    /// "started by docs tab" → "docs tab", "started by you" → "You". The name of a session stays as the user wrote it.
    private static func by(_ s: String, named: Bool) -> String {
        let t = s.hasPrefix("started by ") ? String(s.dropFirst(11)) : s
        return named ? t : t.prefix(1).uppercased() + t.dropFirst()
    }
    static func toolLabels(_ tools: [String]) -> [String] {
        let names = ["mcp": "MCP", "skills": "Skills", "ssh": "SSH", "secrets": "Password Store", "sessions": "Sessions", "operations": "Operations",
                     "schedules": "Schedules", "bridge": "Other Macs", "misc": "Plan board and usage", "all": "All Muya tools"]
        return tools.map { names[$0] ?? $0 }
    }

    /// The small labels of a list row: three, then how many more.
    static func rowLabels(_ tools: [String]) -> [String] {
        let all = toolLabels(tools)
        return all.count <= 3 ? all : all.prefix(2) + ["+\(all.count - 2)"]
    }

    public static func facts(_ a: BackgroundAgent, engine: String) -> [Fact] {
        var f = [Fact("Model", engine), Fact("Started by", by(a.startedBy, named: a.crew.isEmpty && !a.owner.isEmpty && !a.ownerName.isEmpty)), Fact("Folder", a.cwd)]
        f.append(Fact("Tools", a.tools.isEmpty ? "No Muya tools" : toolLabels(a.shownTools).joined(separator: ", ")))
        if !a.usedServers.isEmpty { f.append(Fact("Used", a.usedServers.joined(separator: ", "))) }
        if !a.secrets.isEmpty { f.append(Fact("May use", a.secrets.joined(separator: ", "))) }
        if a.projectRules { f.append(Fact("Rules", "This project's rules")) }
        if !a.message.isEmpty { f.append(Fact("Message", a.message)) }
        return f
    }
    public static func facts(_ r: CrewRun) -> [Fact] {
        var f = [Fact("Started by", by(r.startedBy, named: r.owner.contains("-tab-"))), Fact("Folder", r.cwd)]
        if !r.secrets.isEmpty { f.append(Fact("May use", r.secrets.joined(separator: ", "))) }
        if !r.message.isEmpty { f.append(Fact("Message", r.message)) }
        return f
    }

    // MARK: Run again

    /// It ended, or stopped with an error. A crew's member runs again with its crew.
    private static func ended(_ a: BackgroundAgent) -> Bool { a.crew.isEmpty && !a.canStop && (!a.isOpen || a.problem != nil) }
    /// Only a session can hand on Password Store entries. A new start from the form would have no such limit, so there is none.
    public static func canRunAgain(_ a: BackgroundAgent) -> Bool { ended(a) && !a.limited }
    public static func canRunAgain(_ r: CrewRun, crewExists: Bool) -> Bool { !r.canStop && !r.limited && crewExists }
    /// An agent's role may close the folder for writing. Without the role the new agent would be wider than the old one.
    public static func roleIsGone(_ a: BackgroundAgent, roles: [BackgroundRole]) -> Bool { !a.role.isEmpty && !roles.contains { $0.id == a.role } }
    static let limitedWhy = "It could use only the Password Store entries it was given. To run it again with them, ask the session that started it."
    public static func whyNotAgain(_ a: BackgroundAgent) -> String? { ended(a) && a.limited ? limitedWhy : nil }
    public static func whyNotAgain(_ r: CrewRun) -> String? { !r.canStop && r.limited ? limitedWhy : nil }

    /// The tools of the run before that the form has no button for: single ones, or "all". They go along unchanged and are named in the form.
    public static func otherTools(_ tools: [String], groups: [String]) -> [String] { tools.filter { !groups.contains($0) } }
    public static func otherToolsNote(_ tools: [String]) -> String? {
        tools.isEmpty ? nil : "As before, it also gets \(tools.map { $0 == "all" ? "all of Muya's tools" : $0 }.joined(separator: ", ")). Choose another role to leave that out."
    }

    /// The daemon keeps the task in memory only, and no more than 4000 bytes of it, cut with "…".
    public static func taskNote(_ task: String) -> String? {
        if task.isEmpty { return "Muya no longer has the task: it is never stored. Write it again." }
        return task.utf8.count > 3990 && task.hasSuffix("…") ? "This is only the start of the task. Muya does not keep the rest." : nil
    }
}
