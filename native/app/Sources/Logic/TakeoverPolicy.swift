// PRD update-keeps-sessions P1.6: muyad is restarted alone; a ptyd with live sessions is never restarted, re-registered
// or signalled by a takeover (muyad replaces it in place, or when idle). Pure rules, tested in ServiceIdentityTests.

import Foundation

extension ServiceTakeover {
    public static let muyadProgram = "muyad", ptydProgram = "muya-ptyd"
    public static let muyadPlist = MuyaNamespace.plist(MuyaNamespace.muyadLabel), ptydPlist = MuyaNamespace.plist(MuyaNamespace.ptydLabel)
    public static let muyadLabel = MuyaNamespace.muyadLabel, ptydLabel = MuyaNamespace.ptydLabel

    /// How a takeover is carried out once `decide` said `.takeover` (or the dialog's button was pressed).
    public enum Plan: Equatable, Sendable {
        /// muyad speaks 1.4: `upgrade.begin` (it parks every terminal in ptyd and exits), re-register the muyad agent only.
        case liveMuyad
        /// muyad speaks 1.3 or older: no `Upgrade` (it would end the sessions); re-register the muyad agent only, then
        /// SIGTERM the socket peer if that same process is still alive.
        case muyadOnlyNoUpgrade
        /// An idle ptyd of another copy, muyad speaks 1.4: ask muyad to run the idle replacement (`ptyd.request_replace`).
        case requestPtydReplace
        /// The legacy restart: `Upgrade` ends every session, all agents are re-registered, the resume plan reopens them.
        /// Only for an explicit choice (version skew, a ptyd the release must replace) or when nothing is running.
        case fullRestart
        /// Nothing may be restarted (a ptyd with live sessions).
        case nothing
    }

    /// `forcePtyd`: the user pressed Restart on a dialog that ends the sessions (version skew, `ptyd_replace_required`).
    public static func plan(program: String, daemonMinor: UInt16, liveSessions: Int, forcePtyd: Bool = false) -> Plan {
        if forcePtyd { return .fullRestart }
        if program == ptydProgram {
            guard liveSessions == 0 else { return .nothing }
            return daemonMinor >= minorHandoff ? .requestPtydReplace : .fullRestart
        }
        return daemonMinor >= minorHandoff ? .liveMuyad : .muyadOnlyNoUpgrade
    }

    /// Can the ptyd behind this service hold a live session? With muyad down nobody can count them, so a ptyd that answers
    /// is treated as busy: the app never acts against a ptyd it cannot prove idle.
    public static func ptydMayHoldSessions(ptydAlive: Bool, muyadConnected: Bool, liveSessions: Int) -> Bool {
        guard ptydAlive else { return false }
        return muyadConnected ? liveSessions > 0 : true
    }

    /// The agents a re-registration may touch (`requested` nil = every bundled agent).
    public static func agentsToReregister(requested: [String]?, ptydBusy: Bool, all: [String] = [muyadPlist, ptydPlist]) -> [String] {
        (requested ?? all).filter { all.contains($0) && !(ptydBusy && $0 == ptydPlist) }
    }

    /// Foreign service jobs that may be booted out before registering this copy's agents.
    public static func bootoutLabels(foreign: [String], ptydBusy: Bool) -> [String] {
        foreign.filter { !(ptydBusy && $0 == ptydLabel) }
    }

    /// The 1.3 path signals only the process the app was connected to, and only while it is still that process.
    public static func shouldSignal(peer: Int32?, startedBefore: Date?, startedNow: Date?) -> Bool {
        guard let peer, peer > 1, let a = startedBefore, let b = startedNow else { return false }
        return a == b
    }
}

/// What `upgrade.status` says about the ptyd handoff (protocol 1.4 fields; an older muyad leaves them out).
public struct HandoffStatus: Equatable, Sendable {
    public var linked: Bool?
    public var deferred = false
    public var deferredReason: String?
    public var replaceRequired = false
    public var unverified = false
    public var inProgress: String?
    public var lastRefused: String?

    public init(linked: Bool? = nil, deferred: Bool = false, deferredReason: String? = nil, replaceRequired: Bool = false, unverified: Bool = false, inProgress: String? = nil, lastRefused: String? = nil) {
        self.linked = linked; self.deferred = deferred; self.deferredReason = deferredReason; self.replaceRequired = replaceRequired
        self.unverified = unverified; self.inProgress = inProgress; self.lastRefused = lastRefused
    }

