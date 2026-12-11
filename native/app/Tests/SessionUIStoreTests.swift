// Session UI state keyed by uuid (Sources/Logic/SessionUIStore.swift, AC35): the schema-1 file round trip, a newer schema
// left untouched, the copy-forward of the 5.0.12 keys, pins by name and the guarded GC.

import Foundation

func runSessionUIStoreTests() {
    let u1 = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0", u2 = "11111111-2222-4333-8444-555555555555", u3 = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
    func tmp() -> URL {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("sui-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d.appendingPathComponent("session-ui.json")
    }
    func reply(_ extra: [String: Any] = [:], sessions: [[String: Any]] = []) -> [String: Any] {
        var d: [String: Any] = ["schema": 1, "sessions": sessions, "unreadable": false, "stale": false, "ptyd_linked": true, "unadopted": 0]
        for (k, v) in extra { d[k] = v }
        return d
    }

    test("session ui: schema 1 round-trips every field, and an unchanged state is not written again (AC35)") {
        var s = SessionUIState()
        s.migrated = SessionUIState.marker
        s.names = [u1: "alpha", u2: "beta"]; s.order = [u2, u1]; s.pins = [u1]; s.openers = [u2: "boss"]; s.selected = u2
        s.groups = [SplitGroup(id: "g", keys: [u1, u2])]
        let url = tmp()
        let f = SessionUIFile(url: url)
        check(f.save(s), "first save writes")
        let text = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
        check(text.contains("\"schema\" : 1"), "schema 1 on disk: \(text)")
        let g = SessionUIFile(url: url)
        check(g.load() == s, "read back equal")
        check(!g.save(s), "the same state is not rewritten (a second launch keeps the shasum)")
        check(((try? FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions]) as? NSNumber)?.intValue == 0o600, "0600 like every other state file")
    }

    test("session ui: a newer schema is never overwritten, and nothing unmigrated is ever written (AC35)") {
        let url = tmp()
        let newer = Data("{\"schema\": 2, \"names\": {\"x\": \"y\"}, \"future\": true}".utf8)
        try? newer.write(to: url)
        let f = SessionUIFile(url: url)
        check(f.load() == nil, "a schema-2 file gives no state")
        check(f.readOnly && f.newerSchema == 2, "reported as newer")
        var s = SessionUIState(); s.migrated = SessionUIState.marker; s.names = [u1: "a"]
        check(!f.save(s), "save refused")
        check((try? Data(contentsOf: url)) == newer, "the file is byte-identical")
        let url2 = tmp()
        check(!SessionUIFile(url: url2).save(SessionUIState()), "a state without the migrated marker is never written")
        check(!FileManager.default.fileExists(atPath: url2.path), "...no file appears")
    }

    test("session ui: an id:pid key never reaches the file") {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        s.names = [u1: "a", "3:4242": "b"]; s.order = ["3:4242", u1]; s.pins = ["3:4242"]; s.selected = "3:4242"
        s.groups = [SplitGroup(id: "g", keys: [u1, "3:4242"]), SplitGroup(id: "h", keys: [u1, u2])]
        let text = String(decoding: s.encoded(), as: UTF8.self)
        check(!text.contains(":4242"), "no legacy key: \(text)")
        guard case let .ok(back) = SessionUIState.decode(s.encoded()) else { check(false, "decodes"); return }
        check(back.groups == [SplitGroup(id: "h", keys: [u1, u2])], "a group left with one durable member is not written")
    }

    test("session ui: migration maps names, order, openers and split keys; stale keys go (AC30, AC35)") {
        var l = LegacySessionUI()
        l.names = ["1:100": "alpha", "2:200": "beta", "9:900": "stale"]
        for i in 0 ..< 138 { l.names["\(500 + i):\(99000 + i)"] = "old \(i)" }
        l.order = ["2:200", "9:900", "1:100"]
        l.openers = ["2:200": "boss", "9:900": "gone"]
        l.groups = [SplitGroup(id: "g", keys: ["1:100", "2:200"]), SplitGroup(id: "old", keys: ["1", "2"]), SplitGroup(id: "half", keys: ["1:100", "9:900"])]
        let entries = [RegistryEntry(uuid: u1, id: 1, pid: 100, cwd: "/w", state: "live"), RegistryEntry(uuid: u3, id: nil, pid: nil, cwd: "/p", state: "pending_restore")]
        let map = SessionUIMigration.mapping(entries: entries, live: [(key: "2:200", uuid: u2)])
        check(map == ["1:100": u1, "2:200": u2], "mapped from the registry's id/pid and the live sessions: \(map)")
        let s = SessionUIMigration.migrate(l, map: map)
        check(s.migrated == SessionUIState.marker, "marked")
        check(s.names == [u1: "alpha", u2: "beta"], "only mapped names: \(s.names)")
        check(s.order == [u2, u1], "order kept: \(s.order)")
        check(s.openers == [u2: "boss"], "openers")
        check(s.groups == [SplitGroup(id: "g", keys: [u1, u2])], "split keys mapped; bare-id and half-stale groups dissolve: \(s.groups)")
        check(!String(decoding: s.encoded(), as: UTF8.self).contains("\":"), "no key with a colon")
    }

    test("session ui: a pinned name shared by two live sessions pins both; a session showing another name stays unpinned (AC35)") {
        var l = LegacySessionUI()
        l.names = ["1:100": "twin", "2:200": "twin", "3:300": "solo"]
        l.pinNames = ["twin", "w4"]
        let map = ["1:100": u1, "2:200": u2, "3:300": u3, "4:400": "44444444-4444-4444-8444-444444444444"]
        let s = SessionUIMigration.migrate(l, map: map, fallbackNames: ["4:400": "w4"])
        check(Set(s.pins) == [u1, u2, "44444444-4444-4444-8444-444444444444"], "both twins and the one whose folder name is pinned: \(s.pins)")
        check(!s.pins.contains(u3), "solo is not pinned")
    }

    test("session ui: a pin follows the session through a rename; forgetting a uuid clears it everywhere") {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        s.names = [u1: "a", u2: "b", u3: "c"]; s.pins = [u1]; s.order = [u1, u2, u3]; s.selected = u1; s.openers = [u1: "x"]
        s.groups = [SplitGroup(id: "g", keys: [u1, u2]), SplitGroup(id: "h", keys: [u2, u3])]
        s.names[u1] = "renamed"
        check(s.pins == [u1], "a rename leaves the pin")
        check(s.forget(u1), "changed")
        check(s.names[u1] == nil && s.pins.isEmpty && s.order == [u2, u3] && s.selected == nil && s.openers.isEmpty, "gone from every map")
        check(s.groups == [SplitGroup(id: "h", keys: [u2, u3])], "its group dissolves, the other stays")
    }

    test("session ui: rekey moves a late uuid's state off the id:pid key") {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        s.names = ["5:500": "late"]; s.order = [u1, "5:500"]; s.groups = [SplitGroup(id: "g", keys: [u1, "5:500"])]; s.pins = ["5:500"]
        s.rekey("5:500", to: u2)
        check(s.names == [u2: "late"] && s.order == [u1, u2] && s.pins == [u2] && s.groups == [SplitGroup(id: "g", keys: [u1, u2])], "all moved")
    }

    test("session ui: migration and GC wait for a readable, same-schema registry with ptyd linked and every session adopted (AC30, AC32)") {
        check(SessionUIMigration.readiness(reply()).ready, "ready")
        check(SessionUIMigration.readiness(reply(["unreadable": true])).reason == "registry unreadable", "unreadable")
        check(!SessionUIMigration.readiness(reply(["schema": 2])).ready, "another schema")
        check(SessionUIMigration.readiness(reply(["ptyd_linked": false])).reason == "ptyd not linked", "not linked")
        check(!SessionUIMigration.readiness(reply(["unadopted": 2])).ready, "unadopted")
        var old = reply(); old["ptyd_linked"] = nil; old["unadopted"] = nil
        check(!SessionUIMigration.readiness(old).ready, "an older muyad without the fields is not ready")
        check(!SessionUIMigration.readiness(nil).ready, "no answer")
    }

    test("session ui: GC removes what nothing knows and never an id:pid key (AC32)") {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        s.names = [u1: "live", u2: "pending", u3: "gone", "7:70": "legacy"]; s.pins = [u3]; s.groups = [SplitGroup(id: "g", keys: [u1, u3])]
        let gone = SessionUIMigration.collect(&s, keep: [u1, u2])
        check(gone == [u3], "only the unknown uuid: \(gone)")
        check(s.names == [u1: "live", u2: "pending", "7:70": "legacy"] && s.pins.isEmpty && s.groups.isEmpty, "removed everywhere")
    }

    test("restore: a placeholder shows the session's own name when one is saved (P3.1)") {
        let e = [RegistryEntry(uuid: u1, cwd: "/w/proj", state: "pending_restore"), RegistryEntry(uuid: u2, cwd: "/w/other", state: "pending_restore")]
        let rows = RestoreLogic.placeholders(e, liveUUIDs: [], restoring: true, home: "/h", names: [u1: "my build"])
        check(rows.map(\.name) == ["my build", "other"], "custom name, else the folder: \(rows.map(\.name))")
    }

    test("session ui: a file larger than 1 MB is refused, kept in memory only and never overwritten (L3)") {
        let url = tmp()
        var big = Data("{\"schema\":1,\"migrated\":\"legacy-1\",\"names\":{\"\(u1)\":\"".utf8)
        big.append(Data(repeating: 0x61, count: BoundedFile.cap))
        big.append(Data("\"}}".utf8))
        try big.write(to: url)
        let f = SessionUIFile(url: url)
        check(f.load() == nil, "not loaded")
        check(f.readOnly && (f.readOnlyReason ?? "").contains("larger"), "refused: \(f.readOnlyReason ?? "nil")")
        var s = SessionUIState(); s.migrated = SessionUIState.marker; s.names = [u1: "x"]
        check(!f.save(s), "a refused file is not written")
        check((try? Data(contentsOf: url)) == big, "byte-identical")
        let small = tmp()
        try Data("{\"schema\":1,\"migrated\":\"legacy-1\",\"names\":{\"\(u1)\":\"a\"}}".utf8).write(to: small)
        check(SessionUIFile(url: small).load()?.names == [u1: "a"], "a file under the cap still loads")
    }

    test("session ui: a symlink or a FIFO is refused at once, never followed or waited on (L3)") {
        let target = tmp()
        try Data("{\"schema\":1,\"migrated\":\"legacy-1\",\"names\":{\"\(u1)\":\"planted\"}}".utf8).write(to: target)
        let link = tmp()
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: target)
        let f = SessionUIFile(url: link)
        check(f.load() == nil && f.readOnly, "symlink refused: \(f.readOnlyReason ?? "nil")")
        let fifo = tmp()
        check(mkfifo(fifo.path, 0o600) == 0, "mkfifo")
        let done = DispatchSemaphore(value: 0)
        var got: BoundedFile.Read?
        DispatchQueue.global().async { got = BoundedFile.read(fifo); done.signal() }
        check(done.wait(timeout: .now() + 3) == .success, "a FIFO does not block the read")
        check(got == .refused("is not a regular file"), "FIFO refused: \(String(describing: got))")
        check(BoundedFile.read(tmp()) == .missing, "a missing file is missing, not refused")
    }

    test("session ui: keys that are not session uuids are dropped at load (L3)") {
        let url = tmp()
        let doc: [String: Any] = ["schema": 1, "migrated": "legacy-1",
                                  "names": [u1: "ok", "../../x": "bad", "7:70": "legacy", u3.uppercased(): "upper"],
                                  "order": [u1, "nope", u2], "pins": ["x", u2], "openers": ["y": "z", u1: "boss"], "selected": "not-a-uuid",
                                  "groups": [["id": "g", "keys": [u1, "bad"]], ["id": "h", "keys": [u1, u2, "bad"]]]]
        try JSONSerialization.data(withJSONObject: doc).write(to: url)
        let s = SessionUIFile(url: url).load()
        check(s?.names == [u1: "ok"], "names: \(String(describing: s?.names))")
        check(s?.order == [u1, u2] && s?.pins == [u2] && s?.openers == [u1: "boss"] && s?.selected == nil, "lists filtered")
        check(s?.groups == [SplitGroup(id: "h", keys: [u1, u2])], "groups filtered, a one-member group dropped: \(String(describing: s?.groups))")
        check(SessionUIState.isUUID("deadbeef-0000-4000-8000-00000000c0de") && !SessionUIState.isUUID("deadbeef-0000-3000-8000-00000000c0de"), "v4 only")
    }

    test("session ui: a spawn's uuid from the registry only when exactly one entry in its state names its id and pid (L1)") {
        let stale = RegistryEntry(uuid: u1, id: 1, pid: 100, cwd: "/w", state: "live")
        let fresh = RegistryEntry(uuid: u2, id: 1, pid: 100, cwd: "/w", state: "live")
        check(RegistryEntry.matchUUID([fresh], id: 1, pid: 100) == u2, "one match")
        check(RegistryEntry.matchUUID([stale, fresh], id: 1, pid: 100) == nil, "two matches: ask again later")
        let ended = RegistryEntry(uuid: u3, id: 1, pid: 100, cwd: "/w", state: "exited")
        check(RegistryEntry.matchUUID([ended, fresh], id: 1, pid: 100) == u2, "a live session ignores an exited entry")
        check(RegistryEntry.matchUUID([ended, fresh], id: 1, pid: 100, exited: true) == u3, "a session that exited first still learns its uuid")
    }

    // Everything the operator can set on a session before its uuid is known, under its runtime key.
    func buffered(_ rt: String, started: UInt64) -> SessionUIState {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        check(s.adoptKey(runtime: rt, uuid: nil, started: started) == rt, "keyed by the runtime key until the uuid arrives")
        s.names[rt] = "early"; s.openers[rt] = "boss"; s.pins = [rt]; s.order = [u2, rt]; s.selected = rt
        s.groups = [SplitGroup(id: "g", keys: [u2, rt])]
        return s
    }

    test("session ui: state set before the uuid is buffered under the runtime key and flushed onto the uuid (phase-3-plan §2)") {
        var s = buffered("3:300", started: 42)
        check(s.adoptKey(runtime: "3:300", uuid: u1, started: 42) == u1, "the uuid is the key once known")
        check(s.names == [u1: "early"] && s.openers == [u1: "boss"] && s.pins == [u1] && s.order == [u2, u1] && s.selected == u1, "name, opener, pin, order, selection flushed: \(s)")
        check(s.groups == [SplitGroup(id: "g", keys: [u2, u1])] && s.pending.isEmpty, "split membership flushed, buffer empty")
    }

    test("session ui: a buffer survives an app quit, and is flushed only onto the same process") {
        let url = tmp()
        check(SessionUIFile(url: url).save(buffered("3:300", started: 42)), "written with the runtime key")
        guard let back = SessionUIFile(url: url).load() else { check(false, "reloaded"); return }
        check(back.pending == ["3:300": 42] && back.names["3:300"] == "early" && back.groups.count == 1, "runtime key kept on disk: \(back)")
        var same = back
        check(same.adoptKey(runtime: "3:300", uuid: u1, started: 42) == u1 && same.names[u1] == "early" && same.pins == [u1], "same leader: flushed")
        var reused = back
        _ = reused.adoptKey(runtime: "3:300", uuid: u1, started: 43)
        check(reused.names.isEmpty && reused.pins.isEmpty && reused.groups.isEmpty && reused.pending.isEmpty, "another process with the same id and pid gets nothing: \(reused)")
        var unreadable = back
        _ = unreadable.adoptKey(runtime: "3:300", uuid: u1, started: nil)
        check(unreadable.names.isEmpty && unreadable.pins.isEmpty && unreadable.pending.isEmpty, "an unreadable start time fails closed: \(unreadable)")
    }

    test("session ui: re-keying a session already under its uuid changes nothing") {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        s.names[u1] = "kept"; s.pins = [u1]; s.order = [u1]; s.selected = u1
        let before = s
        check(s.adoptKey(runtime: "3:300", uuid: u1, started: 42) == u1 && s == before, "every refresh is a no-op once keyed: \(s)")
    }

    test("session ui: a session closed before its uuid leaves nothing behind; an unknown start time is not persisted") {
        var s = buffered("3:300", started: 42)
        s.forget("3:300")
        check(s.pending.isEmpty && s.names.isEmpty && s.pins.isEmpty && s.selected == nil && s.groups.isEmpty, "close clears the buffer")
        check(!String(decoding: s.encoded(), as: UTF8.self).contains("3:300"), "nothing on disk")
        var u = SessionUIState(); u.migrated = SessionUIState.marker
        _ = u.adoptKey(runtime: "4:400", uuid: nil, started: nil)
        u.names["4:400"] = "x"
        check(!String(decoding: u.encoded(), as: UTF8.self).contains("4:400"), "no start time: memory only, never a key another process could inherit")
        var g = buffered("3:300", started: 42)
        check(SessionUIMigration.collect(&g, keep: [u2]) == ["3:300"] && g.pending.isEmpty, "GC drops a buffer no live session holds")
        var live = buffered("3:300", started: 42)
        check(SessionUIMigration.collect(&live, keep: [u2, "3:300"]).isEmpty, "GC keeps a live session's buffer")
        check(SessionUIState.processStart(getpid()) != nil && SessionUIState.processStart(0) == nil, "own start time readable")
    }

    // Model.swift: adopt -> refreshKey(fresh: true); setName/togglePin/markOpened/saveGroups write under uiKey;
    // syncWithDaemonList drops a vanished session without a Close and GC keeps id:pid keys (AC32); learnedUUID re-keys.
    test("session ui: a later session reusing an id:pid inherits nothing from an unbuffered one (review L2)") {
        var s = SessionUIState(); s.migrated = SessionUIState.marker
        check(s.adoptKey(runtime: "5:500", uuid: nil, started: nil, fresh: true) == "5:500" && s.pending.isEmpty, "start time unreadable: not buffered")
        s.names["5:500"] = "old"; s.pins.append("5:500"); s.openers["5:500"] = "boss"; s.groups = [SplitGroup(id: "g", keys: [u2, "5:500"])]
        check(SessionUIMigration.collect(&s, keep: [u2]).isEmpty && s.names["5:500"] == "old", "setup: GC leaves the runtime key (AC32)")
        var a = s
        check(a.adoptKey(runtime: "5:500", uuid: nil, started: 77, fresh: true) == "5:500", "the new session is keyed by its runtime key")
        check(a.names.isEmpty && a.pins.isEmpty && a.openers.isEmpty && a.groups.isEmpty, "no name, pin, opener or split inherited: \(a)")
        check(a.pending == ["5:500": 77], "and its own buffer starts empty")
        var b = s
        check(b.adoptKey(runtime: "5:500", uuid: u1, started: 77, fresh: true) == u1, "a new session that already has its uuid")
        check(b.names.isEmpty && b.pins.isEmpty && b.openers.isEmpty && b.groups.isEmpty, "nothing flushed onto its uuid: \(b)")
        var c = s
        check(c.adoptKey(runtime: "5:500", uuid: u1, started: nil) == u1 && c.names == [u1: "old"] && c.pins == [u1], "a re-key of the session shown keeps its own state")
        var d = s
        check(d.closed("5:500"), "Close changes the state")
        check(d.names.isEmpty && d.pins.isEmpty && d.openers.isEmpty && d.groups.isEmpty, "Close forgets a never-persistable key: \(d)")
        var e = SessionUIState(); e.migrated = SessionUIState.marker
        e.names[u1] = "kept"; e.pins = [u1]
        let keyed = e
        check(e.adoptKey(runtime: "5:500", uuid: u1, started: 77, fresh: true) == u1 && e == keyed, "a fresh adoption of a uuid-keyed session changes nothing")
    }

    test("session ui: the renamed-in-Muya flag persists, follows a uuid re-key and goes on Close") {
        var s = SessionUIState()
        s.migrated = SessionUIState.marker
        s.renamed = [u1]
        guard case let .ok(back) = SessionUIState.decode(s.encoded()) else { check(false, "decodes"); return }
        check(back.renamed == [u1], "round trip")
        var plain = SessionUIState(); plain.migrated = SessionUIState.marker
        check(!String(decoding: plain.encoded(), as: UTF8.self).contains("renamed"), "no key while empty: existing files are not rewritten")
        var p = SessionUIState()
        check(p.adoptKey(runtime: "3:300", uuid: nil, started: 9) == "3:300", "buffered")
        p.renamed = ["3:300"]
        check(p.adoptKey(runtime: "3:300", uuid: u2, started: 9) == u2 && p.renamed == [u2], "re-keyed with the uuid")
        check(p.closed(u2) && p.renamed.isEmpty, "Close forgets it")
        guard case let .ok(junk) = SessionUIState.decode(Data("{\"schema\":1,\"renamed\":[\"../x\",\"\(u3)\"]}".utf8)) else { check(false, "decodes"); return }
        check(junk.renamed == [u3], "only uuids are read back")
    }
}
