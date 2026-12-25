// Session UI state keyed by the daemon's stable session uuid (PRD update-keeps-sessions P3.1-P3.4): names, order, pins,
// openers, selection and split groups in `session-ui.json`. Pure logic, so Tests/SessionUIStoreTests.swift pins it.

import Foundation

public struct SessionUIState: Equatable, Sendable {
    public static let schema = 1
    public static let marker = "legacy-1"
    public var migrated: String?
    public var names: [String: String] = [:]
    public var order: [String] = []
    public var pins: [String] = []
    public var openers: [String: String] = [:]
    public var selected: String?
    public var groups: [SplitGroup] = []
    /// Sessions renamed in Muya: their name follows only a Claude `/rename` made after that (ClaudeTitleLogic.afterMuyaRename).
    public var renamed: [String] = []
    /// For those: the conversation and the name it had when it was first looked at after the rename.
    public var titleSeen: [String: String] = [:]
    /// Terminal groups of the agent list (PRD terminal-groups).
    public var tgroups: [TerminalGroup] = []
    /// Top-level keys this build does not know, kept as canonical JSON fragments and written back untouched (D11).
    public var unknown: [String: Data] = [:]
    /// State buffered under a session's runtime key (`id:pid`) until its uuid is known, with the leader's start time (µs),
    /// so it survives an app quit and is flushed only onto the same process (phase-3-plan §2).
    public var pending: [String: UInt64] = [:]

    public init() {}

    public var uuids: Set<String> {
        Set(names.keys).union(order).union(pins).union(openers.keys).union(selected.map { [$0] } ?? []).union(groups.flatMap(\.keys)).union(renamed).union(titleSeen.keys).union(tgroups.flatMap(\.keys))
    }

    /// Everything about `uuid` goes; a group left with one member dissolves. True when something changed.
    @discardableResult
    public mutating func forget(_ uuid: String) -> Bool {
        let before = self
        names[uuid] = nil; openers[uuid] = nil; titleSeen[uuid] = nil
        order.removeAll { $0 == uuid }; pins.removeAll { $0 == uuid }; renamed.removeAll { $0 == uuid }
        if selected == uuid { selected = nil }
        groups = SplitLogic.removeFromGroups(groups, uuid)
        tgroups = TerminalGroupLogic.remove(tgroups, key: uuid)
        pending[uuid] = nil
        return self != before
    }

    /// A session first known by its `id:pid` key whose uuid arrived later.
    public mutating func rekey(_ old: String, to new: String) {
        guard old != new else { return }
        if let n = names.removeValue(forKey: old), names[new] == nil { names[new] = n }
        if let o = openers.removeValue(forKey: old), openers[new] == nil { openers[new] = o }
        if let t = titleSeen.removeValue(forKey: old), titleSeen[new] == nil { titleSeen[new] = t }
        order = Self.unique(order.map { $0 == old ? new : $0 })
        pins = Self.unique(pins.map { $0 == old ? new : $0 })
        renamed = Self.unique(renamed.map { $0 == old ? new : $0 })
        if selected == old { selected = new }
        groups = groups.map { SplitGroup(id: $0.id, keys: Self.unique($0.keys.map { $0 == old ? new : $0 })) }.filter { $0.keys.count > 1 }
        // Exclusive (I2): when `new` is already in a group, `old` is dropped rather than rewritten.
        let newTaken = tgroups.contains { $0.keys.contains(new) }
        tgroups = tgroups.map { g in
            var g = g
            g.keys = Self.unique(newTaken ? g.keys.filter { $0 != old } : g.keys.map { $0 == old ? new : $0 })
            return g
        }.filter { !$0.keys.isEmpty }
        pending[old] = nil
    }

    /// The key a session's state lives under: its runtime key until `uuid` is known (buffered, persisted while the leader's
    /// start time is known), then the uuid, onto which the buffer is flushed. `started` nil = not readable (exited, other uid).
    /// `fresh`: the first call for a newly adopted session (Store.adopt), not a re-key of one already shown.
    public mutating func adoptKey(runtime: String, uuid: String?, started: UInt64?, fresh: Bool = false) -> String {
        // A reused id and pid, or a start time that cannot be read: not provably the buffering process, so drop (fail closed).
        if let t = pending[runtime], started != t { forget(runtime) }
        // Unbuffered state under the key of a session just adopted belongs to an earlier one with the same id and pid.
        else if fresh, pending[runtime] == nil { forget(runtime) }
        guard let uuid else {
            if let started, pending[runtime] == nil { pending[runtime] = started }
            return runtime
        }
        rekey(runtime, to: uuid)
        return uuid
    }

