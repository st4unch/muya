// App state: the connection to muyad, one SessionModel per daemon session. Everything the UI shows comes
// from muyad; stored locally is each session's UI state, keyed by its uuid (SessionUIStore.swift).

import AppKit
import Darwin
import Foundation

/// What the sidebar shows for a session, derived from `Control::Screen`.
struct ScreenSummary: Equatable {
    var activity: String?
    var busy = false
    /// Background agents still running (daemon `subagents`); the session is working while > 0.
    var subagents = 0
    /// Background shells / monitors Claude's footer reports ("1 shell, 2 monitors"); working while set.
    var background: String?
    var working: Bool { busy || activity != nil || subagents > 0 || background != nil }
    var mode = "default"
    var modeDetected = false
    var agentKind: String?
    var agentSessionId: String?
    var permission = false
    /// The key that answers "Allow" and an id of what is being asked (tool + target), from the daemon's screen state.
    var approveKey: String?
    /// The "yes, and don't ask again" answer of the prompt (permission kind approveAlways) and its label, when the prompt has one.
    var alwaysKey: String?, alwaysLabel: String?
    var promptKey = ""
    /// 0-based positions of the Allow / Deny / "don't ask again" options (the fallback moves the `❯` marker there).
    var approveIndex = 0, denyIndex = 0
    var alwaysIndex: Int?
    /// Row carrying the `❯` marker (daemon `selected`, absent = 0).
    var selectedIndex = 0
    /// The TUI could not draw the whole dialog ("N more lines"); the prompt is still live.
    var truncated = false

    init?(json: String) {
        guard let obj = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any] else { return nil }
        if let a = obj["activity"] as? [String: Any] { activity = a["verb"] as? String }
        busy = (obj["busy"] as? Bool) ?? false
        subagents = (obj["subagents"] as? Int) ?? 0
        background = obj["background"] as? String
        mode = (obj["mode"] as? String) ?? "default"
        modeDetected = (obj["modeDetected"] as? Bool) ?? false
        agentKind = obj["agentKind"] as? String
        agentSessionId = obj["agentSessionId"] as? String
        permission = obj["permission"] != nil
        if let p = obj["permission"] as? [String: Any] {
            promptKey = "\((p["tool"] as? String) ?? "")|\((p["target"] as? String) ?? "")|\((p["question"] as? String) ?? "")"
            approveKey = (p["options"] as? [[String: Any]])?.first { ($0["kind"] as? String) == "approve" }?["key"] as? String
            let always = (p["options"] as? [[String: Any]])?.first { ($0["kind"] as? String) == "approveAlways" }
            alwaysKey = always?["key"] as? String; alwaysLabel = always?["label"] as? String
            let opts = (p["options"] as? [[String: Any]]) ?? []
            approveIndex = opts.firstIndex { ($0["kind"] as? String) == "approve" } ?? 0
            denyIndex = opts.lastIndex { ($0["kind"] as? String) == "deny" } ?? max(0, opts.count - 1)
            alwaysIndex = opts.firstIndex { ($0["kind"] as? String) == "approveAlways" }
            truncated = (p["truncated"] as? Bool) ?? false
            selectedIndex = (p["selected"] as? Int) ?? 0
        }
    }
}

final class SessionModel {
    let id: UInt64
    let pid: Int32
    var name: String
    var cwd: String
    /// The folder the session started in. `cwd` follows `cd`; this does not, so a session can't move muyad's scp roots.
    let startCwd: String
    var exited: Int32?
    /// Set for a tab Muya started with a Claude command (resume, New agent): what it ran, so its exit can be explained.
    var claudeLaunch: ClaudeLaunch?
    /// Set when that tab ended unexpectedly (ExitDiag.classify): the exit panel shows it with the last lines of output.
    var exitVerdict: ExitVerdict?
    var exitTail: [String] = []
    var screen: ScreenSummary?
    /// Optional display overrides (the dev mock mode fills them; the daemon path leaves them nil): the card's status line,
    /// the elapsed time ("4m 15s") and the agent kind ("claude" / "opencode").
    /// Set when an agent opened this terminal through open_session: the opener's name (nil = the operator opened it).
    var openedBy: String?
    var statusLine: String?, elapsed: String?, kind: String?, progress: String?   // progress: the strip above the message box
    let replica: Replica
    /// The size muyad was last asked for, and when; the replica takes it when the output for it begins.
    var asked: (cols: Int, rows: Int, at: Double) = (0, 0, 0)
    // `Spawned` carries no uuid: a fresh spawn learns it later, from `sessions.registry` or `list` (Store.resolveUUIDs).
    var uuid: String?
    /// The leader's start time when first seen running: proves a buffered runtime key is this process's.
    var started: UInt64?
    // What names, order, pins, openers and split groups are stored under: the uuid once migrated, else `id:pid` (Store.refreshKey).
    var uiKey: String
    var agentLaunch: AgentLaunch?
    var annotated: AgentLaunch?
    /// The registry was asked what an earlier run recorded for this tab; until then nothing seen in it may replace that.
    var factsAsked = false
    var agentLive = AgentLiveness()

    init(id: UInt64, pid: Int32, name: String, cwd: String, replica: Replica) {
        self.id = id; self.pid = pid; self.name = name; self.cwd = cwd; self.startCwd = cwd; self.replica = replica
        uiKey = "\(id):\(pid)"
    }

    var agentKind: String? {
        screen?.agentKind ?? kind ?? (screen?.modeDetected == true ? "claude" : nil)
    }

    /// State label + colour token for the sidebar row.
    var state: (text: String, color: NSColor) {
        if let code = exited { return ("Exited (\(code))", Token.stateExited) }
        guard let s = screen else { return (agentKind == "codex" ? "Codex" : agentKind == "opencode" ? "opencode" : "Shell", Token.stateIdle) }
        if s.permission { return ("Needs permission", Token.statePermission) }
        if s.working { return ("Working" + (s.activity.map { " · \($0)" } ?? (s.subagents > 0 ? " · \(s.subagents) subagent\(s.subagents == 1 ? "" : "s") running" : (s.background.map { " · \($0) running" } ?? ""))), Token.stateBusy) }
        if agentKind == "codex" { return ("Codex", Token.stateIdle) }
        if agentKind == "opencode" { return ("opencode" + (s.mode == "plan" ? " · plan" : ""), Token.stateIdle) }
        if s.modeDetected { return ("Claude · \(s.mode)", Token.stateClaude) }
        return ("Shell", Token.stateIdle)
    }

    /// The shell's live working directory (the daemon does not report it).
    static func currentDirectory(of pid: Int32) -> String? {
        var info = proc_vnodepathinfo()
        let n = proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &info, Int32(MemoryLayout<proc_vnodepathinfo>.size))
        guard n == MemoryLayout<proc_vnodepathinfo>.size else { return nil }
        return withUnsafePointer(to: &info.pvi_cdir.vip_path) {
            $0.withMemoryRebound(to: CChar.self, capacity: Int(MAXPATHLEN)) { String(cString: $0) }
        }
    }
}

extension SessionModel {
    /// The kind icon and its colour: Claude / opencode / terminal, and a robot for a terminal an agent opened (open_session).
    var kindIconChoice: (icon: ThemeIcon, color: NSColor) {
        if openedBy != nil { return (.agentOpened, Theme.dynamic(.agentClaude)) }
        if agentKind == "codex" { return (.codexKind, Theme.dynamic(.accent)) }
        let isClaude = agentKind == "claude"
        return (kind == "opencode" || agentKind == "opencode" ? .opencodeKind : isClaude ? .claudeKind : .terminalKind, Theme.dynamic(kind == "opencode" || agentKind == "opencode" ? .agentOpencode : isClaude ? .agentClaude : .accent))
    }
    var openedByTooltip: String? { SessionOrigin.tooltip(openedBy: openedBy) }
}

extension String {
    /// `/Users/x/dev` -> `~/dev` for the given home.
    func abbreviatingHome(_ home: String) -> String {
        if self == home { return "~" }
        if let label = LabsLogic.folderLabel(self) { return label }
        if hasPrefix(home + "/") { return "~" + dropFirst(home.count) }
        return self
    }
}

