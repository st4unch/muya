// Folder access (docs/prd-folder-access.md): macOS asks for Documents, Desktop and Downloads, and Muya asks it itself, from the
// processes that really read those folders (muya-ptyd, muyad, the app), in one user-started pass. Pure logic and injected
// system calls only; the card, the Settings rows and the debug hooks are Sources/App/FolderAccessUI.swift.
//
// Nothing here ever probes on its own: a probe of a folder nobody answered raises the macOS dialog, so every probe starts from
// a click (Continue, Allow access, Ask again) or from a re-read of a folder the user already went through while the card or
// Settings is visible.

import Darwin
import Foundation

public enum FolderKind: String, CaseIterable, Sendable {
    case documents, desktop, downloads

    public var title: String { switch self { case .documents: "Documents"; case .desktop: "Desktop"; case .downloads: "Downloads" } }
    /// The directory name under the home.
    public var dirName: String { title }
    /// The TCC service `tccutil reset` takes.
    public var service: String {
        switch self { case .documents: "SystemPolicyDocumentsFolder"; case .desktop: "SystemPolicyDesktopFolder"; case .downloads: "SystemPolicyDownloadsFolder" }
    }
    public var helper: String {
        switch self {
        case .documents: "Your documents and projects kept in ~/Documents."
        case .desktop: "Files and projects on your Desktop."
        case .downloads: "Files in ~/Downloads."
        }
    }
}

public enum FolderProcess: String, CaseIterable, Sendable { case ptyd, muyad, app }

/// Muya's record for one folder (never a live read).
public enum FolderStored: String, Sendable {
    case notAsked, granted, denied, unknown
    public var label: String { switch self { case .notAsked: "Not asked"; case .granted: "Allowed"; case .denied: "Denied"; case .unknown: "Unknown" } }
}

/// What one process said about one folder.
public enum FolderOutcome: Equatable, Sendable {
    case granted, denied, missing, error, skipped, interrupted
    /// ptyd (or muyad) too old to probe, or answered "unknown method": no frame was sent, nothing is learned.
    case tooOld

    public static func parse(_ status: String) -> FolderOutcome {
        switch status {
        case "granted": .granted
        case "denied": .denied
        case "missing": .missing
        case "skipped": .skipped
        case "interrupted": .interrupted
        case "unavailable": .tooOld
        default: .error
        }
    }
}

public struct FolderProbeResult: Equatable, Sendable {
    public var outcome: FolderOutcome
    /// The bundle id the process reports about itself (daemons only).
    public var bundleID: String
    public init(_ outcome: FolderOutcome, bundleID: String = "") { self.outcome = outcome; self.bundleID = bundleID }

    /// The answer of `folder_access.probe`, or the error text of a failed call.
    public static func fromRPC(value: Any?, error: String?) -> FolderProbeResult {
        if let error { return FolderProbeResult(error.contains("unknown method") ? .tooOld : .interrupted) }
        guard let d = value as? [String: Any], let s = d["status"] as? String else { return FolderProbeResult(.error) }
        return FolderProbeResult(FolderOutcome.parse(s), bundleID: d["bundle_id"] as? String ?? "")
    }
}

public enum PassMerge: Equatable, Sendable {
    case unchanged, interrupted
    case set(FolderStored)
}

/// Does the running muya-ptyd speak protocol 1.5 (the folder probe)? Learned from the `ptyd` field of the existing `upgrade.status`.
public enum PtydAvailability: Equatable, Sendable {
    /// Not asked yet in this run.
    case pending
    case speaks, tooOld
    /// "unknown method" from an old muyad, a ptyd that is not linked, or an unreadable answer.
    case unknown

    public static let minMinor = 5

    public static func parse(upgradeStatus value: Any?, error: String?) -> PtydAvailability {
        if error != nil { return .unknown }
        guard let d = value as? [String: Any], let p = d["ptyd"] as? [String: Any],
              let major = (p["major"] as? NSNumber)?.intValue, let minor = (p["minor"] as? NSNumber)?.intValue else { return .unknown }
        return major == 1 && minor >= minMinor ? .speaks : .tooOld
    }
}

