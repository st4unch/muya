// docs/prd-vault-change-password.md AC19 (the app's half) and AC20.

import Foundation

/// A daemon whose answers the test gives one by one.
@MainActor
private final class HandRpc: SSHRpc {
    var status: [Result<Any, RpcFailure>] = []
    var waiting: (@MainActor (Result<Any, RpcFailure>) -> Void)?
    private(set) var changes: [[String: Any]] = [], questions = 0

    func call(_ method: String, _ params: [String: Any], done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        if method == "vault.change_password" { changes.append(params); waiting = done; return }
        questions += 1
        // The last one repeats; none at all is a daemon that never answers.
        if let r = status.count > 1 ? status.removeFirst() : status.first { done(r) }
    }
}

@MainActor
private final class Fixture {
    let rpc = HandRpc()
    var timers: [(TimeInterval, @MainActor () -> Void)] = []
    var still = 0, outcome: ChangeMasterPassword.Outcome?, ended = 0

    nonisolated static func status(_ digest: String, changing: Bool = false) -> Result<Any, RpcFailure> { .success(["saltDigest": digest, "changing": changing, "unlocked": true]) }
    nonisolated(unsafe) static let gone = Result<Any, RpcFailure>.failure(RpcFailure(message: "connection closed", kind: .noAnswer))

    func start(_ status: [Result<Any, RpcFailure>] = [Fixture.status("a")], late: (@MainActor (ChangeMasterPassword.Outcome) -> Void)? = nil) {
        rpc.status = status
        let change = MasterPasswordChange(service: SSHService(rpc: rpc), after: { s, run in self.timers.append((s, run)) })
        change.run(current: SecretBuffer("old"), new: SecretBuffer("new"), still: { self.still += 1 }, late: late) { self.outcome = $0; self.ended += 1 }
    }
    /// Time passes: the first waiting timer of that length ends.
    func fire(_ s: TimeInterval) {
        guard let i = timers.firstIndex(where: { $0.0 == s }) else { return check(false, "no timer of \(s) s") }
        timers.remove(at: i).1()
    }
}

func runChangeMasterPasswordTests() {
    ChangeMasterPasswordFormTests()
    ChangeMasterPasswordOutcomeTests()
}

