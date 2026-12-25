// View models of the Sessions, Schedules and Settings views and the command palette: pure Foundation, no
// AppKit, so they are unit-tested (Tests/PageTests.swift). Labels and messages follow today's UI
// (src/components/SessionsPage.tsx, SchedulesPage.tsx, SettingsModal.tsx).

import Foundation

// MARK: - Sessions

public struct HistoryEntry: Equatable, Sendable {
    public var sessionId: String
    public var cwd: String
    public var name: String?
    public var path: String
    public var lastModified: Int64
    public var lastMessageAt: Int64?
    public var sizeBytes: Int64
    /// "claude" | "codex" | "opencode" (an old daemon sends no field: Claude).
    public var agent: String
    /// False when the transcript has no `cwd` at all: the card says "unknown folder" and no path filter matches it.
    public var cwdKnown: Bool
    /// The git branch recorded in the transcript (Claude rows), nil when unknown.
    public var gitBranch: String?
    /// Codex / opencode rows: the CLI's own resume command (`codex resume <id>`); Claude rows build theirs in the app.
    public var resumeCommand: String?

    public init?(json d: [String: Any]) {
        guard let id = d["sessionId"] as? String, let path = d["path"] as? String else { return nil }
        sessionId = id; self.path = path
        cwd = (d["cwd"] as? String) ?? ""
        agent = ((d["agent"] as? String)?.lowercased()).flatMap { $0.isEmpty ? nil : $0 } ?? "claude"
        cwdKnown = (d["cwdKnown"] as? Bool) ?? !cwd.isEmpty
        gitBranch = (d["gitBranch"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        resumeCommand = (d["resumeCommand"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        name = (d["name"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        lastModified = (d["lastModified"] as? NSNumber)?.int64Value ?? 0
        lastMessageAt = (d["lastMessageAt"] as? NSNumber)?.int64Value
        sizeBytes = (d["sizeBytes"] as? NSNumber)?.int64Value ?? 0
    }

    public var displayName: String { name ?? String(sessionId.prefix(8)) }
    public var lastActivity: Int64 { lastMessageAt ?? lastModified }
    public var isClaude: Bool { agent == "claude" }
    /// The folder as the card shows it; "unknown folder" when the transcript never recorded one.
    public func folderLabel(home: String) -> String {
        guard cwdKnown, !cwd.isEmpty else { return "unknown folder" }
        return home.isEmpty || !(cwd == home || cwd.hasPrefix(home + "/")) ? cwd : "~" + cwd.dropFirst(home.count)
    }
}

/// Something that was said, with the words of the search marked by the daemon.
public struct MarkedText: Equatable, Sendable {
    /// Its number in the conversation.
    public var message: Int64
    /// "user" | "assistant" | "tool" | "session" (from another session, a paired Mac or a program)
    public var role: String
    public var at: Int64?
    public var text: String
    public var marks: [NSRange]

    public init?(json d: [String: Any], text key: String = "text") {
        guard let n = (d["message"] as? NSNumber)?.int64Value, let role = d["role"] as? String, let text = d[key] as? String else { return nil }
        message = n; self.role = role; self.text = text
        at = (d["at"] as? NSNumber)?.int64Value
        let length = (text as NSString).length
        marks = (d["marks"] as? [[NSNumber]] ?? []).compactMap { $0.count == 2 ? NSRange(location: $0[0].intValue, length: $0[1].intValue) : nil }
            .filter { $0.location >= 0 && $0.length > 0 && $0.location + $0.length <= length }
    }

    public func who(_ agent: String) -> String {
        switch role {
        case "user": return "You"
        case "tool": return "Tool"
        case "session": return "Message"
        default: return agent == "codex" ? "Codex" : agent == "opencode" ? "opencode" : "Claude"
        }
    }
}

/// Part of a conversation, as `sessions.around` sends it.
public struct ConversationPart: Equatable, Sendable {
    public var messages: [MarkedText]
    public var earlier: Bool
    public var later: Bool
    /// The messages with a hit in the whole conversation, first to last.
    public var hits: [Int64]

    public init?(json d: [String: Any]) {
        guard let m = d["messages"] as? [[String: Any]] else { return nil }
        messages = m.compactMap { MarkedText(json: $0) }
        earlier = (d["earlier"] as? Bool) ?? false
        later = (d["later"] as? Bool) ?? false
        hits = (d["hits"] as? [NSNumber] ?? []).map(\.int64Value)
    }

    /// The text to show, where to mark it, and where each message starts.
    public func render(agent: String, when: (Int64) -> String) -> (text: String, marks: [NSRange], starts: [Int64: Int]) {
        var text = "", length = 0, marks: [NSRange] = [], starts: [Int64: Int] = [:]
        func add(_ s: String) { text += s; length += (s as NSString).length }
        for m in messages {
            if length > 0 { add("\n\n") }
            if starts[m.message] == nil { starts[m.message] = length }
            add(m.who(agent) + (m.at.map { " · " + when($0) } ?? "") + "\n")
            marks += m.marks.map { NSRange(location: $0.location + length, length: $0.length) }
            add(m.text)
        }
        return (text, marks, starts)
    }
}

public struct ContentMatch: Equatable, Sendable {
    public var sessionId: String
    public var snippet: String
    public var matchCount: Int
    public var score: Double
    /// The best places in the conversation, at most three.
    public var passages: [MarkedText]
    /// The row of a conversation that its program did not list: Codex and opencode name only their latest.
    public var entry: HistoryEntry?
    public init?(json d: [String: Any]) {
        guard let id = d["sessionId"] as? String else { return nil }
        sessionId = id
        score = (d["score"] as? NSNumber)?.doubleValue ?? 0
        passages = (d["passages"] as? [[String: Any]] ?? []).compactMap { MarkedText(json: $0, text: "snippet") }
        entry = (d["entry"] as? [String: Any]).flatMap(HistoryEntry.init(json:))
        snippet = (d["snippet"] as? String) ?? ""
        matchCount = (d["matchCount"] as? NSNumber)?.intValue ?? 0
    }
}

/// The answer to `sessions.search`: the matches, and what is not among them.
public struct SearchReport: Equatable, Sendable {
    public var matches: [String: ContentMatch] = [:]
    /// How many there are, also those the daemon cut.
    public var total = 0
    /// What could not be read, and why.
    public var unreadable: [String] = []
    /// OpenCode's conversations were still being read.
    public var late = false

    public init() {}

    /// A daemon from before this answer sends the matches alone.
    public init(_ v: Any) {
        let d = v as? [String: Any]
        let list = (d?["matches"] ?? v) as? [[String: Any]] ?? []
        matches = Dictionary(list.compactMap(ContentMatch.init(json:)).map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
        total = (d?["total"] as? NSNumber)?.intValue ?? matches.count
        unreadable = d?["unreadable"] as? [String] ?? []
        late = d?["late"] as? Bool ?? false
    }

    /// For the status line; nil when nothing is missing.
    public var note: String? {
        var out: [String] = []
        if total > matches.count { out.append("best \(matches.count) of \(total) matches") }
        if unreadable.contains("opencode") { out.append("OpenCode's conversations could not be read") }
        else if late { out.append("OpenCode's conversations are still being read") }
        let files = unreadable.filter { $0 != "opencode" }.count
        if files > 0 { out.append(files == 1 ? "1 session could not be read" : "\(files) sessions could not be read") }
        return out.isEmpty ? nil : out.joined(separator: " · ")
    }
}

/// The search box: free text plus `session=` `include=` `path=` `id=` `branch=` filters (same keys as the Tauri page).
public struct SessionQuery: Equatable, Sendable {
    public var text = ""
    public var name = ""
    public var include = ""
    public var path = ""
    public var id = ""
    public var branch = ""

    public init() {}

    public static func parse(_ raw: String) -> SessionQuery {
        var q = SessionQuery()
        var free: [String] = []
        for token in raw.split(whereSeparator: \.isWhitespace) {
            let t = String(token)
            guard let eq = t.firstIndex(of: "="), eq != t.startIndex else { free.append(t); continue }
            let key = t[..<eq].lowercased()
            let value = String(t[t.index(after: eq)...])
            switch key {
            case "session", "name", "s": q.name = value
            case "include", "text", "in", "has": q.include = value
            case "path", "cwd", "dir", "folder": q.path = value
            case "branch": q.branch = value
            case "id": q.id = value
            default: free.append(t)
            }
        }
        q.text = free.joined(separator: " ")
        return q
    }

    /// What the daemon should grep the transcripts for (>= 2 characters), or nil.
    public var contentTerm: String? {
        let t = include.isEmpty ? text : include
        return t.count >= 2 ? t : nil
    }
}

/// The filter bar of the Sessions page: which agent, how recent, one list or one section per project.
public struct SessionFilters: Equatable, Sendable {
    public enum Agent: String, CaseIterable, Sendable {
        case all, claude, codex, opencode
        public var title: String { switch self { case .all: return "All"; case .claude: return "Claude"; case .codex: return "Codex"; case .opencode: return "opencode" } }
    }
    public enum Recency: String, CaseIterable, Sendable {
        case any, today, week, month
        public var title: String { switch self { case .any: return "Any"; case .today: return "Today"; case .week: return "7 days"; case .month: return "30 days" } }
    }
    public var agent: Agent = .all
    public var date: Recency = .any
    public var groupByProject = false
    public init() {}
    public init(agent: String, date: String, groupByProject: Bool) {
        self.agent = Agent(rawValue: agent) ?? .all
        self.date = Recency(rawValue: date) ?? .any
        self.groupByProject = groupByProject
    }
}

public enum SessionsLogic {
    /// Codex threads that a Muya terminal is running right now. Codex's `thread/list` returns every old thread, so only those
    /// whose id a terminal reports (`agentKind == "codex"`, `agentSessionId`) count as live; the rest are past history.
    public static func liveCodex(_ rows: [AgentRow], running: [(kind: String?, sessionId: String?)]) -> [AgentRow] {
        let ids = Set(running.compactMap { $0.kind == "codex" ? $0.sessionId : nil })
        return rows.filter { $0.isCodex && ids.contains($0.sessionId) }
    }

    /// The listed sessions and those that only the search knows.
    public static func withFound(_ entries: [HistoryEntry], _ matches: [String: ContentMatch]?) -> [HistoryEntry] {
        guard let found = matches?.values.compactMap(\.entry), !found.isEmpty else { return entries }
        let listed = Set(entries.map(\.sessionId))
        return entries + found.filter { !listed.contains($0.sessionId) }.sorted { $0.sessionId < $1.sessionId }
    }

    /// Entries passing the query. `matches` are the content hits for `query.contentTerm` (nil while the search runs).
    public static func filter(_ entries: [HistoryEntry], _ q: SessionQuery, matches: [String: ContentMatch]?) -> [HistoryEntry] {
        entries.filter { e in
            if !q.name.isEmpty, !e.displayName.localizedCaseInsensitiveContains(q.name) { return false }
            if !q.path.isEmpty, !(e.cwdKnown && e.cwd.localizedCaseInsensitiveContains(q.path)) { return false }   // an unknown folder matches no path
            if !q.branch.isEmpty, e.gitBranch?.caseInsensitiveCompare(q.branch) != .orderedSame { return false }   // no branch recorded: not on this branch
            if !q.id.isEmpty, !e.sessionId.lowercased().hasPrefix(q.id.lowercased()) { return false }
            if !q.include.isEmpty, let matches, matches[e.sessionId] == nil { return false }
            if q.include.isEmpty, !q.text.isEmpty {
                let meta = e.displayName.localizedCaseInsensitiveContains(q.text) || (e.cwdKnown && e.cwd.localizedCaseInsensitiveContains(q.text)) || e.sessionId.lowercased().hasPrefix(q.text.lowercased())
                if !meta, matches?[e.sessionId] == nil { return false }
            }
            return true
        }
    }

    /// What the daemon leaves out before it reads and cuts: never more than the page itself would hide. `live` are the running
    /// sessions, which have no date filter and whose names and folders the daemon may not know.
    public static func searchFilter(_ q: SessionQuery, _ f: SessionFilters, live: [String], now: Foundation.Date, calendar: Calendar = .current) -> [String: Any] {
        var out: [String: Any] = ["keep": live]
        if f.agent != .all { out["agent"] = f.agent.rawValue }
        if let c = cutoff(f.date, now: now, calendar: calendar) { out["since"] = Int64(c) }
        if !q.path.isEmpty { out["folder"] = q.path }
        if !q.name.isEmpty { out["name"] = q.name }
        if !q.id.isEmpty { out["id"] = q.id }
        return out
    }

    static func cutoff(_ date: SessionFilters.Recency, now: Foundation.Date, calendar: Calendar) -> Double? {
        let nowMs = now.timeIntervalSince1970 * 1000
        return switch date {
        case .any: nil
        case .today: calendar.startOfDay(for: now).timeIntervalSince1970 * 1000
        case .week: nowMs - 7 * 86_400_000
        case .month: nowMs - 30 * 86_400_000
        }
    }

    /// The filter bar on top of the query: agent and recency (by the last message). `now` / `calendar` are parameters so the tests are exact.
    public static func filter(_ entries: [HistoryEntry], _ f: SessionFilters, now: Foundation.Date, calendar: Calendar = .current) -> [HistoryEntry] {
        let cutoff = cutoff(f.date, now: now, calendar: calendar)
        return entries.filter { e in
            if f.agent != .all, e.agent != f.agent.rawValue { return false }
            if let cutoff, Double(e.lastActivity) < cutoff { return false }
            return true
        }
    }

    /// The running sessions the page lists: the same agent / name / folder / id filters as the past ones, and the content hits when the search has finished.
    /// The date filter and grouping are for past sessions only.
    public static func filterLive(_ rows: [AgentRow], _ q: SessionQuery, matches: [String: ContentMatch]?, filters f: SessionFilters) -> [AgentRow] {
        rows.filter { a in
            let kind = a.isCodex ? "codex" : a.isOpencode ? "opencode" : "claude"
            if f.agent != .all, kind != f.agent.rawValue { return false }
            if !q.name.isEmpty, !a.name.localizedCaseInsensitiveContains(q.name) { return false }
            if !q.path.isEmpty, !a.cwd.localizedCaseInsensitiveContains(q.path) { return false }
            if !q.id.isEmpty, !a.sessionId.lowercased().hasPrefix(q.id.lowercased()) { return false }
            if !q.branch.isEmpty { return false }   // the live list knows no branch from a transcript
            if !q.include.isEmpty, let matches, matches[a.sessionId] == nil { return false }
            if q.include.isEmpty, !q.text.isEmpty {
                let meta = a.name.localizedCaseInsensitiveContains(q.text) || a.cwd.localizedCaseInsensitiveContains(q.text) || a.sessionId.lowercased().hasPrefix(q.text.lowercased())
                if !meta, matches?[a.sessionId] == nil { return false }
            }
            return true
        }
    }

    /// Where a resume starts: the session's own folder, or nowhere (gone / never recorded) until the user picks the home folder.
    public enum ResumePlace: Equatable, Sendable { case folder(String), missing(String), unknown }

    public static func resumePlace(cwd: String, known: Bool, isDirectory: (String) -> Bool) -> ResumePlace {
        guard known, !cwd.isEmpty else { return .unknown }
        return isDirectory(cwd) ? .folder(cwd) : .missing(cwd)
    }

    /// The words of the "folder is gone" toast: title, message, and the one line for the status bar.
    public static func folderGoneNotice(name: String, place: ResumePlace) -> (title: String, message: String, status: String) {
        switch place {
        case let .missing(path):
            return ("Folder no longer exists", "“\(path)” is gone, so “\(name)” cannot continue there. You can resume it in your home folder instead.", "Folder \(path) no longer exists")
        default:
            return ("Folder unknown", "“\(name)” does not record which folder it ran in. You can resume it in your home folder instead.", "The folder of this session is unknown")
        }
    }

    /// Adds `id` to the list, or removes it when it is there (Pin / Unpin).
    public static func toggled(_ list: [String], _ id: String) -> [String] { list.contains(id) ? list.filter { $0 != id } : list + [id] }

    /// Codex / opencode rows of a session that is running now are shown once, under "Running now". Claude rows stay (the clean-up needs them).
    public static func dedupe(_ entries: [HistoryEntry], live: Set<String>) -> [HistoryEntry] {
        entries.filter { $0.isClaude || !live.contains($0.sessionId) }
    }

    /// Pinned sessions first, each part newest first.
    public static func pinnedFirst(_ entries: [HistoryEntry], pinned: Set<String>) -> [HistoryEntry] {
        let sorted = entries.sorted { $0.lastActivity > $1.lastActivity }
        return sorted.filter { pinned.contains($0.sessionId) } + sorted.filter { !pinned.contains($0.sessionId) }
    }

    /// One block of the list: the flat "PAST SESSIONS", the "PINNED" block, or one project.
    public struct Section: Equatable, Sendable {
        public var key: String        // stable id, used for the collapsed state
        public var cwd: String         // "" for the flat list, the pinned block and unknown folders
        public var title: String
        public var entries: [HistoryEntry]
    }

    public static let flatKey = "past", pinnedKey = "pinned", unknownKey = "unknown"

    /// What the list shows. Flat: one block, pinned on top. Grouped: a "Pinned" block (when anything is pinned), then one block per
    /// project, newest project first; sessions without a known folder share one "Unknown folder" block.
    /// With `matches` the best result comes first, in each group and among the groups, whatever is pinned.
    public static func sections(_ entries: [HistoryEntry], pinned: Set<String>, grouped: Bool, home: String = "", matches: [String: ContentMatch]? = nil) -> [Section] {
        guard !entries.isEmpty else { return [] }
        if let matches {
            func score(_ e: HistoryEntry) -> Double { matches[e.sessionId]?.score ?? 0 }
            let best = entries.sorted { (score($0), $0.lastActivity, $1.sessionId) > (score($1), $1.lastActivity, $0.sessionId) }
            guard grouped else { return [Section(key: flatKey, cwd: "", title: "Results", entries: best)] }
            var order: [String] = [], byFolder: [String: [HistoryEntry]] = [:]
            for e in best {
                let folder = e.cwdKnown ? e.cwd : ""
                if byFolder[folder] == nil { order.append(folder) }
                byFolder[folder, default: []].append(e)
            }
            return order.map { Section(key: $0.isEmpty ? unknownKey : "cwd:" + $0, cwd: $0, title: $0.isEmpty ? "Unknown folder" : abbreviate($0, home: home), entries: byFolder[$0] ?? []) }
        }
        if !grouped { return [Section(key: flatKey, cwd: "", title: "Past sessions", entries: pinnedFirst(entries, pinned: pinned))] }
        var out: [Section] = []
        let pins = entries.filter { pinned.contains($0.sessionId) }
        if !pins.isEmpty { out.append(Section(key: pinnedKey, cwd: "", title: "Pinned", entries: pinnedFirst(pins, pinned: pinned))) }
        let rest = entries.filter { !pinned.contains($0.sessionId) }
        var byFolder: [String: [HistoryEntry]] = [:]
        for e in rest { byFolder[e.cwdKnown ? e.cwd : "", default: []].append(e) }
        let groups = byFolder.map { Section(key: $0.key.isEmpty ? unknownKey : "cwd:" + $0.key, cwd: $0.key,
                                            title: $0.key.isEmpty ? "Unknown folder" : abbreviate($0.key, home: home),
                                            entries: $0.value.sorted { $0.lastActivity > $1.lastActivity }) }
            .sorted { ($0.entries.first?.lastActivity ?? 0, $1.key) > ($1.entries.first?.lastActivity ?? 0, $0.key) }
        return out + groups
    }

    static func abbreviate(_ path: String, home: String) -> String {
        guard !home.isEmpty, path == home || path.hasPrefix(home + "/") else { return path }
        return "~" + path.dropFirst(home.count)
    }

    public struct Group: Equatable, Sendable {
        public var cwd: String
        public var entries: [HistoryEntry]
        public var title: String { cwd.isEmpty ? "Unknown folder" : (cwd as NSString).lastPathComponent }
    }

    /// Sessions per project folder: groups and the sessions inside both newest first.
    public static func group(_ entries: [HistoryEntry]) -> [Group] {
        var byCwd: [String: [HistoryEntry]] = [:]
        for e in entries { byCwd[e.cwd, default: []].append(e) }
        return byCwd.map { Group(cwd: $0.key, entries: $0.value.sorted { $0.lastActivity > $1.lastActivity }) }
            .sorted { ($0.entries.first?.lastActivity ?? 0, $1.cwd) > ($1.entries.first?.lastActivity ?? 0, $0.cwd) }
    }

    /// `claude --resume '<id>' <flag of the stored mode>`; nil when the id could break out of the quotes.
    /// `claude` is the program word: the bare name, or the quoted absolute path of the CLI muyad probed (`NewAgentCommand.claudeProgram`).
    public static func resumeCommand(_ id: String, mode: String? = nil, claude: String = "claude") -> String? {
        guard !id.isEmpty, id.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }) else { return nil }
        return "\(claude) --resume '\(id)' \(NewAgentCommand.flag(for: mode))"
    }

    /// Default file name of an export: the session label with runs of odd characters turned into `-`.
    public static func exportFilename(label: String, id: String) -> String {
        let base = label.isEmpty ? String(id.prefix(8)) : label
        var out = ""
        var lastDash = false
        for ch in base.unicodeScalars {
            if CharacterSet.alphanumerics.contains(ch) && ch.isASCII || ch == "_" || ch == "." || ch == "-" {
                out.unicodeScalars.append(ch); lastDash = false
            } else if !lastDash { out += "-"; lastDash = true }
        }
        return out + ".md"
    }

    /// "just now", "5 min ago", "3 h ago", "6 d ago" up to a week, then the date ("3 Dec", with the year when it is not this one).
    public static func relativeTime(ms: Int64, now: Foundation.Date, calendar: Calendar = .current) -> String {
        let secs = Int(now.timeIntervalSince1970 - Double(ms) / 1000)
        if secs < 45 { return "just now" }
        if secs < 3600 { return "\(max(1, secs / 60)) min ago" }
        if secs < 86400 { return "\(secs / 3600) h ago" }
        if secs <= 86400 * 7 { return "\(secs / 86400) d ago" }
        let date = Foundation.Date(timeIntervalSince1970: Double(ms) / 1000)
        let f = DateFormatter(); f.calendar = calendar; f.timeZone = calendar.timeZone; f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = calendar.isDate(date, equalTo: now, toGranularity: .year) ? "d MMM" : "d MMM yyyy"
        return f.string(from: date)
    }

    /// The tooltip of a card: the full date and time of the last message.
    public static func fullDate(ms: Int64, calendar: Calendar = .current) -> String {
        let f = DateFormatter(); f.calendar = calendar; f.timeZone = calendar.timeZone; f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "EEE d MMM yyyy, HH:mm"
        return f.string(from: Foundation.Date(timeIntervalSince1970: Double(ms) / 1000))
    }

    public static func byteSize(_ n: Int64) -> String {
        if n < 1024 { return "\(n) B" }
        if n < 1 << 20 { return String(format: "%.0f KB", Double(n) / 1024) }
        if n < 1 << 30 { return String(format: n < 10 << 20 ? "%.1f MB" : "%.0f MB", Double(n) / Double(1 << 20)) }   // formatBytes of src/lib/sessionStorage.ts
        return String(format: "%.1f GB", Double(n) / Double(1 << 30))
    }
}

// MARK: - Schedules

/// The running session a schedule types its prompt into (instead of starting a headless `claude -p`).
public struct ScheduleTarget: Equatable, Sendable {
    public var id: UInt64, name: String, cwd: String
    public init(id: UInt64, name: String, cwd: String) { self.id = id; self.name = name; self.cwd = cwd }
    init?(json d: [String: Any]?) {
        guard let d, let id = (d["id"] as? NSNumber)?.uint64Value, let name = d["name"] as? String else { return nil }
        self.init(id: id, name: name, cwd: (d["cwd"] as? String) ?? "")
    }
    var json: [String: Any] { ["id": id, "name": name, "cwd": cwd] }
}

public struct ScheduleJob: Equatable, Sendable {
    public var id: String, name: String, prompt: String, folder: String
    public var target: ScheduleTarget?
    public var kind: String            // interval | daily | weekly | once
    public var minutes: Int
    public var date: String            // "YYYY-MM-DD", only for kind "once"
    public var times: [String]         // first = main time, rest = extra times
    public var days: [Int]             // 0 = Monday ... 6 = Sunday
    public var enabled: Bool
    public var timeoutMin: Int
    public var bypass: Bool
    public var chrome: Bool
    public var provider: String
    public var model: String       // claude --model; "" = Claude's default
    public var effort: String      // claude --effort; "" = Claude's default
    public var nextRun: Int64?
    public var running: Bool, queued: Bool
    public var runs: Int, ok: Int, failed: Int
    public var lastStatus: String?
    public var lastStarted: Int64?

    public init?(json d: [String: Any]) {
        guard let id = d["id"] as? String, let name = d["name"] as? String, let sch = d["schedule"] as? [String: Any], let kind = sch["kind"] as? String else { return nil }
        self.id = id; self.name = name; self.kind = kind
        prompt = (d["prompt"] as? String) ?? ""
        folder = (d["folder"] as? String) ?? ""
        target = ScheduleTarget(json: d["target"] as? [String: Any])
        minutes = (sch["minutes"] as? NSNumber)?.intValue ?? 60
        date = (sch["date"] as? String) ?? ""
        let main = (sch["time"] as? String).map { [$0] } ?? []
        times = main + ((sch["extraTimes"] as? [String]) ?? [])
        days = ((sch["days"] as? [NSNumber]) ?? []).map(\.intValue)
        enabled = (d["enabled"] as? Bool) ?? true
        timeoutMin = (d["timeoutMin"] as? NSNumber)?.intValue ?? 30
        bypass = (d["bypass"] as? Bool) ?? true
        chrome = (d["chrome"] as? Bool) ?? true
        provider = (d["provider"] as? String) ?? "claude"
        model = (d["model"] as? String) ?? ""
        effort = (d["effort"] as? String) ?? ""
        nextRun = (d["nextRun"] as? NSNumber)?.int64Value
        running = (d["running"] as? Bool) ?? false
        queued = (d["queued"] as? Bool) ?? false
        runs = (d["runs"] as? NSNumber)?.intValue ?? 0
        ok = (d["ok"] as? NSNumber)?.intValue ?? 0
        failed = (d["failed"] as? NSNumber)?.intValue ?? 0
        let last = d["last"] as? [String: Any]
        lastStatus = last?["status"] as? String
        lastStarted = (last?["started"] as? NSNumber)?.int64Value
    }

    public var stateLabel: String {
        if running { return "Running" }
        if queued { return "Waiting" }
        if runs == 0 { return "Never run" }
        switch lastStatus { case "success": return "Success"; case "timeout": return "Timed out"; default: return "Failed" }
    }

    static let dayNames = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]

    public var describe: String {
        let at = ScheduleFormat.dayTimes(times).joined(separator: ", ")   // dayTimes() of src/lib/schedules.ts: sorted, no duplicates
        switch kind {
        case "interval": return minutes % 60 == 0 ? (minutes == 60 ? "Every hour" : "Every \(minutes / 60) hours") : "Every \(minutes) min"
        case "daily": return "Every day at \(at)"
        case "once": return "Once, \(date) at \(times.first ?? "")"   // a one-off has one moment; extra times are ignored
        default:
            let d = Set(days)
            if d == [0, 1, 2, 3, 4] { return "Weekdays at \(at)" }
            if d == [5, 6] { return "Weekends at \(at)" }
            if d.count == 7 { return "Every day at \(at)" }
            return days.sorted().compactMap { $0 < 7 ? Self.dayNames[$0] : nil }.joined(separator: ", ") + " at \(at)"
        }
    }

    public func nextRunText(now: Date, calendar: Calendar = .current) -> String {
        if !enabled { return "off" }
        guard let ms = nextRun else { return "—" }
        let date = Date(timeIntervalSince1970: Double(ms) / 1000)
        let f = DateFormatter(); f.calendar = calendar; f.timeZone = calendar.timeZone; f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "HH:mm"
        let hm = f.string(from: date)
        if calendar.isDate(date, inSameDayAs: now) { return "today \(hm)" }
        if let t = calendar.date(byAdding: .day, value: 1, to: now), calendar.isDate(date, inSameDayAs: t) { return "tomorrow \(hm)" }
        f.dateFormat = "d MMM HH:mm"   // fmtClock: `${getDate()} ${month short} ${HH:mm}`
        return f.string(from: date)
    }
}

/// The formatters of src/lib/schedules.ts that the Schedules page shares with the old app.
public enum ScheduleFormat {
    /// Every time of day a daily / weekly schedule runs, sorted, without duplicates.
    public static func dayTimes(_ times: [String]) -> [String] { Array(Set(times)).sorted() }

    /// "just now", "5 min ago", "in 2 h", "in 3 d" (relTime): rounds, switches unit at 45 s / 1 h / 1 d.
    public static func relTime(ms: Int64, now: Date) -> String {
        let d = Double(ms) - now.timeIntervalSince1970 * 1000
        let a = abs(d)
        if a < 45_000 { return d > 0 ? "in a moment" : "just now" }
        func r(_ x: Double) -> Int { Int((x + 0.5).rounded(.down)) }
        let (n, u) = a < 3_600_000 ? (r(a / 60_000), "min") : a < 86_400_000 ? (r(a / 3_600_000), "h") : (r(a / 86_400_000), "d")
        return d > 0 ? "in \(n) \(u)" : "\(n) \(u) ago"
    }
}

public struct ScheduleStats: Equatable, Sendable {
    public var schedules: String, runs: String, successRate: String, lastFailure: String

    public init(_ jobs: [ScheduleJob]) {
        let on = jobs.filter(\.enabled).count
        schedules = "\(jobs.count) (\(on) on · \(jobs.count - on) off)"
        let total = jobs.reduce(0) { $0 + $1.runs }, ok = jobs.reduce(0) { $0 + $1.ok }
        runs = "\(total)"
        successRate = total == 0 ? "—" : "\(Int((Double(ok) / Double(total) * 100).rounded()))%"
        let failed = jobs.filter { $0.lastStatus != nil && $0.lastStatus != "success" && $0.runs > 0 }.max { ($0.lastStarted ?? 0) < ($1.lastStarted ?? 0) }
        lastFailure = failed?.name ?? "None"
    }
}

public struct ScheduleRun: Equatable, Sendable {
    public var started: Int64, ended: Int64
    public var status: String, trigger: String
    public var costUsd: Double?
    public var output: String

    public init?(json d: [String: Any]) {
        guard let s = (d["started"] as? NSNumber)?.int64Value, let st = d["status"] as? String else { return nil }
        started = s
        ended = (d["ended"] as? NSNumber)?.int64Value ?? s
        status = st
        trigger = (d["trigger"] as? String) ?? "schedule"
        costUsd = (d["costUsd"] as? NSNumber)?.doubleValue
        output = (d["output"] as? String) ?? ""
    }

    public var triggerLabel: String { trigger == "manual" ? "Run now" : "Scheduled" }
    public var statusLabel: String { status == "success" ? "Success" : status == "timeout" ? "Timed out" : "Failed" }
    public var duration: String {
        let s = max(0, (ended - started) / 1000)
        return s < 60 ? "\(s) s" : "\(s / 60) min \(s % 60) s"
    }
}

/// The text of the banner above the cards, per runner state (nil = no banner).
public func runnerBanner(_ runner: String) -> String? {
    switch runner {
    case "other": return "Another Muya window is running these schedules, so timers are paused here. Run now still works."
    case "none": return "No process is running the schedule timers right now."
    default: return nil
    }
}

public func runnerLabel(_ runner: String) -> String {
    switch runner {
    case "service": return "Run by the Muya service"
    case "here": return "Run by this window"
    case "other": return "Run by another Muya window"
    default: return "Not running"
    }
}

/// The create / edit form. `toParams` is what `schedules.save` takes.
public struct ScheduleDraft: Equatable, Sendable {
    public var id: String?
    public var name = ""
    public var prompt = ""
    public var folder = ""
    /// Set: the schedule types into this session (the editor opened from a session's right-click menu).
    public var target: ScheduleTarget?
    public var kind = "daily"
    public var minutes = 60
    /// "YYYY-MM-DD" in local time; used only by kind "once".
    public var date = ""
    public var times = ["09:00"]
    public var days: Set<Int> = [0, 1, 2, 3, 4]
    public var enabled = true
    public var bypass = true
    public var chrome = true
    public var provider = "claude"
    public var timeoutMin = 30
    public var model = ""
    public var effort = ""
    /// The effort levels `claude --effort` takes; "" (first) = Claude's default.
    public static let efforts = ["", "low", "medium", "high", "xhigh", "max"]

    public static let maxTimes = 6

    public init() {}

    public init(_ j: ScheduleJob) {
        id = j.id; name = j.name; prompt = j.prompt; folder = j.folder; target = j.target; kind = j.kind; minutes = j.minutes; date = j.date
        times = j.times.isEmpty ? ["09:00"] : j.times
        days = Set(j.days)
        enabled = j.enabled; bypass = j.bypass; chrome = j.chrome; provider = j.provider; timeoutMin = j.timeoutMin
        model = j.model; effort = j.effort
    }

    public func toParams() -> [String: Any] {
        var sch: [String: Any] = ["kind": kind]
        switch kind {
        case "interval": sch["minutes"] = minutes
        case "daily": sch["time"] = times.first ?? ""; sch["extraTimes"] = Array(times.dropFirst())
        case "once": sch["date"] = date; sch["time"] = times.first ?? ""
        default: sch["days"] = days.sorted(); sch["time"] = times.first ?? ""; sch["extraTimes"] = Array(times.dropFirst())
        }
        var job: [String: Any] = ["name": name, "prompt": prompt, "folder": folder, "schedule": sch, "enabled": enabled,
                                  "timeoutMin": timeoutMin, "bypass": bypass, "chrome": chrome, "provider": provider,
                                  "model": model.trimmingCharacters(in: .whitespaces), "effort": effort]
        if let id { job["id"] = id }
        if let target { job["target"] = target.json }
        return ["job": job]
    }

    /// "Runs: ..." line under the schedule picker.
    public var summary: String {
        var j: [String: Any] = ["id": "x", "name": "x", "schedule": ["kind": kind, "minutes": minutes, "date": date, "time": times.first ?? "", "extraTimes": Array(times.dropFirst()), "days": days.sorted()] as [String: Any]]
        j["enabled"] = true
        return "Runs: " + (ScheduleJob(json: j)?.describe.lowercasedFirst ?? "")
    }

    /// A new schedule for one running session: named after it, prompt empty, runs in its folder.
    public init(target t: ScheduleTarget) {
        name = t.name; folder = t.cwd; target = t
    }

    public mutating func addTime() {
        guard times.count < Self.maxTimes else { return }
        times.append(times.last ?? "09:00")
    }
}

extension String {
    var lowercasedFirst: String { prefix(1).lowercased() + dropFirst() }
}

// MARK: - Command palette

public struct PaletteItem: Equatable, Sendable {
    public var id: String
    public var group: String
    public var title: String
    public var subtitle: String
    public init(id: String, group: String, title: String, subtitle: String = "") {
        self.id = id; self.group = group; self.title = title; self.subtitle = subtitle
    }
}

public enum Fuzzy {
    /// Subsequence score (higher is better); nil when `query` is not a subsequence of `text`.
    public static func score(_ query: String, _ text: String) -> Int? {
        let q = Array(query.lowercased().filter { !$0.isWhitespace }), t = Array(text.lowercased())
        if q.isEmpty { return 0 }
        var score = 0, ti = 0, prev = -2
        for c in q {
            guard let hit = (ti ..< t.count).first(where: { t[$0] == c }) else { return nil }
            score += 10
            if hit == prev + 1 { score += 15 }                                  // consecutive
            if hit == 0 || !t[hit - 1].isLetter && !t[hit - 1].isNumber { score += 12 } // word start
            score -= min(hit - ti, 6)                                            // gaps cost a little
            prev = hit; ti = hit + 1
        }
        if t.starts(with: q) { score += 30 }
        return score - t.count / 8
    }

    /// Items matching `query`, best first (ties keep their order). An empty query keeps everything in order.
    public static func rank(_ items: [PaletteItem], _ query: String) -> [PaletteItem] {
        if query.trimmingCharacters(in: .whitespaces).isEmpty { return items }
        let scored: [(Int, Int, PaletteItem)] = items.enumerated().compactMap { i, it in
            let s = [score(query, it.title), score(query, it.title + " " + it.subtitle).map { $0 - 20 }].compactMap { $0 }.max()
            return s.map { ($0, i, it) }
        }
        return scored.sorted { $0.0 != $1.0 ? $0.0 > $1.0 : $0.1 < $1.1 }.map(\.2)
    }
}

// MARK: - Settings

public enum SettingKind: Sendable { case segmented([String]), toggle, popup([String]), text }

public struct SettingRow: Sendable {
    public var id: String          // key in the store
    public var section: String
    public var title: String
    public var helper: String
    public var kind: SettingKind
    /// "core": held by muya-core behind `prefs.*` / `debug_log.*`; "ui": the app's own prefs file.
    public var store: String
}

public enum SettingsSchema {
    public static let cleanupChoices = ["7 days", "14 days", "30 days", "60 days", "90 days", "180 days", "1 year"]
    public static let cleanupDays = [7, 14, 30, 60, 90, 180, 365]
    public static let appearanceChoices = ["System", "Light", "Dark"]

    public static let rows: [SettingRow] = [
        SettingRow(id: "appearance", section: "Appearance", title: "Theme", helper: "System follows your macOS appearance.", kind: .segmented(appearanceChoices), store: "ui"),
        SettingRow(id: "keepRunningInBackground", section: "Startup", title: "Keep running when the window is closed", helper: "Sessions and schedules stay alive; closing the window only hides it.", kind: .toggle, store: "core"),
        SettingRow(id: "openAtLogin", section: "Startup", title: "Open at login", helper: "Starts Muya when you log in to your Mac.", kind: .toggle, store: "ui"),
        SettingRow(id: "resumeOnLaunch", section: "Startup", title: "Resume agent sessions on launch", helper: "Reopen Claude and known Codex conversations.", kind: .toggle, store: "ui"),
        SettingRow(id: "autoApprove", section: "Startup", title: "Auto-allow permission prompts", helper: "Answers a permission prompt for you after 2 seconds, in Claude sessions and background agents.", kind: .toggle, store: "ui"),
        SettingRow(id: "permissionMode", section: "Claude", title: "Default permission mode", helper: "How Claude sessions start.", kind: .popup(NewAgentCommand.modes.map(\.label)), store: "ui"),
        SettingRow(id: "claudeStatusInFooter", section: "Claude", title: "Claude status in Muya's footer", helper: "Shows model, context and cost through a statusLine in ~/.claude/settings.json.", kind: .toggle, store: "core"),
        SettingRow(id: "claudeCleanupDays", section: "Claude", title: "Delete old Claude sessions after", helper: "Claude removes session history older than this (cleanupPeriodDays).", kind: .popup(cleanupChoices), store: "core"),
        SettingRow(id: "codexPermissionMode", section: "Codex and opencode", title: "Codex permission mode", helper: "How Muya starts Codex sessions. Codex defaults uses your existing approval and sandbox policy.", kind: .popup(NewAgentCommand.codexModes.map(\.label)), store: "ui"),
        SettingRow(id: "opencodePermissionMode", section: "Codex and opencode", title: "opencode permission mode", helper: "How Muya starts opencode sessions. A fresh install uses Bypass (--auto); opencode defaults uses your own opencode config.", kind: .popup(NewAgentCommand.opencodeModes.map(\.label)), store: "ui"),
        SettingRow(id: "autoSave", section: "Editor", title: "Auto-save files", helper: "Saves a changed file a moment after you stop typing.", kind: .toggle, store: "ui"),
        SettingRow(id: "spotlightRoots", section: "Command palette", title: "Search files in these folders", helper: "Comma-separated folders for the palette's “Files on this Mac” results. Empty: no file search.", kind: .text, store: "ui"),
        SettingRow(id: "debugLog", section: "Debug logging", title: "Log CyberArk + SSH connection steps", helper: "Writes the steps (never secrets) to the log file below.", kind: .toggle, store: "core"),
        SettingRow(id: "debugLogPath", section: "Debug logging", title: "Log file", helper: "Default: ~/.claude/muya-debug.log", kind: .text, store: "core"),
    ]

    public static func cleanupLabel(days: Int?) -> String {
        guard let days else { return "30 days" }
        return cleanupDays.firstIndex(of: days).map { cleanupChoices[$0] } ?? "\(days) days"
    }
}

/// The app's own preferences (theme, terminal font size, ...) in one JSON file, written atomically.
public final class UIPrefs: @unchecked Sendable {
    public static let defaults: [String: Any] = ["appearance": "System", "resumeOnLaunch": false, "openAtLogin": false, "spotlightRoots": "", "autoApprove": false, "autoSave": false, "terminalFontSize": 13, "permissionMode": NewAgentCommand.defaultMode, "codexPermissionMode": "default"]
    private let url: URL
    private let lock = NSLock()
    private var values: [String: Any]

    public init(url: URL) {
        self.url = url
        values = (try? Data(contentsOf: url)).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
    }

    public var fileURL: URL { url }

    public func get(_ key: String) -> Any? {
        lock.lock(); defer { lock.unlock() }
        return values[key] ?? Self.defaults[key]
    }

    public func string(_ key: String) -> String { (get(key) as? String) ?? "" }
    public func bool(_ key: String) -> Bool { (get(key) as? Bool) ?? false }
    public func int(_ key: String) -> Int { (get(key) as? NSNumber)?.intValue ?? 0 }

    /// P4 hook: every write is mirrored to ui-prefs.json under today's localStorage key (Prefs.swift).
    public var onSet: ((String, Any) -> Void)?

    private let queue = DispatchQueue(label: "muya.uiprefs", qos: .utility)
    private var timer: DispatchSourceTimer?
    private var dirty = false
    /// Number of times the file was written (tests assert a burst of changes costs one write).
    public private(set) var writeCount = 0

    /// The change is visible at once; the file follows a quarter second later on a private queue (a burst of changes is one
    /// write, and the main thread never waits for the disk). `flush()` writes now.
    public func set(_ key: String, _ value: Any) {
        onSet?(key, value)
        lock.lock()
        values[key] = value
        dirty = true
        lock.unlock()
        queue.async { [self] in
            if timer != nil { return }
            let t = DispatchSource.makeTimerSource(queue: queue)
            t.schedule(deadline: .now() + 0.25, leeway: .milliseconds(100))
            t.setEventHandler { [self] in timer?.cancel(); timer = nil; writeNow() }
            timer = t
            t.resume()
        }
    }

    /// Writes pending changes now (quit, losing focus, tests).
    public func flush() { queue.sync { timer?.cancel(); timer = nil; writeNow() } }

    private func writeNow() {
        lock.lock()
        guard dirty else { lock.unlock(); return }
        dirty = false
        let snapshot = values
        lock.unlock()
        guard let data = try? JSONSerialization.data(withJSONObject: snapshot, options: [.sortedKeys, .prettyPrinted]) else { return }
        do { try SecureFile.write(data, to: url); writeCount += 1 } catch { lock.lock(); dirty = true; lock.unlock() }
    }
}

// MARK: - Compact Schedules list (docs/prd-schedules-compact.md)

/// Running (or waiting) schedules first, then by next run (soonest first); schedules that are off or have no next run last.
public func sortedForList(_ jobs: [ScheduleJob]) -> [ScheduleJob] {
    func rank(_ j: ScheduleJob) -> Int { (j.running || j.queued) ? 0 : (j.enabled && j.nextRun != nil) ? 1 : 2 }
    return jobs.enumerated().sorted { a, b in
        let (x, y) = (a.element, b.element)
        if rank(x) != rank(y) { return rank(x) < rank(y) }
        if rank(x) == 1, x.nextRun != y.nextRun { return (x.nextRun ?? 0) < (y.nextRun ?? 0) }
        return a.offset < b.offset
    }.map(\.element)
}

/// "1 schedule · 1 on · 3 runs · 100% success" — the one-line replacement of the four stat tiles.
public func scheduleSummaryParts(_ jobs: [ScheduleJob]) -> [String] {
    func n(_ k: Int, _ w: String) -> String { "\(k) \(w)\(k == 1 ? "" : "s")" }
    let on = jobs.filter(\.enabled).count
    let total = jobs.reduce(0) { $0 + $1.runs }, ok = jobs.reduce(0) { $0 + $1.ok }
    var p = [n(jobs.count, "schedule"), "\(on) on", n(total, "run")]
    if total > 0 { p.append("\(Int((Double(ok) / Double(total) * 100).rounded()))% success") }
    return p
}

public enum ScheduleColumn: CaseIterable, Sendable { case enable, name, when, folder, last, next, runs, actions }

/// Column frames of the list for a given width. Low-priority columns drop out first (folder, runs, last, then when);
/// the switch, the name, the next run and the action buttons are always kept.
public enum ScheduleListLayout {
    public static let pad: CGFloat = 12, gap: CGFloat = 10
    static let fixed: [ScheduleColumn: CGFloat] = [.enable: 32, .last: 84, .next: 96, .runs: 84, .actions: 4 * 28 + 3 * 4]
    static let flexMin: [ScheduleColumn: CGFloat] = [.name: 190, .when: 150, .folder: 120]
    static let flexWeight: [ScheduleColumn: CGFloat] = [.name: 4, .when: 3, .folder: 2]
    static let dropOrder: [ScheduleColumn] = [.folder, .runs, .last, .when]

    public static func frames(width: CGFloat) -> [(ScheduleColumn, CGFloat, CGFloat)] {
        var shown = ScheduleColumn.allCases
        func need(_ cols: [ScheduleColumn]) -> CGFloat {
            cols.reduce(2 * pad) { $0 + (fixed[$1] ?? flexMin[$1] ?? 0) } + gap * CGFloat(cols.count - 1)
        }
        for d in dropOrder where need(shown) > width { shown.removeAll { $0 == d } }
        var extra = max(0, width - need(shown))
        let weights = shown.reduce(CGFloat(0)) { $0 + (flexWeight[$1] ?? 0) }
        let unit = weights > 0 ? extra / weights : 0
        extra = 0
        var x = pad
        var out: [(ScheduleColumn, CGFloat, CGFloat)] = []
        for c in shown {
            let w = fixed[c] ?? ((flexMin[c] ?? 0) + unit * (flexWeight[c] ?? 0))
            out.append((c, x, w)); x += w + gap
        }
        return out
    }
}
