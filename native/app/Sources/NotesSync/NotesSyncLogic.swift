// Notes vault sync (P3): the decoding types, the text rules and the service over the daemon's `notes_sync.*`
// RPCs (muyad rpc_notes_sync.rs, sync_host.rs). No AppKit, so `build.sh test` covers it.

import Foundation

enum NotesSyncMethod {
    static let status = "notes_sync.status", setConfig = "notes_sync.set_config", devices = "notes_sync.devices"
    static let setDevice = "notes_sync.set_device", syncNow = "notes_sync.sync_now", conflicts = "notes_sync.conflicts"
    static let confirmDeletes = "notes_sync.confirm_deletes", appActive = "notes_sync.app_active"
}

/// serde's externally tagged enums: a unit variant is a string, a payload variant a one-key object.
private func variant(_ v: Any?) -> (name: String, payload: Any?)? {
    if let s = v as? String { return (s, nil) }
    if let o = v as? [String: Any], o.count == 1, let k = o.keys.first { return (k, o[k]) }
    return nil
}

enum SyncMode: Equatable {
    case realtime, interval(Int), manual, other(String)

    static let choices: [SyncMode] = [.realtime, .interval(5), .interval(10), .interval(25), .interval(60), .manual]

    init(json: Any?) {
        switch variant(json) {
        case let (n, p)? where n == "Realtime" && p == nil: self = .realtime
        case let (n, p)? where n == "Manual" && p == nil: self = .manual
        case let ("Interval", p)?: self = (p as? Int).map { .interval($0) } ?? .other("Interval")
        case let (n, _)?: self = .other(n)
        case nil: self = .other("unknown")
        }
    }

    var json: Any {
        switch self {
        case .realtime: return "Realtime"
        case let .interval(m): return ["Interval": m]
        case .manual: return "Manual"
        case let .other(t): return t
        }
    }

    var title: String {
        switch self {
        case .realtime: return "Realtime"
        case let .interval(m): return "Every \(m) min"
        case .manual: return "Manual"
        case let .other(t): return t
        }
    }
}

enum SyncNetwork: String { case any = "Any", local = "Local" }

enum SyncState: Equatable {
    case off, noVault, idle, syncing, error(String), other(String)

    init(json: Any?) {
        switch variant(json) {
        case let ("Off", p)? where p == nil: self = .off
        case let ("NoVault", p)? where p == nil: self = .noVault
        case let ("Idle", p)? where p == nil: self = .idle
        case let ("Syncing", p)? where p == nil: self = .syncing
        case let ("Error", p)?: self = .error((p as? String) ?? "")
        case let (n, _)?: self = .other(n)
        case nil: self = .other("unknown")
        }
    }
}

enum SyncConnection: Equatable {
    case offline, direct, relayed, refused(String), other(String)

    init(json: Any?) {
        switch variant(json) {
        case let ("Offline", p)? where p == nil: self = .offline
        case let ("Direct", p)? where p == nil: self = .direct
        case let ("Relayed", p)? where p == nil: self = .relayed
        case let ("Refused", p)?: self = .refused((p as? String) ?? "")
        case let (n, _)?: self = .other(n)
        case nil: self = .other("unknown")
        }
    }
}

struct SyncReport: Equatable {
    var taken, deleted, merged, conflicts, failed: Int
    var atMs: Int

    init(taken: Int, deleted: Int, merged: Int, conflicts: Int, failed: Int, atMs: Int) {
        self.taken = taken; self.deleted = deleted; self.merged = merged; self.conflicts = conflicts; self.failed = failed; self.atMs = atMs
    }

    init?(json: Any?) {
        guard let o = json as? [String: Any] else { return nil }
        func n(_ k: String) -> Int { (o[k] as? Int) ?? 0 }
        self.init(taken: n("taken"), deleted: n("deleted"), merged: n("merged"), conflicts: n("conflicts"), failed: n("failed"), atMs: n("at_ms"))
    }
}

struct SyncDevice: Equatable {
    var spkiHash, label: String
    var inGroup: Bool
    var connection: SyncConnection
    var needsDeleteConfirm: Int?
    var lastReport: SyncReport?
    var lastError: String?

    init?(json: Any) {
        guard let o = json as? [String: Any], let h = o["spki_hash"] as? String else { return nil }
        spkiHash = h
        label = (o["label"] as? String) ?? ""
        inGroup = (o["in_group"] as? Bool) ?? false
        connection = SyncConnection(json: o["connection"])
        needsDeleteConfirm = o["needs_delete_confirm"] as? Int
        lastReport = SyncReport(json: o["last_report"])
        lastError = o["last_error"] as? String
    }

    /// What to call the device in the UI; a peer can send an empty or unprintable label.
    var name: String {
        let n = NotesSyncText.clean(label)
        return n.isEmpty ? String(spkiHash.prefix(8)) : n
    }
}

struct SyncStatus: Equatable {
    var enabled: Bool
    var mode: SyncMode
    var network: SyncNetwork?
    var lanDiscovery, lanDiscoveryRunning: Bool
    var deviceLabel: String
    var state: SyncState
    var active: String?
    var thisIsActive, claimConfirmed: Bool
    var lastSyncMs: Int?
    var devices: [SyncDevice]
    var conflicts: [String]
    var localAddrs: [String]
    var vaultPath: String?