/// The card's primary/secondary buttons: .continuePass = Continue + Not now, .askAgain = Ask again + Done, .done = Done + Not now.
public enum FolderCardMode: Equatable, Sendable { case continuePass, askAgain, done }

/// Re-asking `upgrade.status` for ptyd's protocol while the answer is unknown / too old. During an in-place update muyad has not
/// linked the surviving ptyd yet, so the first answer says `ptyd: null` (muyad lib.rs `ptyd_version` is None until the hello).
/// Bounded: `limit` asks, `interval` apart, then it stops for this run; a ptyd that really is old gets no card either way.
public struct PtydRetry: Equatable, Sendable {
    public static let interval: TimeInterval = 2
    public static let limit = 10
    public private(set) var asked = 0
    public init() {}
    /// The delay before the next ask, or nil: nothing to wait for (speaks, not asked yet) or the budget is spent.
    public mutating func next(after ptyd: PtydAvailability) -> TimeInterval? {
        guard ptyd == .unknown || ptyd == .tooOld, asked < Self.limit else { return nil }
        asked += 1
        return Self.interval
    }
}

public protocol FolderPrefsIO: AnyObject {
    func get(_ key: String) -> Any?
    func set(_ key: String, _ value: Any)
}
extension UIPrefs: FolderPrefsIO {}

/// The record: one status per folder, the identity it was obtained under, a "user-started pass completed" marker, and the offer flag.
public final class FolderAccessRecord {
    public static let offeredKey = "folderAccessOffered"
    private let prefs: FolderPrefsIO
    public init(prefs: FolderPrefsIO) { self.prefs = prefs }

    private func key(_ f: FolderKind, _ part: String) -> String { "folderAccess" + f.title + part }

    public var offered: Bool { (prefs.get(Self.offeredKey) as? Bool) ?? false }
    public func markOffered() { setOffered(true) }
    public func setOffered(_ on: Bool) { prefs.set(Self.offeredKey, on) }

    /// An unknown or missing value reads as notAsked, the safe default (it never probes on its own).
    public func status(_ f: FolderKind) -> FolderStored { (prefs.get(key(f, "Status")) as? String).flatMap(FolderStored.init(rawValue:)) ?? .notAsked }
    /// A user-started pass completed for this folder: only then may a re-read probe it without a click.
    public func passed(_ f: FolderKind) -> Bool { (prefs.get(key(f, "Passed")) as? Bool) ?? false }
    public func team(_ f: FolderKind) -> String { (prefs.get(key(f, "Team")) as? String) ?? "" }
    public func bundle(_ f: FolderKind) -> String { (prefs.get(key(f, "Bundle")) as? String) ?? "" }

    public func write(_ f: FolderKind, _ s: FolderStored, team: String, bundle: String, passed: Bool?) {
        prefs.set(key(f, "Status"), s.rawValue); prefs.set(key(f, "Team"), team); prefs.set(key(f, "Bundle"), bundle)
        if let passed { prefs.set(key(f, "Passed"), passed) }
    }

    /// Launch check (no probe): a status obtained under another team id or app bundle id reads notAsked again.
    @discardableResult
    public func validate(team: String, bundle: String) -> [FolderKind] {
        var reset: [FolderKind] = []
        for f in FolderKind.allCases where status(f) != .notAsked && (self.team(f) != team || self.bundle(f) != bundle) {
            write(f, .notAsked, team: team, bundle: bundle, passed: false); reset.append(f)
        }
        return reset
    }
}

public struct FolderAccessIdentity: Equatable, Sendable {
    public var team: String, bundle: String
    public init(team: String, bundle: String) { self.team = team; self.bundle = bundle }
}

public enum FolderAccess {
    public static let settingsURL = "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders"
    public static let settingsFallbackURL = "x-apple.systempreferences:com.apple.preference.security"
    public static let deadline: TimeInterval = 120
    public static let tccutilTimeout: TimeInterval = 10

    // MARK: Rules

    /// The card is offered once per install (first run, and once after the update): every term must hold.
    public static func shouldOffer(offered: Bool, realInstall: Bool, serviceProblem: Bool, otherCardUp: Bool, ptydSpeaks15: Bool) -> Bool {
        !offered && realInstall && !serviceProblem && !otherCardUp && ptydSpeaks15
    }

