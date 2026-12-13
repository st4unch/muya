// AC19: "restart the background service now / later". The dialog, the Store side of the restart (talk to the old
// daemon, wait for launchd to bring the new one, open the sessions again from the resume plan) and the state both
// share (ServiceState).
//
// Later: the app reconnects with the daemon's own protocol version (Incompat.speak). Sessions keep running, untouched.
// Now:   `Upgrade` -> the daemon keeps a resume plan, ends the sessions and exits; launchd starts the new build; the
//        app reconnects, opens each session again in its folder (`claude --resume <id>` where it had a Claude
//        conversation) through the normal spawn path, then tells the daemon the plan is done (`upgrade.resume_done`).

import AppKit

/// Everything the AC19/AC21 screens need to know about the daemon link, kept apart from the Store's session state.
final class ServiceState: @unchecked Sendable {
    /// What the last failed connection meant (nil = connected or never failed).
    var problem: ServiceProblem?
    /// The skew detail of the last refusal, kept so the dialog can be opened again after "Later".
    var lastSkew: Incompat?
    /// A stale background service (another copy's muyad / ptyd) the user chose "Later" for; the menu entry reopens the dialog.
    var lastStale: StaleService?
    var staleDismissed = false
    /// Automatic takeover of a service that is not this copy's (ServiceTakeover); tests may switch it off to see the dialog first.
    var autoTakeover = true
    /// Only a real install (the user's own HOME, a .app bundle; or a test that says what "this copy" is) has services launchd restarts.
    /// For anything else (a dev build, a fake HOME, MUYA_SOCKET pointing at a hand-started muyad) the takeover, the stale-service check
    /// and the socket sweep do nothing: ending that daemon would leave nobody to start it again.
    var managedInstall = false
    /// A takeover was started in this run: a second mismatch goes straight to the dialog instead of looping.
    var takeoverTried = false
    /// The restart in progress is the automatic takeover (no dialog is up; a failure must open it).
    var takeoverRunning = false
    var takeoverStale: StaleService?
    var takeoverFailure: String?
    /// What the automatic takeover in progress replaces: a start that fails later (asynchronously) opens the dialog for it.
    var takeoverTarget: StaleService?
    /// Starts this copy's own services in place of the stale ones (SMAppService unregister + register); nil result = fine, else why not.
    var reregister: (Bool) -> String? = { _ in nil }
    /// Duplicate bundles with this app's identifier / a job that cannot spawn (BundleCopies). nil = not applicable (dev build, fake HOME).
    var bundleReport: () -> BundleReport? = { nil }
    /// Re-registers this copy with LaunchServices and drops the others from it; nil = fine, else what failed. The agents are registered again by the caller.
    var fixBundles: () -> String? = { nil }
    var bundleFixTried = false
    /// The user closed the duplicate-bundle dialog (Later / Escape): it does not come back in this launch (the "Muya" status line still says why).
    var bundlesDismissed = false
    /// "Use this copy's service" was pressed: the next successful connect ends the dialog; the deadline says when to give up.
    var fixingBundles = false
    var fixingDeadline = Date.distantPast
    /// Test hook: where the services should come from, instead of the ones inside the app bundle.
    var expectedMuyad: String?, expectedPtyd: String?
    /// This app's release, to compare with what muyad announces (nil = dev build, nothing to compare). Test hook may override.
    var expectedProduct: String? = ServiceIdentity.bundledProduct()
    /// The hello version the app uses instead of its own ("later"); nil = its own.
    var speak: ProtoVersion?
    /// Test hook (debug socket `skew on`): announce this major instead of the real one, as a newer app would.
    /// Cleared by a successful "Restart service", because the restarted daemons are then the new build.
    var simulatedAppMajor: UInt16?
    var restarting = false
    /// The restart's first request to the old daemon is out and not answered yet (`restarting` is set only after it).
    var start = RestartStart()
    var restartPlan: [LiveSession] = []
    var restartDeadline = Date.distantPast
    var waitsForApproval: () -> Bool = { false }
    var onProblem: ((ServiceProblem?) -> Void)?
    var onCompat: ((Bool) -> Void)?
    var onProgress: ((RestartPhase) -> Void)?
    /// After a restart the services were still another copy's (launchd started the old program again).
    var staleAfterRestart: StaleService?
    var reregisterError: String?
    // Recovery of a service that is not running (ServiceRecovery): counters since the last attempt, what the banner and the pages say.
    var failures = 0, attempts = 0
    var statusText: String?
    var lastRetry = Date.distantPast
    /// launchd lists the muyad job? (nil = cannot tell / not a real install)
    var jobLoaded: () -> Bool? = { nil }
    /// plist names of the agents whose socket answers nothing (the only ones worth registering again)
    var deadAgents: () -> [String] = { [] }
    /// Removes sockets nobody listens on (left behind by a booted-out job).
    var sweepSockets: () -> Void = { }
    /// Registers just these agents again (unregister + register); nil = fine / not applicable, else what macOS said.
    /// The Bool: a ptyd that may hold sessions is kept (its label is not booted out). Call `Store.reregisterOnly`, never this directly.
    var reregisterAgents: ([String], Bool) -> String? = { _, _ in nil }
    var phase: RestartPhase = .idle

