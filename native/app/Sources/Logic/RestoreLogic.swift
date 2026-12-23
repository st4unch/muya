// Pure logic of the durable restore's app half (PRD update-keeps-sessions P2.6), kept free of AppKit so
// Tests/RestoreTests.swift can pin the exact state-line text and the allow-list shapes muyad accepts.

import Foundation

public struct RestoreStatus: Equatable, Sendable {
    public var pending = 0, done = 0, total = 0
    public var failed: [String] = []
    public var offered = false, suspended = false, running = false, disabled = false
    public var inFlight = 0
    public var cause: String?
    public var output = "restored"

    public init() {}

    public static func parse(_ v: Any) -> RestoreStatus? {
        guard let d = v as? [String: Any], let pending = (d["pending"] as? NSNumber)?.intValue else { return nil }
        var s = RestoreStatus()
        s.pending = pending
        s.done = (d["done"] as? NSNumber)?.intValue ?? 0
        s.total = (d["total"] as? NSNumber)?.intValue ?? 0
        s.failed = ((d["failed"] as? [[String: Any]]) ?? []).compactMap { $0["uuid"] as? String }
        s.offered = (d["offered"] as? Bool) ?? false
        s.suspended = (d["suspended"] as? Bool) ?? false
        s.running = (d["running"] as? Bool) ?? false
        s.disabled = (d["disabled"] as? Bool) ?? false
        s.inFlight = (d["in_flight"] as? NSNumber)?.intValue ?? 0
        s.cause = d["cause"] as? String
        s.output = (d["output"] as? String) ?? "restored"
        return s
    }
}

public struct RegistryEntry: Equatable, Sendable {
    public var uuid: String
    public var id: UInt64?
    public var pid: Int32?
    public var cwd: String
    public var kind: String
    public var agentSessionId: String?
    public var state: String
    public var mode: String?
    /// muyad checked the signature of these facts: only then do they carry a mode, and only then may the app sign them again.
    public var verified = false

    public init(uuid: String, id: UInt64? = nil, pid: Int32? = nil, cwd: String, kind: String = "shell", agentSessionId: String? = nil, state: String) {
        self.uuid = uuid; self.id = id; self.pid = pid; self.cwd = cwd; self.kind = kind; self.agentSessionId = agentSessionId; self.state = state
    }

    public static func parseList(_ v: Any) -> [RegistryEntry]? {
        guard let d = v as? [String: Any], let rows = d["sessions"] as? [[String: Any]] else { return nil }
        return rows.compactMap { r in
            guard let uuid = r["uuid"] as? String, let state = r["state"] as? String else { return nil }
            return RegistryEntry(uuid: uuid, id: (r["id"] as? NSNumber)?.uint64Value, pid: (r["pid"] as? NSNumber)?.int32Value, cwd: (r["cwd"] as? String) ?? "",
                                 kind: (r["kind"] as? String) ?? "shell", agentSessionId: r["agent_session_id"] as? String, state: state)
                .checked(mode: r["permission_mode"] as? String, verified: (r["verified"] as? Bool) ?? false)
        }
    }

    private func checked(mode: String?, verified: Bool) -> RegistryEntry {
        var e = self
        (e.mode, e.verified) = (verified ? mode : nil, verified)
        return e
    }

    /// What an earlier run of the app recorded for this tab.
    public var facts: AgentLaunch? { verified && kind != "shell" ? AgentLaunch(kind: kind, mode: mode, agentId: agentSessionId) : nil }

    /// The uuid of the one entry in the session's state (live, or exited once it has exited) with this ptyd id and pid; nil
    /// when none or several match (a stale entry of another ptyd process can repeat both), so the caller asks again later.
    public static func matchUUID(_ entries: [RegistryEntry], id: UInt64, pid: Int32, exited: Bool = false) -> String? {
        let hits = entries.filter { $0.id == id && $0.pid == pid && $0.state == (exited ? "exited" : "live") }
        return hits.count == 1 ? hits[0].uuid : nil
    }
}

public struct RestorePlaceholder: Equatable, Sendable {
    public var uuid: String
    public var name: String
    public var cwd: String
    public var kind: String
    public var state: String
}

public struct AgentLaunch: Equatable, Sendable {
    public var kind: String
    public var mode: String?
    public var agentId: String?
    public init(kind: String, mode: String?, agentId: String?) { self.kind = kind; self.mode = mode; self.agentId = agentId }

