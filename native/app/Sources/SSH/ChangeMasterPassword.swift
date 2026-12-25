// Changing the master password (docs/prd-vault-change-password.md): the fixed texts, the checks of the form, and what the app
// says when the answer never came. No AppKit here, so the unit tests cover all of it.

import Foundation

enum ChangeMasterPassword {
    static let title = "Change master password"
    static let menuTitle = "Change master password…"
    /// What the operator reads before confirming (D11).
    static let notices = [
        "Backups you exported earlier and any other copy of the store file (Time Machine, another Mac, a synced folder) still open with the current password.",
        "If the current password may have leaked, also change the stored secrets themselves: an earlier copy still reveals them.",
        "A file made with “Export master password” will hold the old password.",
        "Quit classic Muya and any other running copy of Muya first. An older copy that saves afterwards brings the old password back, and one that does not know model-provider or gateway entries drops them.",
        "There is no way to recover a forgotten master password.",
    ]
    static let wrongCurrent = "Wrong master password."
    static let blankNew = "Choose a new master password."
    static let sameAsCurrent = "The new password is the same as the current one."
    static let done = "Master password changed."
    /// The file has another password, and it is not known whose change that was.
    static let changedWithoutAnswer = "The master password of this store was changed, but Muya did not get the answer to your change. If the new password does not open the store, another copy of Muya changed it."
    static let touchIdIsOff = "Touch ID unlock is off now. Turn it on again in the Password Store."
    static let changing = "Changing the master password…"
    static let stillChanging = "Still changing…"
    static let unconfirmed = "Muya could not confirm the change. Lock the store, then try the new password; if it fails, use the old one."
    static let earlierNotice = "This store opened with an earlier master password. Another copy of Muya replaced the file; entries added since the change may be missing. Quit other copies and change the password again."

    /// Names only. A name can be any text, so it is kept to one short line and cannot pass for a part of the notice.
    static func putBackNotice(_ names: [String]) -> String {
        let short = names.prefix(5).map { n in
            let line = n.components(separatedBy: .whitespacesAndNewlines.union(.controlCharacters)).filter { !$0.isEmpty }.joined(separator: " ")
            return "“\(line.count > 40 ? line.prefix(40) + "…" : line)”"
        }
        let list = short.joined(separator: ", ") + (names.count > 5 ? " and \(names.count - 5) more" : "")
        return "An older copy of Muya overwrote the store. Muya put back: \(list). If you removed one of them in the older copy, delete it here again. Quit the older copy."
    }

    /// 2 s for another copy that is saving, plus ten times what a change takes in a release build (0.12 s at most in ten runs).
    static let limit: TimeInterval = 2 + 10 * 0.12

    static func errors(current: String, new: String, again: String) -> [FieldError] {
        // Byte for byte, as the daemon does it: two spellings of the same letter are two passwords.
        let same = { (a: String, b: String) in a.utf8.elementsEqual(b.utf8) }
        var out: [FieldError] = []
        if current.isEmpty { out.append(.init(field: "current", message: "Type the current master password.")) }
        if new.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { out.append(.init(field: "new", message: blankNew)) }
        else if same(new, current) { out.append(.init(field: "new", message: sameAsCurrent)) }
        else if !same(new, again) { out.append(.init(field: "again", message: "The two passwords differ.")) }
        return out
    }

    /// Where a refusal of the daemon belongs; one that is about no field goes below the form.
    static func refusal(_ message: String) -> (fields: [FieldError], general: String?) {
        let field = [wrongCurrent: "current", blankNew: "new", sameAsCurrent: "new"][message]
        return field.map { ([FieldError(field: $0, message: message)], nil) } ?? ([], message)
    }

    enum Outcome: Equatable {
        /// `warning`: there is more to read than that it worked.
        case changed(String, warning: Bool)
        case notChanged(String)
        case unconfirmed
    }

    /// Without an answer, but with another password in the file: the daemon's record of its own change, else only what is known.
    static func changed(before: SSHService.VaultStatus, now: SSHService.VaultStatus) -> Outcome {
        switch now.lastChange {
        case let .ended(outcome): return outcome
        case nil: return .changed(done, warning: false)
        case .some(.none):
            let touch = before.biometricAvailable && !now.biometricAvailable
            return .changed(changedWithoutAnswer + (touch ? " " + touchIdIsOff : ""), warning: true)
        }
    }

    static func changed(_ reply: Any) -> Outcome {
        let o = reply as? [String: Any] ?? [:]
        var text = done
        if let touch = o["touchId"] as? [String: Any], touch["enabled"] as? Bool == false {
            var why = touch["error"] as? String ?? "the key could not be saved"
            while why.hasSuffix(".") { why.removeLast() }
            text += " Touch ID unlock was turned off: \(why). Turn it on again in the Password Store."
        }
        let notes = o["notes"] as? [String] ?? []
        text = ([text] + notes).joined(separator: " ")
        return .changed(text, warning: text != done)
    }
}