    /// An explicit Close: the session's state goes under any key, also a runtime key that was never persistable.
    @discardableResult
    public mutating func closed(_ key: String) -> Bool { forget(key) }

    /// A key that may be written: a uuid, or a buffered runtime key.
    public func persistable(_ k: String) -> Bool { Self.durable(k) || pending[k] != nil }

    static func isRuntimeKey(_ k: String) -> Bool {
        let parts = k.split(separator: ":", omittingEmptySubsequences: false)
        return parts.count == 2 && UInt64(parts[0]) != nil && Int32(parts[1]).map { $0 > 0 } == true
    }

    /// Start time of `pid` in µs since the epoch (the daemon's `pid_start_time`); nil when unreadable or a zombie.
    public static func processStart(_ pid: Int32) -> UInt64? {
        guard pid > 0 else { return nil }
        var i = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &i, size) == size, i.pbi_status != UInt32(SZOMB) else { return nil }
        return i.pbi_start_tvsec &* 1_000_000 &+ i.pbi_start_tvusec
    }

    static func unique(_ a: [String]) -> [String] { var seen = Set<String>(); return a.filter { seen.insert($0).inserted } }
    // A ptyd id restarts at 1, so an `id:pid` key alone never names the same session in another run (see `pending`).
    static func durable(_ k: String) -> Bool { !k.isEmpty && !k.contains(":") }

    /// Deterministic bytes (sorted keys), so an unchanged state never rewrites the file.
    public func encoded() -> Data {
        var d: [String: Any] = ["schema": Self.schema]
        if let migrated { d["migrated"] = migrated }
        let used = uuids
        let buffered = pending.filter { used.contains($0.key) }
        let keep: (String) -> Bool = { Self.durable($0) || buffered[$0] != nil }
        d["names"] = names.filter { keep($0.key) }
        d["order"] = order.filter(keep)
        d["pins"] = pins.filter(keep)
        if !renamed.isEmpty { d["renamed"] = renamed.filter(keep) }
        if !titleSeen.isEmpty { d["titleSeen"] = titleSeen.filter { keep($0.key) } }
        d["openers"] = openers.filter { keep($0.key) }
        if let s = selected, keep(s) { d["selected"] = s }
        d["groups"] = SplitLogic.encode(groups.map { SplitGroup(id: $0.id, keys: $0.keys.filter(keep)) }.filter { $0.keys.count > 1 })
        let tg = TerminalGroupLogic.encode(tgroups, keep: keep)
        if !tg.isEmpty { d["tgroups"] = tg }
        for (k, frag) in unknown where d[k] == nil {
            if let v = try? JSONSerialization.jsonObject(with: frag, options: .fragmentsAllowed) { d[k] = v }
        }
        if !buffered.isEmpty { d["pending"] = buffered.mapValues { NSNumber(value: $0) } }
        return (try? JSONSerialization.data(withJSONObject: d, options: [.sortedKeys, .prettyPrinted])) ?? Data()
    }

    public enum Decoded: Equatable { case ok(SessionUIState), newer(Int), corrupt }

    public static func decode(_ data: Data) -> Decoded {
        guard let d = try? JSONSerialization.jsonObject(with: data) as? [String: Any], let schema = (d["schema"] as? NSNumber)?.intValue else { return .corrupt }
        if schema > Self.schema { return .newer(schema) }
        guard schema == Self.schema else { return .corrupt }
        // Only uuids and buffered runtime keys name a session here: any other key was not written by the app and is dropped.
        var s = SessionUIState()
        s.migrated = d["migrated"] as? String
        for (k, v) in (d["pending"] as? [String: NSNumber]) ?? [:] where isRuntimeKey(k) { s.pending[k] = v.uint64Value }
        let ok: (String) -> Bool = { [pending = s.pending] in isUUID($0) || pending[$0] != nil }
        s.names = ((d["names"] as? [String: String]) ?? [:]).filter { ok($0.key) }
        s.order = ((d["order"] as? [String]) ?? []).filter(ok)
        s.pins = ((d["pins"] as? [String]) ?? []).filter(ok)
        s.renamed = ((d["renamed"] as? [String]) ?? []).filter(ok)
        s.titleSeen = ((d["titleSeen"] as? [String: String]) ?? [:]).filter { ok($0.key) }
        s.openers = ((d["openers"] as? [String: String]) ?? [:]).filter { ok($0.key) }
        s.selected = (d["selected"] as? String).flatMap { ok($0) ? $0 : nil }
        s.groups = (SplitLogic.decode(d["groups"]) ?? []).map { SplitGroup(id: $0.id, keys: $0.keys.filter(ok)) }.filter { $0.keys.count > 1 }
        s.tgroups = TerminalGroupLogic.decode(d["tgroups"], ok: ok)
        // A split stays whole inside one group (I1), checked against the STORED splits.
        s.tgroups = TerminalGroupLogic.absorb(s.tgroups, splits: s.groups)
        for (k, v) in d where !Self.knownKeys.contains(k) {
            if let frag = try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys, .fragmentsAllowed]) { s.unknown[k] = frag }
        }
        return .ok(s)
    }

    static let knownKeys: Set<String> = ["schema", "migrated", "names", "order", "pins", "renamed", "titleSeen", "openers", "selected", "groups", "tgroups", "pending"]

    /// The daemon's form (`muya_proto::is_uuid`): lowercase v4, RFC 4122 variant.
    public static func isUUID(_ s: String) -> Bool {
        let b = Array(s.utf8)
        guard b.count == 36 else { return false }
        for (i, c) in b.enumerated() {
            switch i {
            case 8, 13, 18, 23: if c != UInt8(ascii: "-") { return false }
            case 14: if c != UInt8(ascii: "4") { return false }
            case 19: if !"89ab".utf8.contains(c) { return false }
            default: if !((c >= 0x30 && c <= 0x39) || (c >= 0x61 && c <= 0x66)) { return false }
            }
        }
        return true
    }
}