    // PRD update-keeps-sessions P1.6: muyad restarts alone, a ptyd with sessions is never touched.
    /// How the restart in progress is carried out (nil = none yet).
    var takeoverPlan: ServiceTakeover.Plan?
    /// The muyad the app was connected to when the restart began: reaching it again is not the restarted service.
    var oldPeer: Int32?
    /// The `instance` id the old muyad gave in its `upgrade.begin` reply (nil: a 1.3 muyad, which has none).
    var oldInstance: String?
    /// Input is queued (InputHold), not sent, from just before `upgrade.begin` until the new muyad lists the sessions.
    var holdingInput = false
    /// The handoff fields of the last `upgrade.status`.
    var handoff = HandoffStatus()
    /// Does ptyd speak protocol 1.5 (the folder probe)? Read from the same `upgrade.status` answer (FolderAccess.swift).
    var ptyd = PtydAvailability.pending { didSet { if ptyd != oldValue { onPtyd?(ptyd) } } }
    /// The learned availability changed (the Folder access offer is re-evaluated; see Onboarding.offerFolderAccessIfNeeded).
    var onPtyd: ((PtydAvailability) -> Void)?
    #if MUYA_TEST_HOOKS
    /// Scripted `upgrade.status` answers for the offer's re-asks ("unknown,unknown,speaks"); consumed one per ask, then the real call.
    var ptydScript: [String] = []
    var ptydAsks = 0
    #endif
    #if MUYA_TEST_HOOKS
    var ptydRaw = ""
    #endif
    /// For the debug socket and the verify scripts: the `upgrade.begin` answer, what was re-registered, the pid signalled (1.3).
    var beginReply: [String: Any]?
    var lastReregistered: [String]?
    var signalled: Int32?
    var replaceJobs = 0, replaceAcks = 0, notDelivered = 0, heldTotal = 0
    /// Is ptyd's socket answering? (A live ptyd counts as busy whenever the sessions cannot be counted.)
    var ptydSocketAlive: () -> Bool = { true }
    #if MUYA_TEST_HOOKS
    /// Test hooks: the Phase 0 branch-2 behaviour (no agent re-registered while a session exists; the idle replacement then
    /// re-registers muyad too) and a withheld `ptyd.job_replaced`.
    var noReregisterWithSessions = false, muyadReregisterPending = false, withholdReplaceAck = false
    #endif
}

extension Store {
    var problem: ServiceProblem? { service.problem }
    var restarting: Bool { service.restarting }

    /// The version the next hello announces (nil = this build's own).
    var helloAnnounce: (major: UInt16, minor: UInt16)? {
        if let s = service.speak { return (s.major, s.minor) }
        return service.simulatedAppMajor.map { ($0, protoMinor) }
    }

    private func setProblem(_ p: ServiceProblem?) {
        guard p != service.problem else { return }
        service.problem = p
        if case let .versionSkew(info)? = p { service.lastSkew = info }
        if case let .staleService(st)? = p { service.lastStale = st }
        service.onProblem?(p)
    }

    private func progress(_ ph: RestartPhase) { service.phase = ph; service.onProgress?(ph) }

    /// What `upgrade.status` says about ptyd's protocol (folder access). A call that merely failed (link dropped) says nothing and
    /// leaves the last answer alone; "unknown method" from an old muyad is a definite `unknown`.
    func learnPtyd(_ result: Result<Any, ClientError>) {
        switch result {
        case let .success(v): service.ptyd = PtydAvailability.parse(upgradeStatus: v, error: nil)
        case let .failure(e):
            let text = describe(e)
            if text.contains("unknown method") { service.ptyd = PtydAvailability.parse(upgradeStatus: nil, error: text) }
        }
    }

    /// The same `upgrade.status` again, for the Folder access offer when the first answer never came.
    @MainActor func refreshPtyd(then done: @escaping @MainActor () -> Void) {
        #if MUYA_TEST_HOOKS
        service.ptydAsks += 1
        if !service.ptydScript.isEmpty {
            let a = service.ptydScript.removeFirst()
            let v: Any = a == "speaks" ? ["ptyd": ["major": 1, "minor": 5, "build": "t"]] : a == "tooold" ? ["ptyd": ["major": 1, "minor": 4, "build": "t"]] : ["ptyd": NSNull()]
            learnPtyd(.success(v)); done(); return
        }
        #endif
        call("upgrade.status") { [weak self] r in self?.learnPtyd(r); done() }
    }

    /// A connect succeeded (the daemon answered `list`): that is the only proof the service runs.
    /// muyad serves without ptyd (AC21), so "connected" alone proves nothing: `upgrade.status` makes it try the link and
    /// says whether it worked. Not linked -> the onboarding screen, polled every 2 s over this same connection (the poll
    /// is also what lets muyad adopt ptyd the moment the user approves it).
    func serviceConnected() {
        service.failures = 0; service.attempts = 0; service.statusText = nil; service.reregisterError = nil
        call("upgrade.status") { [weak self] result in
            guard let self else { return }
            #if MUYA_TEST_HOOKS
            self.service.ptydRaw = String(describing: result).prefix(400).description
            #endif
            self.learnPtyd(result)
            if case let .success(v) = result, let h = HandoffStatus.parse(v) {
                self.service.handoff = h
                if h.deferred { NSLog("muya: ptyd deferred (\(h.deferredReason ?? "?")): \(ServiceCopy.deferredNote(reason: h.deferredReason))") }
            }
            if case let .success(v) = result, let d = v as? [String: Any], (d["ptyd_linked"] as? Bool) == false {
                // A handoff or an idle replacement holds the link for a moment: that is not "not approved".
                if !self.service.handoff.linkBusy { self.setProblem(.needsApproval) }
                self.reconnectTimer?.invalidate()
                self.reconnectTimer = Timer.scheduledTimer(withTimeInterval: ReconnectPolicy.delay(onboarding: true, restarting: false), repeats: false) { [weak self] _ in
                    self?.serviceConnected()
                }
                self.reconnectTimer?.tolerance = 0.5
                return
            }
            self.serviceReady(status: result)
        }
    }

    /// Are the running muyad and muya-ptyd the ones inside this app? (Same protocol does not mean same copy: see ServiceIdentity.)
    /// The daemon pid is the other end of our socket; ptyd is the parent of a live session's shell.
    func staleServices(sessions: [LiveSession]) -> StaleService? {
        staleCandidates(sessions: sessions).reduce(nil) { found, st in found == nil || ServiceIdentity.worst(found!.verdict, st.verdict) != found!.verdict ? st : found }
    }