protocol StoreDelegate: AnyObject {
    func storeDidChangeSessions(_ store: Store)
    func store(_ store: Store, didUpdate session: SessionModel)
    func store(_ store: Store, selectionChanged session: SessionModel?)
    func store(_ store: Store, connectionChanged connected: Bool, message: String)
    func store(_ store: Store, outputFor session: SessionModel)
}

final class Store: @unchecked Sendable {
    weak var delegate: StoreDelegate?
    private(set) var sessions: [SessionModel] = [] { didSet { pushWorkspaceRoots() } }
    private(set) var selected: SessionModel?
    /// The workspace scope (docs/prd-workspace-scope-native.md): the folder whose sessions the lists show; nil = all workspaces.
    /// A view filter only: out-of-scope sessions keep running.
    var selectedRoot: String? { didSet { pushWorkspaceRoots() } }
    /// The roots last sent with `workspace.set_roots`; nil = not yet sent on this link.
    private var pushedRoots: [String]?
    let labsState = LabsStoreState()
    /// The sessions the lists show under the current scope.
    var scopedSessions: [SessionModel] {
        guard let root = selectedRoot else { return sessions }
        return sessions.filter { WorkspaceScope.inScope(cwd: $0.cwd, scope: root) }
    }
    private(set) var connected = false
    /// AC19/AC21: what the last failed connection meant, the "later" hello version, the restart in progress (RestartDialog.swift).
    let service = ServiceState()
    let socketPath: String
    let home: String
    /// Settings > "Keep running when the window is closed" (muya-core owns it; the daemon's default is on). The red close
    /// button has to answer at once, so the value is cached: `connect()` reads it and SettingsPalette updates it when it writes.
    var keepRunningInBackground = true
    var theme: TerminalTheme = .dark
    /// Grid of the visible terminal view; new sessions start at this size.
    var grid = (cols: 100, rows: 30)
    var cell = (w: 8, h: 16)

    var connection: MuyadConnection? // AC19/AC21 (ServiceGate) reads it
    let restore = RestoreTracker()
    let refresh = RefreshTracker()
    var claudeAgentRows: ((@escaping @MainActor ([AgentRow]) -> Void) -> Void)?
    /// The Claude `/rename` follow-up (ClaudeTitles.swift): when it last ran, and whether a run is still out.
    /// By `uiKey`: the name a tab was given in Muya and that its Claude gets too, until Claude has answered.
    var givenToClaude: [String: String] = [:]
    var titlePoll = (at: Date.distantPast, busy: false, misses: 0)
    /// Input typed while muyad restarts (RestartDialog.swift `holdOrSend`), main thread only.
    var inputHold = InputHold()
    /// Test hook (D28 negative control): the pre-fix behaviour, no proof of a new service before the hold ends.
    static var noInstanceGuard: Bool {
        #if MUYA_TEST_HOOKS
        return ProcessInfo.processInfo.environment["MUYA_TEST_NO_INSTANCE_GUARD"] != nil
        #else
        return false
        #endif
    }
    #if MUYA_TEST_HOOKS
    /// Test hook: postpones applying a learned uuid by this many ms (read once), to hold a session in the `id:pid` gap.
    static let uuidDelayMs: Int = Int(ProcessInfo.processInfo.environment["MUYA_TEST_UUID_DELAY_MS"] ?? "") ?? 0
    var uuidHeld = Set<String>()
    var uuidReleased = Set<String>()
    #endif
    /// The app's own preferences (theme, flags); the ones muya-core owns go through `call`.
    let prefs: UIPrefs
    /// P4: today's localStorage keys (ui-prefs.json); `bridge` keeps the settings above in step with them.
    let legacy: LegacyStore
    let bridge: PrefsBridge
    private let namesURL: URL
    private let orderURL: URL
    private let openersURL: URL
    /// The 5.0.12 state (names, order, openers, pins by name, split groups by `id:pid`): the working copy until the
    /// migration to `session-ui.json`; written back only while the daemon gives no uuids (`legacyWrites`).
    var legacyUI = LegacySessionUI()
    let uiFile: SessionUIFile
    /// The uuid-keyed state (P3.1); `ui.migrated` set = it is the one in use.
    var ui = SessionUIState()
    var uiMigrated: Bool { ui.migrated != nil }
    var uiStatus = "waiting: no registry answer"
    var uiGCReport = "never ran"
    /// Split groups changed under the controller (migration, GC, a uuid learned late): it reloads them.
    var onUIGroupsChanged: (() -> Void)?
    // A selection the store picked itself (connect, a session gone) gives way to the saved one when that session is back.
    private var selectionIsFallback = false
    private var uiSaveScheduled = false
    private var linkMinor: UInt16 = 0
    var reconnectTimer: Timer?
    private let build = "muya-native-dev"
    /// Launch timing for the AC9 check (debug socket `launch`): when the sidebar first listed the daemon's
    /// sessions, and when each session's attach snapshot (its restored screen) was first written.
    private(set) var sessionsShownAt: Date?
    private(set) var snapshotAt: [UInt64: Date] = [:] // guarded by outputLock
    func snapshotTimes() -> [UInt64: Date] { outputLock.lock(); defer { outputLock.unlock() }; return snapshotAt }

    /// Settings > Default permission mode as stored ("" when never set); every command that starts Claude passes it to NewAgentCommand.flag(for:).
    var permissionMode: String { prefs.string("permissionMode") }

    /// The `claude` muyad found AND probed (`agents.bins`: the first one that answers `agents --json`, not the first on PATH).
    private(set) var claudeBin: String?
    /// The installed opencode lists `--standalone` (`agents.bins` `opencodeStandalone`); read by split clones of an opencode tab.
    private(set) var opencodeStandalone = false
    /// The opencode muyad found AND probed (the one `opencodeStandalone` was asked of); typed commands use it instead of the shell's PATH.
    private(set) var opencodeBin: String?
    /// `agents.bins` has answered once, so `opencodeStandalone` is a fact and not the default. muyad probes the CLI on its own
    /// (first use is synchronous there), so waiting for this answer is what makes the very first opencode command line right.
    private(set) var agentBinsAnswered = false
    /// Runs `done` once the installed CLIs are known (at once when they already are). The call is async, so the main thread never waits.
    func whenAgentBinsKnown(_ done: @escaping () -> Void) {
        if agentBinsAnswered || mockMode { done(); return }
        loadClaudeBin(done)
    }
    /// The installed Codex lists `--no-daemon`; `codexCLI` sets it, and every Codex command line is built after that answer.
    private(set) var codexNoDaemon = false
    /// The Codex muyad found (nil: none), with `codexNoDaemon` known. Async, like `whenAgentBinsKnown`.
    func codexCLI(_ done: @escaping @MainActor (String?) -> Void) {
        call("agents.codex_bin") { [weak self] r in
            guard let self, case let .success(v) = r, let bin = v as? String else { done(nil); return }
            // An older muyad does not know the question: the command stays as it was.
            self.call("agents.codex_no_daemon") { [weak self] r in
                if case let .success(v) = r { self?.codexNoDaemon = (v as? Bool) == true }
                done(bin)
            }
        }
    }
    /// What a typed Claude command starts with: that CLI's quoted path, else the bare name until muyad has answered.
    var claudeProgram: String { NewAgentCommand.claudeProgram(claudeBin) }
    /// Asks muyad once per connection; `done` runs after the answer (or failure: the bare name then stays).
    func loadClaudeBin(_ done: (() -> Void)? = nil) {
        if claudeBin != nil { done?(); return }
        call("agents.bins") { [weak self] r in
            if case let .success(v) = r, let d = v as? [String: Any] { self?.opencodeStandalone = (d["opencodeStandalone"] as? Bool) == true; self?.agentBinsAnswered = true; self?.opencodeBin = d["opencode"] as? String }
            if case let .success(v) = r, let d = v as? [String: Any], let p = d["claude"] as? String, p.hasPrefix("/") { self?.claudeBin = p }
            done?()
        }
    }

