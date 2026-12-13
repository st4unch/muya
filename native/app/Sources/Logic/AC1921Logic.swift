// AC19 / AC21 logic without any UI: how a failed connection is classified (needs approval / version skew / just
// unreachable), what the onboarding and restart screens say, the resume plan the daemon keeps across a restart, and the
// state machine of "Restart service". Pure functions and values so the unit tests can drive them.

import Foundation

/// What a failed connection to muyad means for the user.
public enum ServiceProblem: Equatable, Sendable {
    /// ptyd/muyad is not approved in Login Items (AC21): muyad answers `not_approved`, or its socket does not exist
    /// while the system says the login item waits for approval.
    case needsApproval
    /// The app and the running daemons speak different protocol majors (AC19).
    case versionSkew(Incompat)
    /// The protocol matches but the running services belong to another copy of the app (moved to the Trash, or replaced in place):
    /// they lack this copy's fixes. The same restart dialog offers to start this copy's own.
    case staleService(StaleService)
    /// Another bundle with this app's identifier makes macOS start (or fail to start) the service from the wrong copy.
    case brokenBundles(BundleReport)
    /// Anything else: the normal "not connected, retrying" banner.
    case unreachable(String)

    public static func classify(_ error: Error, loginItemWaitsForApproval: Bool = false) -> ServiceProblem {
        guard let e = error as? ClientError else { return .unreachable("\(error)") }
        switch e {
        case let .incompatible(info): return .versionSkew(info)
        case let .server(code, message):
            if code == "not_approved" { return .needsApproval }
            if code == "incompatible" { return .versionSkew(skewWithoutDetail(message)) }
            _ = message; return .unreachable("\(e)")
        case .socket: return loginItemWaitsForApproval ? .needsApproval : .unreachable("\(e)")
        default: return .unreachable("\(e)")
        }
    }

    /// An `incompatible` error from a daemon that predates the detail: the dialog still works, without versions or sessions.
    static func skewWithoutDetail(_ message: String) -> Incompat {
        let unknown = ProtoVersion(major: 0, minor: 0, build: "")
        return Incompat(daemon: unknown, client: ProtoVersion(major: protoMajor, minor: protoMinor, build: ""), required: unknown, speak: unknown, sessions: [])
    }
}

/// What is wrong with the running background services and what a restart would end.
public struct StaleService: Equatable, Sendable {
    public var verdict: ServiceIdentity.Verdict
    /// "muyad" / "muya-ptyd": which program the verdict is about.
    public var program: String
    public var sessions: [LiveSession]
    /// For the message: this copy's bundle path and release, the release the running service announced, and why an automatic
    /// takeover did not work (nil = not tried / not applicable).
    public var appPath: String?, appVersion: String?, daemonVersion: String?, takeoverFailure: String?
    /// muyad's policy requires this ptyd build to be replaced (`ptyd_replace_required`): the dialog's Restart ends the sessions.
    public var replaceRequired = false
    /// The protocol minor the running muyad announced; nil = unknown (the dialog then says the conservative "ends").
    public var daemonMinor: UInt16?
    /// A version-skew restart is in play (the app speaks another major): the button then takes the legacy `Upgrade` path.
    public var skewActive = false
    public init(verdict: ServiceIdentity.Verdict, program: String, sessions: [LiveSession], appPath: String? = nil, appVersion: String? = nil, daemonVersion: String? = nil, takeoverFailure: String? = nil, replaceRequired: Bool = false, daemonMinor: UInt16? = nil, skewActive: Bool = false) {
        self.verdict = verdict; self.program = program; self.sessions = sessions
        self.appPath = appPath; self.appVersion = appVersion; self.daemonVersion = daemonVersion; self.takeoverFailure = takeoverFailure
        self.replaceRequired = replaceRequired; self.daemonMinor = daemonMinor; self.skewActive = skewActive
    }

    /// Does the button of this dialog keep the running sessions? Read from the plan the button runs, never a second predicate.
    public var restartKeepsSessions: Bool {
        guard !replaceRequired, !skewActive, let m = daemonMinor else { return false }
        let live = sessions.filter { $0.exited == nil }.count
        let plan = ServiceTakeover.plan(program: program, daemonMinor: m, liveSessions: live)
        return plan == .liveMuyad || plan == .muyadOnlyNoUpgrade
    }
}

