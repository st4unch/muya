// Pure logic of bringing an open session to the new version (docs/prd-session-refresh.md §6): the rows of refresh.status,
// the texts, the confirmation, the menu entries and how long a restarting tab keeps its restore facts.

import Foundation

public struct RefreshRow: Equatable, Sendable {
    public enum State: String, Sendable { case ready, waiting, working, failed }
    public var uuid, kind, from, to, reason: String
    public var lost: [String]
    public var state: State
    public var note: String
    public var canWait: Bool
}

public enum RefreshAction: Equatable, Sendable {
    case cancel, cancelWaiting, dismiss, whenIdle, restartNow, tryAgain
    public var title: String {
        switch self {
        case .cancel: return "Cancel"
        case .cancelWaiting: return "Cancel waiting"
        case .dismiss: return "Dismiss"
        case .whenIdle: return "When idle"
        case .restartNow: return "Restart now"
        case .tryAgain: return "Try again"
        }
    }
}

/// The buttons are left to right; the last one is the primary.
public struct RefreshDialog: Equatable, Sendable {
    public var title, text: String
    public var buttons: [RefreshAction]
}

/// `action` nil = the entry opens the confirmation.
public struct RefreshMenuEntry: Equatable, Sendable {
    public var title: String
    public var action: RefreshAction?
}

/// While muyad restarts a tab its shell holds the terminal for a moment: that must not be recorded as the agent's exit.
public struct RefreshHold: Sendable {
    public static let after: TimeInterval = 5
    private var working = Set<String>()
    private var until: [String: TimeInterval] = [:]
    public init() {}

    public mutating func update(_ rows: [RefreshRow], now: TimeInterval) {
        let next = Set(rows.filter { $0.state == .working }.map(\.uuid))
        for u in working.subtracting(next) { until[u] = now + Self.after }
        working = next
        until = until.filter { $0.value > now }
    }

    public func held(_ uuid: String, now: TimeInterval) -> Bool { working.contains(uuid) || until[uuid].map { now < $0 } == true }
}

public enum RefreshLogic {
    public static let poll: TimeInterval = 60
    static let names = ["claude": "Claude", "codex": "Codex", "opencode": "OpenCode"]

    public static func parse(_ v: Any) -> [RefreshRow]? {
        guard let d = v as? [String: Any], let tabs = d["tabs"] as? [[String: Any]] else { return nil }
        return tabs.compactMap { t in
            guard let uuid = t["uuid"] as? String, let kind = t["kind"] as? String, names[kind] != nil,
                  let state = (t["state"] as? String).flatMap(RefreshRow.State.init) else { return nil }
            return RefreshRow(uuid: uuid, kind: kind, from: (t["from"] as? String) ?? "", to: (t["to"] as? String) ?? "", reason: (t["reason"] as? String) ?? "cli",
                              lost: (t["lost"] as? [String]) ?? [], state: state, note: (t["note"] as? String) ?? "", canWait: (t["canWait"] as? Bool) ?? false)
        }
    }

    /// `short` is for a one-line row, where the mark shares the line with the tab's name.
    public static func mark(_ r: RefreshRow, short: Bool = false) -> String {
        switch r.state {
        case .ready: return "Update"
        case .waiting: return short ? "When idle" : "Restarts when idle"
        case .working: return "Restarting…"
        case .failed: return short ? "Failed" : "Update failed"
        }
    }

    public static func tooltip(_ r: RefreshRow) -> String {
        switch r.state {
        case .waiting where !r.note.isEmpty: return r.note
        case .failed: return r.note.isEmpty ? "The restart did not work" : r.note
        default: break
        }
        if r.reason == "tools" { return "This session started with an older Muya. A restart gives it the current tools" }
        let name = names[r.kind] ?? r.kind
        return r.from.isEmpty || r.to.isEmpty ? "A newer \(name) is installed" : "\(name) \(r.from) is running, \(r.to) is installed"
    }

    public static func dialog(_ r: RefreshRow) -> RefreshDialog? {
        var parts = ["The conversation continues in the same tab. Work in progress is stopped and unsent text is lost."]
        if !r.lost.isEmpty { parts.append("These options will not be kept: \(r.lost.joined(separator: ", "))") }
        let buttons: [RefreshAction]
        switch r.state {
        case .ready: buttons = r.canWait ? [.cancel, .whenIdle, .restartNow] : [.cancel, .restartNow]
        case .waiting:
            parts.insert(r.note.isEmpty ? mark(r) : "\(mark(r)): \(r.note)", at: 0)
            buttons = [.cancelWaiting, .restartNow]
        case .failed:
            parts.insert(tooltip(r), at: 0)
            buttons = [.cancel, .dismiss, .tryAgain]
        case .working: return nil
        }
        return RefreshDialog(title: "Restart \(names[r.kind] ?? r.kind) in this tab?", text: parts.joined(separator: "\n\n"), buttons: buttons)
    }

    public static func menu(_ r: RefreshRow) -> [RefreshMenuEntry] {
        switch r.state {
        case .ready: return [RefreshMenuEntry(title: "Restart to update…", action: nil)]
        case .waiting: return [RefreshMenuEntry(title: "Cancel waiting", action: .cancelWaiting), RefreshMenuEntry(title: "Restart now…", action: nil)]
        case .failed: return [RefreshMenuEntry(title: "Try again…", action: nil)]
        case .working: return []
        }
    }
}
