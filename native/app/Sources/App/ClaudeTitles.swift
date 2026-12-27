// A tab's name follows a `/rename` done inside its Claude session (classic parity, ClaudeTitleLogic). Rides the 3 s
// directory refresh, runs at most every 20 s and only while some tab may hold a Claude; nothing here blocks the main thread.

import AppKit

extension Store {
    /// `force` (test hook) skips the 20 s spacing, not the other guards.
    func followClaudeTitles(force: Bool = false) {
        let since = Date().timeIntervalSince(titlePoll.at)
        // claudeAgentRows never answers a failed `claude agents`: a run still out after 60 s is over, and counts as a miss.
        if titlePoll.busy, since > 60 { titlePoll.busy = false; titlePoll.misses += 1 }
        guard uiMigrated, connected, !mockMode, !titlePoll.busy, let rows = claudeAgentRows else { return }
        guard force || since >= ClaudeTitleLogic.spacing(misses: titlePoll.misses) else { return }
        // A Claude typed at a prompt has no launch record and, in its default mode, no mode line: a busy shell counts too.
        let live = sessions.filter { s in
            guard s.exited == nil else { return false }
            if s.agentKind == "claude" || s.agentLaunch?.kind == "claude" { return true }
            let g = Self.ttyGroups(s.pid)
            return g != nil && !AgentLiveness.atPrompt(shellGroup: g?.shell, foreground: g?.foreground)
        }
        guard !live.isEmpty else { return }
        titlePoll.at = Date(); titlePoll.busy = true
        rows { [weak self] list in
            guard let self else { return }
            self.titlePoll.misses = 0
            var found: [(SessionModel, AgentRow)] = []
            for s in live where self.sessions.contains(where: { $0 === s }) {
                if let r = ClaudeTitleLogic.row(forShell: s.pid, in: list, isDescendant: MainController.isDescendant) { found.append((s, r)) }
            }
            // Also the one poll that notices a Claude typed by hand and a conversation changed inside the tab (/resume, /clear).
            for (s, r) in found { self.noteAgentSeen(s, kind: "claude", id: r.sessionId) }
            if !found.isEmpty { self.annotateSoon() }
            guard !found.isEmpty else { self.titlePoll.busy = false; return }
            self.call("sessions.titles", ["ids": found.map(\.1.sessionId)]) { [weak self] r in
                guard let self else { return }
                self.titlePoll.busy = false
                // An older muyad has no such method: the row names alone still apply.
                let asked = (try? r.get()) as? [String: String], titles = asked ?? [:]
                for (s, row) in found where self.sessions.contains(where: { $0 === s }) && s.exited == nil {
                    if self.ui.renamed.contains(s.uiKey) {
                        guard asked != nil else { continue }
                        switch ClaudeTitleLogic.afterMuyaRename(seen: self.ui.titleSeen[s.uiKey], title: titles[row.sessionId], row: row, given: self.givenToClaude[s.uiKey]) {
                        case .keep: break
                        case let .note(now):
                            // Claude's answer to the given name, or what it had before.
                            if let had = self.ui.titleSeen[s.uiKey], had != now { self.givenToClaude[s.uiKey] = nil }
                            self.ui.titleSeen[s.uiKey] = now; self.saveUISoon()
                        case let .follow(name):
                            self.ui.renamed.removeAll { $0 == s.uiKey }; self.ui.titleSeen[s.uiKey] = nil; self.givenToClaude[s.uiKey] = nil
                            self.setName(s, name)
                            self.delegate?.store(self, didUpdate: s)
                        }
                        continue
                    }
                    guard let name = ClaudeTitleLogic.adopt(current: s.name, title: titles[row.sessionId], row: row, userRenamed: false) else { continue }
                    self.setName(s, name)
                    self.delegate?.store(self, didUpdate: s)
                }
            }
        }
    }
}