    /// Dev-only mock mode (MUYA_MOCK=1 with MUYA_DEBUG_SOCKET): `Mock.swift` seeds sessions without a daemon so screenshots
    /// can be compared with the web UI's mock data (ui-diff measures style, not content).
    private(set) var mockMode = false
    func installMock(_ list: [SessionModel], selected idx: Int) {
        mockMode = true; sessions = list; selected = list.indices.contains(idx) ? list[idx] : nil; connected = true
        delegate?.storeDidChangeSessions(self)
    }

    init(socketPath: String, home: String) {
        self.socketPath = socketPath
        self.home = realpath(home, nil).map { let p = String(cString: $0); free($0); return p } ?? home // shells report physical paths
        let dir = URL(fileURLWithPath: home).appendingPathComponent("Library/Application Support/MuyaNative")
        SecureFile.ensureDirectory(dir)
        namesURL = dir.appendingPathComponent("names.json")
        orderURL = dir.appendingPathComponent("order.json")
        prefs = UIPrefs(url: dir.appendingPathComponent("prefs.json"))
        legacy = LegacyStore(url: URL(fileURLWithPath: LegacyStore.path(home: self.home)))
        bridge = PrefsBridge(prefs: prefs, legacy: legacy)
        selectedRoot = legacy.get(PrefKeys.selectedRoot).flatMap { $0.isEmpty ? nil : $0 }
        openersURL = dir.appendingPathComponent("openers.json")
        uiFile = SessionUIFile(url: dir.appendingPathComponent("session-ui.json"))
        if let data = BoundedFile.data(namesURL), let d = try? JSONSerialization.jsonObject(with: data) as? [String: String] { legacyUI.names = d }
        if let data = BoundedFile.data(openersURL), let d = try? JSONSerialization.jsonObject(with: data) as? [String: String] { legacyUI.openers = d }
        if let data = BoundedFile.data(orderURL), let d = try? JSONSerialization.jsonObject(with: data) as? [String] { legacyUI.order = d }
        legacyUI.pinNames = (prefs.get("pinnedAgents") as? [String]) ?? []
        let saved = legacy.get(PrefKeys.splitGroups).flatMap { $0.data(using: .utf8) }.flatMap { try? JSONSerialization.jsonObject(with: $0) }.flatMap(SplitLogic.decode) ?? []
        legacyUI.groups = SplitLogic.dropLegacyKeys(saved)
        if !Self.disableUUID, let s = uiFile.load(), s.migrated != nil { ui = s; uiStatus = "done (from file)" }
        if let why = uiFile.readOnlyReason { uiStatus = "waiting: session-ui.json \(why), kept in memory only" }
    }

    // MARK: Connection

    func connect() {
        reconnectTimer?.invalidate()
        // A second connect() (a reconnect that overlapped the first one) must not leave the old link alive: muyad would keep
        // it as a second app and every event (open_session!) would reach this process twice, opening two tabs.
        if let old = connection { old.onFrame = nil; old.onClose = nil; old.close(); connection = nil }
        do {
            let conn = try MuyadConnection(path: socketPath, build: build, announce: helloAnnounce)
            conn.onFrame = { [weak self] f in self?.handle(f) }
            conn.onClose = { [weak self] in DispatchQueue.main.async { self?.connectionLost() } }
            conn.start()
            connection = conn
            pushedRoots = nil
            resetLabs()
            // Right after `upgrade.begin` the old muyad still listens for a moment: it is not the restarted service.
            if service.restarting, let old = service.oldPeer, conn.peerPID == old, !Self.noInstanceGuard { throw ClientError.socket("the previous background service is still shutting down") }
            guard case let .sessions(list) = try conn.request(.list) else { throw ClientError.handshake("bad list reply") }
            linkMinor = conn.serverMinor
            let keepSelected = selected?.id, keepUUID = selected?.uuid
            sessions = []
            attached = []
            sizes.forget()
            publishSnapshot()
            for info in list.sorted(by: { $0.id < $1.id }) { try adopt(info) }
            applySavedOrder()
            connected = true
            loadClaudeBin()
            pushWorkspaceRoots()
            refreshLabs()
            delegate?.store(self, connectionChanged: true, message: "")
            delegate?.storeDidChangeSessions(self)
            // An EMPTY list right after connecting is usually a daemon that is still finding its
            // terminals again (an update restarts muyad; it adopts ptyd's sessions as it comes up).
            // The socket is healthy by then, so nothing would ever ask a second time and the window
            // stayed empty until the operator quit and reopened Muya (reported after 5.0.9).
            if list.isEmpty { settleAfterEmptyList() }
            if sessionsShownAt == nil { sessionsShownAt = Date() }
            readKeepRunning()
            // A reconnect (a muyad restart keeps the sessions) stays on the tab the user was in; ptyd ids restart, uuids do not.
            let wanted = sessions.first { s in s.uuid != nil && s.uuid == keepUUID } ?? (keepUUID == nil ? sessions.first { $0.id == keepSelected && $0.exited == nil } : nil)
            select(wanted ?? sessions.first(where: { $0.exited == nil }) ?? sessions.first, persist: false)
            selectionIsFallback = wanted == nil
            reapplySelection()
            serviceConnected()
            restoreKick()
            refreshKick()
        } catch {
            connected = false
            connection?.close()
            connection = nil
            delegate?.store(self, connectionChanged: false, message: service.statusText ?? "\(error)")
            serviceFailed(error)
        }
    }

    /// AC19 "restart now": the daemon ended every session and exited; forget them here, the resume plan reopens them.
    func dropAllSessions() {
        connected = false
        connection?.close()
        connection = nil
        sessions = []
        attached = []
        publishSnapshot()
        delegate?.storeDidChangeSessions(self)
        select(nil, persist: false)
    }

    /// Lets go of the old muyad without forgetting the sessions: they still run in ptyd and come back with the new muyad.
    func detachForRestart() {
        connected = false
        if let c = connection { c.onFrame = nil; c.onClose = nil; c.close() }
        connection = nil
        delegate?.store(self, connectionChanged: false, message: RestartPhase.restarting.text)
        scheduleReconnect()
    }

    /// Connected, but the daemon had nothing yet: ask again a few times while it settles. Each try is the
    /// same harmless re-sync the Mac does after waking, and they stop as soon as something shows up.
    private func settleAfterEmptyList() {
        settleTimer?.invalidate()
        let until = Date().addingTimeInterval(60)
        let t = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { [weak self] tm in
            guard let self, self.connected, self.sessions.isEmpty, Date() < until else { tm.invalidate(); return }
            self.resyncAfterWake()
        }
        t.tolerance = 0.5
        settleTimer = t
    }

    /// After the Mac woke from sleep: ask muyad for its session list again. Sessions the daemon still has stay;
    /// ones it has that we lack are adopted; exit states are refreshed. A dead socket goes through the normal reconnect.
    func resyncAfterWake() {
        guard connected, let conn = connection else { if !connected { connect() }; return }
        do {
            guard case let .sessions(list) = try conn.request(.list, timeout: 3) else { throw ClientError.handshake("bad list reply") }
            var changed = false
            for info in list.sorted(by: { $0.id < $1.id }) {
                if let s = sessions.first(where: { $0.id == info.id }) {
                    if s.exited != info.exited { s.exited = info.exited; delegate?.store(self, didUpdate: s) }
                } else { try adopt(info); changed = true }
            }
            if changed { applySavedOrder(); delegate?.storeDidChangeSessions(self); reapplySelection() }
        } catch {
            connection?.close()
            connection = nil
            connectionLost2()
        }
    }