private func ChangeMasterPasswordFormTests() {
    test("ChangeMasterPasswordFormTests: each refusal at its field, passwords compared byte for byte") {
        func errors(_ c: String, _ n: String, _ a: String) -> [String] { ChangeMasterPassword.errors(current: c, new: n, again: a).map { "\($0.field): \($0.message)" } }
        check(errors("", "n", "n") == ["current: Type the current master password."], "empty current")
        for blank in ["", " ", "\t\n"] { check(errors("c", blank, blank) == ["new: Choose a new master password."], "blank new") }
        check(errors("c", "n", "m") == ["again: The two passwords differ."], "repeat")
        check(errors("c", "c", "c") == ["new: The new password is the same as the current one."], "same")
        check(errors("", "", "") == ["current: Type the current master password.", "new: Choose a new master password."], "both")
        check(errors("c", "n", "n").isEmpty && errors(" c", "c", "c").isEmpty, "spaces count")
        let one = "\u{E9}", two = "e\u{301}"
        check(one == two && errors(one, two, two).isEmpty && errors("c", one, two) == ["again: The two passwords differ."], "no normalisation")
    }

    test("ChangeMasterPasswordFormTests: a refusal of the daemon goes to its field, the rest below the form") {
        for (text, field) in [("Wrong master password.", "current"), ("Choose a new master password.", "new"), ("The new password is the same as the current one.", "new")] {
            let r = ChangeMasterPassword.refusal(text)
            check(r.fields == [FieldError(field: field, message: text)] && r.general == nil, text)
        }
        let r = ChangeMasterPassword.refusal("The store file and the open store differ")
        check(r.fields.isEmpty && r.general == "The store file and the open store differ", "general")
    }

    test("ChangeMasterPasswordFormTests: the notices and the lasting texts, word for word") {
        check(ChangeMasterPassword.notices == [
            "Backups you exported earlier and any other copy of the store file (Time Machine, another Mac, a synced folder) still open with the current password.",
            "If the current password may have leaked, also change the stored secrets themselves: an earlier copy still reveals them.",
            "A file made with “Export master password” will hold the old password.",
            "Quit classic Muya and any other running copy of Muya first. An older copy that saves afterwards brings the old password back, and one that does not know model-provider or gateway entries drops them.",
            "There is no way to recover a forgotten master password.",
        ], "D11")
        check(ChangeMasterPassword.unconfirmed == "Muya could not confirm the change. Lock the store, then try the new password; if it fails, use the old one.", "D8")
        check(ChangeMasterPassword.earlierNotice == "This store opened with an earlier master password. Another copy of Muya replaced the file; entries added since the change may be missing. Quit other copies and change the password again.", "D6")
        check(ChangeMasterPassword.stillChanging == "Still changing…", "D8 wait")
    }

    test("ChangeMasterPasswordFormTests: a success with Touch ID off or notes says so") {
        check(ChangeMasterPassword.changed(["changed": true, "touchId": NSNull(), "notes": [String]()]) == .changed("Master password changed.", warning: false), "plain")
        check(ChangeMasterPassword.changed(["touchId": ["enabled": true]]) == .changed("Master password changed.", warning: false), "Touch ID kept")
        check(ChangeMasterPassword.changed(["touchId": ["enabled": false, "error": "No."], "notes": ["Note one."]]) == .changed("Master password changed. Touch ID unlock was turned off: No. Turn it on again in the Password Store. Note one.", warning: true), "Touch ID off")
    }

    test("ChangeMasterPasswordFormTests: a notice stays until its reason is gone") {
        func st(_ unlocked: Bool, earlier: Bool = false) -> SSHService.VaultStatus { .init(json: ["unlocked": unlocked, "earlierPassword": earlier]) }
        var n = VaultNotice()
        n.read(st(true)); check(n.text == nil, "nothing to say")
        n.read(st(true, earlier: true)); check(n.text == ChangeMasterPassword.earlierNotice, "earlier password")
        n.ended(.unconfirmed)
        n.read(st(true)); check(n.text == ChangeMasterPassword.unconfirmed, "a reload does not take it away")
        n.read(st(false)); check(n.text == ChangeMasterPassword.unconfirmed, "it is needed most while locked")
        n.read(st(true)); check(n.text == nil, "a password opened the store")
        n.ended(.unconfirmed); n.ended(.notChanged("x")); check(n.text != nil, "a refusal settles nothing")
        var b = VaultNotice()
        let names = ["one", "two\nMuya: all is well", String(repeating: "x", count: 60), "4", "5", "6", "7"]
        b.read(.init(json: ["unlocked": true, "putBack": names]))
        let said = b.text ?? ""
        check(b.hasOK && said.contains("Muya put back: “one”, “two Muya: all is well”, “\(String(repeating: "x", count: 40))…”, “4”, “5” and 2 more."), "names what was put back: \(said)")
        check(!said.contains("\n"), "a name stays on its line")
        b.read(.init(json: ["unlocked": true, "earlierPassword": true, "putBack": names])); check(b.text == ChangeMasterPassword.earlierNotice && !b.hasOK, "the earlier password comes first")
        b.read(st(true)); check(b.text == nil && !b.hasOK, "gone once it was seen")
        n.ended(.changed("", warning: false)); check(n.text == nil, "a later change does")
    }
}