    /// Each program judged on its own: muyad first, then ptyd (a ptyd verdict needs a live session, its shell's parent).
    /// `ptyd_replace_required` adds the ptyd even when its path looks right.
    func staleCandidates(sessions: [LiveSession]) -> [StaleService] {
        let live = sessions.filter { $0.exited == nil }
        let muyadWant = service.expectedMuyad ?? ServiceIdentity.bundled("muyad"), ptydWant = service.expectedPtyd ?? ServiceIdentity.bundled("muya-ptyd")
        var found: [StaleService] = []
        func consider(_ v: ServiceIdentity.Verdict, _ program: String, replaceRequired: Bool = false) {
            guard replaceRequired || (v != .unknown && v != .current) else { return }
            found.append(StaleService(verdict: v, program: program, sessions: live, appPath: (service.expectedMuyad ?? ServiceIdentity.bundled("muyad")).map(ServiceTakeover.bundlePath(ofProgram:)),
                                      appVersion: service.expectedProduct, daemonVersion: connection.flatMap { ServiceTakeover.productOf(serverBuild: $0.serverBuild) }, takeoverFailure: service.takeoverFailure,
                                      replaceRequired: replaceRequired, daemonMinor: connection?.serverMinor,
                                      skewActive: service.speak != nil || service.simulatedAppMajor != nil))
        }
        if let conn = connection {
            var v = conn.peerPID.map { ServiceIdentity.verdict(pid: $0, expected: muyadWant) } ?? .unknown
            // The path cannot decide (unreadable, or it looks right): the release the daemon announces still can.
            if v == .unknown || v == .current {
                let b = ServiceIdentity.buildVerdict(serverBuild: conn.serverBuild, product: service.expectedProduct)
                if b != .unknown && b != .current { v = b }
            }
            consider(v, "muyad")
        }
        var ptydVerdict = ServiceIdentity.Verdict.unknown
        if let shell = live.first?.pid, let ptyd = ServiceIdentity.parentPID(of: shell) { ptydVerdict = ServiceIdentity.verdict(pid: ptyd, expected: ptydWant) }
        consider(ptydVerdict, ServiceTakeover.ptydProgram, replaceRequired: service.handoff.replaceRequired)
        return found
    }

    /// What to do about the running services: the first takeover wins (it keeps the sessions), else the first dialog.
    /// A ptyd of another copy with live sessions is kept: no takeover, no dialog.
    func serviceDecision(sessions: [LiveSession], takeoverTried: Bool, autoEnabled: Bool) -> (StaleService, ServiceTakeover.Decision)? {
        let live = sessions.filter { $0.exited == nil }.count
        var dialog: (StaleService, ServiceTakeover.Decision)?
        for st in staleCandidates(sessions: sessions) {
            let d = ServiceTakeover.decide(verdict: st.verdict, takeoverTried: takeoverTried, autoEnabled: autoEnabled, program: st.program, liveSessions: live, ptydReplaceRequired: st.replaceRequired)
            switch d {
            case .takeover: return (st, d)
            case .dialog: if dialog == nil { dialog = (st, d) }
            case .keep: NSLog("muya: \(st.program) of another copy keeps running: it holds \(live) session(s)")
            case .use: break
            }
        }
        return dialog
    }

    /// Can ptyd hold a live session right now? Decides whether a re-registration may touch the ptyd job.
    var ptydBusy: Bool {
        ServiceTakeover.ptydMayHoldSessions(ptydAlive: service.ptydSocketAlive(), muyadConnected: connected, liveSessions: sessions.filter { $0.exited == nil }.count)
    }

    /// Every re-registration of single agents goes through here: a ptyd that may hold sessions is never re-registered or booted out.
    @discardableResult
    func reregisterOnly(_ plists: [String]) -> String? {
        let busy = ptydBusy
        let list = ServiceTakeover.agentsToReregister(requested: plists, ptydBusy: busy)
        service.lastReregistered = list
        if list.isEmpty && !plists.isEmpty { NSLog("muya: not re-registering \(plists): ptyd may hold sessions"); return nil }
        return service.reregisterAgents(list, busy)
    }

    /// The automatic takeover could not start (old service too old, or it refused): ask, with what the restart said.
    private func takeoverNotStarted() {
        guard service.takeoverRunning, let st = service.takeoverTarget else { return }
        service.takeoverRunning = false
        var failed = st; failed.takeoverFailure = service.phase.text; service.takeoverFailure = service.phase.text
        showTakeoverDialog(failed)
    }

    /// The restart's start failed: the dialog says why, or (automatic takeover) the dialog for the takeover opens.
    private func startFailed(_ text: String) {
        progress(.failed(text))
        takeoverNotStarted()
    }

    /// The automatic takeover did not work: the dialog with the one-click "Use this copy's service" (and the reason).
    private func showTakeoverDialog(_ st: StaleService) {
        var s = st; s.takeoverFailure = service.takeoverFailure
        service.phase = .idle
        setProblem(nil)
        setProblem(.staleService(s))
        service.onCompat?(true)
    }