    // Built from the stored mode the command builder used, never from the typed text: a prompt cannot name the mode.
    public static func claude(mode stored: String?, resume id: String? = nil) -> AgentLaunch {
        AgentLaunch(kind: "claude", mode: NewAgentCommand.mode(for: stored).value, agentId: id.flatMap { RestoreLogic.safeId($0) ? $0 : nil })
    }
    public static func codex(mode stored: String?, resume id: String? = nil) -> AgentLaunch {
        AgentLaunch(kind: "codex", mode: NewAgentCommand.codexMode(for: stored).value, agentId: id.flatMap { RestoreLogic.safeId($0) ? $0 : nil })
    }
    public static func opencode(mode stored: String?, resume id: String? = nil) -> AgentLaunch {
        AgentLaunch(kind: "opencode", mode: NewAgentCommand.opencodeMode(for: stored).value, agentId: id.flatMap { RestoreLogic.safeId($0) ? $0 : nil })
    }
    public static let shell = AgentLaunch(kind: "shell", mode: nil, agentId: nil)
}

/// The launched agent runs as the terminal's foreground job: once a job was seen on two passes, the agent is gone when the
/// shell itself holds the tty on two passes (a later `vim` only delays that). Prompt helpers never hold the tty.
public struct AgentLiveness: Equatable, Sendable {
    public var candidate: Int32?
    public var seen = false
    public var misses = 0
    public var last: TimeInterval = -.infinity
    // annotatePass re-enters within milliseconds; passes closer than this count once.
    public static let spacing: TimeInterval = 1
    public init() {}

    // nil = the shell or its tty is gone (ptyd crash, failed handoff): a lost tab keeps the facts its restore needs.
    public mutating func step(shellGroup: Int32?, foreground: Int32?, now: TimeInterval) -> Bool {
        guard let sg = shellGroup, let fg = foreground, fg > 0 else { misses = 0; return false }
        guard now - last >= Self.spacing else { return false }
        last = now
        let job: Int32? = fg == sg ? nil : fg
        if seen { misses = job == nil ? misses + 1 : 0; return misses >= 2 }
        if let c = candidate, job == c { seen = true } else { candidate = job }
        return false
    }

    public static func atPrompt(shellGroup: Int32?, foreground: Int32?) -> Bool { shellGroup != nil && foreground == shellGroup }
}

/// POSIX-shell words of a typed line, for the debug and legacy paths that only hold a string. Anything beyond one simple
/// command (operators, substitutions, comments, open quotes) is nil, so the caller annotates nothing.
public enum ShellWords {
    public struct Word: Equatable, Sendable {
        public var text: String
        /// Nothing quoted or escaped: only such a word can be an option.
        public var bare: Bool
        /// Holds an expansion or a glob, so its value is not known until the shell runs it.
        public var dynamic: Bool
    }

    public static func split(_ line: String) -> [Word]? {
        var words: [Word] = [], cur = "", inWord = false, bare = true, dynamic = false
        var it = Array(line.unicodeScalars)[...]
        func end() { if inWord { words.append(Word(text: cur, bare: bare, dynamic: dynamic)) }; cur = ""; inWord = false; bare = true; dynamic = false }
        while let c = it.popFirst() {
            switch c {
            case " ", "\t": end()
            case "\n", "\r", ";", "&", "|", "<", ">", "(", ")", "`": return nil
            case "#" where !inWord: return nil
            case "'":
                inWord = true; bare = false
                guard let close = it.firstIndex(of: "'") else { return nil }
                cur.unicodeScalars.append(contentsOf: it[it.startIndex ..< close]); it = it[(close + 1)...]
            case "\"":
                inWord = true; bare = false
                var closed = false
                while let d = it.popFirst() {
                    if d == "\"" { closed = true; break }
                    if d == "`" { return nil }
                    if d == "$" { dynamic = true }
                    if d == "\\", let n = it.first, "$`\"\\\n".unicodeScalars.contains(n) { it.removeFirst(); cur.unicodeScalars.append(n); continue }
                    cur.unicodeScalars.append(d)
                }
                if !closed { return nil }
            case "\\":
                inWord = true; bare = false
                guard let n = it.popFirst() else { return nil }
                if n == "\n" { return nil }
                cur.unicodeScalars.append(n)
            default:
                if c == "$" || c == "*" || c == "?" || c == "[" || c == "{" || (c == "~" && !inWord) { dynamic = true }
                inWord = true; cur.unicodeScalars.append(c)
            }
        }
        end()
        return words
    }
}

public enum RestoreLogic {
    public enum Poll: Equatable { case fast, slow, idle }
    public static let fastPoll: TimeInterval = 0.5
    public static let slowPoll: TimeInterval = 2
    public static let idlePoll: TimeInterval = 3
    // A refused begin (`upgrading`, `PtydUnavailable` during an idle exchange) is retried, but not on every tick.
    public static let beginInterval: TimeInterval = 2

    public static func sessionsText(_ n: Int) -> String { n == 1 ? "1 session" : "\(n) sessions" }

