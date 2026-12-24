// App half of the durable restore (PRD update-keeps-sessions P2.6). Any connected app completes a pending plan, so
// the poll never stops while connected: a failed handoff re-links the same muyad without dropping the app's link.

import AppKit

final class RestoreTracker {
    var status: RestoreStatus?
    var placeholders: [RestorePlaceholder] = []
    // Gates the legacy resume-on-launch until the durable restore has said what it owns.
    var known = false
    var unsupported = false
    fileprivate var timer: Timer?
    fileprivate var ticking = false
    // A tick of an older link must not clear `ticking` or publish state for the new one.
    fileprivate var epoch = 0
    fileprivate var lastBegin = Date.distantPast
    fileprivate var waiters: [() -> Void] = []
    // The registry as it was when a restore was first seen under way, and who wants to know when that restore is over.
    var lost: [RegistryEntry]?
    fileprivate var doneWaiters: [([RegistryEntry]) -> Void] = []
    fileprivate var annotateScheduled = false
    fileprivate var idLookupAt = Date.distantPast
    fileprivate var idRetryScheduled = false
    // Each lookup runs `claude agents --json`; a tab whose conversation never shows up must stop costing that.
    fileprivate var idTries: [UInt64: Int] = [:]
    static let maxIdTries = 30
    var begins = 0, nows = 0, ticks = 0, annotations = 0
    var lastError: String?

    var line: String? { RestoreLogic.stateLine(status) }
    var offered: Bool { status.map { $0.offered && $0.pending > 0 } ?? false }
    // The legacy resume-on-launch would run these conversations a second time.
    var owned: Int { status.map { max($0.total, $0.pending) } ?? 0 }
}

extension Store {
    // Another path (the empty-list resync) may adopt a restored session before the next tick drops its row.
    var restorePlaceholders: [RestorePlaceholder] {
        let live = Set(sessions.compactMap(\.uuid))
        return restore.placeholders.filter { !live.contains($0.uuid) }
    }

    func restoreKick() {
        guard !mockMode else { restoreKnown(); return }
        restore.timer?.invalidate(); restore.timer = nil
        restore.epoch += 1
        restore.ticking = false
        restore.unsupported = false   // a takeover may have replaced a 1.3 muyad with one that restores
        restore.idTries = [:]   // ids restart at 1 with a new ptyd
        restore.lastBegin = .distantPast
        restoreTick()
        annotateSoon()
    }

    func whenRestoreKnown(_ body: @escaping () -> Void) {
        if restore.known { body() } else { restore.waiters.append(body) }
    }

    /// Runs `body` with the entries a restore found, once it has brought back what it can; at once without entries when
    /// there is no restore. A paused restore waits for "Restore now".
    func whenRestoreDone(_ body: @escaping ([RegistryEntry]) -> Void) {
        if restore.lost == nil { body([]) } else { restore.doneWaiters.append(body) }
    }

    private func restoreKnown() {
        guard !restore.known else { return }
        restore.known = true
        let w = restore.waiters; restore.waiters = []
        w.forEach { $0() }
    }

    // Registry and status are applied in one main-thread turn, so the rows never dip between two answers.
    func restoreTick() {
        guard connected, connection != nil, !restore.ticking, !restore.unsupported else { return }
        restore.ticking = true
        restore.ticks += 1
        let epoch = restore.epoch
        call("sessions.registry") { [weak self] reg in
            guard let self, self.restore.epoch == epoch else { return }
            if case .failure = reg, self.connection == nil { self.restore.ticking = false; return }   // a call without a link would start a service retry
            self.call("restore.status") { [weak self] st in
                guard let self, self.restore.epoch == epoch else { return }
                self.restore.ticking = false
                self.applyRestore(registry: reg, status: st)
            }
        }
    }

    private func scheduleRestoreTick(_ after: TimeInterval) {
        restore.timer?.invalidate()
        let t = Timer.scheduledTimer(withTimeInterval: after, repeats: false) { [weak self] _ in self?.restoreTick() }
        t.tolerance = after / 5
        restore.timer = t
    }