    private func serviceReady(status: Result<Any, ClientError>) {
        var sessions: [LiveSession] = []
        if case let .success(v) = status, let d = v as? [String: Any], let arr = d["sessions"] as? [Any] { sessions = arr.compactMap { try? Control.live($0) } }
        if service.fixingBundles {   // "Use this copy's service" worked: the service answers
            service.fixingBundles = false; service.bundleFixTried = false
            NSLog("muya: bundle fix done, the background service answers")
            progress(.finished(resumed: 0))
            setProblem(nil)
            service.onCompat?(false)
            return
        }
        // The restart's start is out: its answer decides what follows. Deciding again now (takeover tried) would open the dialog.
        if service.start.pending { NSLog("muya: service status while the restart start waits: left to its answer"); return }
        if service.restarting, service.takeoverPlan == .liveMuyad || service.takeoverPlan == .muyadOnlyNoUpgrade, !restartProven(status) {
            if Date() < service.restartDeadline { detachForRestart(); return }   // still the old muyad, or not whole yet: keep holding
            service.restarting = false
            dropHeldInput()
            progress(.failed("The new background service did not show up within a minute. Quit Muya and open it again."))
            return
        }
        if service.restarting {
            // The restart finished: the services that answer now must be this copy's. If they are not, say so instead of looping.
            service.staleAfterRestart = serviceDecision(sessions: sessions, takeoverTried: false, autoEnabled: true).flatMap { $0.1 == .takeover ? $0.0 : nil }
            if service.takeoverRunning {
                service.takeoverRunning = false
                if let st = service.staleAfterRestart { service.takeoverFailure = service.reregisterError ?? "the other copy's service started again"; service.takeoverStale = st; service.staleAfterRestart = nil }
            }
            setProblem(nil)
            service.onCompat?(service.speak != nil)
            finishRestart()
            return
        }
        if service.managedInstall, !service.staleDismissed, let (st, decision) = serviceDecision(sessions: sessions, takeoverTried: service.takeoverTried, autoEnabled: service.autoTakeover) {
            if decision == .takeover {
                service.takeoverTried = true; service.takeoverRunning = true; service.takeoverTarget = st
                restartService(target: st)
                if service.takeoverPlan == .requestPtydReplace { service.takeoverRunning = false; setProblem(nil); return }   // muyad replaces the idle ptyd
                if !service.restarting && !service.start.pending { takeoverNotStarted() }   // could not even start (too old, nothing to do)
                return
            }
            var shown = st
            if service.takeoverTried { shown.takeoverFailure = service.takeoverFailure ?? "the other copy's service is still the one running" }
            setProblem(.staleService(shown))
            service.onCompat?(true)
            return
        }
        setProblem(nil)
        service.onCompat?(service.speak != nil || service.lastStale != nil && service.staleDismissed)
    }

    /// A connect failed. Skew waits for the user's choice; everything else retries (slowly while onboarding).
    func serviceFailed(_ error: Error) {
        if service.restarting {
            if Date() < service.restartDeadline { scheduleReconnect(); return } // launchd is still bringing the daemons back
            service.restarting = false
            drainHeldInput()   // nowhere to send it: reported as not delivered
            progress(.failed("The service did not come back within a minute. Quit Muya and open it again, or check System Settings > General > Login Items."))
        }
        if service.fixingBundles {
            if Date() < service.fixingDeadline { scheduleReconnect(); return }
            service.fixingBundles = false
            progress(.failed("The background service still did not start. Open System Settings › General › Login Items & Extensions and switch Muya off and on, then press Try again."))
        }
        let p = ServiceProblem.classify(error, loginItemWaitsForApproval: service.waitsForApproval())
        // The duplicate-bundle dialog is up: a plain "unreachable" must not replace it (it would flicker on every retry).
        if case .brokenBundles? = service.problem, case .unreachable = p { scheduleReconnect(); return }
        setProblem(p)
        if case .versionSkew = p { return }
        recoverIfNeeded(error: error, problem: p)
        scheduleReconnect()
    }

    /// The socket is dead although nothing says "not approved": launchd may have lost the job (booted out, app moved or replaced).
    /// After a short grace, clear dead sockets and register this copy's agents again; after two tries say precisely what is wrong.
    private func recoverIfNeeded(error: Error, problem: ServiceProblem) {
        var isSocket = false
        if let e = error as? ClientError, case .socket = e { isSocket = true }
        if case .unreachable = problem {} else { return }
        // Only a real install may repair the background service. A dev build, a fake HOME or a hand-started daemon has
        // no launchd job of its own: re-registering agents or bundles from here would touch the INSTALLED Muya's
        // registrations, and the "switch Muya on under Allow in the Background" text would send the user to change the
        // installed app's setting because of a copy that never had a service. Such a build just says it is not connected.
        guard service.managedInstall else {
            let text = ServiceCopy.noServiceHere
            service.statusText = text
            delegate?.store(self, connectionChanged: false, message: text)
            return
        }
        service.failures += 1
        let action = ServiceRecovery.plan(isSocketError: isSocket, approvalPending: false, jobLoaded: service.jobLoaded(), failures: service.failures,
                                          attempts: service.attempts, detail: service.reregisterError)
        // A second bundle with our identifier / a job that cannot spawn: fix at the first failure (startup), never leave "Starting…".
        if (service.failures == 1 && service.attempts == 0) || { if case .restart = action { return true }; if case .giveUp = action { return true }; return false }(),
           !service.fixingBundles, let report = service.bundleReport() {
            switch BundleCopies.decide(report: report, servicesDown: true, fixTried: service.bundleFixTried) {
            case .ok: break
            case .reregister:
                service.bundleFixTried = true
                NSLog("muya: found \(report.copies.count) bundle(s) with this app's identifier (\(report.copies.map(\.path).joined(separator: ", "))), job spawnFailed=\(report.spawnFailed): re-registering this copy")
                if let why = service.fixBundles() { service.reregisterError = why; NSLog("muya: bundle fix failed: \(why)") }
                let dead = service.deadAgents()
                if let why = reregisterOnly(dead) { service.reregisterError = why }
                service.statusText = ServiceCopy.starting
                delegate?.store(self, connectionChanged: false, message: ServiceCopy.starting)
                return
            case .dialog:
                var r = report; r.failure = service.reregisterError ?? "the service did not start from this copy"
                service.statusText = ServiceCopy.bundlesStatus
                if BundleCopies.offer(dismissed: service.bundlesDismissed) == .dialog {
                    NSLog("muya: bundle fix did not hold, asking (\(r.failure ?? ""))")
                    setProblem(.brokenBundles(r))
                }
                delegate?.store(self, connectionChanged: false, message: ServiceCopy.bundlesStatus)
                return
            }
        }
        switch action {
        case .wait: break
        case .restart:
            service.attempts += 1; service.failures = 0
            service.statusText = ServiceCopy.starting
            service.sweepSockets()
            let dead = service.deadAgents()
            service.reregisterError = dead.isEmpty ? nil : reregisterOnly(dead)
            if service.waitsForApproval() { setProblem(.needsApproval) }
        case let .giveUp(text):
            service.statusText = text
            setProblem(.unreachable(text))
        }
        delegate?.store(self, connectionChanged: false, message: service.statusText ?? "\(error)")
    }