    // `total` stays set after a pass ends, so only `pending` says whether a restore is under way.
    public static func stateLine(_ s: RestoreStatus?) -> String? {
        guard let s, !s.disabled, s.pending > 0 else { return nil }
        if s.offered { return "Restore paused — \(sessionsText(s.pending))" }
        return "Restoring \(sessionsText(s.total > 0 ? s.total : s.pending))"
    }

    public static func shouldBegin(_ s: RestoreStatus) -> Bool { s.pending > 0 && !s.offered && !s.running && !s.disabled }

    public static func poll(_ s: RestoreStatus?) -> Poll {
        guard let s, !s.disabled else { return .idle }
        if s.offered && s.pending > 0 { return .slow }
        if s.pending > 0 || s.running || s.inFlight > 0 { return .fast }
        return .idle
    }

    // A live entry not adopted yet keeps its row while restoring, so a session never disappears between its placeholder and its real row.
    // `names`: the session's own name from session-ui.json (P3.1), so a placeholder reads like the row it stands for.
    public static func placeholders(_ entries: [RegistryEntry], liveUUIDs: Set<String>, restoring: Bool, home: String, names: [String: String] = [:]) -> [RestorePlaceholder] {
        entries.compactMap { e in
            guard !liveUUIDs.contains(e.uuid) else { return nil }
            guard e.state == "pending_restore" || e.state == "spawning" || (restoring && e.state == "live") else { return nil }
            let name = names[e.uuid] ?? (e.cwd.isEmpty || e.cwd == home ? "Shell" : (e.cwd as NSString).lastPathComponent)
            return RestorePlaceholder(uuid: e.uuid, name: name, cwd: e.cwd.isEmpty ? home : e.cwd, kind: e.kind, state: e.state)
        }
    }

    public static func listCount(live: Int, placeholders: Int) -> Int { live + placeholders }

    // MARK: Annotation

    /// The facts of a tab in which `kind` is seen running conversation `id`; nil = nothing changes. The mode of an agent
    /// typed by hand is not known, so it restores with the agent's own defaults (for opencode a missing mode means `--auto`).
    public static func observed(_ now: AgentLaunch?, kind: String, id: String) -> AgentLaunch? {
        guard ["claude", "codex", "opencode"].contains(kind), safeId(id) else { return nil }
        guard var l = now, l.kind != "shell" else { return AgentLaunch(kind: kind, mode: kind == "claude" ? nil : "default", agentId: id) }
        guard l.kind == kind, l.agentId != id else { return nil }
        if let old = l.agentId {
            // muyad keeps no history: after its restart it can name only the first of a Codex tab's threads (ids grow with time).
            if kind == "opencode" || (kind == "codex" && id < old) { return nil }
        }
        l.agentId = id
        return l
    }

    static let claudeModes = ["manual", "acceptEdits", "plan", "auto"]
    static let claudeBypassFlag = "--dangerously-skip-permissions"
    // Options whose next word is their value, so that value is never read as an option of its own.
    static let claudeValueOptions: Set<String> = ["--permission-mode", "--resume", "-r", "--name", "-n", "--append-system-prompt", "--system-prompt",
        "--disallowedTools", "--disallowed-tools", "--allowedTools", "--allowed-tools", "--worktree", "-w", "--dangerously-load-development-channels",
        "--model", "--fallback-model", "--add-dir", "--session-id", "--settings", "--mcp-config", "--agent", "--agents", "--output-format",
        "--input-format", "--permission-prompt-tool", "--setting-sources", "--plugin-dir"]
    static let codexValueOptions: Set<String> = ["--sandbox", "-s", "--ask-for-approval", "-a", "--model", "-m", "--profile", "-p", "--cd", "-C",
        "--config", "-c", "--image", "-i", "--add-dir", "--enable", "--disable", "--local-provider"]

    static func isProgram(_ w: ShellWords.Word, _ name: String) -> Bool {
        !w.dynamic && (w.text == name || w.text.hasSuffix("/" + name))
    }