public enum ServiceCopy {
    public static let starting = "Starting the background service…"
    /// A build that owns no background service (a dev build, a fake HOME, a hand-started daemon): it must never send
    /// the user to the installed Muya's Login Items switch over a service this copy was never going to have.
    public static let noServiceHere = "Not connected to a background service. This copy does not manage one — start a daemon for it, or use the installed Muya."
    /// The last-resort text: what is wrong and the one thing to do. Never "connection closed".
    public static func cannotStart(detail: String?, jobLoaded: Bool?) -> String {
        let why = jobLoaded == true ? "macOS lists the background service but it does not answer." : "macOS did not start the background service."
        return why + " Open System Settings › General › Login Items & Extensions, make sure Muya is switched on under “Allow in the Background”, then press Retry. If it still fails, quit Muya, sign out of macOS and in again."
            + (detail.map { " (macOS said: \($0))" } ?? "")
    }
    /// What a page shows when it asked the service for something and there is no connection.
    public static func notConnected(status: String?) -> String {
        if let s = status, s.contains("Retry") { return s }
        return (status ?? "The background service is not running yet. Muya is starting it.") + " Press Retry in a moment."
    }
    /// The status line while macOS cannot start the service because of a second copy; stays after the dialog was dismissed.
    public static let bundlesStatus = "macOS cannot start the background service: more than one copy of Muya is installed."
    public static let bundlesTitle = "More than one copy of Muya is installed"
    public static let staleTitle = "Restart the Muya background service?"
    /// `home` shortens the path the way the app does elsewhere.
    public static func staleBody(_ s: StaleService, kept: Int, home: String) -> String {
        let why: String
        switch s.verdict {
        case let .otherCopy(running): why = "The background service (\(s.program)) that is running belongs to another copy of Muya (\(KeptSession.abbreviate(running, home: home))), so the latest fixes in this copy are not active yet."
        case let .differentBuild(daemon, app): why = "The background service (\(s.program)) is \(daemon.map { "from release \($0)" } ?? "from an older release"), this copy of Muya is \(app), so the latest fixes are not active yet."
        case .replaced: why = "The background service (\(s.program)) was started before this copy of Muya was installed, so the latest fixes are not active yet."
        default: why = "The background service is not the one inside this copy of Muya."
        }
        var names = ""
        if let ap = s.appPath {
            names = " This copy: \(KeptSession.abbreviate(ap, home: home))\(s.appVersion.map { " (\($0))" } ?? ""). Running service: "
            if case let .otherCopy(running) = s.verdict { names += KeptSession.abbreviate(ServiceTakeover.bundlePath(ofProgram: running), home: home) } else { names += "this copy's path" }
            names += s.daemonVersion.map { " (\($0))." } ?? "."
        }
        let failed = s.takeoverFailure.map { " Muya tried to switch to this copy's service by itself and could not (\($0))." } ?? ""
        let n = "\(kept) running session\(kept == 1 ? "" : "s")"
        let tail = kept == 0 ? "No sessions are open, so nothing is lost." : s.restartKeepsSessions ? "Restarting keeps your \(n). “Later” keeps everything running as it is." :
            "Restarting ends the \(n) below and opens each again in the same folder, resuming the Claude conversation where there is one; anything running in a plain shell stops. “Later” keeps everything running as it is."
        return why + names + failed + " " + tail
    }

    public static let onboardingTitle = "Allow the Muya background service"
    public static let onboardingWhat = "Muya runs your terminals in a small background service. It keeps your sessions alive when you quit or update the app, and it is what lets schedules and permission prompts keep working while the window is closed."
    public static let onboardingWhy = "macOS asks you to approve background services once. Until you do, Muya cannot start any session."
    public static let onboardingSteps = "Open System Settings > General > Login Items, and under “Allow in the Background” switch on Muya. This screen continues by itself as soon as it is on."
    public static let onboardingButton = "Open Login Items"
    public static let waiting = "Waiting for approval…"
    public static let approved = "Approved. Starting…"

    public static let restartTitle = "Restart the Muya background service?"
    public static func restartBody(daemon: ProtoVersion, app: ProtoVersion, kept: Int) -> String {
        let versions = daemon.major == 0 ? "The app and the background service run different versions."
            : "The app speaks protocol \(app.major).\(app.minor) but the background service still runs \(daemon.major).\(daemon.minor)."
        let tail = kept == 0 ? "No sessions are open, so nothing is lost." :
            "Restarting ends the \(kept) running session\(kept == 1 ? "" : "s") below and opens each again in the same folder, resuming the Claude conversation where there is one. “Later” keeps everything running as it is."
        return versions + " " + tail
    }
    public static let restartButton = "Restart service"
    public static let staleRestartButton = "Use this copy's service"
    public static let laterButton = "Later"
    public static let compatNote = "Muya and its background service run different versions. Choose Restart Background Service in the Muya menu when it suits you."
}

/// One row of the “sessions that will be kept” list.
public struct KeptSession: Equatable, Sendable {
    public var title: String
    public var detail: String
    public static func rows(_ sessions: [LiveSession], home: String) -> [KeptSession] {
        sessions.filter { $0.exited == nil }.map { s in
            let folder = s.cwd.isEmpty ? "~" : abbreviate(s.cwd, home: home)
            let name = s.cwd.isEmpty || s.cwd == home ? "Shell" : (s.cwd as NSString).lastPathComponent
            return KeptSession(title: name, detail: s.claudeSessionId.map { "\(folder) · resumes Claude conversation \(String($0.prefix(8)))" } ?? folder)
        }
    }
    static func abbreviate(_ path: String, home: String) -> String {
        if path == home { return "~" }
        return !home.isEmpty && path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path
    }
}