    /// What the card's two buttons are, from the three stored statuses.
    /// Done: nothing left to ask (all Allowed). Ask again: something is Denied and nothing is still unanswered, so Continue
    /// would only re-read the same denial and look dead. Otherwise Continue (it probes every folder).
    public static func cardMode(_ statuses: [FolderStored]) -> FolderCardMode {
        if statuses.allSatisfy({ $0 == .granted }) { return .done }
        let unanswered = statuses.contains { $0 == .notAsked || $0 == .unknown }
        return statuses.contains(.denied) && !unanswered ? .askAgain : .continuePass
    }

    /// The table of §2.1, first match wins.
    public static func merge(_ results: [FolderProbeResult]) -> PassMerge {
        let o = results.map(\.outcome)
        if o.contains(.interrupted) { return .interrupted }
        if o.contains(.tooOld) { return .unchanged }
        if o.contains(.denied) { return .set(.denied) }
        if o.contains(.error) { return .set(.unknown) }
        if o.allSatisfy({ $0 == .skipped }) { return .unchanged }
        return .set(.granted)
    }

    /// A real install: `$HOME` equals the passwd home (not `LoginItem.isRealHome`, whose e2e branch is inverted).
    public static func realInstall(home: String) -> Bool {
        guard let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir else { return false }
        return String(cString: dir) == home
    }

    public static func passwdHome() -> String? {
        guard let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir else { return nil }
        return String(cString: dir)
    }

    // MARK: Probe (the app's own leg)

    /// Lists the folder itself (nothing below it is read or kept).
    public static func list(_ path: String) -> Int32? {
        guard let d = opendir(path) else { return errno }
        _ = readdir(d); closedir(d)
        return nil
    }

    public static func classify(errno e: Int32?) -> FolderOutcome {
        guard let e else { return .granted }
        switch e { case EPERM, EACCES: return .denied; case ENOENT: return .missing; default: return .error }
    }

    /// A listing the app did on its own (file tree, ...): which of the three folders, if it is exactly one of them.
    public static func folder(forPath path: String, home: String) -> FolderKind? {
        let p = (path as NSString).standardizingPath
        return FolderKind.allCases.first { p == (home as NSString).appendingPathComponent($0.dirName) }
    }

    /// A failed listing of one of the folders itself: EPERM (not EACCES) is macOS' decision, recorded without any new filesystem call or prompt.
    @discardableResult
    public static func passiveDenied(path: String, errno e: Int32, home: String, record: FolderAccessRecord, identity: FolderAccessIdentity) -> FolderKind? {
        guard e == EPERM, let f = folder(forPath: path, home: home) else { return nil }
        record.write(f, .denied, team: identity.team, bundle: identity.bundle, passed: nil)
        return f
    }

    /// The errno behind a Foundation listing error (its underlying POSIX error), if any.
    public static func posixCode(of error: Error) -> Int32? {
        let ns = error as NSError
        if ns.domain == NSPOSIXErrorDomain { return Int32(ns.code) }
        if let u = ns.userInfo[NSUnderlyingErrorKey] as? NSError, u.domain == NSPOSIXErrorDomain { return Int32(u.code) }
        return nil
    }

    public static func resetArgv(service: String, id: String) -> [String] { ["/usr/bin/tccutil", "reset", service, id] }

    // MARK: Wording

    public static let title = "Folder access"
    public static let cardTitle = "Let Muya work in your folders"
    public static let cardBody = "Your terminals and Claude sessions run inside Muya. macOS asks once for each of Documents, Desktop and Downloads. Press Continue, then choose Allow in each macOS dialog. Muya cannot answer the dialog for you."
    public static let cardBodyAskAgain = "macOS remembers a Don't Allow. Press Ask again and macOS will ask once more for the denied folder; choose Allow. Muya cannot answer the dialog for you."
    public static func cardBody(_ mode: FolderCardMode) -> String { mode == .askAgain ? cardBodyAskAgain : cardBody }
    public static let waiting = "Waiting for your answer in the macOS dialog"
    public static let interruptedText = "Interrupted. Try again."
    public static let fallback = "macOS did not ask again. Switch Muya on under Privacy & Security > Files and Folders."
    public static let unavailable = "Available after Muya's background service restarts"
    public static let confirmAskAgain = "macOS may close running terminals and sessions when it resets this permission. Ask again now?"
    public static let rowsHelper = "macOS asks once per folder; Muya cannot answer for you."
}