    private func applyRestore(registry: Result<Any, ClientError>, status: Result<Any, ClientError>) {
        guard case let .success(sv) = status, let st = RestoreStatus.parse(sv) else {
            if case let .failure(e) = status {
                restore.lastError = describe(e)
                if describe(e).contains("unknown method") { restore.unsupported = true; restoreKnown(); return }   // a 1.3 muyad
            }
            scheduleRestoreTick(RestoreLogic.idlePoll)
            return
        }
        let entries: [RegistryEntry] = { if case let .success(v) = registry { return RegistryEntry.parseList(v) ?? [] }; return [] }()
        let restoring = st.pending > 0 || st.running || st.inFlight > 0
        if restoring || entries.contains(where: { e in e.state == "live" && !sessions.contains { $0.uuid == e.uuid } }) { syncWithDaemonList() }
        fillUUIDs(entries)
        takeBackFacts(entries)
        if st.pending > 0, restore.lost == nil, !st.disabled { restore.lost = entries.filter { $0.state != "exited" } }
        let live = Set(sessions.compactMap(\.uuid))
        let rows = RestoreLogic.placeholders(entries, liveUUIDs: live, restoring: restoring, home: home, names: placeholderNames)
        if case let .success(v) = registry { uiRegistryAnswer(v, restoring: restoring, placeholders: Set(rows.map(\.uuid))) }
        let changed = rows != restore.placeholders || RestoreLogic.stateLine(st) != restore.line
        restore.placeholders = rows
        restore.status = st
        if changed { delegate?.storeDidChangeSessions(self) }
        restoreKnown()
        if let lost = restore.lost, !restoring {
            let w = restore.doneWaiters
            (restore.doneWaiters, restore.lost) = ([], nil)
            w.forEach { $0(lost) }
        }
        if RestoreLogic.shouldBegin(st), Date().timeIntervalSince(restore.lastBegin) >= RestoreLogic.beginInterval {
            restore.lastBegin = Date()
            restore.begins += 1
            call("restore.begin") { [weak self] r in if case let .failure(e) = r { self?.restore.lastError = describe(e) } }
        }
        annotateSoon()
        switch RestoreLogic.poll(st) {
        case .fast: scheduleRestoreTick(RestoreLogic.fastPoll)
        case .slow: scheduleRestoreTick(RestoreLogic.slowPoll)
        case .idle: scheduleRestoreTick(RestoreLogic.idlePoll)
        }
    }

    func restoreNow() {
        restore.nows += 1
        call("restore.now") { [weak self] r in
            guard let self else { return }
            if case let .failure(e) = r { self.restore.lastError = describe(e); Toasts.center?.show(title: "Could not restore", message: describe(e), seconds: 10) }
            self.restoreTick()
        }
    }

    // A claimed (spawning) entry is refused by muyad, so the row goes only on success.
    func closePlaceholder(_ uuid: String) {
        call("sessions.close", ["uuid": uuid]) { [weak self] r in
            guard let self else { return }
            switch r {
            case .success:
                self.restore.placeholders.removeAll { $0.uuid == uuid }
                self.forgetUI(uuid)
                self.delegate?.storeDidChangeSessions(self)
            case let .failure(e):
                Toasts.center?.show(title: "Could not close the session", message: describe(e), seconds: 8)
            }
            self.restoreTick()
        }
    }

    // MARK: Annotation (sessions.annotate)

    func noteAgentLaunch(_ s: SessionModel, launch: AgentLaunch?, command: String, codex: Bool = false) {
        guard let l = RestoreLogic.resolve(launch: launch, command: command, codex: codex) else { return }
        s.agentLaunch = l
        s.agentLive = AgentLiveness()
        annotateSoon()
    }

    /// The tab shell's process group and what holds its terminal: the foreground group, or a child in the shell's own group
    /// (`/bin/sh -c`, the non-zsh/bash launch, has no job control). nil when the shell is gone or a zombie.
    static func ttyGroups(_ pid: Int32) -> (shell: Int32, foreground: Int32)? {
        func info(_ p: Int32) -> proc_bsdinfo? {
            var i = proc_bsdinfo()
            let size = Int32(MemoryLayout<proc_bsdinfo>.size)
            return proc_pidinfo(p, PROC_PIDTBSDINFO, 0, &i, size) == size && i.pbi_status != UInt32(SZOMB) ? i : nil
        }
        guard let me = info(pid) else { return nil }
        let group = Int32(bitPattern: me.pbi_pgid), fg = me.e_tpgid > 0 ? Int32(bitPattern: me.e_tpgid) : -1
        guard fg == group else { return (group, fg) }
        var kids = [pid_t](repeating: 0, count: 64)
        let n = Int(max(0, proc_listchildpids(pid, &kids, Int32(kids.count * MemoryLayout<pid_t>.size))))
        let inline = kids.prefix(n).first { $0 > 0 && info($0).map { Int32(bitPattern: $0.pbi_pgid) == group } == true }
        return (group, inline ?? fg)
    }