    init?(json: Any) {
        guard let o = json as? [String: Any] else { return nil }
        enabled = (o["enabled"] as? Bool) ?? false
        mode = SyncMode(json: o["mode"])
        network = (o["network"] as? String).flatMap(SyncNetwork.init(rawValue:))
        lanDiscovery = (o["lan_discovery"] as? Bool) ?? false
        lanDiscoveryRunning = (o["lan_discovery_running"] as? Bool) ?? false
        deviceLabel = (o["device_label"] as? String) ?? ""
        state = SyncState(json: o["state"])
        active = o["active"] as? String
        thisIsActive = (o["this_is_active"] as? Bool) ?? false
        claimConfirmed = (o["claim_confirmed"] as? Bool) ?? false
        lastSyncMs = o["last_sync_ms"] as? Int
        devices = ((o["devices"] as? [Any]) ?? []).compactMap(SyncDevice.init(json:))
        conflicts = (o["conflicts"] as? [String]) ?? []
        localAddrs = (o["local_addrs"] as? [String]) ?? []
        vaultPath = o["vault_path"] as? String
    }
}

enum NotesSyncText {
    static func statusLine(_ s: SyncStatus, nowMs: Int) -> String {
        let when = s.lastSyncMs.map { ago($0, nowMs: nowMs) } ?? "never synced"
        switch s.state {
        case .off: return "Off"
        case .noVault: return "No notes vault set"
        case let .error(m): return "Error: \(clean(m, max: 200))"
        case .syncing: return "Syncing…"
        case .idle where s.thisIsActive && !s.claimConfirmed: return "Active: this Mac (not confirmed, no device reachable) · \(when)"
        case .idle where s.thisIsActive: return "Up to date · active: this Mac · \(when)"
        case .idle: return "Up to date · active: \(s.active.map { clean($0) } ?? "none") · \(when)"
        case let .other(t): return t
        }
    }

    static func deviceLine(_ d: SyncDevice) -> String {
        switch d.connection {
        case .direct: return "connected (direct)"
        case .relayed: return "connected (relayed)"
        case .offline: return d.lastError.map { "offline · \(clean($0))" } ?? "offline"
        case let .refused(why): return "refused: \(clean(why))"
        case let .other(t): return clean(t)
        }
    }

    /// Text that can come from the other Mac: no control or format characters (bidi overrides), one bounded line.
    static func clean(_ s: String, max: Int = 64) -> String {
        let kept = String(String.UnicodeScalarView(s.unicodeScalars.filter {
            $0.properties.generalCategory != .control && $0.properties.generalCategory != .format
        }))
        return kept.count > max ? kept.prefix(max - 1) + "…" : kept
    }

    static func parseAddrs(_ field: String) -> [String] {
        field.components(separatedBy: CharacterSet(charactersIn: ",").union(.whitespacesAndNewlines)).filter { !$0.isEmpty }
    }

    static func ago(_ ms: Int, nowMs: Int) -> String {
        let s = max(0, (nowMs - ms) / 1000)
        switch s {
        case ..<60: return "just now"
        case ..<3600: return "\(s / 60) min ago"
        case ..<86400: return "\(s / 3600) h ago"
        default: return "\(s / 86400) d ago"
        }
    }
}

@MainActor
final class NotesSyncService {
    private let rpc: SSHRpc
    init(rpc: SSHRpc) { self.rpc = rpc }

    func status(_ done: @escaping @MainActor (Result<SyncStatus, RpcFailure>) -> Void) {
        rpc.call(NotesSyncMethod.status, [:]) { r in
            done(r.flatMap { v in SyncStatus(json: v).map(Result.success) ?? .failure(RpcFailure(message: "unexpected reply from muyad")) })
        }
    }

    func setConfig(_ change: [String: Any], _ done: @escaping @MainActor (RpcFailure?) -> Void) {
        send(NotesSyncMethod.setConfig, change, done)
    }

    /// `addrs` nil leaves the typed addresses alone, so a toggle never wipes them.
    func setDevice(spkiHash: String, sync: Bool, addrs: [String]?, _ done: @escaping @MainActor (RpcFailure?) -> Void) {
        var p: [String: Any] = ["spki_hash": spkiHash, "sync": sync]
        if let addrs { p["addrs"] = addrs }
        send(NotesSyncMethod.setDevice, p, done)
    }

    func syncNow(_ done: @escaping @MainActor (RpcFailure?) -> Void) { send(NotesSyncMethod.syncNow, [:], done) }

    func confirmDeletes(spkiHash: String, count: Int, _ done: @escaping @MainActor (RpcFailure?) -> Void) {
        send(NotesSyncMethod.confirmDeletes, ["spki_hash": spkiHash, "count": count], done)
    }

    func appActive() { rpc.call(NotesSyncMethod.appActive, [:]) { _ in } }

    private func send(_ method: String, _ params: [String: Any], _ done: @escaping @MainActor (RpcFailure?) -> Void) {
        rpc.call(method, params) { r in
            if case let .failure(e) = r { done(e) } else { done(nil) }
        }
    }
}
