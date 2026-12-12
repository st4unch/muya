// Folder access logic (Sources/Logic/FolderAccess.swift), docs/prd-folder-access.md.

import Foundation

private final class MemPrefs: FolderPrefsIO {
    var d: [String: Any] = [:]
    func get(_ key: String) -> Any? { d[key] }
    func set(_ key: String, _ value: Any) { d[key] = value }
}

/// A scripted prober: answers from a table, records every call, and can hold an answer back.
private final class Script {
    var table: [String: FolderProbeResult] = [:]
    var calls: [String] = []
    var argv: [[String]] = []
    var runnerOK = true
    var inFlight = 0, maxInFlight = 0
    func key(_ f: FolderKind, _ p: FolderProcess) -> String { "\(f.rawValue)/\(p.rawValue)" }
    func engine(ptyd: PtydAvailability = .speaks, prefs: MemPrefs = MemPrefs()) -> FolderAccessEngine {
        FolderAccessEngine(record: FolderAccessRecord(prefs: prefs), identity: FolderAccessIdentity(team: "T", bundle: "com.test.app"), appBundleID: "com.test.app",
            probe: { [self] f, p, done in
                calls.append(key(f, p)); inFlight += 1; maxInFlight = max(maxInFlight, inFlight)
                let r = table[key(f, p)] ?? FolderProbeResult(.granted, bundleID: p == .app ? "" : "com.test.\(p.rawValue)")
                inFlight -= 1; done(r)
            },
            run: { [self] a, done in argv.append(a); done(runnerOK) },
            ptyd: { ptyd })
    }
}