    func annotateSoon() {
        guard !restore.annotateScheduled, !mockMode else { return }
        restore.annotateScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in
            guard let self else { return }
            self.restore.annotateScheduled = false
            self.annotatePass()
        }
    }

    /// A restored tab, or one of an earlier run, continues with the facts it has, so a later change (a new conversation, the
    /// agent's exit) is recorded without losing its mode. Already stored, so nothing is sent.
    private func takeBackFacts(_ entries: [RegistryEntry]) {
        for e in entries where e.state == "live" {
            guard let s = sessions.first(where: { $0.uuid == e.uuid }), !s.factsAsked else { continue }
            s.factsAsked = true
            if s.agentLaunch == nil, let f = e.facts { s.agentLaunch = f; s.annotated = f; s.agentLive = AgentLiveness() }
        }
    }

    /// `kind` is seen running conversation `id` in this tab, whoever started it. Not while the shell holds the terminal:
    /// what was seen is then older than the agent's exit.
    func noteAgentSeen(_ s: SessionModel, kind: String, id: String) {
        guard s.exited == nil, s.factsAsked, let l = RestoreLogic.observed(s.agentLaunch, kind: kind, id: id) else { return }
        guard let g = Self.ttyGroups(s.pid), !AgentLiveness.atPrompt(shellGroup: g.shell, foreground: g.foreground) else { return }
        if s.agentLaunch?.kind != l.kind { s.agentLive = AgentLiveness() }
        s.agentLaunch = l
    }

    // muyad overwrites every annotated field, so a pass works on full facts only: launched here, taken back or seen.
    private func annotatePass() {
        guard connected else { return }
        // A tab that is being restarted keeps its stored facts: its shell alone on the terminal is not the agent's exit.
        let now = ProcessInfo.processInfo.systemUptime
        let free = sessions.filter { s in s.uuid.map { !refresh.hold.held($0, now: now) } ?? true }
        for s in free {
            if let k = s.screen?.agentKind, let id = s.screen?.agentSessionId { noteAgentSeen(s, kind: k, id: id) }
        }
        let mine = free.filter { $0.exited == nil && $0.agentLaunch != nil }
        guard !mine.isEmpty else { return }
        // The facts would otherwise outlive the agent: a tab back at its shell prompt would restore as that agent.
        for s in mine where s.agentLaunch?.kind != "shell" {
            let g = Self.ttyGroups(s.pid)
            if s.agentLive.step(shellGroup: g?.shell, foreground: g?.foreground, now: ProcessInfo.processInfo.systemUptime) {
                if let id = s.agentLaunch?.agentId { onConversationEnded?(id) }
                s.agentLaunch = .shell
            }
        }
        if mine.contains(where: { $0.uuid == nil }) {
            call("sessions.registry") { [weak self] r in
                guard let self, case let .success(v) = r, let entries = RegistryEntry.parseList(v) else { return }
                let before = self.sessions.filter { $0.uuid == nil }.count
                self.fillUUIDs(entries)
                if self.sessions.filter({ $0.uuid == nil }).count < before { self.annotatePass() }
            }
        }
        for s in mine {
            guard let uuid = s.uuid, let want = s.agentLaunch else { continue }
            guard want != s.annotated, let params = RestoreLogic.annotateParams(uuid: uuid, launch: want) else { continue }
            s.annotated = want
            restore.annotations += 1
            call("sessions.annotate", params) { [weak self] r in
                if case let .failure(e) = r { s.annotated = nil; self?.restore.lastError = describe(e); NSLog("muya: sessions.annotate -> \(describe(e))") }
            }
        }
        lookUpClaudeIds(mine.filter { $0.agentLaunch?.kind == "claude" && $0.agentLaunch?.agentId == nil })
    }

    // `upgrade.status` would also name the id, but it runs `claude agents` on every call; this runs at most every 10 s.
    private func lookUpClaudeIds(_ all: [SessionModel]) {
        let waiting = all.filter { (restore.idTries[$0.id] ?? 0) < RestoreTracker.maxIdTries }
        guard !waiting.isEmpty, let rows = claudeAgentRows else { return }
        guard Date().timeIntervalSince(restore.idLookupAt) >= 10 else {
            if !restore.idRetryScheduled {
                restore.idRetryScheduled = true
                DispatchQueue.main.asyncAfter(deadline: .now() + 10) { [weak self] in self?.restore.idRetryScheduled = false; self?.annotateSoon() }
            }
            return
        }
        restore.idLookupAt = Date()
        for s in waiting { restore.idTries[s.id, default: 0] += 1 }
        rows { [weak self] list in
            guard let self else { return }
            for s in waiting where s.exited == nil && s.agentLaunch?.agentId == nil {
                let mine = list.filter { $0.status != "stopped" && $0.parentId == nil && ($0.pid.map { MainController.isDescendant($0, of: s.pid) } ?? false) }
                if mine.count == 1, RestoreLogic.safeId(mine[0].sessionId) { s.agentLaunch?.agentId = mine[0].sessionId }
            }
            self.annotateSoon()
        }
    }
}