/// One change, from the first question to an outcome that is a fact. The salt of the file says whether it changed (D8).
@MainActor
final class MasterPasswordChange {
    typealias After = (TimeInterval, @escaping @MainActor () -> Void) -> Void
    private let service: SSHService
    private let after: After
    private var done: (@MainActor (ChangeMasterPassword.Outcome) -> Void)?
    private var still: @MainActor () -> Void = {}
    private var late: (@MainActor (ChangeMasterPassword.Outcome) -> Void)?
    private var before = SSHService.VaultStatus()
    private var settling = false
    /// The connection is gone, so no late answer can come.
    private var lost = false
    /// A daemon that was replaced or restarted needs a moment before it answers again.
    static let unreadableTries = 15
    static let statusLimit: TimeInterval = 5

    init(service: SSHService, after: @escaping After = { s, run in DispatchQueue.main.asyncAfter(deadline: .now() + s) { MainActor.assumeIsolated { run() } } }) {
        self.service = service; self.after = after
    }

    /// `still` runs whenever the app keeps waiting after its time limit; `late` when the answer comes after all, once `done` had
    /// to say that nothing is confirmed. The buffers are wiped once the call is on its way.
    func run(current: SecretBuffer, new: SecretBuffer, still: @escaping @MainActor () -> Void, late: (@MainActor (ChangeMasterPassword.Outcome) -> Void)? = nil,
             done: @escaping @MainActor (ChangeMasterPassword.Outcome) -> Void) {
        self.still = still; self.done = done; self.late = late
        status { r in
            switch r {
            case let .failure(e):
                current.wipe(); new.wipe()
                self.finish(.notChanged(e.message))
            case let .success(st):
                self.before = st
                self.service.changePassword(current: current, new: new) { self.answered($0) }
                self.after(ChangeMasterPassword.limit) { self.settle() }
            }
        }
    }

    private func answered(_ r: Result<Any, RpcFailure>) {
        switch r {
        case let .success(reply): finish(ChangeMasterPassword.changed(reply))
        case let .failure(e) where e.kind != .noAnswer: finish(.notChanged(e.message))
        case .failure: lost = true; settle()
        }
    }

    /// The answer did not come. Asks until the daemon says that nothing changes any more.
    private func settle() {
        guard !settling, done != nil else { return }
        settling = true
        still()
        look(tries: Self.unreadableTries)
    }

    private func look(tries: Int) {
        guard done != nil else { return }
        status { r in
            switch r {
            case let .success(st) where st.changing:
                self.still()
                self.after(1) { self.look(tries: Self.unreadableTries) }
            case let .success(st):
                let differs = self.before.saltDigest != nil && st.saltDigest != nil && st.saltDigest != self.before.saltDigest
                let end = { @MainActor in self.finish(differs ? ChangeMasterPassword.changed(before: self.before, now: st) : .unconfirmed) }
                // A slow answer that is on its way says more (Touch ID, notes, a refusal) than the salt does.
                if self.lost { end() } else { self.after(1, end) }
            case .failure where tries > 1: self.after(1) { self.look(tries: tries - 1) }
            case .failure: self.finish(.unconfirmed)
            }
        }
    }

    /// A status that answers in time or counts as unreadable.
    private func status(_ then: @escaping @MainActor (Result<SSHService.VaultStatus, RpcFailure>) -> Void) {
        var open = true
        let once: @MainActor (Result<SSHService.VaultStatus, RpcFailure>) -> Void = { r in
            guard open else { return }
            open = false
            then(r)
        }
        service.readVaultStatus(once)
        after(Self.statusLimit) { once(.failure(RpcFailure(message: "The background service did not answer in time. The password was not changed.", kind: .noAnswer))) }
    }

    private func finish(_ o: ChangeMasterPassword.Outcome) {
        guard let done else {
            if o != .unconfirmed { late?(o); late = nil }
            return
        }
        self.done = nil
        if o != .unconfirmed { late = nil }
        done(o)
    }
}

/// The notice that stays on the page: an unconfirmed change until the store is opened again, else the earlier password (D6), else
/// what was put back, which the operator takes away.
struct VaultNotice {
    private var unconfirmed = false, seenClosed = false, earlier = false
    private(set) var putBack: [String] = []

    var text: String? { unconfirmed ? ChangeMasterPassword.unconfirmed : earlier ? ChangeMasterPassword.earlierNotice : putBack.isEmpty ? nil : ChangeMasterPassword.putBackNotice(putBack) }
    var hasOK: Bool { !unconfirmed && !earlier && !putBack.isEmpty }

    mutating func ended(_ o: ChangeMasterPassword.Outcome) {
        switch o {
        case .changed: unconfirmed = false
        case .unconfirmed: unconfirmed = true; seenClosed = false
        case .notChanged: break
        }
    }

    /// The answer came after all, so there is nothing left to confirm.
    mutating func answered() { unconfirmed = false }

    mutating func read(_ st: SSHService.VaultStatus) {
        earlier = st.earlierPassword
        putBack = st.putBack
        if !st.unlocked { seenClosed = true } else if seenClosed { unconfirmed = false }
    }
}