    /// The dialog's "Use this copy's service" for duplicate bundles: LaunchServices + all agents registered again from this copy
    /// (also when macOS says they are already enabled), then connect. Nothing runs (the services are down), so no session is cut.
    func fixBundlesNow() {
        progress(.restarting)
        service.bundleFixTried = true
        var why = service.fixBundles()
        if why == nil { why = service.reregister(ptydBusy) }
        if let why { NSLog("muya: bundle fix failed: \(why)"); progress(.failed("Could not register this copy (\(why)). Quit Muya, move the other copy to the Trash, then sign out of macOS and in again.")); return }
        service.sweepSockets()
        service.fixingBundles = true
        service.fixingDeadline = Date().addingTimeInterval(30)
        service.failures = 0; service.attempts = 0
        connect()
    }

    /// The user (or a page that found no service) asks again: start the recovery from the top and connect now.
    /// `keepStatus`: a page asking is a quiet retry; what the user was told (e.g. the Login Items fix) stays until the new attempt says otherwise.
    func retryService(minInterval: TimeInterval = 0, keepStatus: Bool = false) {
        guard !connected, !service.restarting, !mockMode else { return }
        guard Date().timeIntervalSince(service.lastRetry) >= minInterval else { return }
        service.lastRetry = Date()
        service.failures = 0; service.attempts = 0
        if !keepStatus || service.statusText == nil { service.statusText = ServiceCopy.starting }
        delegate?.store(self, connectionChanged: false, message: service.statusText ?? ServiceCopy.starting)
        connect()
    }

    /// "Later" on the dialog: keep the running daemon, talk to it in the version it knows.
    func chooseLater() {
        if case .staleService? = service.problem {   // keep everything running; the menu entry brings the dialog back
            service.staleDismissed = true
            setProblem(nil)
            service.onCompat?(true)
            return
        }
        guard case let .versionSkew(info)? = service.problem ?? service.lastSkew.map(ServiceProblem.versionSkew) else { return }
        service.speak = Self.compatVersion(info)
        setProblem(nil)
        connect()
    }

    /// The hello that keeps a daemon of another major usable; a daemon too old to say gets major 1 / minor 0.
    static func compatVersion(_ info: Incompat) -> ProtoVersion {
        info.speak.major == 0 ? ProtoVersion(major: 1, minor: 0, build: "") : info.speak
    }

    /// "Restart service" and the automatic takeover (`target` nil = the service the dialog shows). muyad restarts alone and every
    /// session stays; only a version skew or a ptyd the release must replace takes the legacy restart (ServiceTakeover.plan).
    func restartService(target: StaleService? = nil) {
        guard !service.start.pending else { NSLog("muya: restart not started again: the previous start still waits for the service"); return }
        if !connected {
            if case let .versionSkew(info)? = service.problem { service.speak = Self.compatVersion(info) }
            else if let info = service.lastSkew { service.speak = Self.compatVersion(info) }
            connect()
        }
        guard connected, let conn = connection else { progress(.failed("The background service is not reachable. Try again in a moment.")); return }
        var skew = service.speak != nil || service.simulatedAppMajor != nil
        if case .versionSkew? = service.problem { skew = true }
        var st = target
        if st == nil, case let .staleService(shown)? = service.problem { st = shown }
        if st == nil, service.staleDismissed { st = service.lastStale }
        let live = sessions.filter { $0.exited == nil }.count
        let plan: ServiceTakeover.Plan = skew || st == nil ? .fullRestart
            : ServiceTakeover.plan(program: st!.program, daemonMinor: conn.serverMinor, liveSessions: live, forcePtyd: st!.replaceRequired)
        service.takeoverPlan = plan
        NSLog("muya: restart plan \(plan) for \(st?.program ?? "the service") (daemon minor \(conn.serverMinor), \(live) live sessions)")
        switch plan {
        case .liveMuyad: liveRestart(conn, live: live)
        case .muyadOnlyNoUpgrade: muyadOnlyRestart(conn)
        case .requestPtydReplace:
            call("ptyd.request_replace", ["reason": "job_stale"]) { r in NSLog("muya: ptyd.request_replace -> \(r)") }
        case .nothing: progress(.failed("The terminal service holds running sessions, so it is not restarted. Nothing was changed."))
        case .fullRestart: legacyRestart(conn)
        }
    }

    /// Protocol 1.4: muyad parks every terminal in ptyd and exits; only the muyad agent is registered again; ptyd and its
    /// sessions are untouched (no `dropAllSessions`). Input typed meanwhile is held and sent once the new muyad lists the sessions.
    private func liveRestart(_ conn: MuyadConnection, live: Int) {
        progress(.restarting)
        service.holdingInput = true
        guard let token = service.start.begin() else { return }
        let peer = conn.peerPID
        // Barrier: muyad answers `list` on the worker that delivers input, so everything typed before this is in ptyd.
        answerWithin(5, { conn.send(.list, completion: $0) }) { [weak self] _ in
            guard let self, self.service.start.current(token) else { return }
            // D27: upgrade.begin first waits for a running handoff (its timeouts, ~22 s), so the main thread never waits for it.
            answerWithin(30, { conn.call("upgrade.begin", completion: $0) }) { [weak self] r in
                guard let self, self.service.start.settle(token) else { return }
                self.beginAnswered(r, peer: peer, live: live)
            }
        }
    }

    private func beginAnswered(_ r: Result<Any, ClientError>, peer: Int32?, live: Int) {
        let begin: [String: Any]
        switch r {
        case let .success(v): begin = v as? [String: Any] ?? [:]
        case let .failure(e):
            drainHeldInput()
            startFailed("The service did not accept the restart (\(e)). Nothing was changed.")
            return
        }
        service.beginReply = begin
        service.oldInstance = begin["instance"] as? String
        NSLog("muya: upgrade.begin -> \(begin)")
        awaitRestartedService(oldPeer: peer)
        var reregisterMuyad = true
        #if MUYA_TEST_HOOKS
        if service.noReregisterWithSessions && live > 0 { service.muyadReregisterPending = true; reregisterMuyad = false }
        #endif
        if reregisterMuyad, let why = reregisterOnly([ServiceTakeover.muyadPlist]) { service.reregisterError = why }
        detachForRestart()
    }