    /// A string-only launch (debug hooks, unconverted callers): top-level options of one simple command, else nil. A
    /// contradiction (two modes, two ids) drops that fact rather than guessing.
    public static func claudeLaunch(_ command: String) -> AgentLaunch? {
        guard let w = ShellWords.split(command), let first = w.first, isProgram(first, "claude") else { return nil }
        var mode: String?, bypass = false, id: String?, conflict = false, fork = false
        var i = 1
        while i < w.count {
            let o = w[i]; i += 1
            guard o.bare else { continue }
            if o.text == "--" { break }
            if o.text == claudeBypassFlag { bypass = true; continue }
            if o.text == "--fork-session" || o.text == "--continue" || o.text == "-c" { fork = true; continue }
            guard claudeValueOptions.contains(o.text) else { continue }
            guard i < w.count else { break }
            let v = w[i]; i += 1
            if o.text == "--permission-mode" {
                if !v.dynamic, claudeModes.contains(v.text), mode == nil || mode == v.text { mode = v.text } else { conflict = true }
            } else if o.text == "--resume" || o.text == "-r" {
                if !v.dynamic, safeId(v.text), id == nil || id == v.text { id = v.text } else { id = nil; fork = true }
            }
        }
        let m: String? = conflict || (bypass && mode != nil) ? nil : bypass ? "bypass" : mode
        return AgentLaunch(kind: "claude", mode: m, agentId: fork ? nil : id)
    }

    /// The Codex counterpart: `[env NAME=VALUE...] codex [resume|fork] <options> [<id>] [-- <prompt>]`.
    public static func codexLaunch(_ command: String) -> AgentLaunch? {
        guard var w = ShellWords.split(command)?[...] else { return nil }
        if let e = w.first, e.bare, e.text == "env" {
            w = w.dropFirst()
            while let a = w.first, a.text.contains("="), let n = a.text.split(separator: "=").first, n.allSatisfy({ $0.isLetter || $0 == "_" }) { w = w.dropFirst() }
        }
        guard let first = w.first, isProgram(first, "codex") else { return nil }
        w = w.dropFirst()
        var sub: String?
        if let s = w.first, s.bare, !s.text.hasPrefix("-") { sub = s.text; w = w.dropFirst() }
        var flags: [String] = [], id: String?, ids = 0, unknown = false
        while let o = w.first {
            w = w.dropFirst()
            if o.bare, o.text == "--" { break }
            if o.bare, o.text.hasPrefix("-") {
                if o.text == "--dangerously-bypass-approvals-and-sandbox" || o.text == "--approve-for-me" || o.text == "--worktree" { flags.append(o.text); continue }
                guard codexValueOptions.contains(o.text) else { continue }
                guard let v = w.first else { break }
                w = w.dropFirst()
                if ["--sandbox", "-s", "--ask-for-approval", "-a"].contains(o.text) { if v.dynamic { unknown = true } else { flags += [o.text, v.text] } }
                continue
            }
            ids += 1
            if sub == "resume", !o.dynamic { id = o.text }
        }
        let shape = flags.filter { $0 != "--worktree" }.joined(separator: " ")
        let hit = NewAgentCommand.codexModes.first { $0.flag == shape }
        return AgentLaunch(kind: "codex", mode: unknown ? nil : hit?.value, agentId: sub == "resume" && ids == 1 ? id.flatMap { safeId($0) ? $0 : nil } : nil)
    }

    // `launch` comes from the command builder; the parse is only for paths that never had one (debug hooks, attach).
    public static func resolve(launch: AgentLaunch?, command: String, codex: Bool) -> AgentLaunch? {
        launch ?? (codex ? codexLaunch(command) : claudeLaunch(command))
    }

    // Mirrors muyad's `registry::safe_id`: an id it would refuse makes the whole annotate fail.
    public static func safeId(_ s: String) -> Bool {
        let alnum: (UInt8) -> Bool = { ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) }
        return (1 ... 128).contains(s.utf8.count) && alnum(s.utf8.first!) && s.utf8.allSatisfy { alnum($0) || $0 == 45 || $0 == 95 }
    }

    // muyad overwrites every field on annotate, so the full set is always sent.
    public static func annotateParams(uuid: String, launch l: AgentLaunch) -> [String: Any]? {
        let id = l.agentId.flatMap { safeId($0) ? $0 : nil }
        var p: [String: Any] = ["uuid": uuid, "kind": l.kind]
        switch l.kind {
        case "claude":
            let mode = l.mode.flatMap { claudeModes.contains($0) || $0 == "bypass" ? $0 : nil }
            if let mode { p["permission_mode"] = mode }
            if let id {
                p["agent_session_id"] = id
                var argv = ["claude", "--resume", id]
                if mode == "bypass" { argv.append(claudeBypassFlag) } else if let mode { argv += ["--permission-mode", mode] }
                p["resume_argv"] = argv
            }
        case "codex":
            p["permission_mode"] = NewAgentCommand.codexMode(for: l.mode).value
            if let id { p["agent_session_id"] = id; p["resume_argv"] = ["codex", "resume", id] }
        case "opencode":
            p["permission_mode"] = NewAgentCommand.opencodeMode(for: l.mode).value
            if let id { p["agent_session_id"] = id; p["resume_argv"] = ["opencode", "--session", id] }
        case "shell": break
        default: return nil
        }
        return p
    }
}
