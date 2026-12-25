// Bringing an open session to the new version, app side (Sources/Logic/RefreshLogic.swift, docs/prd-session-refresh.md):
// the refresh.status rows, the texts, the confirmation, the menu entries and the hold on restore facts.

import Foundation

func runRefreshTests() {
    func row(_ state: RefreshRow.State = .ready, kind: String = "claude", from: String = "2.1.353", to: String = "2.1.358", reason: String = "cli",
             lost: [String] = [], note: String = "", canWait: Bool = true, uuid: String = "u1") -> RefreshRow {
        RefreshRow(uuid: uuid, kind: kind, from: from, to: to, reason: reason, lost: lost, state: state, note: note, canWait: canWait)
    }
    test("refresh: the answer of refresh.status becomes rows") {
        let v: [String: Any] = ["tabs": [
            ["uuid": "a", "kind": "claude", "from": "2.1.353", "to": "2.1.358", "reason": "cli", "lost": ["--foo"], "state": "ready", "note": "", "canWait": true],
            ["uuid": "b", "kind": "codex", "from": "", "to": "0.9", "reason": "tools", "lost": [String](), "state": "failed", "note": "it stayed", "canWait": false],
        ] as [[String: Any]]]
        let rows = RefreshLogic.parse(v)
        check(rows == [row(lost: ["--foo"], uuid: "a"), row(.failed, kind: "codex", from: "", to: "0.9", reason: "tools", note: "it stayed", canWait: false, uuid: "b")], "both rows")
    }
    test("refresh: rows without a uuid or with an unknown state or kind are dropped; no tabs is no answer") {
        let v: [String: Any] = ["tabs": [
            ["kind": "claude", "state": "ready"], ["uuid": "a", "kind": "claude", "state": "paused"], ["uuid": "b", "kind": "vim", "state": "ready"],
            ["uuid": "c", "kind": "opencode", "state": "waiting"],
        ] as [[String: Any]]]
        check(RefreshLogic.parse(v)?.map(\.uuid) == ["c"], "only the known one")
        check(RefreshLogic.parse(v)?.first?.canWait == false && RefreshLogic.parse(v)?.first?.reason == "cli", "defaults")
        check(RefreshLogic.parse(["tabs": [Any]()]) == [], "empty")
        check(RefreshLogic.parse(["x": 1]) == nil && RefreshLogic.parse("no") == nil, "not an answer")
    }
    test("refresh: the mark per state") {
        check(RefreshLogic.mark(row()) == "Update", "ready")
        check(RefreshLogic.mark(row(.waiting)) == "Waiting to restart", "waiting")
        check(RefreshLogic.mark(row(.working)) == "Restarting…", "working")
        check(RefreshLogic.mark(row(.failed)) == "Update failed", "failed")
    }
    test("refresh: one line speaks for all tabs") {
        func bar(_ rows: [RefreshRow], _ hidden: String = "") -> [String?] { let b = RefreshLogic.bar(rows, hidden: hidden); return [b?.text, b?.button == nil ? nil : b?.buttonTitle] }
        check(bar([]) == [nil, nil], "nothing to say")
        check(bar([row()]) == ["1 update ready", "Update"], "one")
        check(bar([row(), row(uuid: "u2"), row(.failed, uuid: "u3")]) == ["2 updates ready", "Update all"], "several")
        check(bar([row(), row(.waiting), row(.waiting), row(.working)]) == ["1 restarting, 2 waiting", "Cancel"], "under way")
        check(bar([row(), row(.working)]) == ["1 restarting", nil], "nothing left to cancel")
        check(bar([row(.failed)]) == ["1 update failed", "Show"], "failed")
    }
    test("refresh: the line that was put away comes back for the next version, and for what runs or failed") {
        let hidden = RefreshLogic.target([row(), row(uuid: "u2")])
        check(RefreshLogic.bar([row()], hidden: hidden) == nil, "put away")
        check(RefreshLogic.bar([row(to: "2.1.359")], hidden: hidden) != nil, "a newer one")
        check(RefreshLogic.bar([row(), row(.working)], hidden: hidden) != nil && RefreshLogic.bar([row(), row(.failed)], hidden: hidden)?.tone == .failed, "the rest is shown")
    }
    test("refresh: the question before all tabs restart") {
        check(RefreshLogic.allDialog([row(), row(.waiting)]) == nil, "one tab has its own question")
        let d = RefreshLogic.allDialog([row(lost: ["--b"]), row(lost: ["--a", "--b"], uuid: "2"), row(kind: "codex", canWait: false, uuid: "3"), row(.failed, uuid: "4")])
        check(d?.title == "Update 3 agents?", "title")
        check(d?.buttons == [.cancel, .restartNow, .whenIdle], "the safe one is the primary")
        for t in ["2 Claude tabs restart, each as soon as it has nothing to do", "all 3 tabs restart", "1 Codex tab cannot wait: it does not tell", "not be kept: --a, --b"] { check(d?.text.contains(t) == true, t) }
        let o = RefreshLogic.allDialog([row(kind: "codex", canWait: false), row(kind: "opencode", canWait: false)])
        check(o?.buttons == [.cancel, .restartNow] && o?.text.contains("idle") == false, "without Claude nothing can wait")
    }
    test("refresh: the tooltip names both versions, not when from is unknown, and says why for old tools") {
        check(RefreshLogic.tooltip(row()) == "Claude 2.1.353 is running, 2.1.358 is installed", "versions")
        check(RefreshLogic.tooltip(row(kind: "opencode", from: "")) == "A newer OpenCode is installed", "no from")
        check(RefreshLogic.tooltip(row(kind: "codex", from: "1", to: "")) == "A newer Codex is installed", "no to")
        check(RefreshLogic.tooltip(row(reason: "tools")) == "This session started with an older Muya. A restart gives it the current tools", "tools")
        check(RefreshLogic.tooltip(row(.waiting, note: "Claude is working")) == "Waiting to restart: Claude is working", "waiting: the note")
        check(RefreshLogic.tooltip(row(.failed, note: "The tab is at its shell")) == "The tab is at its shell", "failed: the note")
        check(RefreshLogic.tooltip(row(.failed)) == "The restart did not work", "failed without a note")
    }
    test("refresh: the confirmation says what happens, and offers When idle only when canWait") {
        let d = RefreshLogic.dialog(row())
        check(d?.title == "Restart Claude in this tab?", "title")
        check(d?.text == "The conversation continues in the same tab. Work in progress is stopped and unsent text is lost.", "text")
        check(d?.buttons.map(\.title) == ["Cancel", "When idle", "Restart now"], "buttons")
        check(RefreshLogic.dialog(row(canWait: false))?.buttons.map(\.title) == ["Cancel", "Restart now"], "cannot wait")
        check(RefreshLogic.dialog(row(kind: "codex"))?.title == "Restart Codex in this tab?", "the agent's name")
    }
    test("refresh: the confirmation names the options that are not kept") {
        check(RefreshLogic.dialog(row(lost: ["--foo", "--bar"]))?.text.hasSuffix("\n\nThese options will not be kept: --foo, --bar") == true, "lost")
        check(RefreshLogic.dialog(row())?.text.contains("will not be kept") == false, "nothing lost")
    }
    test("refresh: waiting, failed and working confirmations") {
        let w = RefreshLogic.dialog(row(.waiting, note: "Claude is working"))
        check(w?.text.hasPrefix("Waiting to restart: Claude is working\n\nThe conversation continues") == true, "waiting text")
        check(w?.buttons.map(\.title) == ["Cancel waiting", "Restart now"], "waiting buttons")
        let f = RefreshLogic.dialog(row(.failed, note: "The tab is at its shell"))
        check(f?.text.hasPrefix("The tab is at its shell\n\nThe conversation continues") == true, "failed text")
        check(f?.buttons.map(\.title) == ["Cancel", "Dismiss", "Try again"], "failed buttons")
        check(RefreshLogic.dialog(row(.working)) == nil, "nothing to ask while it restarts")
    }
    test("refresh: the menu entries per state") {
        check(RefreshLogic.menu(row()).map(\.title) == ["Restart to update…"], "ready")
        check(RefreshLogic.menu(row(.waiting)).map(\.title) == ["Cancel waiting", "Restart now…"], "waiting")
        check(RefreshLogic.menu(row(.waiting)).map(\.action) == [.cancelWaiting, nil], "only cancel acts without asking")
        check(RefreshLogic.menu(row(.failed)).map(\.title) == ["Try again…"], "failed")
        check(RefreshLogic.menu(row(.working)).isEmpty, "working")
    }
    test("refresh: a working tab is held, and for 5 s after it ends") {
        var h = RefreshHold()
        check(!h.held("u1", now: 0), "nothing yet")
        h.update([row(.working)], now: 10)
        check(h.held("u1", now: 500), "held as long as it works")
        h.update([row(.failed)], now: 20)
        check(h.held("u1", now: 24.9) && !h.held("u1", now: 25), "5 s after failed")
        h.update([row(.working)], now: 30)
        h.update([], now: 40)
        check(h.held("u1", now: 44.9) && !h.held("u1", now: 45), "5 s after the row is gone")
        h.update([row(.working)], now: 50)
        h.update([row()], now: 60)
        h.update([row()], now: 64)
        check(!h.held("u1", now: 65), "later answers do not push the end back")
        check(!h.held("u2", now: 65), "another tab is not held")
    }
}