    /// Protocol 1.3 (the first update from 5.0.12 or older): `Upgrade` would end the sessions, so none is sent. The muyad agent
    /// is registered again and, if the process the app was connected to still runs, that one pid gets SIGTERM.
    private func muyadOnlyRestart(_ conn: MuyadConnection) {
        progress(.restarting)
        service.holdingInput = true
        guard let token = service.start.begin() else { return }
        let peer = conn.peerPID, born = peer.flatMap(ServiceIdentity.startTime(of:))
        answerWithin(5, { conn.send(.list, completion: $0) }) { [weak self] _ in
            guard let self, self.service.start.settle(token) else { return }
            self.service.beginReply = nil
            self.service.oldInstance = nil
            self.awaitRestartedService(oldPeer: peer)
            if let why = self.reregisterOnly([ServiceTakeover.muyadPlist]) { self.service.reregisterError = why }
            self.detachForRestart()
            if ServiceTakeover.shouldSignal(peer: peer, startedBefore: born, startedNow: peer.flatMap(ServiceIdentity.startTime(of:))), let p = peer {
                kill(p, SIGTERM)
                self.service.signalled = p
                NSLog("muya: sent SIGTERM to the 1.3 muyad pid \(p) (no Upgrade: its sessions stay in ptyd)")
            }
        }
    }

    private func awaitRestartedService(oldPeer: Int32?) {
        service.oldPeer = oldPeer
        service.restarting = true
        service.restartPlan = []
        service.restartDeadline = Date().addingTimeInterval(ReconnectPolicy.restartTimeout)
        service.speak = nil
        service.simulatedAppMajor = nil
        service.onCompat?(false)
    }

    /// An rpc answered on the reader thread; never call from it.
    static func blockingCall(_ conn: MuyadConnection, _ method: String, _ params: [String: Any] = [:], timeout: TimeInterval) -> Result<Any, ClientError> {
        let sem = DispatchSemaphore(value: 0)
        nonisolated(unsafe) var out: Result<Any, ClientError> = .failure(.timeout)
        conn.call(method, params) { r in out = r; sem.signal() }
        return sem.wait(timeout: .now() + timeout) == .success ? out : .failure(.timeout)
    }

    /// The legacy restart (needs `Upgrade`, minor 3): it ends every session; the resume plan opens them again.
    private func legacyRestart(_ conn: MuyadConnection) {
        guard conn.serverMinor >= minorUpgrade else {
            startFailed("The running background service is too old to be restarted from here. Quit Muya, then sign out and in again, or restart the Mac.")
            return
        }
        progress(.restarting)
        guard let token = service.start.begin() else { return }
        // muyad tells ptyd under its request lock, which a running handoff holds: the main thread never waits for it.
        answerWithin(15, { conn.send(.upgrade, completion: $0) }) { [weak self] r in
            guard let self, self.service.start.settle(token) else { return }
            self.upgradeAnswered(r)
        }
    }

    private func upgradeAnswered(_ r: Result<Control, ClientError>) {
        let reply: Control
        switch r {
        case let .success(.error(code, message)):
            startFailed("The service did not accept the restart (\(ClientError.server(code: code, message: message))). Nothing was changed.")
            return
        case let .success(c): reply = c
        case let .failure(e):
            startFailed("The service did not accept the restart (\(e)). Nothing was changed.")
            return
        }
        guard case let .upgrading(plan, _) = reply else { startFailed("The service answered something unexpected. Nothing was changed."); return }
        service.restartPlan = plan
        service.restarting = true
        service.restartDeadline = Date().addingTimeInterval(ReconnectPolicy.restartTimeout)
        service.speak = nil
        service.simulatedAppMajor = nil // the restarted daemons are the new build
        // launchd starts whatever its job points at: after the daemon left, point the job at THIS copy (no-op without a real bundle / HOME).
        // `Upgrade` ended every session, so the ptyd job may be registered again too.
        if let why = service.reregister(false) { service.reregisterError = why }
        service.onCompat?(false)
        dropAllSessions() // the daemon ended them; the plan has what to open again
        scheduleReconnect()
    }

    /// The new daemons answer: open every session of the plan again, then tell the daemon it is done.
    private func finishRestart() {
        if service.takeoverPlan == .liveMuyad || service.takeoverPlan == .muyadOnlyNoUpgrade { finishLiveRestart(); return }
        call("upgrade.resume_plan") { [weak self] result in
            guard let self else { return }
            var plan = self.service.restartPlan // the answer to `Upgrade`; the daemon's file wins when it has one
            if case let .success(v) = result, let p = ResumeStep.parsePlan(v) { plan = p }
            let steps = ResumeStep.steps(plan, home: self.home, mode: self.permissionMode, claude: self.claudeProgram) { var d: ObjCBool = false; return FileManager.default.fileExists(atPath: $0, isDirectory: &d) && d.boolValue }
            self.progress(.resuming(done: 0, total: steps.count))
            for (i, step) in steps.enumerated() {
                if let cmd = step.command { self.openShell(cwd: step.cwd, name: step.name, typing: cmd, launch: step.launch) } else { self.spawn(cwd: step.cwd, name: step.name) }
                self.progress(.resuming(done: i + 1, total: steps.count))
            }
            self.call("upgrade.resume_done") { _ in }
            self.service.restarting = false
            self.service.restartPlan = []
            if let st = self.service.takeoverStale {   // the automatic takeover did not take: sessions are back, now ask
                self.service.takeoverStale = nil
                self.showTakeoverDialog(st)
                return
            }
            if let st = self.service.staleAfterRestart, case let .otherCopy(running) = st.verdict {
                self.progress(.failed("The service came back from the same other copy of Muya (\(KeptSession.abbreviate(running, home: self.home))). Your sessions were opened again, but the old program still runs. Quit Muya, move that old copy out of the way, then sign out of macOS and in again (or run: launchctl bootout gui/$(id -u)/\(ServiceTakeover.muyadLabel))." + (self.service.reregisterError.map { " Registering this copy said: \($0)." } ?? "")))
                return
            }
            self.service.staleDismissed = false; self.service.lastStale = nil; self.service.staleAfterRestart = nil; self.service.takeoverFailure = nil
            self.progress(.finished(resumed: steps.count))
        }
    }
}