    public static func parse(_ value: Any) -> HandoffStatus? {
        guard let d = value as? [String: Any] else { return nil }
        return HandoffStatus(linked: d["ptyd_linked"] as? Bool, deferred: d["ptyd_deferred"] as? Bool ?? false, deferredReason: d["ptyd_deferred_reason"] as? String,
                             replaceRequired: d["ptyd_replace_required"] as? Bool ?? false, unverified: d["ptyd_unverified"] as? Bool ?? false,
                             inProgress: d["handoff_in_progress"] as? String, lastRefused: d["last_handoff_refused"] as? String)
    }

    /// A handoff or an idle replacement holds the ptyd link for a moment: "not linked" then is not "not approved".
    public var linkBusy: Bool { inProgress != nil }
}

/// D28: when the app may stop holding input across a muyad restart. Only positive proof of a new service counts; an
/// unreadable or missing identity means "still the old one".
public enum InputRelease {
    /// `oldInstance`: what the muyad that accepted `upgrade.begin` reported (nil for a 1.3 predecessor, which reports none).
    public static func decide(oldInstance: String?, status: Any?, held: Set<UInt64>) -> Bool {
        guard let d = status as? [String: Any], let now = d["instance"] as? String, !now.isEmpty, now != oldInstance,
              (d["ptyd_linked"] as? Bool) == true, let list = d["sessions"] as? [Any] else { return false }
        let listed = Set(list.compactMap { ($0 as? [String: Any])?["id"] as? NSNumber }.map { $0.uint64Value })
        return held.isSubset(of: listed)
    }
}

/// Bounded, ordered input held while muyad restarts (PRD §2.1 "Input in flight"): nothing within the bound is dropped or
/// reordered; a frame beyond it is refused at once so the app can say it was not delivered.
public struct InputHold: Sendable {
    public enum Item: Equatable, Sendable {
        case raw(Data)
        case key(key: String, mods: UInt16, text: String?)
        case paste(String)
        case mouse(col: UInt16, row: UInt16, button: String, action: String, mods: UInt16)
    }
    public struct Held: Equatable, Sendable { public var session: UInt64; public var item: Item }

    /// `HELD_INPUT_MAX` (muyad `handoff.rs`): the same bound per session on both sides of the socket.
    public static let maxPerSession = 1 << 20
    public private(set) var items: [Held] = []
    public private(set) var bytes: [UInt64: Int] = [:]
    public init() {}

    public static func size(_ i: Item) -> Int {
        switch i {
        case let .raw(d): return d.count
        case let .key(k, _, t): return k.utf8.count + (t?.utf8.count ?? 0)
        case let .paste(s): return s.utf8.count
        case .mouse: return 8
        }
    }

    /// false = refused (the session's held bytes would exceed the bound); nothing was taken.
    public mutating func hold(_ session: UInt64, _ item: Item) -> Bool {
        let n = Self.size(item), now = bytes[session, default: 0]
        guard now + n <= Self.maxPerSession else { return false }
        bytes[session] = now + n
        items.append(Held(session: session, item: item))
        return true
    }

    public mutating func drain() -> [Held] {
        defer { items = []; bytes = [:] }
        return items
    }

    public var isEmpty: Bool { items.isEmpty }
}

extension ServiceCopy {
    /// The restart dialog when this release must replace the terminal service (`ptyd_replace_required`, D23).
    public static func ptydReplaceBody(kept: Int) -> String {
        let why = "This version of Muya has to replace its terminal service (muya-ptyd), which still runs an earlier build with a known problem."
        let tail = kept == 0 ? "No sessions are open, so nothing is lost." :
            "Restarting ends the \(kept) running session\(kept == 1 ? "" : "s") below and opens each again in the same folder, resuming the Claude conversation where there is one; anything running in a plain shell stops. “Later” keeps everything running as it is."
        return why + " " + tail
    }

    /// What `ptyd_deferred_reason` means for the user (no dialog: the sessions keep running on the earlier terminal service).
    public static func deferredNote(reason: String?) -> String {
        let base = "Your sessions keep running on the earlier terminal service; it is replaced once no session is open."
        switch reason {
        case "legacy"?: return "The terminal service is from an earlier version of Muya. " + base
        case "handoff_failed"?: return "The terminal service could not switch to the new version in place. " + base
        case "handoff_retrying"?: return "The terminal service is switching to the new version; Muya tries again shortly."
        case "writer_denied"?: return "This version of Muya does not switch the running terminal service in place. " + base
        case "replace_timed_out"?: return "Replacing the idle terminal service did not finish; Muya tries again with the next version."
        default: return "The terminal service still runs an earlier build. " + base
        }
    }

    public static func inputNotDelivered(bytes: Int) -> String {
        "\(bytes) bytes were not delivered while the background service restarted (at most 1 MB is held per session). Paste it again."
    }
}
