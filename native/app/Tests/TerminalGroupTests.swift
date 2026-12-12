// Terminal groups (Sources/Logic/TerminalGroupLogic.swift, PRD terminal-groups): the pure rules, the split-stays-whole invariant
// (I1) and the session-ui.json round trip.

import Foundation

func runTerminalGroupTests() {
    typealias L = TerminalGroupLogic
    let u1 = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0", u2 = "11111111-2222-4333-8444-555555555555", u3 = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
    let u4 = "bbbbbbbb-cccc-4ddd-8eee-ffffffffffff"
    func g(_ id: String, _ keys: [String], name: String = "n", collapsed: Bool = false) -> TerminalGroup { TerminalGroup(id: id, name: name, collapsed: collapsed, keys: keys) }
    func sp(_ id: String, _ keys: [String]) -> SplitGroup { SplitGroup(id: id, keys: keys) }

    test("terminal groups: create holds exactly the keys, moves them, deletes emptied groups, trims and cuts the name (AC-1)") {
        let r = L.create([], name: " api ", keys: ["a", "b", "a"], newId: "G")
        check(r == [g("G", ["a", "b"], name: "api")], "one group, deduplicated keys: \(String(describing: r))")
        let m = L.create([g("G1", ["a"]), g("G2", ["b", "c"])], name: "x", keys: ["a", "b"], newId: "G3")
        check(m == [g("G2", ["c"]), g("G3", ["a", "b"], name: "x")], "keys leave their groups, G1 emptied and deleted: \(String(describing: m))")
        check(L.create([], name: "x", keys: [], newId: "G") == nil, "no keys")
        check(L.create([], name: "  \n", keys: ["a"], newId: "G") == nil, "blank name")
        check(L.create([], name: String(repeating: "x", count: 70), keys: ["a"], newId: "G")?.first?.name == String(repeating: "x", count: 64), "64 characters")
    }

    test("terminal groups: add, remove, ungroup, rename, toggle (AC-2)") {
        let base = [g("G1", ["a", "b"]), g("G2", ["c"])]
        check(L.add(base, key: "c", to: "G1") == [g("G1", ["a", "b", "c"])], "add moves the key and deletes the emptied G2")
        check(L.add(base, key: "a", to: "G1") == nil, "already in that group")
        check(L.add(base, key: "z", to: "nope") == nil, "unknown group")
        check(L.remove(base, key: "c") == [g("G1", ["a", "b"])], "last key deletes the group")
        check(L.remove(base, key: "a") == [g("G1", ["b"]), g("G2", ["c"])], "remove one")
        check(L.ungroup(base, id: "G1") == [g("G2", ["c"])], "ungroup only G1")
        check(L.rename(base, id: "G2", to: "new") == [g("G1", ["a", "b"]), g("G2", ["c"], name: "new")], "rename only the name")
        check(L.rename(base, id: "G2", to: " ") == nil, "blank rename")
        check(L.toggle(base, id: "G1") == [g("G1", ["a", "b"], collapsed: true), g("G2", ["c"])], "toggle only collapsed")
    }

    test("terminal groups: absorb keeps a split whole (I1, AC-3)") {
        check(L.absorb([g("G1", ["a"])], splits: [sp("s", ["a", "b"])]) == [g("G1", ["a", "b"])], "b joins a's group")
        check(L.absorb([g("G1", ["a"]), g("G2", ["b"])], splits: [sp("s", ["b", "a"])]) == [g("G2", ["b", "a"])], "first pane names the target, G1 vanishes")
        let untouched = [g("G1", ["a"]), g("G2", ["z"])]
        check(L.absorb(untouched, splits: [sp("s", ["x", "y"])]) == untouched, "a split with no member pane changes nothing")
        let whole = L.absorb([g("G1", ["a"])], splits: [sp("s", ["a", "b", "c"])])
        check(whole == [g("G1", ["a", "b", "c"])], "stored panes are absorbed, live or not")
        check(L.removeUnit(whole, key: "a", splits: [sp("s", ["a", "b", "c"])]).isEmpty, "removing a's unit removes a, b and c")
        check(L.removeUnit([g("G1", ["a", "z"])], key: "z", splits: []) == [g("G1", ["a"])], "a loose key leaves alone")
        var st = SessionUIState()
        st.groups = [sp("s", [u1, u2])]; st.tgroups = [g("G1", [u1])]
        if case let .ok(d) = SessionUIState.decode(st.encoded()) { check(d.tgroups == [g("G1", [u1, u2])], "decode absorbs: \(d.tgroups)") } else { check(false, "decode") }
    }

    test("terminal groups: membership is by session, removal is event driven (I3, I4, I5, AC-4)") {
        let tg = [g("G1", ["a", "b"])]
        // b leaves the split [a,b]: the split dissolves, the group is untouched.
        let splitsAfter = SplitLogic.removeFromGroups([sp("s", ["a", "b"])], "b")
        check(splitsAfter.isEmpty, "the split dissolved")
        check(L.absorb(tg, splits: splitsAfter) == tg, "G1 unchanged")
        let u = L.units(tg[0], live: ["a", "x"], splits: [])
        check(u == [.session("a")], "b absent from live is omitted: \(u)")
        check(tg[0].keys == ["a", "b"], "the stored group still holds b")
        var st = SessionUIState()
        st.tgroups = [g("G1", [u1, u2])]
        if case let .ok(d) = SessionUIState.decode(st.encoded()) { check(d.tgroups == st.tgroups, "decode(encoded()) keeps a group none of whose keys are live") } else { check(false, "decode") }
    }

    test("terminal groups: units in list order, a split at its first pane with panes in split order (AC-5)") {
        let grp = g("G", ["a", "b", "c", "d"])
        let u = L.units(grp, live: ["x", "c", "a", "y", "b", "d"], splits: [sp("s", ["b", "a"])])
        check(u == [.session("c"), .split(id: "s", keys: ["b", "a"]), .session("d")], "units: \(u)")
        check(u.count == 3, "count equals units")
        check(L.units(grp, live: ["a", "b"], splits: [sp("s", ["a", "b", "z"])]) == [.split(id: "s", keys: ["a", "b"])], "stored pane not live is left out of the display")
    }

    test("terminal groups: tail text and default name (AC-23)") {
        check(L.tailText(units: 5, waiting: 1) == "5 members · 1 waiting", "5 and 1")
        check(L.tailText(units: 1, waiting: 0) == "1 member", "one")
        check(L.defaultName(existing: []) == "Group 1", "none")
        check(L.defaultName(existing: ["Group 1", "Group 2"]) == "Group 3", "1 and 2")
        check(L.defaultName(existing: ["Group 1", "Group 3"]) == "Group 2", "gap")
    }

    test("session ui: tgroups round-trip, tolerant decode, unchanged bytes without groups, unknown keys kept (AC-6)") {
        var s = SessionUIState()
        s.migrated = SessionUIState.marker
        s.names = [u1: "alpha"]
        let before = s.encoded()
        s.tgroups = [g("G1", [u1, u2], name: "api", collapsed: true), g("G2", [u3], name: "b")]
        check(s.encoded() != before, "groups are written")
        if case let .ok(d) = SessionUIState.decode(s.encoded()) { check(d == s, "round trip equal") } else { check(false, "decode") }
        s.tgroups = []
        check(s.encoded() == before, "no groups: identical bytes")
        check(!(String(data: before, encoding: .utf8) ?? "").contains("tgroups"), "no tgroups key")
        let old = Data("{\"schema\":1,\"names\":{}}".utf8)
        if case let .ok(d) = SessionUIState.decode(old) { check(d.tgroups.isEmpty && SessionUIState.schema == 1, "5.0.15 file") } else { check(false, "old file") }
        let bad: [String: Any] = ["schema": 1, "tgroups": [
            "junk", ["id": 1, "name": "a", "keys": [u1]], ["id": "a", "keys": [u1]], ["id": "b", "name": "b"],
            ["id": "c", "name": "c", "keys": [u1, "not-a-uuid", 5, u2]], ["id": "d", "name": "d", "keys": [u2, u3], "collapsed": "yes"],
            ["id": "e", "name": "e", "keys": ["x"]]]]
        let data = try! JSONSerialization.data(withJSONObject: bad)
        if case let .ok(d) = SessionUIState.decode(data) {
            check(d.tgroups == [g("c", [u1, u2], name: "c"), g("d", [u3], name: "d")], "bad entries dropped, duplicate key dropped: \(d.tgroups)")
        } else { check(false, "bad decode") }
        let x = Data("{\"schema\":1,\"x\":{\"b\":[1,2,{\"c\":null}],\"a\":\"é\"},\"tgroups\":[]}".utf8)
        if case let .ok(d) = SessionUIState.decode(x), let frag = d.unknown["x"] {
            check(d.unknown.count == 1, "only x is unknown")
            if case let .ok(d2) = SessionUIState.decode(d.encoded()) { check(d2.unknown["x"] == frag, "x byte-equal after a round trip") } else { check(false, "re-decode") }
        } else { check(false, "x kept") }
    }

    test("session ui: forget, rekey, uuids and the GC know terminal groups (AC-7)") {
        var s = SessionUIState()
        s.tgroups = [g("G1", [u1, u2]), g("G2", [u3])]
        check(s.uuids.isSuperset(of: [u1, u2, u3]), "uuids holds group keys")
        s.forget(u3)
        check(s.tgroups == [g("G1", [u1, u2])], "forget removes the key and deletes the empty group")
        s.rekey(u2, to: u4)
        check(s.tgroups == [g("G1", [u1, u4])], "rekey rewrites in place")
        s.tgroups = [g("G1", [u1, "1:2"]), g("G2", [u4])]
        s.rekey("1:2", to: u4)
        check(s.tgroups == [g("G1", [u1]), g("G2", [u4])], "new already in a group: old dropped: \(s.tgroups)")
        s.tgroups = [g("G1", [u1, u2])]
        SessionUIMigration.collect(&s, keep: [u1]).forEach { _ in }
        check(s.tgroups == [g("G1", [u1])], "collect drops a member keep does not name and keeps the other")
    }
}