/// A bounded, non-blocking read of the app's own small state files (L3): never follows a symlink, never waits on a FIFO,
/// never loads more than `cap` bytes.
public enum BoundedFile {
    public static let cap = 1 << 20

    public enum Read: Equatable { case ok(Data), missing, refused(String) }

    public static func read(_ url: URL, cap: Int = BoundedFile.cap) -> Read {
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else {
            let e = errno
            return e == ENOENT ? .missing : .refused(e == ELOOP ? "is a symlink" : "cannot be opened (errno \(e))")
        }
        defer { close(fd) }
        var st = stat()
        guard fstat(fd, &st) == 0 else { return .refused("cannot be read (errno \(errno))") }
        guard (st.st_mode & S_IFMT) == S_IFREG else { return .refused("is not a regular file") }
        var out = Data()
        var buf = [UInt8](repeating: 0, count: 64 * 1024)
        while out.count <= cap {
            let n = buf.withUnsafeMutableBytes { Darwin.read(fd, $0.baseAddress, $0.count) }
            if n < 0 { if errno == EINTR { continue }; return .refused("cannot be read (errno \(errno))") }
            if n == 0 { return .ok(out) }
            out.append(buf, count: n)
        }
        return .refused("is larger than \(cap) bytes")
    }

    /// The bytes, or nil for a missing or refused file.
    public static func data(_ url: URL) -> Data? {
        if case let .ok(d) = read(url) { return d }
        return nil
    }
}

/// The 5.0.12 state, keyed `id:pid` (names.json, order.json, openers.json) and by display name (pins); read, never written
/// once the daemon gives sessions a uuid.
public struct LegacySessionUI: Equatable, Sendable {
    public var names: [String: String] = [:]
    public var order: [String] = []
    public var openers: [String: String] = [:]
    public var pinNames: [String] = []
    public var groups: [SplitGroup] = []
    public init() {}
}

/// `session-ui.json` on disk. A file of a newer schema is never written: the state then lives in memory only (AC35).
public final class SessionUIFile: @unchecked Sendable {
    public let url: URL
    public private(set) var newerSchema: Int?
    /// Why the file was not read (a symlink, not a regular file, too large): like a newer schema, it is never written.
    public private(set) var refused: String?
    private var lastBytes: Data?
    public var readOnly: Bool { newerSchema != nil || refused != nil }
    public var readOnlyReason: String? { refused ?? newerSchema.map { "has schema \($0)" } }

    public init(url: URL) { self.url = url }

