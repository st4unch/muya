// Notes vault sync (P3): decoding of the daemon's notes_sync.status, the status text rules, and the service.

import Foundation

final class FakeSyncRpc: SSHRpc {
    var calls: [(String, [String: Any])] = []
    var answers: [String: Result<Any, RpcFailure>] = [:]
    func call(_ method: String, _ params: [String: Any], done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        calls.append((method, params))
        done(answers[method] ?? .success(NSNull()))
    }
}

private func status(_ over: [String: Any] = [:]) -> SyncStatus {
    var o: [String: Any] = [
        "enabled": true, "mode": "Realtime", "network": "Local", "lan_discovery": true, "lan_discovery_running": false,
        "device_label": "Mac A", "state": "Idle", "active": NSNull(), "this_is_active": false, "claim_confirmed": true,
        "last_sync_ms": NSNull(), "devices": [], "conflicts": [], "local_addrs": [], "vault_path": NSNull(),
    ]
    for (k, v) in over { o[k] = v }
    return SyncStatus(json: o)!
}

func runNotesSyncTests() {
    test("status_decodes_every_field") {
        let s = SyncStatus(json: [
            "enabled": true, "mode": ["Interval": 25], "network": "Any", "lan_discovery": true, "lan_discovery_running": true,
            "device_label": "Mac A", "state": ["Error": "disk full"], "active": "Mac B", "this_is_active": false, "claim_confirmed": true,
            "last_sync_ms": 1_700_000_000_000,
            "devices": [["spki_hash": "ab12", "label": "Mac B", "in_group": true, "connection": "Direct", "needs_delete_confirm": 7,
                         "last_report": NSNull(), "last_error": NSNull()]],
            "conflicts": ["a.md", "b.md"], "local_addrs": ["10.0.0.2:7000"], "vault_path": "/v/n",
            "stats": ["rounds": 3],
        ])
        check(s != nil, "decodes")
        check(s?.enabled == true && s?.mode == .interval(25) && s?.network == .any, "enabled/mode/network")
        check(s?.lanDiscovery == true && s?.lanDiscoveryRunning == true && s?.deviceLabel == "Mac A", "lan + label")
        check(s?.state == .error("disk full") && s?.active == "Mac B" && s?.thisIsActive == false && s?.claimConfirmed == true, "state/active")
        check(s?.lastSyncMs == 1_700_000_000_000, "last sync")
        check(s?.devices.count == 1 && s?.devices[0].needsDeleteConfirm == 7 && s?.devices[0].connection == .direct, "device")
        check(s?.conflicts == ["a.md", "b.md"] && s?.localAddrs == ["10.0.0.2:7000"] && s?.vaultPath == "/v/n", "lists + path")
        let off = status(["enabled": false, "network": NSNull(), "mode": "Manual"])
        check(off.network == nil && off.mode == .manual && off.lastSyncMs == nil && off.vaultPath == nil, "nulls")
        check(SyncStatus(json: "x") == nil && SyncStatus(json: NSNull()) == nil, "not an object")
    }

    test("mode_round_trips") {
        check(SyncMode.choices == [.realtime, .interval(5), .interval(10), .interval(25), .interval(60), .manual], "choices")
        for m in SyncMode.choices { check(SyncMode(json: m.json) == m, "round trip \(m)") }
        check((SyncMode.interval(5).json as? [String: Int]) == ["Interval": 5], "serde shape of an interval")
        check((SyncMode.realtime.json as? String) == "Realtime" && (SyncMode.manual.json as? String) == "Manual", "serde unit variants")
        check(SyncMode.choices.map(\.title) == ["Realtime", "Every 5 min", "Every 10 min", "Every 25 min", "Every 60 min", "Manual"], "titles")
    }

    test("device_decodes_refused_and_report") {
        let d = SyncDevice(json: ["spki_hash": "ab12", "label": "Mac B", "in_group": false, "connection": ["Refused": "vault mismatch"],
                                  "needs_delete_confirm": NSNull(),
                                  "last_report": ["taken": 1, "deleted": 2, "merged": 3, "conflicts": 4, "failed": 5, "at_ms": 99],
                                  "last_error": "timeout"])
        check(d?.connection == .refused("vault mismatch") && d?.inGroup == false && d?.lastError == "timeout", "refused")
        check(d?.lastReport == SyncReport(taken: 1, deleted: 2, merged: 3, conflicts: 4, failed: 5, atMs: 99), "report")
        check(d?.needsDeleteConfirm == nil, "no pending delete")
        check(SyncDevice(json: ["label": "no hash"]) == nil, "a device needs a hash")
        check(SyncDevice(json: ["spki_hash": "ab", "label": "x", "in_group": true, "connection": "Relayed"])?.connection == .relayed, "relayed")
    }

    test("status_line_table") {
        let now = 1_000_000_000
        func line(_ s: SyncStatus) -> String { NotesSyncText.statusLine(s, nowMs: now) }
        check(line(status(["state": "Off"])) == "Off", "off")
        check(line(status(["state": "NoVault"])) == "No notes vault set", "no vault")
        check(line(status(["state": ["Error": "boom"]])) == "Error: boom", "error")
        check(line(status(["state": "Syncing"])) == "Syncing…", "syncing")
        let two = now - 120_000
        check(line(status(["this_is_active": true, "claim_confirmed": false, "last_sync_ms": two]))
              == "Active: this Mac (not confirmed, no device reachable) · 2 min ago", "unconfirmed")
        check(line(status(["this_is_active": true, "last_sync_ms": two])) == "Up to date · active: this Mac · 2 min ago", "this mac")
        check(line(status(["active": "Mac B", "last_sync_ms": two])) == "Up to date · active: Mac B · 2 min ago", "other")
        check(line(status(["this_is_active": true])) == "Up to date · active: this Mac · never synced", "never synced")
    }

    test("device_line_table") {
        func dev(_ c: Any, err: Any = NSNull()) -> SyncDevice {
            SyncDevice(json: ["spki_hash": "ab", "label": "B", "in_group": true, "connection": c, "last_error": err])!
        }
        check(NotesSyncText.deviceLine(dev("Direct")) == "connected (direct)", "direct")
        check(NotesSyncText.deviceLine(dev("Relayed")) == "connected (relayed)", "relayed")
        check(NotesSyncText.deviceLine(dev("Offline")) == "offline", "offline")
        check(NotesSyncText.deviceLine(dev("Offline", err: "timeout")) == "offline · timeout", "offline + error")
        check(NotesSyncText.deviceLine(dev(["Refused": "vault mismatch"])) == "refused: vault mismatch", "refused")
        check(NotesSyncText.deviceLine(dev(["Queued": 1])) == "Queued", "unknown")
    }

    test("ago_buckets") {
        let now = 10_000_000_000
        check(NotesSyncText.ago(now, nowMs: now) == "just now", "0 s")
        check(NotesSyncText.ago(now - 119_000, nowMs: now) == "1 min ago", "119 s")
        check(NotesSyncText.ago(now - 2 * 3_600_000, nowMs: now) == "2 h ago", "2 h")
        check(NotesSyncText.ago(now - 3 * 86_400_000, nowMs: now) == "3 d ago", "3 d")
        check(NotesSyncText.ago(now + 5_000, nowMs: now) == "just now", "clock ahead")
        check(NotesSyncText.ago(now - 59_000, nowMs: now) == "just now" && NotesSyncText.ago(now - 60_000, nowMs: now) == "1 min ago", "minute edge")
        check(NotesSyncText.ago(now - 3_599_000, nowMs: now) == "59 min ago" && NotesSyncText.ago(now - 3_600_000, nowMs: now) == "1 h ago", "hour edge")
        check(NotesSyncText.ago(now - 86_399_000, nowMs: now) == "23 h ago" && NotesSyncText.ago(now - 86_400_000, nowMs: now) == "1 d ago", "day edge")
    }

    test("parse_addrs") {
        check(NotesSyncText.parseAddrs("10.0.0.2:7000, 10.0.0.3:7000\n") == ["10.0.0.2:7000", "10.0.0.3:7000"], "two")
        check(NotesSyncText.parseAddrs("  ").isEmpty, "blank")
        check(NotesSyncText.parseAddrs("[::1]:7000") == ["[::1]:7000"], "ipv6 keeps its colons")
    }

    // Labels, refusal reasons and file names can come from the other Mac.
    test("peer_text_is_cleaned_before_it_is_shown") {
        check(NotesSyncText.clean("Mac\u{202E}B\n\u{200B}x\u{07}") == "MacBx", "bidi, zero-width and control characters go")
        check(NotesSyncText.clean(String(repeating: "a", count: 80)) == String(repeating: "a", count: 63) + "…", "capped at 64")
        check(NotesSyncText.clean("notes/a b.md", max: 200) == "notes/a b.md", "ordinary text is untouched")
        let d = SyncDevice(json: ["spki_hash": "0123456789abcdef", "label": "\u{202E}", "connection": ["Refused": "no\u{202E}pe"]])!
        check(d.name == "01234567", "an empty label falls back to the key")
        check(NotesSyncText.deviceLine(d) == "refused: nope", "refusal reason is cleaned")
        check(NotesSyncText.statusLine(status(["state": "Idle", "active": "B\u{202E}"]), nowMs: 0).contains("active: B ·"), "active label is cleaned")
    }

    test("unknown_enum_values_survive") {
        let s = status(["state": "Paused", "mode": "Hourly"])
        check(s.state == .other("Paused") && s.mode == .other("Hourly"), "state + mode")
        check(NotesSyncText.statusLine(s, nowMs: 0) == "Paused", "line")
        let d = SyncDevice(json: ["spki_hash": "ab", "label": "B", "in_group": true, "connection": ["Queued": 1]])
        check(d?.connection == .other("Queued"), "connection")
        check(SyncMode.other("Hourly").title == "Hourly" && SyncMode(json: SyncMode.other("Hourly").json) == .other("Hourly"), "mode text")
    }

    test("set_device_toggle_sends_no_addrs") {
        MainActor.assumeIsolated {
            let rpc = FakeSyncRpc()
            var err: RpcFailure? = RpcFailure(message: "unset")
            NotesSyncService(rpc: rpc).setDevice(spkiHash: "ab12", sync: true, addrs: nil) { err = $0 }
            check(err == nil, "ok")
            check(rpc.calls.map(\.0) == [NotesSyncMethod.setDevice], "method")
            check(rpc.calls[0].1["spki_hash"] as? String == "ab12" && rpc.calls[0].1["sync"] as? Bool == true, "params")
            check(rpc.calls[0].1["addrs"] == nil, "addrs omitted")
        }
    }

    test("set_device_with_addrs_sends_them") {
        MainActor.assumeIsolated {
            let rpc = FakeSyncRpc()
            NotesSyncService(rpc: rpc).setDevice(spkiHash: "ab12", sync: false, addrs: ["10.0.0.2:7000"]) { _ in }
            check(rpc.calls[0].1["addrs"] as? [String] == ["10.0.0.2:7000"] && rpc.calls[0].1["sync"] as? Bool == false, "addrs sent")
            NotesSyncService(rpc: rpc).setDevice(spkiHash: "ab12", sync: true, addrs: []) { _ in }
            check((rpc.calls[1].1["addrs"] as? [String])?.isEmpty == true, "empty list clears")
        }
    }

    test("confirm_deletes_sends_the_shown_count") {
        MainActor.assumeIsolated {
            let rpc = FakeSyncRpc()
            NotesSyncService(rpc: rpc).confirmDeletes(spkiHash: "ab12", count: 42) { _ in }
            check(rpc.calls[0].0 == NotesSyncMethod.confirmDeletes && rpc.calls[0].1["count"] as? Int == 42 && rpc.calls[0].1["spki_hash"] as? String == "ab12", "params")
            rpc.answers[NotesSyncMethod.confirmDeletes] = .failure(RpcFailure(message: "delete count changed"))
            var err: RpcFailure?
            NotesSyncService(rpc: rpc).confirmDeletes(spkiHash: "ab12", count: 42) { err = $0 }
            check(err == RpcFailure(message: "delete count changed"), "daemon refusal passes through")
        }
    }

    test("set_config_sends_only_the_change") {
        MainActor.assumeIsolated {
            let rpc = FakeSyncRpc()
            NotesSyncService(rpc: rpc).setConfig(["network": "Local"]) { _ in }
            check(rpc.calls[0].0 == NotesSyncMethod.setConfig && rpc.calls[0].1.count == 1 && rpc.calls[0].1["network"] as? String == "Local", "one key")
            NotesSyncService(rpc: rpc).syncNow { _ in }
            check(rpc.calls[1].0 == NotesSyncMethod.syncNow && rpc.calls[1].1.isEmpty, "sync now")
            NotesSyncService(rpc: rpc).appActive()
            check(rpc.calls[2].0 == NotesSyncMethod.appActive, "app active")
        }
    }

    test("status_passes_the_daemon_error_through") {
        MainActor.assumeIsolated {
            let rpc = FakeSyncRpc()
            rpc.answers[NotesSyncMethod.status] = .failure(RpcFailure(message: "not connected"))
            var got: Result<SyncStatus, RpcFailure>?
            NotesSyncService(rpc: rpc).status { got = $0 }
            if case let .failure(e)? = got { check(e == RpcFailure(message: "not connected"), "unchanged") } else { check(false, "should fail") }
            check(rpc.calls.map(\.0) == [NotesSyncMethod.status], "status only, not devices or conflicts")
        }
    }

    test("bad_reply_is_an_error") {
        MainActor.assumeIsolated {
            let rpc = FakeSyncRpc()
            rpc.answers[NotesSyncMethod.status] = .success("garbage")
            var got: Result<SyncStatus, RpcFailure>?
            NotesSyncService(rpc: rpc).status { got = $0 }
            if case let .failure(e)? = got { check(e.message == "unexpected reply from muyad", "message") } else { check(false, "should fail") }
        }
    }
}