// MARK: Engine

public typealias FolderProbeFn = (FolderKind, FolderProcess, @escaping (FolderProbeResult) -> Void) -> Void
public typealias FolderRunnerFn = ([String], @escaping (Bool) -> Void) -> Void

public enum PassOutcome: Equatable, Sendable {
    case updated(FolderStored), unchanged, interrupted, unavailable
}

public enum AskAgainOutcome: Equatable, Sendable {
    /// The reset happened (or nothing needed resetting) and the folder reads this now.
    case done(FolderStored)
    /// macOS did not ask again: keep Denied, show the fallback sentence, Open Settings becomes primary.
    case fallback
    case interrupted, unavailable
}

/// Runs the passes. Completions arrive in the order the probes return; the caller drives it from the main thread.
public final class FolderAccessEngine {
    public let record: FolderAccessRecord
    public var identity: FolderAccessIdentity
    public var appBundleID: String
    public var probe: FolderProbeFn
    public var run: FolderRunnerFn
    public var ptyd: () -> PtydAvailability
    /// Progress for the UI: a probe of (folder, process) just started, or the pass for `folder` just ended.
    public var onProbe: ((FolderKind, FolderProcess) -> Void)?
    public var onFolderDone: ((FolderKind, PassOutcome) -> Void)?

    public init(record: FolderAccessRecord, identity: FolderAccessIdentity, appBundleID: String, probe: @escaping FolderProbeFn, run: @escaping FolderRunnerFn, ptyd: @escaping () -> PtydAvailability) {
        self.record = record; self.identity = identity; self.appBundleID = appBundleID; self.probe = probe; self.run = run; self.ptyd = ptyd
    }

    /// One pass per folder in the given order: ptyd, muyad, app, always all three unless a probe is interrupted or ptyd is too old.
    /// A user-started pass marks the folder as "passed" (an unclicked re-read may then probe it).
    public func pass(_ folders: [FolderKind], done: @escaping ([FolderKind: PassOutcome]) -> Void) {
        guard ptyd() == .speaks else {   // an old ptyd must not be bypassed by a partial pass: zero calls
            var m: [FolderKind: PassOutcome] = [:]; for f in folders { m[f] = .unavailable; onFolderDone?(f, .unavailable) }
            done(m); return
        }
        var outcomes: [FolderKind: PassOutcome] = [:]
        func nextFolder(_ i: Int) {
            guard i < folders.count else { done(outcomes); return }
            let f = folders[i]
            collect(f) { [self] results in
                let outcome = apply(f, results)
                outcomes[f] = outcome
                onFolderDone?(f, outcome)
                if outcome == .interrupted || outcome == .unavailable {   // the pass stops: the answer is not known
                    for rest in folders[(i + 1)...] { outcomes[rest] = outcome }
                    done(outcomes); return
                }
                nextFolder(i + 1)
            }
        }
        nextFolder(0)
    }

    /// The three legs of one folder, strictly one after the other (one macOS dialog at a time).
    private func collect(_ f: FolderKind, _ done: @escaping ([(FolderProcess, FolderProbeResult)]) -> Void) {
        var acc: [(FolderProcess, FolderProbeResult)] = []
        func step(_ i: Int) {
            guard i < FolderProcess.allCases.count else { done(acc); return }
            let p = FolderProcess.allCases[i]
            onProbe?(f, p)
            probe(f, p) { r in
                acc.append((p, r))
                if r.outcome == .interrupted || r.outcome == .tooOld { done(acc); return }
                step(i + 1)
            }
        }
        step(0)
    }

    private func apply(_ f: FolderKind, _ results: [(FolderProcess, FolderProbeResult)]) -> PassOutcome {
        switch FolderAccess.merge(results.map(\.1)) {
        case .interrupted: return .interrupted
        case .unchanged: return results.contains { $0.1.outcome == .tooOld } ? .unavailable : .unchanged
        case let .set(s):
            record.write(f, s, team: identity.team, bundle: identity.bundle, passed: true)
            return .updated(s)
        }
    }