    /// nil = no usable file (missing, unparsable, newer or refused: the caller migrates again, in memory unless missing or unparsable).
    public func load() -> SessionUIState? {
        let data: Data
        switch BoundedFile.read(url) {
        case let .ok(d): data = d
        case .missing: return nil
        case let .refused(why): refused = why; return nil
        }
        switch SessionUIState.decode(data) {
        // Compared in its own encoding: a file equal in content but formatted otherwise is not rewritten.
        case let .ok(s): lastBytes = s.encoded(); return s
        case let .newer(n): newerSchema = n; return nil
        case .corrupt: return nil
        }
    }

    /// Writes only a migrated state, only when its bytes changed. True when the file was written.
    @discardableResult
    public func save(_ s: SessionUIState) -> Bool {
        guard !readOnly, s.migrated != nil else { return false }
        let data = s.encoded()
        guard data != lastBytes else { return false }
        do { try SecureFile.write(data, to: url) } catch { return false }
        lastBytes = data
        return true
    }
}

public enum SessionUIMigration {
    public struct Readiness: Equatable, Sendable {
        public var ready: Bool
        public var reason: String
        public var entries: [RegistryEntry]
    }

    /// The `sessions.registry` reply decides whether uuids are settled: a readable registry of this schema, ptyd linked and
    /// every live session adopted. A field an older muyad does not send counts as not ready.
    public static func readiness(_ reply: Any?) -> Readiness {
        guard let d = reply as? [String: Any], let entries = RegistryEntry.parseList(d) else { return Readiness(ready: false, reason: "no registry answer", entries: []) }
        func no(_ r: String) -> Readiness { Readiness(ready: false, reason: r, entries: entries) }
        if (d["unreadable"] as? Bool) != false { return no("registry unreadable") }
        let schema = (d["schema"] as? NSNumber)?.intValue ?? -1
        if schema != 1 { return no("registry schema \(schema)") }
        guard let linked = d["ptyd_linked"] as? Bool else { return no("muyad reports no link state") }
        if !linked { return no("ptyd not linked") }
        guard let unadopted = (d["unadopted"] as? NSNumber)?.intValue else { return no("muyad reports no adoption state") }
        if unadopted != 0 { return no("\(unadopted) sessions without a uuid") }
        return Readiness(ready: true, reason: "ready", entries: entries)
    }

    /// `id:pid` -> uuid from the registry entries that still name a process and from the live sessions. A `pending_restore`
    /// entry has lost its id and pid, so its old key cannot be mapped (its legacy state stays only in the legacy files).
    public static func mapping(entries: [RegistryEntry], live: [(key: String, uuid: String)]) -> [String: String] {
        var map: [String: String] = [:]
        for e in entries { if let id = e.id, let pid = e.pid { map["\(id):\(pid)"] = e.uuid } }
        for l in live { map[l.key] = l.uuid }
        return map
    }

    /// The copy-forward of P3.3. `fallbackNames` (key -> name) is what a session shows without a saved name; a pinned name
    /// pins every mapped session that shows it. Keys that map to nothing are dropped.
    public static func migrate(_ legacy: LegacySessionUI, map: [String: String], fallbackNames: [String: String] = [:], selected: String? = nil) -> SessionUIState {
        var s = SessionUIState()
        s.migrated = SessionUIState.marker
        for (k, v) in legacy.names { if let u = map[k] { s.names[u] = v } }
        for (k, v) in legacy.openers { if let u = map[k] { s.openers[u] = v } }
        s.order = SessionUIState.unique(legacy.order.compactMap { map[$0] })
        let pinned = Set(legacy.pinNames)
        let rank = Dictionary(legacy.order.enumerated().map { ($1, $0) }, uniquingKeysWith: { a, _ in a })
        let keys = map.keys.sorted { (rank[$0] ?? Int.max, $0) < (rank[$1] ?? Int.max, $1) }
        s.pins = SessionUIState.unique(keys.compactMap { k in (legacy.names[k] ?? fallbackNames[k]).flatMap { pinned.contains($0) ? map[k] : nil } })
        let mapped = SplitLogic.dropLegacyKeys(legacy.groups).map { SplitGroup(id: $0.id, keys: $0.keys.compactMap { map[$0] }) }
        s.groups = SplitLogic.resolve(mapped, existing: Set(map.values))
        s.selected = selected
        return s
    }

    /// GC (P3.4): every uuid of the UI state that `keep` does not name goes. Returns what was removed.
    @discardableResult
    public static func collect(_ s: inout SessionUIState, keep: Set<String>) -> [String] {
        let now = s
        let gone = now.uuids.union(now.pending.keys).subtracting(keep).filter { now.persistable($0) }.sorted()
        for u in gone { s.forget(u) }
        return gone
    }
}