    // A failed handoff drops sessions without telling the app, and ptyd ids restart at 1: only id + pid is the same session.
    func syncWithDaemonList() {
        guard connected, let conn = connection else { return }
        guard case let .sessions(listed0) = try? conn.request(.list, timeout: 3) else { return }
        let list = listed0.filter { !userClosed.contains("\($0.id):\($0.pid)") }   // a Close muyad has not processed yet
        let listed = Dictionary(list.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        let gone = sessions.filter { s in listed[s.id].map { $0.pid != s.pid } ?? true }
        var changed = !gone.isEmpty
        if changed {
            sessions.removeAll { s in gone.contains { $0 === s } }
            for s in gone { attached.remove(s.id) }
            publishSnapshot()
        }
        for info in list.sorted(by: { $0.id < $1.id }) {
            if let s = sessions.first(where: { $0.id == info.id }) {
                if s.uuid == nil, let u = info.uuid { learnedUUID(s, u) }
                if s.exited != info.exited { s.exited = info.exited; delegate?.store(self, didUpdate: s) }
            } else if (try? adopt(info)) != nil { changed = true }
        }
        guard changed else { return }
        applySavedOrder()
        delegate?.storeDidChangeSessions(self)
        if let sel = selected, gone.contains(where: { $0 === sel }) { fallbackSelect() }
        else if selected == nil { fallbackSelect() }
        reapplySelection()
    }

    private func fallbackSelect() {
        select(sessions.first(where: { $0.exited == nil }) ?? sessions.first, persist: false)
        selectionIsFallback = true
    }

    private func connectionLost2() {
        connected = false
        MainActor.assumeIsolated { background.dropTest() }
        delegate?.store(self, connectionChanged: false, message: "muyad went away")
        scheduleReconnect()
    }

    private func connectionLost() {
        guard connected else { return }
        connected = false
        connection = nil
        MainActor.assumeIsolated { background.dropTest() }
        delegate?.store(self, connectionChanged: false, message: "muyad went away")
        scheduleReconnect()
    }

    /// Refreshes the cached close-button behaviour from the daemon (also after a reconnect: another window may have changed it).
    private func readKeepRunning() {
        call("prefs.get") { [weak self] r in
            guard case let .success(v) = r, let d = v as? [String: Any], let on = d["keepRunningInBackground"] as? Bool else { return }
            DispatchQueue.main.async { self?.keepRunningInBackground = on }
        }
    }

    private var settleTimer: Timer?
    private var userClosed = Set<String>()

    func scheduleReconnect() {
        reconnectTimer?.invalidate()
        let delay = ReconnectPolicy.delay(onboarding: problem == .needsApproval, restarting: restarting)
        reconnectTimer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in self?.connect() }
        reconnectTimer?.tolerance = delay / 4
    }

    /// Creates the local replica for a daemon session and attaches: muyad answers with a VT
    /// snapshot of its terminal, then live output.
    private func adopt(_ info: SessionInfo) throws {
        guard let replica = Replica(cols: Int(info.cols), rows: Int(info.rows), theme: theme) else { throw ClientError.handshake("terminal allocation failed") }
        let cwd = LabsLogic.isFolder(info.cwd) ? info.cwd : SessionModel.currentDirectory(of: info.pid) ?? home
        let model = SessionModel(id: info.id, pid: info.pid, name: "", cwd: cwd, replica: replica)
        model.exited = info.exited
        model.uuid = info.uuid
        if info.exited == nil { model.started = SessionUIState.processStart(info.pid) }
        refreshKey(model, fresh: true)
        model.name = savedName(model) ?? defaultName(cwd)
        model.openedBy = uiMigrated ? ui.openers[model.uiKey] : legacyUI.openers[model.uiKey]
        noteInOrder(model)
        sessions.append(model)
        publishSnapshot() // output can arrive before the attach reply: the reader thread must find the model
        if let conn = connection, conn.serverMinor >= minorDetach {
            // Screen-only until a view needs the output (AC24: replicas only for visible sessions).
            _ = try conn.request(.detach(id: info.id))
        } else {
            _ = try connection?.request(.attach(id: info.id))
            attached.insert(info.id)
        }
        recomputeInterest()
    }

    // MARK: Output interest (AC24 / AC8)

    /// Sessions muyad currently streams output for (main thread).
    private(set) var attached = Set<UInt64>()
    /// Fast-switch cache: sessions that were visible most recently stay attached.
    static let recentKept = 3
    private var visibleIDs: [UInt64] = []
    private var recent: [UInt64] = []
    private(set) var windowActive = true

    /// The views show these sessions now; everything else is detached after the small recent list.
    func setVisible(_ sessions: [SessionModel]) {
        let ids = sessions.map(\.id)
        guard ids != visibleIDs else { return }
        for id in visibleIDs where !ids.contains(id) { recent.removeAll { $0 == id }; recent.insert(id, at: 0) }
        recent.removeAll { ids.contains($0) }
        recent = Array(recent.prefix(Store.recentKept))
        visibleIDs = ids
        recomputeInterest()
    }

    /// False while the window is occluded, minimized or the Mac sleeps: nothing is streamed.
    func setActive(_ active: Bool) {
        guard active != windowActive else { return }
        windowActive = active
        recomputeInterest()
    }

    private func recomputeInterest() {
        guard let conn = connection, conn.serverMinor >= minorDetach else { return }
        let wanted: Set<UInt64> = windowActive ? Set(visibleIDs + recent) : []
        for s in sessions {
            if wanted.contains(s.id) {
                if attached.insert(s.id).inserted { conn.send(.attach(id: s.id)) }
            } else if attached.remove(s.id) != nil {
                conn.send(.detach(id: s.id))
            }
        }
    }

    // MARK: Frames (reader thread)