extension Store {
    /// The restarted muyad answers and lists the sessions it found in ptyd: nothing to open again, only the held input to send.
    fileprivate func finishLiveRestart() {
        service.restarting = false
        service.oldPeer = nil
        service.oldInstance = nil
        drainHeldInput()
        if let st = service.takeoverStale {   // the automatic takeover did not take: now ask
            service.takeoverStale = nil
            showTakeoverDialog(st)
            return
        }
        if let st = service.staleAfterRestart, case let .otherCopy(running) = st.verdict {
            progress(.failed("The service came back from the same other copy of Muya (\(KeptSession.abbreviate(running, home: home))). Your sessions kept running, but the old program still runs. Quit Muya, move that old copy out of the way, then sign out of macOS and in again (or run: launchctl bootout gui/$(id -u)/\(ServiceTakeover.muyadLabel))." + (service.reregisterError.map { " Registering this copy said: \($0)." } ?? "")))
            return
        }
        service.staleDismissed = false; service.lastStale = nil; service.staleAfterRestart = nil; service.takeoverFailure = nil
        progress(.finished(resumed: 0))
    }

    // MARK: Input held across a muyad restart (PRD §2.1 "Input in flight", AC62 app half)

    /// The one path for terminal input: sent now, or held while muyad restarts. Nothing is dropped silently.
    func holdOrSend(_ id: UInt64, _ item: InputHold.Item) {
        if service.holdingInput {
            if inputHold.hold(id, item) { service.heldTotal += 1 } else { reportNotDelivered(InputHold.size(item)) }
            return
        }
        guard let conn = connection else { return }
        deliver(item, to: id, conn)
    }

    private func deliver(_ item: InputHold.Item, to id: UInt64, _ conn: MuyadConnection) {
        let n = InputHold.size(item)
        let busy: (Result<Control, ClientError>) -> Void = { [weak self] r in
            if case .success(.error(code: "busy", message: _)) = r { DispatchQueue.main.async { self?.reportNotDelivered(n) } }
        }
        switch item {
        case let .raw(d): conn.sendInput(session: id, d)
        case let .key(k, m, t): conn.send(.key(id: id, key: k, mods: m, text: t), completion: busy)
        case let .paste(text): conn.send(.paste(id: id, text: text), completion: busy)
        case let .mouse(c, r, b, a, m): conn.send(.mouse(id: id, col: c, row: r, button: b, action: a, mods: m))
        }
    }

    /// D28: the answering muyad is a new one, linked to ptyd, and lists every session that holds input.
    fileprivate func restartProven(_ status: Result<Any, ClientError>) -> Bool {
        if Self.noInstanceGuard { return true }
        guard case let .success(v) = status else { return false }
        return InputRelease.decide(oldInstance: service.oldInstance, status: v, held: Set(inputHold.items.map(\.session)))
    }

    /// The restart never produced a proven new service: what was held is reported, never sent to the old one.
    func dropHeldInput() {
        service.holdingInput = false
        let lost = inputHold.drain().reduce(0) { $0 + InputHold.size($1.item) }
        if lost > 0 { reportNotDelivered(lost) }
    }

    /// Sends what was held, in order, to sessions the new muyad listed; the rest is reported as not delivered.
    func drainHeldInput() {
        service.holdingInput = false
        let held = inputHold.drain()
        var lost = 0
        for h in held {
            if let conn = connection, connected, sessions.contains(where: { $0.id == h.session && $0.exited == nil }) { deliver(h.item, to: h.session, conn) }
            else { lost += InputHold.size(h.item) }
        }
        if lost > 0 { reportNotDelivered(lost) }
    }

    func reportNotDelivered(_ bytes: Int) {
        service.notDelivered += bytes
        NSLog("muya: \(bytes) bytes of input not delivered")
        Toasts.center?.show(title: "Input not delivered", message: ServiceCopy.inputNotDelivered(bytes: bytes), seconds: 12)
    }

    // MARK: Idle ptyd replacement (D7): muyad decides, the app re-registers the ptyd job and acknowledges

    func daemonEvent(_ name: String, _ payload: String) {
        switch name {
        case "ptyd.replace_job": replaceJob(payload)
        case "input.busy":
            let d = (try? JSONSerialization.jsonObject(with: Data(payload.utf8))) as? [String: Any]
            reportNotDelivered(d?["bytes"] as? Int ?? 0)
        default: break
        }
    }

    private func replaceJob(_ payload: String) {
        service.replaceJobs += 1
        NSLog("muya: ptyd.replace_job \(payload)")
        #if MUYA_TEST_HOOKS
        if service.withholdReplaceAck { NSLog("muya: test hook: ptyd.job_replaced withheld"); return }
        #endif
        let live = sessions.filter { $0.exited == nil }.count
        guard live == 0 else { NSLog("muya: ptyd.replace_job not answered: \(live) live session(s) here"); return }
        if let why = reregisterOnly([ServiceTakeover.ptydPlist]) { service.reregisterError = why; NSLog("muya: re-registering the ptyd agent: \(why)") }
        call("ptyd.job_replaced") { [weak self] r in
            guard let self else { return }
            if case .success = r { self.service.replaceAcks += 1 } else { NSLog("muya: ptyd.job_replaced -> \(r)") }
            #if MUYA_TEST_HOOKS
            // Phase 0 branch 2: the muyad job was not re-registered at the update; it is now that nothing runs.
            if self.service.muyadReregisterPending { self.service.muyadReregisterPending = false; self.reregisterOnly([ServiceTakeover.muyadPlist]) }
            #endif
        }
    }
}