    /// Ask again for one denied folder: silent re-probe (which identities are denied now), `tccutil reset` once per denied identity, probe again.
    public func askAgain(_ f: FolderKind, done: @escaping (AskAgainOutcome) -> Void) {
        guard ptyd() == .speaks else { done(.unavailable); return }
        collect(f) { [self] results in
            let tooOld = results.contains { $0.1.outcome == .tooOld }
            switch FolderAccess.merge(results.map(\.1)) {
            case .interrupted: done(.interrupted); return
            case .unchanged where tooOld: done(.unavailable); return
            default: break
            }
            var ids: [String] = []
            for (p, r) in results where r.outcome == .denied {
                let id = p == .app ? appBundleID : r.bundleID
                if !id.isEmpty, !ids.contains(id) { ids.append(id) }
            }
            guard !ids.isEmpty else {   // nothing is denied any more (the user flipped the switch meanwhile): that is the answer
                if case let .set(s) = FolderAccess.merge(results.map(\.1)) { record.write(f, s, team: identity.team, bundle: identity.bundle, passed: true); done(.done(s)) }
                else { done(.done(record.status(f))) }
                return
            }
            var okCount = 0
            func reset(_ i: Int) {
                guard i < ids.count else {
                    let allFailed = okCount == 0
                    pass([f]) { [self] out in
                        switch out[f] ?? .unavailable {
                        case .interrupted: done(.interrupted)
                        case .unavailable: done(.unavailable)
                        case let .updated(s): done(s == .denied || (allFailed && s != .granted) ? .fallback : .done(s))
                        case .unchanged: done(allFailed ? .fallback : .done(record.status(f)))
                        }
                    }
                    return
                }
                run(FolderAccess.resetArgv(service: f.service, id: ids[i])) { ok in if ok { okCount += 1 }; reset(i + 1) }
            }
            reset(0)
        }
    }
}

// MARK: tccutil

public enum Tccutil {
    /// Runs one program with a deadline; a hang is killed and counts as a failure.
    public static func execute(_ argv: [String], timeout: TimeInterval) -> Bool { exitCode(argv, timeout: timeout) == 0 }

    /// The exit status, or nil when the program did not start or hung past the deadline.
    public static func exitCode(_ argv: [String], timeout: TimeInterval) -> Int32? {
        guard let exe = argv.first else { return nil }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: exe); p.arguments = Array(argv.dropFirst())
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; p.standardInput = FileHandle.nullDevice
        let sem = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in sem.signal() }
        do { try p.run() } catch { return nil }
        if sem.wait(timeout: .now() + timeout) == .timedOut {
            p.terminate()
            if sem.wait(timeout: .now() + 1) == .timedOut { kill(p.processIdentifier, SIGKILL); _ = sem.wait(timeout: .now() + 1) }
            return nil
        }
        return p.terminationStatus
    }

    /// Only the one shape the feature ever runs: `/usr/bin/tccutil reset <Files-and-Folders service> <id>`.
    public static func isAllowed(_ argv: [String]) -> Bool {
        argv.count == 4 && argv[0] == "/usr/bin/tccutil" && argv[1] == "reset" && FolderKind.allCases.contains { $0.service == argv[2] }
            && !argv[3].isEmpty && !argv[3].contains(" ") && argv[3] != "All"
    }

    /// Exit 64 is tccutil's "No such bundle identifier": the daemons' ids are often unknown to TCC. That is expected and only logged.
    public static func reset(_ argv: [String], timeout: TimeInterval = FolderAccess.tccutilTimeout) -> Bool {
        guard isAllowed(argv) else { return false }
        let code = exitCode(argv, timeout: timeout)
        NSLog("muya: tccutil reset %@ %@ -> %@", argv[2], argv[3], resetLogLine(code))
        return code == 0
    }

    public static func resetLogLine(_ code: Int32?) -> String {
        guard let code else { return "no exit (did not start or timed out)" }
        return "exit \(code)" + (code == 64 ? " (no such bundle identifier, expected)" : "")
    }
}