    private func handle(_ frame: Frame) {
        switch frame {
        case let .control(.attached(id, _, _, _)):
            awaitingSnapshot.insert(id)
        case let .output(id, _, data):
            guard let s = sessionForOutput(id) else { return }
            // The first output after Attached is the VT snapshot of muyad's terminal.
            let isSnapshot = awaitingSnapshot.remove(id) != nil
            s.replica.write(isSnapshot ? repairSnapshotCursor(data) : data)
            if isSnapshot { s.replica.scrollToBottom() } // a fresh attach shows the live screen and follows it
            if isSnapshot { outputLock.lock(); if snapshotAt[id] == nil { snapshotAt[id] = Date() }; outputLock.unlock() }
            notifyOutput(s)
        case let .control(.resized(id, cols, rows)):
            guard let s = sessionForOutput(id) else { return }
            s.replica.resize(cols: Int(cols), rows: Int(rows))
            notifyOutput(s)
        case let .control(.screen(id, state)):
            DispatchQueue.main.async { [weak self] in
                guard let self, let s = self.sessions.first(where: { $0.id == id }), let sum = ScreenSummary(json: state), sum != s.screen else { return }
                // Root cause: a back-to-back prompt with the same tool + target keeps the same prompt id, and the
                // tracker had it marked "answered", so the second prompt was never auto-allowed. A redrawn prompt
                // (screen changed, still a permission prompt with the same key) is a new one.
                if let old = s.screen, old.permission, sum.permission, old.promptKey == sum.promptKey {
                    self.autoAllow.renew("\(id)|\(sum.promptKey)", now: Date())
                }
                if s.screen?.agentKind == "codex", sum.agentKind == nil, s.kind == "codex" { s.kind = nil }
                let newId = sum.agentSessionId != nil && sum.agentSessionId != s.screen?.agentSessionId
                s.screen = sum
                if newId { self.annotateSoon() }
                self.delegate?.store(self, didUpdate: s)
                self.evaluateAutoAllow()
            }
        case let .control(.exited(id, status)):
            DispatchQueue.main.async { [weak self] in
                guard let self, let s = self.sessions.first(where: { $0.id == id }) else { return }
                s.exited = status
                self.noteExit(s, status: status)
                self.delegate?.store(self, didUpdate: s)
                self.evaluateAutoAllow()
            }
        case let .control(.event(name, payload)):
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.eventsSeen += 1
                self.adoptStartedTerminal(name, payload)
                self.handleLabsEvent(name)
                self.daemonEvent(name, payload)
                if name == "refresh-changed" { self.refreshAsk() }
                if name == "muya://agents-wait-for-store" { self.notifier.agentsWaitForStore(payload: payload) }
                if name.hasPrefix("muya://gateway-") { self.notifier.gateway(name, payload: payload) }
                if name.hasPrefix("muya://model-provider-") { self.notifier.modelProvider(name, payload: payload) }
                NotificationCenter.default.post(name: Store.eventNotification, object: self, userInfo: ["name": name, "payload": payload])
            }
        default: break
        }
    }

    /// One main-queue hop per burst, not per frame: a stream arrives in thousands of frames.
    private func notifyOutput(_ s: SessionModel) {
        outputLock.lock()
        let hop = outputNotified.insert(s.id).inserted
        outputLock.unlock()
        guard hop else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.outputLock.lock(); self.outputNotified.remove(s.id); self.outputLock.unlock()
            self.delegate?.store(self, outputFor: s)
        }
    }

    /// Sessions whose next output frame is the attach snapshot; touched on the reader thread only.
    private var awaitingSnapshot = Set<UInt64>()
    private let outputLock = NSLock()
    private var outputNotified = Set<UInt64>()
    private let sessionsLock = NSLock()
    private func sessionForOutput(_ id: UInt64) -> SessionModel? { sessionsSnapshot.first { $0.id == id } }
    private var sessionsSnapshot: [SessionModel] { sessionsLock.lock(); defer { sessionsLock.unlock() }; return _snapshot }
    private var _snapshot: [SessionModel] = []
    private func publishSnapshot() { sessionsLock.lock(); _snapshot = sessions; sessionsLock.unlock() }

    // MARK: Actions

    /// `persist: false` = the store picked it (a session went away, a connect); only a choice of the operator is saved.
    func select(_ s: SessionModel?, persist: Bool = true) {
        selected = s
        if persist, let s {
            selectionIsFallback = false
            if uiMigrated, ui.persistable(s.uiKey), ui.selected != s.uiKey { ui.selected = s.uiKey; saveUISoon() }
        }
        delegate?.store(self, selectionChanged: s)
    }

    /// Set while a copy started by an update is still hidden (SwitchTakeover.pushesViewSizes); `showAfterTakeover` clears it.
    var viewSizesHeld = false

    /// Sessions keep the size muyad has until a view shows them; then they take that view's grid.
    func ensureSize(_ s: SessionModel, cols: Int, rows: Int) {
        guard !viewSizesHeld, GridPlan.isUsableTerminalSize(cols: cols, rows: rows), s.exited == nil else { return }
        // An answer that is not here after 2 s is not coming; someone else may have changed the size since.
        let now = Self.uptime, waiting = now - s.asked.at < 2
        sizes.want(s.id, cols: cols, rows: rows, current: waiting ? (s.asked.cols, s.asked.rows) : (s.replica.cols, s.replica.rows), now: now)
        sendSettledSizes()
    }

    /// The terminals are covered (a page, the Files screen, an open file) or the window is being resized (SettledSizes).
    func terminalsCovered(_ on: Bool) { sizes.cover(on, now: Self.uptime); sendSettledSizes() }
    func panelsMoving(_ on: Bool) { sizes.move(on, now: Self.uptime); sendSettledSizes() }
    var areTerminalsCovered: Bool { sizes.covered }

    private static var uptime: Double { ProcessInfo.processInfo.systemUptime }
    private var sizes = SettledSizes()
    private var sizeTimer: Timer?

    private func sendSettledSizes() {
        sizeTimer?.invalidate()
        guard let wait = sizes.delay(now: Self.uptime, buttonDown: NSEvent.pressedMouseButtons & 1 != 0) else { return }
        if wait > 0 {
            let t = Timer(timeInterval: wait, repeats: false) { [weak self] _ in self?.sendSettledSizes() }
            RunLoop.main.add(t, forMode: .common)   // also while a divider is dragged
            sizeTimer = t
            return
        }
        for (id, size) in sizes.take() {
            guard let s = sessions.first(where: { $0.id == id }), s.exited == nil else { continue }
            resize(s, cols: size.cols, rows: size.rows)
        }
    }

    private func resize(_ s: SessionModel, cols: Int, rows: Int) {
        guard let conn = connection else { return }
        s.asked = (cols, rows, Self.uptime)
        s.replica.setCell(cell.w, cell.h)
        // An older muyad does not say where the new size begins.
        if conn.serverMinor < minorResized { s.replica.resize(cols: cols, rows: rows); delegate?.store(self, outputFor: s) }
        conn.send(.resize(id: s.id, cols: UInt16(cols), rows: UInt16(rows)))
    }

    @discardableResult
    func spawn(cwd: String, name: String? = nil, argv: [String] = []) -> SessionModel? {
        guard let conn = connection else { return nil }
        do {
            let reply = try conn.request(.spawn(argv: argv, cwd: cwd, env: [], cols: UInt16(grid.cols), rows: UInt16(grid.rows)), timeout: 10)
            guard case let .spawned(id, pid) = reply else { return nil }
            let display = name ?? defaultName(cwd)
            try adopt(SessionInfo(id: id, pid: pid, cols: UInt16(grid.cols), rows: UInt16(grid.rows), endSeq: 0, exited: nil, cwd: cwd, uuid: nil))
            if let s = sessions.last { setName(s, display) }
            resolveUUIDs()
            delegate?.storeDidChangeSessions(self)
            select(sessions.last)
            return sessions.last
        } catch {
            delegate?.store(self, connectionChanged: connected, message: "New session failed: \(error)")
            return nil
        }
    }

    var preflightCache = PreflightCache()

    // MARK: Daemon events, auto-allow, migration

    /// Posted on the main thread for every `Control::Event` the daemon sends (userInfo: name, payload).
    private(set) lazy var background = BackgroundCenter(store: self)
    static let eventNotification = Notification.Name("MuyaDaemonEvent")
    /// How many daemon events arrived so far (a page that polls as a fallback relaxes once events flow).
    private(set) var eventsSeen = 0

    /// Notifications for permission prompts (AC12): the app posts them itself while it is attached.
    lazy var notifier = PromptNotifier(store: self)

    private var autoAllow = AutoAllowTracker()
    private var autoAllowTimer: Timer?
    /// Prompts answered by auto-allow since launch (test hook and diagnostics).
    private(set) var autoAllowed = 0

    /// Looks at every session's permission prompt: one nobody answered for 2 s gets the "Allow" key (the same
    /// thing the Tauri app does). Sleeps until the next prompt is due instead of polling.
    func evaluateAutoAllow() {
        notifier.check()   // a new permission prompt gets one notification (Notifications.swift)
        let enabled = prefs.bool("autoApprove")
        var prompting: [String: (id: UInt64, key: String)] = [:]
        for s in sessions where s.exited == nil {
            if let sc = s.screen, sc.permission, let k = sc.approveKey { prompting["\(s.id)|\(sc.promptKey)"] = (s.id, k) }
        }
        let asks = Dictionary(MainActor.assumeIsolated { background.asks }.map { ("background|\($0.agentID)|\($0.id)", $0) }, uniquingKeysWith: { a, _ in a })
        let now = Date()
        for key in autoAllow.tick(prompting: Set(prompting.keys).union(asks.keys), enabled: enabled, now: now) {
            if let a = asks[key] {
                autoAllowed += 1
                MainActor.assumeIsolated {
                    background.act("answer", ["id": a.agentID, "askId": a.id, "allow": true]) { [weak self] why in
                        if why != nil { self?.autoAllow.renew(key, now: Date()) }   // not delivered: once more, if it is still open
                    }
                }
                continue
            }
            guard let p = prompting[key] else { continue }
            if let sc = sessions.first(where: { $0.id == p.id })?.screen {
                answerVerified(session: p.id, promptKey: sc.promptKey, choice: .key(p.key, index: sc.approveIndex))
            }
            autoAllowed += 1
        }
        autoAllowTimer?.invalidate(); autoAllowTimer = nil
        if let due = autoAllow.nextDue(now: now) {
            autoAllowTimer = Timer.scheduledTimer(withTimeInterval: due + 0.02, repeats: false) { [weak self] _ in self?.evaluateAutoAllow() }
        }
    }

    /// Types `text` into a specific session (not only the selected one), then Enter after a short pause as a
    /// separate key press: sent as one chunk, the TUI would take the Enter for part of a paste.
    func submitText(_ text: String, to id: UInt64) {
        guard let s = sessions.first(where: { $0.id == id }), s.exited == nil else { return }
        holdOrSend(id, .raw(Data(text.utf8)))
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in self?.holdOrSend(id, .raw(Data("\r".utf8))) }
    }

    /// The Inspector's NEEDS APPROVAL card: Allow sends the key the daemon's prompt parser named, Deny sends Esc.
    func answerPrompt(session id: UInt64, approve: Bool) {
        guard let s = sessions.first(where: { $0.id == id }), s.exited == nil else { return }
        guard let sc = s.screen, sc.permission else { return }
        if approve {
            guard let k = sc.approveKey else { return }
            answerVerified(session: id, promptKey: sc.promptKey, choice: .key(k, index: sc.approveIndex))
        } else {
            answerVerified(session: id, promptKey: sc.promptKey, choice: .escape(denyIndex: sc.denyIndex))
        }
    }

    /// Answers the prompt `promptKey` of a session and checks it went away (PromptAnswer decides each step): the
    /// option key first; if the same prompt is still on screen, the TUI's own selection (arrows, then Enter);
    /// if it is still there after that, stop and count it (`promptAnswerStuck`, debug `prompt-answer-state`).
    func answerVerified(session id: UInt64, promptKey: String, choice: PromptAnswer.Choice, attempt: Int = 0) {
        let live = sessions.first(where: { $0.id == id })
        let present = live.map { $0.exited == nil && $0.screen?.permission == true && $0.screen?.promptKey == promptKey } ?? false
        if attempt > 0 && !present { return }   // answered (or the session is gone)
        switch PromptAnswer.next(attempt: attempt, choice: choice, stillPresent: present, selected: live?.screen?.selectedIndex ?? 0) {
        case .done: return
        case .giveUp:
            promptAnswerStuck += 1
            let name = live?.name ?? "A session"
            Toasts.center?.show(title: "\(name) is waiting for permission", message: "Muya could not answer the dialog. It is still waiting: answer it in the session.", seconds: 15)
            return
        case let .write(writes):
            if attempt == 1 { promptAnswerFallbacks += 1 }
            var at: TimeInterval = 0
            for w in writes {
                at += w.delay
                DispatchQueue.main.asyncAfter(deadline: .now() + at) { [weak self] in self?.holdOrSend(id, .raw(Data(w.bytes))) }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + at + PromptAnswer.verifyDelay) { [weak self] in
                self?.answerVerified(session: id, promptKey: promptKey, choice: choice, attempt: attempt + 1)
            }
        }
    }
    /// Answers that needed the arrow fallback, and prompts still showing after it (test hook and diagnostics).
    private(set) var promptAnswerFallbacks = 0
    private(set) var promptAnswerStuck = 0

    /// First-launch migration of the Tauri app's UI state (muya_core::migrate). The daemon call may not exist yet:
    /// an old daemon answers "unknown method" and nothing is stored, so it is tried again next launch.
    func runMigration(completion: @escaping @MainActor (MigrationCall) -> Void = { _ in }) {
        call("migrate.run") { [weak self] r in
            let outcome: MigrationCall
            switch r {
            case let .success(v): outcome = .done(String(describing: v))
            case let .failure(e): outcome = MigrationCall.interpret(ok: false, text: describe(e))
            }
            if case .done = outcome { self?.prefs.set("migrationDone", true) }
            completion(outcome)
        }
    }

    /// A call into muyad's core logic (protocol minor 2); `completion` runs on the main thread. Returns the
    /// request id for `cancelCall` (0 when not connected).
    @discardableResult
    func call(_ method: String, _ params: [String: Any] = [:], completion: @escaping @MainActor (Result<Any, ClientError>) -> Void) -> UInt64 {
        nonisolated(unsafe) let finish = completion
        if mockMode, let v = MockData.call(method, params) {   // dev mock mode: no daemon, canned rows
            nonisolated(unsafe) let value = v
            DispatchQueue.main.async { MainActor.assumeIsolated { finish(.success(value)) } }
            return 0
        }
        guard let conn = connection else {
            let text = ServiceCopy.notConnected(status: service.statusText)
            retryService(minInterval: 3, keepStatus: true)   // a page asking for something is a "try again": start from the top
            DispatchQueue.main.async { MainActor.assumeIsolated { finish(.failure(.notConnected(text))) } }
            return 0
        }
        return conn.call(method, params) { r in
            nonisolated(unsafe) let result = r
            DispatchQueue.main.async { MainActor.assumeIsolated { finish(result) } }
        }
    }

    /// The folder of the selected terminal, when it is one to work in: nil without a local work folder.
    var workFolder: String? { selected.map(\.cwd).flatMap { LabsLogic.isFolder($0) ? nil : $0 } }

    func cancelCall(_ req: UInt64) { if req != 0 { connection?.cancelCall(req) } }

    /// `muya://terminal-opened` (the MCP `open_terminal`): muyad started a shell itself; adopt it under the name the agent gave it.
    /// The tab joins the list without taking the focus from what the operator is doing (unless nothing is selected).
    func adoptStartedTerminal(_ event: String, _ payload: String) {
        guard event == "muya://terminal-opened", let t = StartedTerminal(payload: payload) else { return }
        if !sessions.contains(where: { $0.id == t.id }) {
            do { try adopt(SessionInfo(id: t.id, pid: t.pid, cols: t.cols ?? UInt16(grid.cols), rows: t.rows ?? UInt16(grid.rows), endSeq: 0, exited: nil, cwd: t.cwd ?? "", uuid: nil)) } catch { return }
            if let s = sessions.last { setName(s, t.name) }
            resolveUUIDs()
            delegate?.storeDidChangeSessions(self)
            if selected == nil { select(sessions.last, persist: false) }
            if wantFocus == t.id { wantFocus = nil; select(sessions.last) }
        }
        labsDidAdoptTerminal(t)
    }

    /// The SSH page's Connect: bring session `id` forward now, or as soon as its `terminal-opened` event adopts it.
    func selectWhenAdopted(_ id: UInt64) {
        guard id != 0 else { return }   // 0 = a reply that did not parse; it would never match and swallow the next focus
        if let s = sessions.first(where: { $0.id == id }) { select(s) } else { wantFocus = id }
    }
    private var wantFocus: UInt64?

    /// Opens a shell in `cwd` and types `command` into it (resume a Claude session).
    func openShell(cwd: String, name: String, typing command: String, agent: String? = nil, launch: AgentLaunch? = nil) {
        if !mockMode, ExitDiag.isClaudeCommand(command), launchClaude(cwd: cwd, name: name, command: command, launch: launch) != nil { return }
        guard let s = spawn(cwd: cwd, name: name), let conn = connection else { return }
        if let agent { s.kind = agent; delegate?.store(self, didUpdate: s) }
        if agent == "codex" { noteAgentLaunch(s, launch: launch, command: command, codex: true) }
        if agent == "opencode", launch != nil { noteAgentLaunch(s, launch: launch, command: command) }
        conn.send(.paste(id: s.id, text: command))
        conn.send(.key(id: s.id, key: "enter", mods: 0, text: nil))
    }

    /// A plain shell tab that runs `command`. Not for starting an agent: `claude auth login` is no conversation to resume.
    func runInNewTab(_ command: String, name: String) -> Bool {
        guard let s = spawn(cwd: NSHomeDirectory(), name: name), let conn = connection else { return false }
        conn.send(.paste(id: s.id, text: command))
        conn.send(.key(id: s.id, key: "enter", mods: 0, text: nil))
        return true
    }

    /// P3: told when the user closes a session (⌘⇧T brings it back).
    var onUserClose: ((SessionModel) -> Void)?
    /// A conversation the user ended (tab closed, agent quit): the resume list must not bring it back.
    var onConversationEnded: ((String) -> Void)?

    func close(_ s: SessionModel) {
        userClosed.insert("\(s.id):\(s.pid)")
        onUserClose?(s)
        if let id = s.agentLaunch?.agentId { onConversationEnded?(id) }
        connection?.send(.close(id: s.id))
        sessions.removeAll { $0 === s }
        publishSnapshot()
        forgetUI(s.uiKey)   // P3.4: an explicit Close is the end of the session
        delegate?.storeDidChangeSessions(self)
        if selected === s { select(sessions.last, persist: false) }
    }

    func rename(_ s: SessionModel, to name: String) {
        setName(s, name)
        if uiMigrated {
            if !ui.renamed.contains(s.uiKey) { ui.renamed.append(s.uiKey) }
            ui.titleSeen[s.uiKey] = nil
            saveUISoon()
            nameClaude(s, name)
            followClaudeTitles(force: true)   // notes the name Claude has now, so that a later one is told from it
        }
        delegate?.store(self, didUpdate: s)
    }

    /// Its Claude gets the name too (`/rename`), as soon as it is at rest. An error means that there is no Claude to name.
    private func nameClaude(_ s: SessionModel, _ name: String) {
        guard !mockMode, s.exited == nil else { return }
        givenToClaude[s.uiKey] = name.trimmingCharacters(in: .whitespacesAndNewlines)
        _ = call("sessions.name_claude", ["id": NSNumber(value: s.id), "name": name]) { [weak self] r in
            if case .failure = r { self?.givenToClaude[s.uiKey] = nil }
        }
    }

    func refreshDirectories() {
        for s in sessions where s.exited == nil {
            if let d = SessionModel.currentDirectory(of: s.pid), d != s.cwd { s.cwd = d; delegate?.store(self, didUpdate: s) }
        }
        followClaudeTitles()
    }

    /// muyad keeps the roots in memory and never reads the app's state (muyad lib.rs `spawn_cwds`), so without this
    /// push ssh_scp refused every path and a restarted daemon lost its git roots. Start folders only: `cd` moves nothing.
    func pushWorkspaceRoots() {
        guard connected, !mockMode, connection != nil else { return }
        let roots = WorkspaceRootsLogic.roots(cwds: sessions.map(\.startCwd), keep: selectedRoot)
        guard roots != pushedRoots else { return }
        pushedRoots = roots
        call("workspace.set_roots", ["roots": roots]) { [weak self] r in
            if case .failure = r, self?.pushedRoots == roots { self?.pushedRoots = nil }
        }
    }

    func applyTheme(_ t: TerminalTheme) {
        theme = t
        for s in sessions { s.replica.apply(theme: t) }
    }

    // MARK: Input (the one path every keystroke takes, real or scripted)

    func sendText(_ text: String) {
        guard let s = selected, s.exited == nil, !text.isEmpty else { return }
        s.replica.scrollToBottom()
        s.replica.clearSelection() // typing replaces the selection, as in Ghostty
        holdOrSend(s.id, .raw(Data(text.utf8)))
    }

    func sendKey(_ key: String, mods: UInt16, text: String? = nil) {
        guard let s = selected, s.exited == nil else { return }
        s.replica.scrollToBottom()
        s.replica.clearSelection()
        holdOrSend(s.id, .key(key: key, mods: mods, text: text))
    }

    /// Both preference files, written now (quit, focus lost, signals).
    // At quit a scheduled UI save may not have run yet; the buffered runtime keys must reach the file too.
    func flushPrefs() { prefs.flush(); legacy.flush(); if uiMigrated { saveUINow() } }

    func paste(_ text: String, allowEmpty: Bool = false) {
        guard let s = selected, s.exited == nil, allowEmpty || !text.isEmpty else { return }
        s.replica.scrollToBottom()
        s.replica.clearSelection()
        holdOrSend(s.id, .paste(text))
    }

    func sendMouse(session: SessionModel? = nil, col: Int, row: Int, button: String, action: String, mods: UInt16) {
        guard let s = session ?? selected, s.exited == nil else { return }
        holdOrSend(s.id, .mouse(col: UInt16(max(0, col)), row: UInt16(max(0, row)), button: button, action: action, mods: mods))
    }

    func applySavedOrder() {
        let saved = uiMigrated ? ui.order : legacyUI.order
        guard !saved.isEmpty else { return }
        let keys = SplitLogic.applyOrder(sessions.map(\.uiKey), saved: saved)
        let byKey = Dictionary(sessions.map { ($0.uiKey, $0) }, uniquingKeysWith: { a, _ in a })
        let next = keys.compactMap { byKey[$0] }
        guard !zip(next, sessions).allSatisfy({ $0 === $1 }) else { return }
        sessions = next
        publishSnapshot()
    }

    /// Drag-to-reorder in the agent list (App.tsx reorderAgents): `s` takes the place of `target`; the order is kept across restarts.
    func moveSession(_ s: SessionModel, to target: SessionModel) {
        let next = SplitLogic.reorder(sessions.map(\.uiKey), from: s.uiKey, to: target.uiKey)
        let byKey = Dictionary(sessions.map { ($0.uiKey, $0) }, uniquingKeysWith: { a, _ in a })
        sessions = next.compactMap { byKey[$0] }
        if uiMigrated {
            // Sessions still being restored keep their place: the move is made in the saved list, not in the live one.
            let all = SessionUIState.unique(ui.order + sessions.map(\.uiKey))
            ui.order = SplitLogic.reorder(all, from: s.uiKey, to: target.uiKey)
            saveUISoon()
        } else {
            legacyUI.order = next
            if legacyWrites, let d = try? JSONSerialization.data(withJSONObject: next) { try? SecureFile.write(d, to: orderURL) }
        }
        publishSnapshot()
        delegate?.storeDidChangeSessions(self)
    }

    /// An agent opened this session (open_session): remembered with the name like the tab name, so it survives a restart of the app.
    func markOpened(_ s: SessionModel, by opener: String) {
        s.openedBy = opener
        if uiMigrated { ui.openers[s.uiKey] = opener; saveUISoon() } else {
            legacyUI.openers[s.uiKey] = opener
            if legacyWrites, let d = try? JSONSerialization.data(withJSONObject: legacyUI.openers, options: [.sortedKeys]) { try? SecureFile.write(d, to: openersURL) }
        }
        delegate?.store(self, didUpdate: s)
    }
}