/// The dialog.
final class RestartDialog: ModalOverlay {
    let later = ThemedButton(ServiceCopy.laterButton, style: .ghost)
    let restart = ThemedButton(ServiceCopy.restartButton, style: .primary)
    private let progressLabel = ThemedText.helper("")
    private(set) var phase: RestartPhase = .idle
    /// "Restart service" was pressed: from then on the dialog is closed only by its own Done / Close.
    private(set) var committed = false
    /// What the dialog says (the debug socket and the verify scripts read these).
    private(set) var bodyText = ""
    private var restartLabel = ServiceCopy.restartButton
    private(set) var keptRows: [KeptSession] = []
    var onLater: (() -> Void)?
    var onRestart: (() -> Void)?
    var onDone: (() -> Void)?

    init(info: Incompat, home: String, bodyOverride: String? = nil, title: String = ServiceCopy.restartTitle) {
        super.init(width: 520)
        setAccessibilityLabel(title)
        let kept = KeptSession.rows(info.sessions, home: home)
        keptRows = kept
        bodyText = bodyOverride ?? ServiceCopy.restartBody(daemon: info.daemon, app: info.client, kept: kept.count)
        let body = Self.paragraph(bodyText)
        var rows: [NSView] = [Self.header(icon: .bypassWarning, color: .warning, title: title), body]
        if !kept.isEmpty { rows.append(Self.sessionList(kept)) }
        progressLabel.maximumNumberOfLines = 0; progressLabel.preferredMaxLayoutWidth = 472
        progressLabel.isHidden = true
        rows.append(progressLabel)
        let spacer = NSView(); spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        rows.append(Kit.hstack([spacer, later, restart], spacing: 10))
        fill(rows)
        later.onClick = { [weak self] in self?.laterTapped() }
        restart.onClick = { [weak self] in self?.restartTapped() }
        later.setAccessibilityLabel(ServiceCopy.laterButton); restart.setAccessibilityLabel(ServiceCopy.restartButton)
        onEscape = { [weak self] in self?.laterTapped() }
        onReturn = { [weak self] in self?.restartTapped() }
    }
    /// A stale background service (another copy's program is running).
    convenience init(stale: StaleService, home: String) {
        self.init(info: Incompat(daemon: ProtoVersion(major: 0, minor: 0, build: ""), client: ProtoVersion(major: protoMajor, minor: protoMinor, build: ""), required: ProtoVersion(major: 0, minor: 0, build: ""), speak: ProtoVersion(major: 0, minor: 0, build: ""), sessions: stale.sessions), home: home, bodyOverride: stale.replaceRequired ? ServiceCopy.ptydReplaceBody(kept: stale.sessions.filter { $0.exited == nil }.count)
                  : ServiceCopy.staleBody(stale, kept: stale.sessions.filter { $0.exited == nil }.count, home: home))
        restartLabel = stale.replaceRequired ? ServiceCopy.restartButton : ServiceCopy.staleRestartButton
        restart.title = restartLabel; restart.setAccessibilityLabel(restartLabel)
    }
    /// Duplicate bundles with this app's identifier: every copy listed, one button that fixes it.
    convenience init(bundles: BundleReport, home: String) {
        self.init(info: Incompat(daemon: ProtoVersion(major: 0, minor: 0, build: ""), client: ProtoVersion(major: protoMajor, minor: protoMinor, build: ""), required: ProtoVersion(major: 0, minor: 0, build: ""), speak: ProtoVersion(major: 0, minor: 0, build: ""), sessions: []), home: home, bodyOverride: BundleCopies.dialogBody(bundles, home: home), title: ServiceCopy.bundlesTitle)
        restartLabel = ServiceCopy.staleRestartButton
        restart.title = restartLabel; restart.setAccessibilityLabel(restartLabel)
    }
    required init?(coder: NSCoder) { fatalError() }

    /// At most 6 rows; the rest as "and N more".
    private static func sessionList(_ kept: [KeptSession]) -> NSView {
        let box = ThemedBox(.rows)
        var views: [NSView] = []
        for k in kept.prefix(6) {
            let t = ThemedText.title(k.title)
            let d = ThemedText.helper(k.detail); d.maximumNumberOfLines = 1; d.lineBreakMode = .byTruncatingMiddle
            views.append(Kit.vstack([t, d], spacing: 2))
        }
        if kept.count > 6 { views.append(ThemedText.helper("and \(kept.count - 6) more")) }
        let stack = Kit.vstack(views, spacing: 10)
        stack.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14), stack.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -14),
            stack.topAnchor.constraint(equalTo: box.topAnchor, constant: 12), stack.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -12),
        ])
        for v in views { v.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true }
        box.setAccessibilityLabel("Sessions that will be opened again")
        return box
    }

    private func laterTapped() {
        guard !phase.busy else { return }
        if case .finished = phase { onDone?() } else if case .failed = phase { onDone?() } else { onLater?() }
    }

    private func restartTapped() {
        guard !phase.busy else { return }
        if case .finished = phase { onDone?(); return }
        committed = true
        onRestart?()
    }

    func setPhase(_ p: RestartPhase) {
        phase = p
        progressLabel.stringValue = p.text
        progressLabel.isHidden = p == .idle
        if case .failed = p { progressLabel.textColor = Theme.dynamic(.dangerText) } else { progressLabel.textColor = Theme.dynamic(.textFaint) }
        switch p {
        case .finished: restart.title = "Done"; later.isHidden = true
        case .failed: restart.title = "Try again"; later.title = "Close"; later.isHidden = false
        default: restart.title = restartLabel; later.title = ServiceCopy.laterButton; later.isHidden = p.busy
        }
        restart.alphaValue = p.busy ? 0.5 : 1
        restart.setAccessibilityLabel(restart.title)
        needsLayout = true
    }
}