/// What the app does with one entry of the resume plan.
public struct ResumeStep: Equatable, Sendable {
    public var cwd: String
    public var name: String
    /// Typed into the new shell (`claude --resume …`), nil for a plain shell.
    public var command: String?
    public var launch: AgentLaunch? = nil

    /// `exists` tells whether a folder is still there (a deleted project falls back to the home folder).
    public static func steps(_ plan: [LiveSession], home: String, mode: String? = nil, claude: String = "claude", exists: (String) -> Bool) -> [ResumeStep] {
        plan.filter { $0.exited == nil }.map { s in
            let cwd = (!s.cwd.isEmpty && exists(s.cwd)) ? s.cwd : home
            let base = cwd == home ? "Shell" : (cwd as NSString).lastPathComponent
            let cmd = s.claudeSessionId.flatMap { SessionsLogic.resumeCommand($0, mode: mode, claude: claude) }
            return ResumeStep(cwd: cwd, name: cmd == nil ? base : "↻ \(base)", command: cmd, launch: cmd == nil ? nil : .claude(mode: mode, resume: s.claudeSessionId))
        }
    }

    /// `upgrade.resume_plan` result -> sessions; `pending == false` or garbage -> nothing to do.
    public static func parsePlan(_ value: Any) -> [LiveSession]? {
        guard let d = value as? [String: Any], (d["pending"] as? Bool) == true, let arr = d["sessions"] as? [Any] else { return nil }
        let list = arr.compactMap { try? Control.live($0) }
        return list.count == arr.count ? list : nil
    }
}

/// Progress of “Restart service” as the dialog shows it.
public enum RestartPhase: Equatable, Sendable {
    case idle
    case restarting
    case resuming(done: Int, total: Int)
    case finished(resumed: Int)
    case failed(String)

    public var text: String {
        switch self {
        case .idle: return ""
        case .restarting: return "Restarting the service…"
        case let .resuming(done, total): return "Opening your sessions again (\(done) of \(total))…"
        case let .finished(n): return n == 0 ? "Done. The service runs the new version." : "Done. \(n) session\(n == 1 ? "" : "s") opened again."
        case let .failed(m): return m
        }
    }
    public var busy: Bool { if case .restarting = self { return true }; if case .resuming = self { return true }; return false }
}

/// The start of a restart (`upgrade.begin` / `Upgrade`): asked without blocking the main thread, one at a time. Its answer,
/// its timeout or a lost link settles it exactly once; whatever comes later (a late answer) is ignored.
public struct RestartStart: Equatable, Sendable {
    public private(set) var inFlight: UInt64?
    private var last: UInt64 = 0
    public init() {}
    public var pending: Bool { inFlight != nil }
    /// A token for a new start, or nil while one is still under way (a second "Restart service" starts nothing).
    public mutating func begin() -> UInt64? {
        guard inFlight == nil else { return nil }
        last += 1
        inFlight = last
        return last
    }
    /// May a chained step of this start go on?
    public func current(_ token: UInt64) -> Bool { inFlight == token }
    /// True only for the first settlement of the start under way.
    public mutating func settle(_ token: UInt64) -> Bool {
        guard inFlight == token else { return false }
        inFlight = nil
        return true
    }
}

/// The first of several racing outcomes (an answer, its timeout) wins; it may be claimed from any thread.
public final class FirstOutcome: @unchecked Sendable {
    private let lock = NSLock()
    private var taken = false
    public init() {}
    public func claim() -> Bool {
        lock.lock(); defer { lock.unlock() }
        if taken { return false }
        taken = true
        return true
    }
}

/// A daemon request whose answer is waited for without blocking anybody: `done` runs once on `queue`, with the answer
/// or `.timeout`, whichever comes first. `send` hands its completion to the connection (it may run on any thread).
public func answerWithin<T>(_ timeout: TimeInterval, on queue: DispatchQueue = .main,
                            _ send: (@escaping @Sendable (Result<T, ClientError>) -> Void) -> Void,
                            done: @escaping (Result<T, ClientError>) -> Void) {
    let first = FirstOutcome()
    nonisolated(unsafe) let finish = done
    send { r in
        nonisolated(unsafe) let r = r
        queue.async { if first.claim() { finish(r) } }
    }
    queue.asyncAfter(deadline: .now() + timeout) { if first.claim() { finish(.failure(.timeout)) } }
}

/// How the app reconnects: the pace, and what a failure means in each state.
public struct ReconnectPolicy: Equatable, Sendable {
    /// Seconds until the next try. Onboarding polls slowly (every 2 s) and a restart quickly (every 0.5 s); a plain
    /// outage keeps the old 1 s.
    public static func delay(onboarding: Bool, restarting: Bool) -> TimeInterval { restarting ? 0.5 : onboarding ? 2 : 1 }
    /// A restart waits for launchd to bring the daemons back; it gives up after this long.
    public static let restartTimeout: TimeInterval = 60
}