// MARK: Session UI state (PRD update-keeps-sessions P3.1-P3.4)

extension Store {
    /// Test hook (AC34 negative control): names, pins, order and split groups keyed by `id:pid` again; the uuid itself stays.
    static var disableUUID: Bool {
        #if MUYA_TEST_HOOKS
        return ProcessInfo.processInfo.environment["MUYA_TEST_DISABLE_UUID"] == "1"
        #else
        return false
        #endif
    }

    /// The 5.0.12 files are written only while the daemon gives no uuid (an old muyad): they are the downgrade copy.
    var legacyWrites: Bool { !uiMigrated && (linkMinor < minorHandoff || Self.disableUUID) }

    func refreshKey(_ s: SessionModel, fresh: Bool = false) {
        let runtime = "\(s.id):\(s.pid)"
        guard uiMigrated, !Self.disableUUID else { s.uiKey = runtime; return }
        let before = ui
        s.uiKey = ui.adoptKey(runtime: runtime, uuid: s.uuid, started: s.started, fresh: fresh)
        if ui != before { saveUISoon() }
    }

    func defaultName(_ cwd: String) -> String { LabsLogic.folderLabel(cwd) ?? (cwd == home || cwd.isEmpty ? "Shell" : (cwd as NSString).lastPathComponent) }
    func savedName(_ s: SessionModel) -> String? { uiMigrated ? ui.names[s.uiKey] : legacyUI.names[s.uiKey] }