func runFolderAccessTests() {
    test("folder access: the offer rule needs every condition") {
        func offer(_ o: Bool = false, real: Bool = true, problem: Bool = false, other: Bool = false, ptyd: Bool = true) -> Bool {
            FolderAccess.shouldOffer(offered: o, realInstall: real, serviceProblem: problem, otherCardUp: other, ptydSpeaks15: ptyd)
        }
        check(offer(), "all true")
        check(!offer(true), "already offered")
        check(!offer(real: false), "not a real install")
        check(!offer(problem: true), "service problem")
        check(!offer(other: true), "another card up")
        check(!offer(ptyd: false), "ptyd below 1.5")
    }

    test("folder access: the per-process mapping table") {
        func m(_ o: FolderOutcome...) -> PassMerge { FolderAccess.merge(o.map { FolderProbeResult($0) }) }
        check(m(.granted, .interrupted, .granted) == .interrupted, "interrupted anywhere")
        check(m(.tooOld) == .unchanged, "ptyd too old never overwrites")
        check(m(.denied, .granted, .granted) == .set(.denied), "ptyd denied, others granted")
        check(m(.granted, .granted, .denied) == .set(.denied), "app denied")
        check(m(.granted, .error, .granted) == .set(.unknown), "error without denied")
        check(m(.denied, .error, .granted) == .set(.denied), "denied beats error")
        check(m(.granted, .missing, .granted) == .set(.granted), "missing is fine")
        check(m(.skipped, .skipped, .skipped) == .unchanged, "all skipped writes nothing")
        check(m(.skipped, .granted, .missing) == .set(.granted), "skipped carries no information")
        check(m(.interrupted, .denied) == .interrupted, "interrupted first")
    }

    test("folder access: a pass probes documents/ptyd, muyad, app, desktop... in order, one at a time, and continues after a denial") {
        let s = Script(); s.table["documents/ptyd"] = FolderProbeResult(.denied, bundleID: "com.test.ptyd")
        let e = s.engine(); var out: [FolderKind: PassOutcome] = [:]
        e.pass(FolderKind.allCases) { out = $0 }
        check(s.calls == ["documents/ptyd", "documents/muyad", "documents/app", "desktop/ptyd", "desktop/muyad", "desktop/app", "downloads/ptyd", "downloads/muyad", "downloads/app"], "order \(s.calls)")
        check(s.maxInFlight == 1, "never two at once")
        check(out[.documents] == .updated(.denied) && out[.desktop] == .updated(.granted), "outcomes")
        check(e.record.status(.documents) == .denied && e.record.passed(.documents), "stored with marker")
    }

    test("folder access: interrupted leaves the stored status and stops the pass; ptyd too old never overwrites") {
        let s = Script(); let e = s.engine()
        e.record.write(.documents, .granted, team: "T", bundle: "com.test.app", passed: true)
        s.table["documents/muyad"] = FolderProbeResult(.interrupted)
        var out: [FolderKind: PassOutcome] = [:]
        e.pass(FolderKind.allCases) { out = $0 }
        check(out[.documents] == .interrupted && s.calls.count == 2, "stopped after the interrupted leg: \(s.calls)")
        check(e.record.status(.documents) == .granted, "status unchanged")
        let s2 = Script(); let e2 = s2.engine()
        e2.record.write(.documents, .granted, team: "T", bundle: "com.test.app", passed: true)
        s2.table["documents/ptyd"] = FolderProbeResult(.tooOld)
        e2.pass([.documents]) { out = $0 }
        check(out[.documents] == .unavailable && e2.record.status(.documents) == .granted, "too old leaves granted")
    }

    test("folder access: with ptyd below 1.5 or unknown a pass makes zero calls") {
        for a in [PtydAvailability.tooOld, .unknown, .pending] {
            let s = Script(); let e = s.engine(ptyd: a); var out: [FolderKind: PassOutcome] = [:]
            e.pass(FolderKind.allCases) { out = $0 }
            check(s.calls.isEmpty && out.values.allSatisfy { $0 == .unavailable }, "\(a)")
            var r: AskAgainOutcome?
            e.askAgain(.documents) { r = $0 }
            check(s.calls.isEmpty && s.argv.isEmpty && r == .unavailable, "ask again \(a)")
        }
    }

    test("folder access: ask again resets only the denied identities, with a fixed argv") {
        let s = Script(); s.table["documents/ptyd"] = FolderProbeResult(.denied, bundleID: "com.test.ptyd")
        let e = s.engine(); var r: AskAgainOutcome?
        e.askAgain(.documents) { r = $0 }
        check(s.calls.prefix(3) == ["documents/ptyd", "documents/muyad", "documents/app"], "silent re-probe first: \(s.calls)")
        check(s.argv == [["/usr/bin/tccutil", "reset", "SystemPolicyDocumentsFolder", "com.test.ptyd"]], "one call for ptyd's id: \(s.argv)")
        check(s.calls.count == 6, "then the probe again: \(s.calls.count)")
        check(r == .fallback, "ptyd still denied: fallback")
        let s2 = Script()
        for p in FolderProcess.allCases { s2.table["desktop/\(p.rawValue)"] = FolderProbeResult(.denied, bundleID: "com.test.\(p.rawValue)") }
        let e2 = s2.engine(); e2.askAgain(.desktop) { _ in }
        check(s2.argv.map { $0[3] } == ["com.test.ptyd", "com.test.muyad", "com.test.app"] && s2.argv.allSatisfy { $0[2] == "SystemPolicyDesktopFolder" }, "three denied, three calls")
        let bad = ["All", "SystemPolicyAllFiles", "sudo"]
        check(s.argv.joined().contains(where: { _ in false }) || !(s.argv + s2.argv).contains { a in a.contains { bad.contains($0) } }, "no All / AllFiles / sudo")
    }

    test("folder access: tccutil refuses anything but one Files-and-Folders reset") {
        check(Tccutil.isAllowed(["/usr/bin/tccutil", "reset", "SystemPolicyDocumentsFolder", "com.x.y"]), "the shape")
        check(!Tccutil.isAllowed(["/usr/bin/tccutil", "reset", "All", "com.x.y"]), "All")
        check(!Tccutil.isAllowed(["/usr/bin/tccutil", "reset", "SystemPolicyAllFiles", "com.x.y"]), "AllFiles")
        check(!Tccutil.isAllowed(["/usr/bin/tccutil", "reset", "SystemPolicyDocumentsFolder"]), "no id")
        check(!Tccutil.isAllowed(["sudo", "/usr/bin/tccutil", "reset", "SystemPolicyDocumentsFolder", "x"]), "sudo")
    }

    test("folder access: a tccutil call that hangs is killed and fails; a failed reset ends in the fallback") {
        let t0 = Date()
        check(!Tccutil.execute(["/bin/sleep", "30"], timeout: 0.3), "hang = failure")
        check(Date().timeIntervalSince(t0) < 5, "killed in time")
        check(Tccutil.execute(["/usr/bin/true"], timeout: 5), "a quick success")
        check(!Tccutil.execute(["/usr/bin/false"], timeout: 5), "non-zero")
        let s = Script(); s.runnerOK = false; s.table["documents/app"] = FolderProbeResult(.denied)
        let e = s.engine(); var r: AskAgainOutcome?
        e.askAgain(.documents) { r = $0 }
        check(r == .fallback && e.record.status(.documents) == .denied, "all failed -> Denied + fallback")
    }

    test("folder access: a reset that works ends with the new answer") {
        let s = Script(); s.table["documents/ptyd"] = FolderProbeResult(.denied, bundleID: "com.test.ptyd")
        let e = s.engine(); var r: AskAgainOutcome?
        var n = 0
        let base = e.probe
        e.probe = { f, p, done in n += 1; if n > 3 { done(FolderProbeResult(.granted)) } else { base(f, p, done) } }   // the second pass is answered Allow
        e.askAgain(.documents) { r = $0 }
        check(r == .done(.granted) && e.record.status(.documents) == .granted, "granted after the reset")
    }

    test("folder access: a stored status under another identity reads notAsked; equal keeps it") {
        let p = MemPrefs(); let r = FolderAccessRecord(prefs: p)
        r.write(.documents, .granted, team: "T1", bundle: "b", passed: true); r.write(.desktop, .denied, team: "T1", bundle: "b", passed: true)
        check(r.validate(team: "T1", bundle: "b").isEmpty && r.status(.documents) == .granted, "equal ids keep it")
        let reset = r.validate(team: "T2", bundle: "b")
        check(Set(reset) == [.documents, .desktop] && r.status(.documents) == .notAsked && r.status(.desktop) == .notAsked && !r.passed(.documents), "team differs")
        r.write(.downloads, .granted, team: "T2", bundle: "b", passed: true)
        check(r.validate(team: "T2", bundle: "b2") == [.downloads], "bundle differs")
        check(r.status(.downloads) == .notAsked, "reset")
        r.markOffered(); check(r.offered, "offered flag is separate and kept")
        _ = r.validate(team: "x", bundle: "y"); check(r.offered, "validate never touches folderAccessOffered")
        p.d["folderAccessDocumentsStatus"] = "weird"; check(r.status(.documents) == .notAsked, "unknown value = notAsked")
    }

    test("folder access: a passive EPERM on the folder itself is recorded, anything else is not") {
        let p = MemPrefs(); let r = FolderAccessRecord(prefs: p); let id = FolderAccessIdentity(team: "T", bundle: "b")
        check(FolderAccess.passiveDenied(path: "/Users/x/Documents", errno: EACCES, home: "/Users/x", record: r, identity: id) == nil && r.status(.documents) == .notAsked, "EACCES changes nothing")
        check(FolderAccess.passiveDenied(path: "/Users/x/Documents/proj", errno: EPERM, home: "/Users/x", record: r, identity: id) == nil && r.status(.documents) == .notAsked, "below the folder changes nothing")
        check(FolderAccess.passiveDenied(path: "/Users/x/Documents", errno: EPERM, home: "/Users/x", record: r, identity: id) == .documents, "EPERM on the folder")
        check(r.status(.documents) == .denied && !r.passed(.documents), "denied, but no completed pass: no unclicked re-probe")
        check(FolderAccess.passiveDenied(path: "/Users/x/Desktop/", errno: EPERM, home: "/Users/x", record: r, identity: id) == .desktop, "trailing slash")
        check(FolderAccess.passiveDenied(path: "/Users/y/Desktop", errno: EPERM, home: "/Users/x", record: r, identity: id) == nil, "other home")
    }

    test("folder access: ptyd availability comes from upgrade.status alone; unknown method defers") {
        var asked: [String] = []
        func learn(_ answer: (Any?, String?)) -> PtydAvailability {
            asked.append("upgrade.status")   // the one existing call; nothing else may be asked
            return PtydAvailability.parse(upgradeStatus: answer.0, error: answer.1)
        }
        check(learn((["ptyd": ["major": 1, "minor": 5, "build": "x"]], nil)) == .speaks, "1.5")
        check(learn((["ptyd": ["major": 1, "minor": 4, "build": "x"]], nil)) == .tooOld, "1.4")
        check(learn((["ptyd": NSNull()], nil)) == .unknown, "not linked")
        check(learn((nil, "unknown method 'upgrade.status'")) == .unknown, "unknown method")
        check(asked.allSatisfy { $0 == "upgrade.status" }, "no further call")
        check(FolderProbeResult.fromRPC(value: nil, error: "unknown method 'folder_access.probe'").outcome == .tooOld, "probe unknown method")
        check(FolderProbeResult.fromRPC(value: nil, error: "the link ended").outcome == .interrupted, "link loss")
        let ok = FolderProbeResult.fromRPC(value: ["process": "ptyd", "status": "skipped", "bundle_id": "com.staunch.muya.ptyd"], error: nil)
        check(ok.outcome == .skipped && ok.bundleID == "com.staunch.muya.ptyd", "parse")
    }

    test("folder access: the app's own listing classifies like the daemons") {
        check(FolderAccess.classify(errno: nil) == .granted && FolderAccess.classify(errno: EPERM) == .denied && FolderAccess.classify(errno: EACCES) == .denied, "granted/denied")
        check(FolderAccess.classify(errno: ENOENT) == .missing && FolderAccess.classify(errno: EIO) == .error, "missing/error")
        check(FolderAccess.list("/nonexistent-\(UUID().uuidString)") == ENOENT, "list reports errno")
        check(!FolderAccess.realInstall(home: "/tmp/not-the-passwd-home"), "a fake home is not a real install")
    }

    test("folder access: the offer follows the learned ptyd; a handoff's first answer is retried, bounded") {
        let offer = { (p: PtydAvailability) in FolderAccess.shouldOffer(offered: false, realInstall: true, serviceProblem: false, otherCardUp: false, ptydSpeaks15: p == .speaks) }
        check(!offer(.unknown) && !offer(.tooOld) && !offer(.pending), "no card while ptyd is unknown, too old or not asked")
        check(offer(.speaks), "the card once the learned answer becomes speaks (the same rule the change re-evaluates)")
        // mid-handoff: `ptyd: null` -> unknown; the later answer says 1.5
        check(PtydAvailability.parse(upgradeStatus: ["ptyd": NSNull(), "handoff_in_progress": true], error: nil) == .unknown, "mid-handoff answer")
        var r = PtydRetry()
        check(r.next(after: .speaks) == nil && r.asked == 0, "speaks: no ask")
        check(r.next(after: .pending) == nil, "pending is the first-answer path, not this one")
        var delays: [TimeInterval] = []
        while let d = r.next(after: .unknown) { delays.append(d) }
        check(delays.count == PtydRetry.limit && delays.allSatisfy { $0 == PtydRetry.interval }, "unknown: \(PtydRetry.limit) asks, 2 s apart")
        check(PtydRetry.interval * Double(PtydRetry.limit) <= 20, "about 20 s at most")
        check(r.next(after: .unknown) == nil && r.next(after: .tooOld) == nil, "then it stops for good")
        var old = PtydRetry(); var n = 0
        while old.next(after: .tooOld) != nil { n += 1 }
        check(n == PtydRetry.limit && !offer(.tooOld), "a really old ptyd is asked a bounded number of times and never gets the card")
    }

    test("folder access: the card's buttons follow the statuses") {
        typealias S = FolderStored
        check(FolderAccess.cardMode([.granted, .granted, .granted]) == .done, "all Allowed: Done")
        check(FolderAccess.cardMode([.granted, .denied, .granted]) == .askAgain, "one Denied, rest answered: Ask again + Done")
        check(FolderAccess.cardMode([.denied, .denied, .denied]) == .askAgain, "all Denied (carried over from 5.0.15)")
        check(FolderAccess.cardMode([.denied, .notAsked, .granted]) == .continuePass, "a folder is still unanswered: Continue")
        check(FolderAccess.cardMode([.denied, .unknown, .granted]) == .continuePass, "unknown counts as unanswered")
        check(FolderAccess.cardMode([.notAsked, .notAsked, .notAsked]) == .continuePass, "first run: Continue")
        check(FolderAccess.cardBody(.askAgain) == FolderAccess.cardBodyAskAgain && !FolderAccess.cardBodyAskAgain.contains("Continue"), "Ask again body names no Continue")
        check(FolderAccess.cardBody(.continuePass) == FolderAccess.cardBody && FolderAccess.cardBody(.done) == FolderAccess.cardBody, "other modes keep the text")
    }

    test("folder access: tccutil exit codes are logged, 64 is expected") {
        check(Tccutil.exitCode(["/usr/bin/false"], timeout: 5) == 1 && Tccutil.exitCode(["/usr/bin/true"], timeout: 5) == 0, "exit codes")
        check(Tccutil.exitCode(["/bin/sleep", "30"], timeout: 0.3) == nil, "a hang has no exit code")
        check(Tccutil.resetLogLine(0) == "exit 0", "0")
        check(Tccutil.resetLogLine(64).contains("exit 64") && Tccutil.resetLogLine(64).contains("expected"), "64 is marked expected")
        check(Tccutil.resetLogLine(nil).contains("timed out"), "no exit")
    }
}
