// Terminal groups of the agent list (PRD terminal-groups): a named, collapsible folder of sessions. Pure functions over
// `[TerminalGroup]`, no UI. Members are session keys (a uuid, or a buffered runtime key); a split stays whole inside one group (I1).

import Foundation

public struct TerminalGroup: Equatable, Sendable {
    public var id: String
    public var name: String
    public var collapsed: Bool
    public var keys: [String]
    public init(id: String, name: String, collapsed: Bool = false, keys: [String]) {
        self.id = id; self.name = name; self.collapsed = collapsed; self.keys = keys
    }
}

/// What a group shows for its members: a loose session, or a whole split (its panes in split order).
public enum TerminalGroupUnit: Equatable, Sendable {
    case session(String)
    case split(id: String, keys: [String])
}

public enum TerminalGroupLogic {
    public static let maxName = 64

    /// Trimmed and cut to 64 characters; nil when nothing is left.
    public static func cleanName(_ raw: String) -> String? {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? nil : String(t.prefix(maxName))
    }

    /// "Group N", N the smallest unused positive integer among the names "Group k" in `existing`.
    public static func defaultName(existing: [String]) -> String {
        var used = Set<Int>()
        for n in existing where n.hasPrefix("Group ") { if let k = Int(n.dropFirst(6)), k > 0, String(k) == n.dropFirst(6) { used.insert(k) } }
        var i = 1
        while used.contains(i) { i += 1 }
        return "Group \(i)"
    }

    /// The header tail: "N members" / "1 member", plus " · W waiting" when W is above 0.
    public static func tailText(units: Int, waiting: Int) -> String {
        (units == 1 ? "1 member" : "\(units) members") + (waiting > 0 ? " · \(waiting) waiting" : "")
    }

    public static func groupOf(_ groups: [TerminalGroup], _ key: String?) -> TerminalGroup? {
        guard let key else { return nil }
        return groups.first { $0.keys.contains(key) }
    }

    /// Every key leaves its current group (I2); a group left empty is deleted (I5).
    private static func without(_ groups: [TerminalGroup], _ keys: Set<String>) -> [TerminalGroup] {
        groups.map { g in
            var g = g
            g.keys.removeAll { keys.contains($0) }
            return g
        }.filter { !$0.keys.isEmpty }
    }

    /// A new group `newId` holding exactly `keys`; they leave any group they were in. Nil for no key or an empty name.
    public static func create(_ groups: [TerminalGroup], name: String, keys: [String], newId: String) -> [TerminalGroup]? {
        let ks = unique(keys)
        guard !ks.isEmpty, let n = cleanName(name) else { return nil }
        return without(groups, Set(ks)) + [TerminalGroup(id: newId, name: n, keys: ks)]
    }

    /// `key` joins group `id` and leaves every other one. Nil for an unknown group or a key already in it.
    public static func add(_ groups: [TerminalGroup], key: String, to id: String) -> [TerminalGroup]? {
        guard let g = groups.first(where: { $0.id == id }), !g.keys.contains(key) else { return nil }
        return without(groups, [key]).map { $0.id == id ? TerminalGroup(id: id, name: $0.name, collapsed: $0.collapsed, keys: $0.keys + [key]) : $0 }
    }

    /// `key` leaves its group; the group is deleted with its last key.
    public static func remove(_ groups: [TerminalGroup], key: String) -> [TerminalGroup] { without(groups, [key]) }

    /// A split is one unit: removing one of its panes removes every pane of that split (stored panes, live or not).
    public static func removeUnit(_ groups: [TerminalGroup], key: String, splits: [SplitGroup]) -> [TerminalGroup] {
        without(groups, Set(SplitLogic.groupOf(splits, key)?.keys ?? [key]).union([key]))
    }

    public static func ungroup(_ groups: [TerminalGroup], id: String) -> [TerminalGroup] { groups.filter { $0.id != id } }