    func setName(_ s: SessionModel, _ name: String) {
        s.name = name
        if uiMigrated { ui.names[s.uiKey] = name; saveUISoon(); return }
        legacyUI.names[s.uiKey] = name
        if legacyWrites, let d = try? JSONSerialization.data(withJSONObject: legacyUI.names, options: [.sortedKeys]) { try? SecureFile.write(d, to: namesURL) }
    }

    // Every session has a place in the saved order, so one restored after a crash (new ptyd id) comes back where it was.
    func noteInOrder(_ s: SessionModel) {
        guard uiMigrated, ui.persistable(s.uiKey), !ui.order.contains(s.uiKey) else { return }
        ui.order = SessionUIState.unique(ui.order + sessions.map(\.uiKey).filter(ui.persistable) + [s.uiKey])
        saveUISoon()
    }

    /// `Spawned` carries no uuid. It is asked for off the main thread's critical path; until it arrives the session's state is
    /// buffered under its runtime key (SessionUIState.pending), and a few bounded retries cover a slow registry write.
    func resolveUUIDs(_ attempt: Int = 0) {
        guard linkMinor >= minorHandoff, connection != nil, !restore.unsupported, sessions.contains(where: { $0.uuid == nil }) else { return }
        call("sessions.registry") { [weak self] r in
            guard let self else { return }
            if case let .success(v) = r, let entries = RegistryEntry.parseList(v) { self.fillUUIDs(entries) }
            guard attempt < 4, self.sessions.contains(where: { $0.uuid == nil }) else { return }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.25 * Double(1 << attempt)) { [weak self] in self?.resolveUUIDs(attempt + 1) }
        }
    }

    func fillUUIDs(_ entries: [RegistryEntry]) {
        for s in sessions where s.uuid == nil {
            if let u = RegistryEntry.matchUUID(entries, id: s.id, pid: s.pid, exited: s.exited != nil) { learnedUUID(s, u) }
        }
    }

    /// The one place a session's uuid arrives after its adoption: its state moves from the `id:pid` key to the uuid.
    func learnedUUID(_ s: SessionModel, _ uuid: String) {
        guard s.uuid == nil else { return }
        #if MUYA_TEST_HOOKS
        let held = "\(s.id):\(s.pid)"
        if Self.uuidDelayMs > 0, !uuidReleased.contains(held) {
            if uuidHeld.insert(held).inserted {
                DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Self.uuidDelayMs)) { [weak self, weak s] in
                    guard let self, let s, self.sessions.contains(where: { $0 === s }) else { return }
                    self.uuidReleased.insert(held); self.learnedUUID(s, uuid)
                }
            }
            return
        }
        #endif
        s.uuid = uuid
        let old = s.uiKey
        refreshKey(s)
        guard old != s.uiKey else { return }
        noteInOrder(s)
        saveUISoon()
        onUIGroupsChanged?()
        delegate?.store(self, didUpdate: s)
    }

    func reapplySelection() {
        guard uiMigrated, let want = ui.selected, selectionIsFallback || selected == nil,
              let s = sessions.first(where: { $0.uiKey == want }), s !== selected else { return }
        select(s, persist: false)
        selectionIsFallback = false
    }

    func forgetUI(_ key: String) {
        guard uiMigrated else { return }
        let groupsBefore = ui.groups, tgroupsBefore = ui.tgroups
        if ui.closed(key) { saveUINow() }
        if ui.groups != groupsBefore || ui.tgroups != tgroupsBefore { onUIGroupsChanged?() }
    }

    // MARK: Pins follow the session (AC33); before the migration they are names, as in 5.0.12.

    func isPinned(_ s: SessionModel) -> Bool { uiMigrated ? ui.pins.contains(s.uiKey) : legacyUI.pinNames.contains(s.name) }

    func togglePin(_ s: SessionModel) {
        if uiMigrated {
            if let i = ui.pins.firstIndex(of: s.uiKey) { ui.pins.remove(at: i) } else { ui.pins.append(s.uiKey) }
            saveUISoon(); return
        }
        if let i = legacyUI.pinNames.firstIndex(of: s.name) { legacyUI.pinNames.remove(at: i) } else { legacyUI.pinNames.append(s.name) }
        if legacyWrites { prefs.set("pinnedAgents", legacyUI.pinNames) }
    }

    func pinnedNames() -> [String] {
        guard uiMigrated else { return legacyUI.pinNames }
        return ui.pins.compactMap { k in sessions.first { $0.uiKey == k }?.name }
    }

    // MARK: Split groups (P3.2)

    func loadGroups() -> [SplitGroup] { uiMigrated ? ui.groups : legacyUI.groups }

    func saveGroups(_ groups: [SplitGroup]) {
        if uiMigrated {
            let before = ui
            ui.groups = groups
            ui.tgroups = TerminalGroupLogic.absorb(ui.tgroups, splits: groups)
            if ui != before { saveUISoon() }
            return
        }
        legacyUI.groups = groups
        guard legacyWrites else { return }
        let data = try? JSONSerialization.data(withJSONObject: SplitLogic.encode(groups))
        legacy.set(PrefKeys.splitGroups, data.flatMap { String(data: $0, encoding: .utf8) })
    }

    // MARK: Terminal groups (PRD terminal-groups); before the migration there are none (no uuid keys to hold them).

    func loadTerminalGroups() -> [TerminalGroup] { uiMigrated ? ui.tgroups : [] }

    /// Stored against the stored split groups, so a split stays whole inside one group (I1).
    func saveTerminalGroups(_ groups: [TerminalGroup]) {
        guard uiMigrated else { return }
        let next = TerminalGroupLogic.absorb(groups, splits: ui.groups)
        if ui.tgroups != next { ui.tgroups = next; saveUISoon() }
    }

    // MARK: Persistence

    func saveUISoon() {
        guard !uiSaveScheduled else { return }
        uiSaveScheduled = true
        DispatchQueue.main.async { [weak self] in self?.saveUINow() }
    }

    func saveUINow() {
        uiSaveScheduled = false
        uiFile.save(ui)
    }

    /// Names for the restore placeholders: the custom name, not the folder.
    var placeholderNames: [String: String] { uiMigrated && !Self.disableUUID ? ui.names : [:] }

    // MARK: Migration (P3.3) and GC (P3.4), driven by every `sessions.registry` answer

    func uiRegistryAnswer(_ reply: Any?, restoring: Bool, placeholders: Set<String>) {
        let r = SessionUIMigration.readiness(reply)
        if !uiMigrated {
            guard !Self.disableUUID else { uiStatus = "waiting: uuid keys disabled (test)"; return }
            guard r.ready else { uiStatus = "waiting: \(r.reason)"; return }
            let live = sessions.compactMap { s in s.uuid.map { (key: "\(s.id):\(s.pid)", uuid: $0) } }
            var fallback: [String: String] = [:]
            for e in r.entries { if let id = e.id, let pid = e.pid { fallback["\(id):\(pid)"] = defaultName(e.cwd) } }
            for s in sessions { fallback["\(s.id):\(s.pid)"] = s.name }
            let map = SessionUIMigration.mapping(entries: r.entries, live: live)
            var next = SessionUIMigration.migrate(legacyUI, map: map, fallbackNames: fallback, selected: selectionIsFallback ? nil : selected?.uuid)
            next.order = SessionUIState.unique(next.order + sessions.compactMap(\.uuid))
            ui = next
            uiStatus = "done (migrated \(map.count) keys)"
            for s in sessions { refreshKey(s) }
            saveUINow()
            applySavedOrder()
            onUIGroupsChanged?()
            delegate?.storeDidChangeSessions(self)
            return
        }
        guard r.ready, !restoring else { uiGCReport = "skipped: \(r.ready ? "a restore is running" : r.reason)"; return }
        let keep = Set(r.entries.map(\.uuid)).union(sessions.map(\.uiKey)).union(placeholders)
        let groupsBefore = ui.groups, tgroupsBefore = ui.tgroups
        let gone = SessionUIMigration.collect(&ui, keep: keep)
        uiGCReport = "ran: removed \(gone.count)\(gone.isEmpty ? "" : " " + gone.joined(separator: ","))"
        guard !gone.isEmpty else { return }
        saveUINow()
        if ui.groups != groupsBefore || ui.tgroups != tgroupsBefore { onUIGroupsChanged?() }
        delegate?.storeDidChangeSessions(self)
    }
}