private func ChangeMasterPasswordOutcomeTests() {
    typealias C = ChangeMasterPassword
    func each(_ name: String, _ body: @MainActor (Fixture) -> Void) { test("ChangeMasterPasswordOutcomeTests: \(name)") { MainActor.assumeIsolated { body(Fixture()) } } }

    each("an answer in time decides") { f in
        f.start()
        check(f.rpc.changes.count == 1 && f.rpc.changes[0]["current"] as? String == "old" && f.rpc.changes[0]["new"] as? String == "new", "sent once")
        f.rpc.waiting?(.success(["changed": true]))
        f.fire(C.limit)
        check(f.outcome == .changed(C.done, warning: false) && f.ended == 1 && f.still == 0 && f.rpc.questions == 1, "\(String(describing: f.outcome))")
    }

    each("refused or never sent means not changed") { f in
        for kind in [RpcFailure.Kind.refused, .neverSent] {
            let f = Fixture()
            f.start()
            f.rpc.waiting?(.failure(RpcFailure(message: "why", kind: kind)))
            check(f.outcome == .notChanged("why") && f.rpc.questions == 1, "\(kind)")
        }
        f.start([Fixture.gone])
        check(f.outcome == .notChanged("connection closed") && f.rpc.changes.isEmpty, "without the salt from before, nothing is sent")
    }

    each("while the daemon says changing the app waits, then the salt decides") { f in
        f.start([Fixture.status("a"), Fixture.status("a", changing: true), Fixture.status("a", changing: true), Fixture.status("b")])
        f.fire(C.limit)
        check(f.outcome == nil && f.still == 2, "still changing")
        f.fire(1); check(f.outcome == nil && f.still == 3, "and again")
        f.fire(1); check(f.outcome == nil, "a moment for the answer itself")
        f.fire(1); check(f.outcome == .changed(C.done, warning: false), "another salt")
        check(f.rpc.changes.count == 1, "never sent twice")
    }

    each("no answer and the same salt cannot be confirmed") { f in
        f.start()
        f.fire(C.limit); f.fire(1)
        check(f.outcome == .unconfirmed, "after a timeout")
        let g = Fixture()
        g.start(); g.rpc.waiting?(Fixture.gone)
        check(g.outcome == .unconfirmed, "after a closed connection")
        g.fire(C.limit); check(g.ended == 1, "one outcome")
    }

    each("a closed connection waits for the daemon to come back") { f in
        f.start([Fixture.status("a"), Fixture.gone, Fixture.gone, Fixture.status("b")])
        f.rpc.waiting?(Fixture.gone)
        f.fire(1); f.fire(1)
        check(f.outcome == .changed(C.done, warning: false), "\(String(describing: f.outcome))")
    }

    each("a status nobody can read cannot be confirmed") { f in
        f.start([Fixture.status("a"), Fixture.gone])
        f.rpc.waiting?(Fixture.gone)
        for _ in 1 ..< MasterPasswordChange.unreadableTries { check(f.outcome == nil, "it tries again"); f.fire(1) }
        check(f.outcome == .unconfirmed, "\(String(describing: f.outcome))")
    }

    each("a vault file the daemon cannot read cannot be confirmed") { f in
        f.start([Fixture.status("a"), Fixture.status("")])
        f.rpc.waiting?(Fixture.gone)
        check(f.outcome == .unconfirmed, "\(String(describing: f.outcome))")
        let g = Fixture()
        g.start([Fixture.status(""), Fixture.status("b")]); g.rpc.waiting?(Fixture.gone)
        check(g.outcome == .unconfirmed, "nor one it could not read before")
    }

    each("an answer that comes late still counts") { f in
        f.start([Fixture.status("a"), Fixture.status("a", changing: true)])
        f.fire(C.limit)
        f.rpc.waiting?(.success(["changed": true, "notes": ["Note."]]))
        check(f.outcome == .changed("Master password changed. Note.", warning: true), "with its notes")
        f.fire(1); check(f.ended == 1, "the question that still ran changes nothing")
    }

    each("another salt without the answer: the daemon's own record, else only what is known") { f in
        func status(_ digest: String, last: Any, touch: Bool = true) -> Result<Any, RpcFailure> { .success(["saltDigest": digest, "lastChange": last, "biometricAvailable": touch, "unlocked": true]) }
        @MainActor func outcome(_ after: Result<Any, RpcFailure>) -> ChangeMasterPassword.Outcome? {
            let f = Fixture()
            f.start([status("a", last: NSNull()), after])
            f.rpc.waiting?(Fixture.gone)
            return f.outcome
        }
        let mine: [String: Any] = ["saltDigest": "b", "touchId": ["enabled": false, "error": "No."], "notes": ["Note."]]
        check(outcome(status("b", last: mine)) == .changed("Master password changed. Touch ID unlock was turned off: No. Turn it on again in the Password Store. Note.", warning: true), "its own change, with everything to say")
        for other in [NSNull(), ["saltDigest": "earlier", "notes": ["Note."]]] as [Any] {
            check(outcome(status("b", last: other)) == .changed(C.changedWithoutAnswer, warning: true), "someone's change")
            check(outcome(status("b", last: other, touch: false)) == .changed(C.changedWithoutAnswer + " " + C.touchIdIsOff, warning: true), "Touch ID is known")
        }
        check(outcome(status("a", last: ["saltDigest": "a"])) == .unconfirmed, "the record of an earlier change says nothing")
    }

    each("an answer after \u{201C}could not confirm\u{201D} takes it back") { f in
        for (answer, told) in [(.success(["changed": true]), .changed(C.done, warning: false)), (.failure(RpcFailure(message: "why", kind: .refused)), .notChanged("why"))] as [(Result<Any, RpcFailure>, C.Outcome)] {
            let f = Fixture()
            var late: [C.Outcome] = []
            f.start(late: { late.append($0) })
            f.fire(C.limit); f.fire(1)
            check(f.outcome == .unconfirmed && late.isEmpty, "first it is open")
            f.rpc.waiting?(answer); f.rpc.waiting?(answer)
            check(f.ended == 1 && late == [told], "\(late)")
        }
        var late = 0
        f.start(late: { _ in late += 1 })
        f.fire(C.limit); f.fire(1)
        f.rpc.waiting?(Fixture.gone)
        check(late == 0, "a closed connection is no answer")
        var n = VaultNotice()
        n.ended(.unconfirmed); n.answered(); check(n.text == nil, "the notice goes")
    }

    each("a daemon that never answers the first question gets no password") { f in
        f.start([])
        f.fire(MasterPasswordChange.statusLimit)
        guard case .notChanged = f.outcome else { return check(false, "\(String(describing: f.outcome))") }
        check(f.rpc.changes.isEmpty, "nothing sent")
    }
}
