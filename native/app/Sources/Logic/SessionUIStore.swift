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

    public init() {}

    public var uuids: Set<String> {
        Set(names.keys).union(order).union(pins).union(openers.keys).union(selected.map { [$0] } ?? []).union(groups.flatMap(\.keys))
    }

    /// Everything about `uuid` goes; a group left with one member dissolves. True when something changed.
    @discardableResult
    public mutating func forget(_ uuid: String) -> Bool {
        let before = self
        names[uuid] = nil; openers[uuid] = nil
        order.removeAll { $0 == uuid }; pins.removeAll { $0 == uuid }
        if selected == uuid { selected = nil }
        groups = SplitLogic.removeFromGroups(groups, uuid)
        return self != before
    }

    /// A session first known by its `id:pid` key whose uuid arrived later.
    public mutating func rekey(_ old: String, to new: String) {
        guard old != new else { return }
        if let n = names.removeValue(forKey: old), names[new] == nil { names[new] = n }
        if let o = openers.removeValue(forKey: old), openers[new] == nil { openers[new] = o }
        order = Self.unique(order.map { $0 == old ? new : $0 })
        pins = Self.unique(pins.map { $0 == old ? new : $0 })
        if selected == old { selected = new }
        groups = groups.map { SplitGroup(id: $0.id, keys: Self.unique($0.keys.map { $0 == old ? new : $0 })) }.filter { $0.keys.count > 1 }
    }

    static func unique(_ a: [String]) -> [String] { var seen = Set<String>(); return a.filter { seen.insert($0).inserted } }
    // A ptyd id restarts at 1, so an `id:pid` key never names the same session in another run: it is never written.
    static func durable(_ k: String) -> Bool { !k.isEmpty && !k.contains(":") }

    /// Deterministic bytes (sorted keys), so an unchanged state never rewrites the file.
    public func encoded() -> Data {
        var d: [String: Any] = ["schema": Self.schema]
        if let migrated { d["migrated"] = migrated }
        d["names"] = names.filter { Self.durable($0.key) }
        d["order"] = order.filter(Self.durable)
        d["pins"] = pins.filter(Self.durable)
        d["openers"] = openers.filter { Self.durable($0.key) }
        if let s = selected, Self.durable(s) { d["selected"] = s }
        d["groups"] = SplitLogic.encode(groups.map { SplitGroup(id: $0.id, keys: $0.keys.filter(Self.durable)) }.filter { $0.keys.count > 1 })
        return (try? JSONSerialization.data(withJSONObject: d, options: [.sortedKeys, .prettyPrinted])) ?? Data()
    }

    public enum Decoded: Equatable { case ok(SessionUIState), newer(Int), corrupt }

    public static func decode(_ data: Data) -> Decoded {
        guard let d = try? JSONSerialization.jsonObject(with: data) as? [String: Any], let schema = (d["schema"] as? NSNumber)?.intValue else { return .corrupt }
        if schema > Self.schema { return .newer(schema) }
        guard schema == Self.schema else { return .corrupt }
        var s = SessionUIState()
        s.migrated = d["migrated"] as? String
        s.names = (d["names"] as? [String: String]) ?? [:]
        s.order = (d["order"] as? [String]) ?? []
        s.pins = (d["pins"] as? [String]) ?? []
        s.openers = (d["openers"] as? [String: String]) ?? [:]
        s.selected = d["selected"] as? String
        s.groups = SplitLogic.decode(d["groups"]) ?? []
        return .ok(s)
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
    private var lastBytes: Data?
    public var readOnly: Bool { newerSchema != nil }

    public init(url: URL) { self.url = url }

    /// nil = no usable file (missing, unreadable or newer: the caller migrates again, in memory for a newer one).
    public func load() -> SessionUIState? {
        guard let data = try? Data(contentsOf: url) else { return nil }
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
        let gone = s.uuids.subtracting(keep).filter(SessionUIState.durable).sorted()
        for u in gone { s.forget(u) }
        return gone
    }
}