    public static func rename(_ groups: [TerminalGroup], id: String, to name: String) -> [TerminalGroup]? {
        guard let n = cleanName(name), groups.contains(where: { $0.id == id }) else { return nil }
        return groups.map { $0.id == id ? TerminalGroup(id: id, name: n, collapsed: $0.collapsed, keys: $0.keys) : $0 }
    }

    public static func toggle(_ groups: [TerminalGroup], id: String) -> [TerminalGroup] {
        groups.map { $0.id == id ? TerminalGroup(id: id, name: $0.name, collapsed: !$0.collapsed, keys: $0.keys) : $0 }
    }

    /// I1: every split is whole inside one group. The first pane (split key order) that is a member names the target; every pane
    /// becomes a member of it and leaves any other group. A split with no member pane is left alone. Run against STORED splits only.
    public static func absorb(_ groups: [TerminalGroup], splits: [SplitGroup]) -> [TerminalGroup] {
        var out = groups
        for s in splits {
            guard let target = s.keys.lazy.compactMap({ k in out.first { $0.keys.contains(k) }?.id }).first else { continue }
            let panes = Set(s.keys)
            let missing = s.keys.filter { k in !(out.first { $0.id == target }?.keys.contains(k) ?? false) }
            guard !missing.isEmpty || out.contains(where: { $0.id != target && !$0.keys.filter(panes.contains).isEmpty }) else { continue }
            out = out.map { g in
                var g = g
                if g.id == target { g.keys += missing } else { g.keys.removeAll { panes.contains($0) } }
                return g
            }.filter { !$0.keys.isEmpty }
        }
        return out
    }

    /// The members of `group` present in `live` (the panel's session keys in list order): a loose session, or a whole split placed
    /// where its first listed pane is, with the live panes in split order. Stored keys absent from `live` are omitted, never removed (I4).
    public static func units(_ group: TerminalGroup, live: [String], splits: [SplitGroup]) -> [TerminalGroupUnit] {
        let liveSet = Set(live), members = Set(group.keys)
        var done = Set<String>(), out: [TerminalGroupUnit] = []
        for k in live where members.contains(k) && !done.contains(k) {
            if let s = SplitLogic.groupOf(splits, k) {
                let panes = s.keys.filter { liveSet.contains($0) }
                panes.forEach { done.insert($0) }
                out.append(.split(id: s.id, keys: panes))
            } else {
                done.insert(k)
                out.append(.session(k))
            }
        }
        return out
    }

    // MARK: Persistence form

    /// `[{"id","name","collapsed","keys"}]`: keys filtered by `keep`, a group with no kept key is not written.
    public static func encode(_ groups: [TerminalGroup], keep: (String) -> Bool) -> [[String: Any]] {
        groups.compactMap { g in
            let ks = g.keys.filter(keep)
            return ks.isEmpty ? nil : ["id": g.id, "name": g.name, "collapsed": g.collapsed, "keys": ks]
        }
    }

    /// Tolerant: an entry without id, name or keys (or of a wrong type) is skipped; a key failing `ok` or already claimed by an
    /// earlier group is dropped; a group left with no key is dropped.
    public static func decode(_ raw: Any?, ok: (String) -> Bool) -> [TerminalGroup] {
        guard let arr = raw as? [Any] else { return [] }
        var claimed = Set<String>(), out: [TerminalGroup] = []
        for e in arr {
            guard let d = e as? [String: Any], let id = d["id"] as? String, !id.isEmpty, let rawName = d["name"] as? String,
                  let name = cleanName(rawName), let keys = d["keys"] as? [Any] else { continue }
            var ks: [String] = []
            for case let k as String in keys where ok(k) && !claimed.contains(k) { claimed.insert(k); ks.append(k) }
            if ks.isEmpty { continue }
            out.append(TerminalGroup(id: id, name: name, collapsed: (d["collapsed"] as? Bool) ?? false, keys: ks))
        }
        return out
    }

    static func unique(_ a: [String]) -> [String] { var seen = Set<String>(); return a.filter { seen.insert($0).inserted } }
}
