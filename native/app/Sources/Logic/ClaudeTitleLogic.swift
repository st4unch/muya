// A tab's name follows the name its Claude session was given inside Claude (`/rename`), as in classic Muya
// (src/App.tsx session poll, commit 0eb4f21). Pure rules, pinned by Tests/Faz4eTests.swift.

import Foundation

public enum ClaudeTitleLogic {
    /// How often the live tabs are compared with their Claude sessions (classic: 20 s).
    public static let pollEvery: TimeInterval = 20

    /// Spacing after `misses` runs in a row that never answered (no usable `claude`): 20 s, then 2, 4 … 64 min.
    public static func spacing(misses: Int) -> TimeInterval { misses == 0 ? pollEvery : 60 * Double(1 << min(misses, 6)) }

    /// The Claude session running in a tab: the one live, top-level row whose process is the tab's shell or below it.
    /// Two candidates are ambiguous and give none (RestoreState.lookUpClaudeIds uses the same rule).
    public static func row(forShell pid: Int32, in rows: [AgentRow], isDescendant: (Int32, Int32) -> Bool) -> AgentRow? {
        let mine = rows.filter { $0.status != "stopped" && $0.parentId == nil && !$0.isCodex && !$0.isOpencode && ($0.pid.map { isDescendant($0, pid) } ?? false) }
        return mine.count == 1 && RestoreLogic.safeId(mine[0].sessionId) ? mine[0] : nil
    }

    /// Claude's auto name: the folder, or `<folder>-N`. It reads as the project name, so the tab keeps its own.
    public static func isAutoName(_ name: String, cwd: String) -> Bool {
        let folder = (cwd as NSString).lastPathComponent
        guard !folder.isEmpty, folder != "/" else { return true }
        if name == folder { return true }
        guard name.hasPrefix(folder + "-") else { return false }
        let n = name.dropFirst(folder.count + 1)
        return !n.isEmpty && n.allSatisfy(\.isASCII) && n.allSatisfy(\.isNumber)
    }

    /// The name the tab should take, or nil to keep its own. `title` is the transcript's `/rename` (or agent name), which
    /// wins; else the `claude agents` row name. Classic's rule: adopt a non-empty, different name unless the tab was
    /// renamed in Muya or the name is Claude's auto name.
    public static func adopt(current: String, title: String?, row: AgentRow, userRenamed: Bool) -> String? {
        guard !userRenamed else { return nil }
        let t = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        // Capped before the comparison, or an over-long title would be re-adopted on every poll.
        let candidate = String((t.isEmpty ? row.name.trimmingCharacters(in: .whitespacesAndNewlines) : t).prefix(200))
        guard !candidate.isEmpty, candidate != current else { return nil }
        // A row without a cwd got its name from the short id (AgentRow.init): never a name anyone gave.
        if t.isEmpty, row.cwd.isEmpty || isAutoName(candidate, cwd: row.cwd) { return nil }
        if !t.isEmpty, !row.cwd.isEmpty, isAutoName(candidate, cwd: row.cwd) { return nil }
        return candidate
    }

    public enum Marked: Equatable { case keep, note(String), follow(String) }

    /// A tab that was renamed in Muya keeps that name until its conversation gets a newer one (`/rename`, the Sessions page):
    /// the name given last counts. `seen` is what `.note` said before: the conversation and the name it had then. Only for a
    /// `title` that was asked for successfully. `given` is the name Muya passed on to Claude: where another live session has it, Claude
    /// adds a word to it (`<name>-quiet-bubble`), and that is not a name anyone chose.
    public static func afterMuyaRename(seen: String?, title: String?, row: AgentRow, given: String? = nil) -> Marked {
        let t = String((title ?? "").trimmingCharacters(in: .whitespacesAndNewlines).prefix(200))
        let now = row.sessionId + " " + t   // a safe id has no space
        guard let seen, seen.hasPrefix(row.sessionId + " ") else { return .note(now) }
        if t.isEmpty || seen == now { return .keep }
        if let given, t.hasPrefix(given + "-") { return .note(now) }
        return !row.cwd.isEmpty && isAutoName(t, cwd: row.cwd) ? .note(now) : .follow(t)
    }
}
