// Unit tests of Sources/Logic/ServiceIdentity.swift: is the running background service this copy's?

import Foundation

func runServiceIdentityTests() {
    let t0 = Date(timeIntervalSince1970: 1_000_000)
    test("service identity: the same program is current, another path is another copy, a newer file is a replaced service") {
        check(ServiceIdentity.verdict(running: "/Applications/Muya.app/Contents/MacOS/muyad", startedAt: t0, expected: "/Applications/Muya.app/Contents/MacOS/muyad", expectedModified: t0 - 60) == .current, "same path, file older than the process")
        check(ServiceIdentity.verdict(running: "/x/.Trash/Muya Native.app/Contents/MacOS/muyad", startedAt: t0, expected: "/Applications/Muya.app/Contents/MacOS/muyad", expectedModified: t0) == .otherCopy(running: "/x/.Trash/Muya Native.app/Contents/MacOS/muyad"), "the old copy in the Trash")
        check(ServiceIdentity.verdict(running: "/A/muyad", startedAt: t0, expected: "/A/muyad", expectedModified: t0 + 3600) == .replaced(path: "/A/muyad"), "updated in place, service not restarted")
        check(ServiceIdentity.verdict(running: "/A/muyad", startedAt: t0, expected: "/A/muyad", expectedModified: t0 + 1) == .current, "2 s tolerance")
    }
    test("service identity: nothing to compare means unknown, never a false alarm") {
        check(ServiceIdentity.verdict(running: nil, startedAt: nil, expected: "/A/muyad", expectedModified: nil) == .unknown && ServiceIdentity.verdict(running: "/A/muyad", startedAt: nil, expected: nil, expectedModified: nil) == .unknown && ServiceIdentity.verdict(running: "", startedAt: nil, expected: "/A", expectedModified: nil) == .unknown, "missing sides")
        check(ServiceIdentity.verdict(pid: getpid(), expected: nil) == .unknown && ServiceIdentity.verdict(pid: getpid(), expected: "/no/such/muyad") == .unknown, "no bundled program")
        check(ServiceIdentity.bundled("muyad", bundleURL: URL(fileURLWithPath: "/tmp/build/MuyaNative")) == nil && ServiceIdentity.bundled("muyad", bundleURL: URL(fileURLWithPath: "/Applications/Muya.app")) == "/Applications/Muya.app/Contents/MacOS/muyad", "only a .app bundle has services inside")
    }
    test("service identity: symlinks do not make a copy look foreign; this very process is judged by its own path") {
        let d = NSTemporaryDirectory() + "svc-id-\(getpid())"
        try? FileManager.default.createDirectory(atPath: d + "/real", withIntermediateDirectories: true)
        FileManager.default.createFile(atPath: d + "/real/muyad", contents: Data())
        try? FileManager.default.createSymbolicLink(atPath: d + "/link", withDestinationPath: d + "/real")
        check(ServiceIdentity.verdict(running: d + "/real/muyad", startedAt: nil, expected: d + "/link/muyad", expectedModified: nil) == .current, "link and target are the same program")
        defer { try? FileManager.default.removeItem(atPath: d) }
        let me = ServiceIdentity.programPath(of: getpid())
        // (start time is not compared here: build.sh exec()s this test, so the process "started" when the script did)
        check(me != nil && ServiceIdentity.verdict(running: me, startedAt: nil, expected: me, expectedModified: nil) == .current, "own pid's path is its own path: \(me ?? "nil")")
        check(ServiceIdentity.parentPID(of: getpid()) != nil && ServiceIdentity.startTime(of: getpid()) != nil, "parent and start time are readable")
    }
    test("service identity: the worse verdict wins, and the stale-service dialog names the other copy and the sessions") {
        check(ServiceIdentity.worst(.current, .otherCopy(running: "/x")) == .otherCopy(running: "/x") && ServiceIdentity.worst(.replaced(path: "/y"), .otherCopy(running: "/x")) == .otherCopy(running: "/x") && ServiceIdentity.worst(.unknown, .current) == .current, "ranking")
        let s = StaleService(verdict: .otherCopy(running: "/Users/u/.Trash/Muya Native.app/Contents/MacOS/muyad"), program: "muyad", sessions: [])
        let body = ServiceCopy.staleBody(s, kept: 2, home: "/Users/u")
        check(body.contains("~/.Trash/Muya Native.app") && body.contains("another copy") && body.contains("ends the 2 running sessions") && body.contains("“Later” keeps everything"), body)
        check(ServiceCopy.staleBody(s, kept: 0, home: "/Users/u").contains("nothing is lost"), "no sessions")
    }
    test("stale-service dialog: the text says what the button does, per path (keeps on 1.4 and 1.3 muyad, ends when it must replace)") {
        var s = StaleService(verdict: .otherCopy(running: "/Users/u/.Trash/Muya Native.app/Contents/MacOS/muyad"), program: "muyad", sessions: [])
        let live = LiveSession(id: 1, pid: 10, cwd: "/Users/u")
        s.sessions = [live, LiveSession(id: 2, pid: 11, cwd: "/Users/u")]
        s.daemonMinor = 4
        let keep = ServiceCopy.staleBody(s, kept: 2, home: "/Users/u")
        check(keep.contains("Restarting keeps your 2 running sessions.") && !keep.contains("ends the") && keep.contains("“Later” keeps everything"), keep)
        s.sessions = [live]
        check(ServiceCopy.staleBody(s, kept: 1, home: "/Users/u").contains("Restarting keeps your 1 running session."), "singular")
        s.sessions = [live, live]; s.daemonMinor = 3
        check(ServiceCopy.staleBody(s, kept: 2, home: "/Users/u").contains("Restarting keeps your 2 running sessions."), "1.3 muyad: no Upgrade is sent, the sessions stay in ptyd")
        s.daemonMinor = nil
        check(ServiceCopy.staleBody(s, kept: 2, home: "/Users/u").contains("ends the 2 running sessions"), "unknown minor: the conservative text")
        s.daemonMinor = 4; s.replaceRequired = true
        check(ServiceCopy.staleBody(s, kept: 2, home: "/Users/u").contains("ends the 2 running sessions") && ServiceCopy.ptydReplaceBody(kept: 2).contains("ends the 2 running sessions"), "replace-required: the sessions end")
        s.replaceRequired = false; s.skewActive = true
        check(ServiceCopy.staleBody(s, kept: 2, home: "/Users/u").contains("ends the 2 running sessions"), "a version-skew restart takes the legacy path: it ends the sessions")
        s.skewActive = false; s.program = "muya-ptyd"
        check(ServiceCopy.staleBody(s, kept: 2, home: "/Users/u").contains("ends the 2 running sessions"), "a ptyd restart is never the keep path")
    }
}

func runServiceTakeoverTests() {
    test("service takeover: same path and release is used; another path or release is taken over once; a failed takeover asks") {
        check(ServiceTakeover.decide(verdict: .current, takeoverTried: false) == .use && ServiceTakeover.decide(verdict: .unknown, takeoverTried: false) == .use, "same path, same version")
        check(ServiceTakeover.decide(verdict: .otherCopy(running: "/Applications/Muya Native.app/Contents/MacOS/muyad"), takeoverTried: false) == .takeover, "other path")
        check(ServiceTakeover.decide(verdict: .differentBuild(daemon: "4.1.24", app: "5.0.1"), takeoverTried: false) == .takeover, "other version")
        check(ServiceTakeover.decide(verdict: .replaced(path: "/A/muyad"), takeoverTried: false) == .takeover, "replaced in place")
        check(ServiceTakeover.decide(verdict: .otherCopy(running: "/x"), takeoverTried: true) == .dialog && ServiceTakeover.decide(verdict: .differentBuild(daemon: nil, app: "5.0.1"), takeoverTried: true) == .dialog, "takeover failed: dialog, no loop")
        check(ServiceTakeover.decide(verdict: .otherCopy(running: "/x"), takeoverTried: false, autoEnabled: false) == .dialog, "automatic takeover off")
        check(ServiceTakeover.productOf(serverBuild: "0.1.0+4.1.24") == "4.1.24" && ServiceTakeover.productOf(serverBuild: "0.1.0") == nil, "product of the hello build")
        check(ServiceTakeover.bundlePath(ofProgram: "/Applications/Muya Native.app/Contents/MacOS/muyad") == "/Applications/Muya Native.app", "bundle of a program")
    }
    test("a copy that manages no service never sends the user to Login Items and never repairs anything") {
        // The text the installed app shows when macOS will not start its service names Muya's Login Items switch.
        // A dev build, a fake HOME or a hand-started daemon has no service of its own, so it must never show that text:
        // the user would go and change the INSTALLED Muya's setting over a copy that was never going to have one.
        let installed = ServiceCopy.cannotStart(detail: nil, jobLoaded: true)
        check(installed.contains("Allow in the Background"), "the installed app still explains the Login Items switch")
        check(!ServiceCopy.noServiceHere.contains("Allow in the Background"), "an unmanaged copy does not mention Login Items")
        check(!ServiceCopy.noServiceHere.contains("Retry"), "and does not ask for a Retry that cannot help")
        check(!ServiceTakeover.isManagedInstall(realHome: false, appBundle: true, testSaysSo: false), "a fake HOME manages nothing")
    }

    test("service takeover: only a real installed app takes over; a dev build, a fake HOME or a plain env var does not") {
        check(ServiceTakeover.isManagedInstall(realHome: true, appBundle: true, testSaysSo: false), "release install on the real home: protected")
        check(!ServiceTakeover.isManagedInstall(realHome: false, appBundle: true, testSaysSo: false), "fake HOME: no takeover")
        check(!ServiceTakeover.isManagedInstall(realHome: true, appBundle: false, testSaysSo: false), "bare dev binary: no takeover")
        check(ServiceTakeover.isManagedInstall(realHome: false, appBundle: true, testSaysSo: true), "a test that says what this copy is")
        // a release install: a daemon from another path or release is still taken over, and a failed takeover still asks
        check(ServiceTakeover.decide(verdict: .otherCopy(running: "/Users/u/Desktop/Muya.app/Contents/MacOS/muyad"), takeoverTried: false) == .takeover, "release: other bundle")
        check(ServiceTakeover.decide(verdict: .differentBuild(daemon: "4.1.24", app: "5.0.2"), takeoverTried: false) == .takeover, "release: other version")
    }
    test("service takeover: a job of the same bundle id but another path is foreign; the message names both copies and versions") {
        let ours = "com.staunch.muya"
        let parents: [String: String?] = ["com.staunch.muya.muyad": .some(ours), "com.staunch.muya.ptyd": .some(ours)]
        let progs = ["com.staunch.muya.muyad": "/Applications/Muya Native.app/Contents/MacOS/muyad", "com.staunch.muya.ptyd": "/Users/u/Desktop/Muya.app/Contents/MacOS/muya-ptyd"]
        let f = LegacyJobs.foreignServiceLabels(parents: parents, ourBundleID: ours, programs: progs, ourBundlePath: "/Users/u/Desktop/Muya.app")
        check(f == ["com.staunch.muya.muyad"], "only the muyad of the other copy: \(f)")
        check(LegacyJobs.foreignServiceLabels(parents: parents, ourBundleID: ours).isEmpty, "without paths the old rule holds")
        check(LaunchctlPrint.program("  program = /A/Muya.app/Contents/MacOS/muyad\n") == "/A/Muya.app/Contents/MacOS/muyad", "launchctl program line")
        let s = StaleService(verdict: .otherCopy(running: "/Applications/Muya Native.app/Contents/MacOS/muyad"), program: "muyad", sessions: [], appPath: "/Users/u/Desktop/Muya.app", appVersion: "5.0.1", daemonVersion: "4.1.24", takeoverFailure: "denied")
        let b = ServiceCopy.staleBody(s, kept: 0, home: "/Users/u")
        check(b.contains("~/Desktop/Muya.app (5.0.1)") && b.contains("/Applications/Muya Native.app (4.1.24)") && b.contains("could not (denied)"), b)
    }
}

func runServiceRecoveryTests() {
    test("service identity: the daemon's announced release decides when the path cannot") {
        check(ServiceIdentity.buildVerdict(serverBuild: "0.1.0+4.1.24", product: "4.1.24") == .current, "same release")
        check(ServiceIdentity.buildVerdict(serverBuild: "0.1.0+4.1.23", product: "4.1.24") == .differentBuild(daemon: "4.1.23", app: "4.1.24"), "older release")
        check(ServiceIdentity.buildVerdict(serverBuild: "0.1.0", product: "4.1.24") == .differentBuild(daemon: nil, app: "4.1.24"), "daemon without a stamp predates it")
        check(ServiceIdentity.buildVerdict(serverBuild: "0.1.0", product: nil) == .unknown && ServiceIdentity.buildVerdict(serverBuild: "0.1.0", product: "0.0.1") == .unknown, "dev build: nothing to compare")
        check(ServiceIdentity.worst(.differentBuild(daemon: nil, app: "1"), .replaced(path: "/x")) == .differentBuild(daemon: nil, app: "1") && ServiceIdentity.worst(.otherCopy(running: "/x"), .differentBuild(daemon: nil, app: "1")) == .otherCopy(running: "/x"), "ranking")
        let s = StaleService(verdict: .differentBuild(daemon: nil, app: "4.1.24"), program: "muyad", sessions: [])
        let body = ServiceCopy.staleBody(s, kept: 0, home: "/Users/u")
        check(body.contains("older release") && body.contains("4.1.24") && body.contains("nothing is lost"), body)
    }
    test("service recovery: wait for launchd, then start this copy's agents, then say what is wrong") {
        typealias R = ServiceRecovery
        check(R.plan(isSocketError: true, approvalPending: false, jobLoaded: true, failures: 3, attempts: 0, detail: nil) == .wait, "job listed: give launchd its grace")
        check(R.plan(isSocketError: true, approvalPending: false, jobLoaded: true, failures: 4, attempts: 0, detail: nil) == .restart, "listed but silent for 4 tries")
        check(R.plan(isSocketError: true, approvalPending: false, jobLoaded: false, failures: 2, attempts: 0, detail: nil) == .restart, "job gone: no point waiting")
        check(R.plan(isSocketError: true, approvalPending: false, jobLoaded: nil, failures: 1, attempts: 0, detail: nil) == .wait, "first miss never acts")
        check(R.plan(isSocketError: true, approvalPending: true, jobLoaded: false, failures: 99, attempts: 0, detail: nil) == .wait, "the approval card owns that case")
        check(R.plan(isSocketError: false, approvalPending: false, jobLoaded: false, failures: 99, attempts: 0, detail: nil) == .wait, "a handshake error is not a dead service")
        check(R.plan(isSocketError: true, approvalPending: false, jobLoaded: false, failures: 7, attempts: 1, detail: nil) == .wait, "after an attempt macOS gets time")
        check(R.plan(isSocketError: true, approvalPending: false, jobLoaded: false, failures: 8, attempts: 1, detail: nil) == .restart, "one more try")
        if case let .giveUp(m) = R.plan(isSocketError: true, approvalPending: false, jobLoaded: false, failures: 8, attempts: 2, detail: "Operation not permitted") {
            check(m.contains("Login Items") && m.contains("Retry") && m.contains("Operation not permitted") && !m.contains("connection closed"), m)
        } else { check(false, "gives up after two attempts") }
        check(ServiceCopy.notConnected(status: nil).contains("Retry") && ServiceCopy.notConnected(status: "Starting the background service…").hasSuffix("Press Retry in a moment."), "page text")
        check(ClientError.notConnected("x").description == "x", "the error says the text, not \"connection closed\"")
    }
    test("service recovery: only a socket nobody listens on is stale, and only that is removed") {
        let d = NSTemporaryDirectory() + "svc-rec-\(getpid())"
        try? FileManager.default.createDirectory(atPath: d, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: d) }
        func bindSocket(_ path: String) -> Int32 {
            let fd = socket(AF_UNIX, SOCK_STREAM, 0)
            var a = sockaddr_un(); a.sun_family = sa_family_t(AF_UNIX)
            let b = Array(path.utf8CString)
            withUnsafeMutableBytes(of: &a.sun_path) { raw in for (i, c) in b.enumerated() { raw[i] = UInt8(bitPattern: c) } }
            _ = withUnsafePointer(to: &a) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
            return fd
        }
        let live = d + "/live.sock", dead = d + "/dead.sock", plain = d + "/file"
        let lfd = bindSocket(live); listen(lfd, 4)
        let dfd = bindSocket(dead); close(dfd)   // the file stays, nothing listens: what a booted-out job leaves behind
        FileManager.default.createFile(atPath: plain, contents: Data())
        check(StaleSocket.state(live) == .alive && StaleSocket.state(dead) == .stale && StaleSocket.state(d + "/none") == .missing && StaleSocket.state(plain) == .missing, "states")
        check(!StaleSocket.sweep(live) && FileManager.default.fileExists(atPath: live), "a live socket is never removed")
        check(StaleSocket.sweep(dead) && !FileManager.default.fileExists(atPath: dead), "the dead one is removed")
        check(!StaleSocket.sweep(plain) && FileManager.default.fileExists(atPath: plain), "a plain file is left alone")
        check(ServiceRecovery.deadAgents(muyadSocket: live, ptydSocket: d + "/gone.sock") == ["com.staunch.muya.ptyd.plist"], "only the dead agent is registered again")
        close(lfd)
    }
}

func runBundleCopiesTests() {
    test("duplicate bundles: re-register when the job cannot spawn or macOS points at the other copy; ask when that did not hold") {
        let me = "/Applications/Muya.app", old = "/Users/u/proj/target/release/bundle/macos/Muya.app"
        check(BundleCopies.decide(selfPath: me, copies: [me], resolved: me, spawnFailed: false, servicesDown: true, fixTried: false) == .ok, "one copy, healthy")
        check(BundleCopies.decide(selfPath: me, copies: [me, old], resolved: me, spawnFailed: false, servicesDown: true, fixTried: false) == .ok, "two copies but macOS picks this one")
        check(BundleCopies.decide(selfPath: me, copies: [me, old], resolved: old, spawnFailed: false, servicesDown: false, fixTried: false) == .ok, "services run: never touched")
        check(BundleCopies.decide(selfPath: me, copies: [me, old], resolved: old, spawnFailed: false, servicesDown: true, fixTried: false) == .reregister, "duplicate bundle id, down: re-register")
        check(BundleCopies.decide(selfPath: me, copies: [me, old], resolved: old, spawnFailed: true, servicesDown: true, fixTried: false) == .reregister, "spawn failed: re-register")
        check(BundleCopies.decide(selfPath: me, copies: [me], resolved: nil, spawnFailed: true, servicesDown: true, fixTried: false) == .reregister, "moved app, BTM keeps the old path: re-register")
        check(BundleCopies.decide(selfPath: me, copies: [me, old], resolved: old, spawnFailed: true, servicesDown: true, fixTried: true) == .dialog, "fix tried: dialog, no loop")
        check(BundleCopies.spawnFailed(launchctlPrint: "\tlast exit code = 78: EX_CONFIG\n\tjob state = spawn failed\n") && !BundleCopies.spawnFailed(launchctlPrint: "\tstate = running\n\tlast exit code = (never exited)\n"), "launchctl print")
        check(BundleCopies.parseMdfind("/Applications/Muya.app\n/x/y/Muya.app\nnoise\n") == ["/Applications/Muya.app", "/x/y/Muya.app"], "mdfind lines")
    }
    test("duplicate bundles: after Later / Escape the dialog is not offered again in this launch, the status line still says why") {
        let me = "/Applications/Muya.app", old = "/x/Muya.app"
        let d = BundleCopies.decide(selfPath: me, copies: [me, old], resolved: old, spawnFailed: true, servicesDown: true, fixTried: true)
        check(d == .dialog && BundleCopies.offer(dismissed: false) == .dialog, "first time: the dialog")
        check(d == .dialog && BundleCopies.offer(dismissed: true) == .statusOnly, "dismissed: status line only, no dialog")
        check(ServiceCopy.bundlesStatus.contains("more than one copy of Muya"), "the status line names the problem")
    }
    test("duplicate bundles: the dialog lists every copy with path and version, names the one in use, and offers the one fix") {
        let r = BundleReport(copies: [BundleCopy(path: "/Applications/Muya.app", version: "5.0.2", isSelf: true, resolved: false), BundleCopy(path: "/Users/u/proj/Muya.app", version: "4.1.24", isSelf: false, resolved: true)], spawnFailed: true, failure: "still failing")
        let b = BundleCopies.dialogBody(r, home: "/Users/u")
        check(b.contains("/Applications/Muya.app (5.0.2) — this copy") && b.contains("~/proj/Muya.app (4.1.24) — macOS uses it for the service") && b.contains("could not (still failing)") && b.contains("Use this copy's service"), b)
    }
}

func runTakeoverPolicyTests() {
    let other = ServiceIdentity.Verdict.otherCopy(running: "/Users/u/.Trash/Muya.app/Contents/MacOS/muya-ptyd")
    test("AC13: a ptyd of another copy with live sessions is kept; muyad of another copy is taken over; an idle ptyd is taken over") {
        check(ServiceTakeover.decide(verdict: other, takeoverTried: false, program: "muya-ptyd", liveSessions: 2) == .keep, "ptyd + otherCopy + sessions -> keep")
        check(ServiceTakeover.decide(verdict: other, takeoverTried: true, program: "muya-ptyd", liveSessions: 1) == .keep, "...also after a muyad takeover: never the dialog")
        check(ServiceTakeover.decide(verdict: other, takeoverTried: false, autoEnabled: false, program: "muya-ptyd", liveSessions: 1) == .keep, "...also with the automatic takeover off")
        check(ServiceTakeover.decide(verdict: .otherCopy(running: "/x/muyad"), takeoverTried: false, program: "muyad", liveSessions: 3) == .takeover, "muyad + otherCopy -> takeover, sessions or not")
        check(ServiceTakeover.decide(verdict: other, takeoverTried: false, program: "muya-ptyd", liveSessions: 0) == .takeover, "ptyd + zero sessions -> takeover")
        check(ServiceTakeover.decide(verdict: .replaced(path: "/A/muya-ptyd"), takeoverTried: false, program: "muya-ptyd", liveSessions: 1) == .keep, "replaced in place, sessions: keep")
    }
    test("D28: the input hold ends only for a different instance, linked to ptyd, listing every held session") {
        func st(_ inst: String?, linked: Bool?, ids: [Int]) -> [String: Any] {
            var d: [String: Any] = ["sessions": ids.map { ["id": $0] }]
            if let inst { d["instance"] = inst }
            if let linked { d["ptyd_linked"] = linked }
            return d
        }
        check(InputRelease.decide(oldInstance: "a", status: st("b", linked: true, ids: [1, 2]), held: [1, 2]), "new instance, linked, all listed")
        check(!InputRelease.decide(oldInstance: "a", status: st("a", linked: true, ids: [1, 2]), held: [1]), "the old muyad still answering")
        check(!InputRelease.decide(oldInstance: "a", status: st("b", linked: false, ids: [1]), held: [1]), "not linked to ptyd")
        check(!InputRelease.decide(oldInstance: "a", status: st("b", linked: nil, ids: [1]), held: [1]), "link unknown")
        check(!InputRelease.decide(oldInstance: "a", status: st("b", linked: true, ids: [1]), held: [1, 3]), "a held session is not listed yet")
        check(!InputRelease.decide(oldInstance: "a", status: st(nil, linked: true, ids: [1]), held: [1]), "no identity counts as the old one")
        check(!InputRelease.decide(oldInstance: nil, status: nil, held: []), "no answer")
        check(InputRelease.decide(oldInstance: nil, status: st("b", linked: true, ids: []), held: []), "a 1.3 predecessor: any reported instance is new")
    }
    test("AC53: ptyd_replace_required asks through the dialog, never takes over") {
        for v in [ServiceIdentity.Verdict.current, .unknown, other, .replaced(path: "/A/muya-ptyd")] {
            for n in [0, 2] {
                let d = ServiceTakeover.decide(verdict: v, takeoverTried: false, program: "muya-ptyd", liveSessions: n, ptydReplaceRequired: true)
                check(d == .dialog, "\(v) sessions=\(n): \(d)")
            }
        }
        check(ServiceTakeover.plan(program: "muya-ptyd", daemonMinor: 4, liveSessions: 2, forcePtyd: true) == .fullRestart, "its button is the explicit restart")
        check(ServiceCopy.ptydReplaceBody(kept: 2).contains("ends the 2 running sessions") && ServiceCopy.ptydReplaceBody(kept: 2).contains("“Later” keeps everything"), "the dialog says what Restart ends and that Later keeps them")
    }
    test("takeover plan: muyad alone, by protocol minor; a busy ptyd is never part of it") {
        check(ServiceTakeover.plan(program: "muyad", daemonMinor: 4, liveSessions: 3) == .liveMuyad, "1.4: upgrade.begin + muyad only")
        check(ServiceTakeover.plan(program: "muyad", daemonMinor: 3, liveSessions: 3) == .muyadOnlyNoUpgrade, "1.3: no Upgrade, muyad only")
        check(ServiceTakeover.plan(program: "muyad", daemonMinor: 0, liveSessions: 0) == .muyadOnlyNoUpgrade, "older: the same")
        check(ServiceTakeover.plan(program: "muya-ptyd", daemonMinor: 4, liveSessions: 0) == .requestPtydReplace, "idle ptyd, 1.4: muyad replaces it")
        check(ServiceTakeover.plan(program: "muya-ptyd", daemonMinor: 3, liveSessions: 0) == .fullRestart, "idle ptyd, 1.3: the old restart ends nothing")
        check(ServiceTakeover.plan(program: "muya-ptyd", daemonMinor: 4, liveSessions: 1) == .nothing, "busy ptyd: nothing")
    }
    test("re-registration never touches a ptyd that may hold sessions (bootout included)") {
        let m = ServiceTakeover.muyadPlist, p = ServiceTakeover.ptydPlist
        check(ServiceTakeover.agentsToReregister(requested: [m], ptydBusy: true) == [m], "muyad only")
        check(ServiceTakeover.agentsToReregister(requested: nil, ptydBusy: true) == [m], "'all' drops the busy ptyd")
        check(ServiceTakeover.agentsToReregister(requested: [p], ptydBusy: true).isEmpty, "a busy ptyd is never re-registered")
        check(ServiceTakeover.agentsToReregister(requested: [p], ptydBusy: false) == [p] && ServiceTakeover.agentsToReregister(requested: nil, ptydBusy: false) == [m, p], "idle / dead ptyd: allowed")
        check(ServiceTakeover.agentsToReregister(requested: ["x.plist"], ptydBusy: false).isEmpty, "unknown plists are ignored")
        check(ServiceTakeover.bootoutLabels(foreign: ["com.staunch.muya.muyad", "com.staunch.muya.ptyd"], ptydBusy: true) == ["com.staunch.muya.muyad"], "no bootout of a busy ptyd label")
        check(ServiceTakeover.bootoutLabels(foreign: ["com.staunch.muya.ptyd"], ptydBusy: false) == ["com.staunch.muya.ptyd"], "an idle foreign ptyd may go")
        check(ServiceTakeover.ptydMayHoldSessions(ptydAlive: true, muyadConnected: false, liveSessions: 0), "muyad down: a live ptyd counts as busy")
        check(ServiceTakeover.ptydMayHoldSessions(ptydAlive: true, muyadConnected: true, liveSessions: 1) && !ServiceTakeover.ptydMayHoldSessions(ptydAlive: true, muyadConnected: true, liveSessions: 0), "connected: the live count decides")
        check(!ServiceTakeover.ptydMayHoldSessions(ptydAlive: false, muyadConnected: false, liveSessions: 4), "a dead ptyd holds nothing")
    }
    test("1.3 path: only the same socket peer is signalled") {
        let t = Date(timeIntervalSince1970: 5)
        check(ServiceTakeover.shouldSignal(peer: 400, startedBefore: t, startedNow: t), "same process")
        check(!ServiceTakeover.shouldSignal(peer: 400, startedBefore: t, startedNow: t + 1), "pid reused by another process")
        check(!ServiceTakeover.shouldSignal(peer: 400, startedBefore: t, startedNow: nil), "gone")
        check(!ServiceTakeover.shouldSignal(peer: nil, startedBefore: t, startedNow: t) && !ServiceTakeover.shouldSignal(peer: 1, startedBefore: t, startedNow: t), "no peer / launchd")
    }
    test("upgrade.status: the 1.4 handoff fields, and their absence from an older muyad") {
        let s = HandoffStatus.parse(["ptyd_linked": false, "ptyd_deferred": true, "ptyd_deferred_reason": "legacy", "ptyd_replace_required": false, "handoff_in_progress": "handoff", "last_handoff_refused": NSNull()])
        check(s == HandoffStatus(linked: false, deferred: true, deferredReason: "legacy", inProgress: "handoff"), "\(String(describing: s))")
        check(s?.linkBusy == true, "a handoff in progress is not 'not approved'")
        check(HandoffStatus.parse(["ptyd_linked": true]) == HandoffStatus(linked: true), "older muyad: defaults")
        check(HandoffStatus.parse("x") == nil, "garbage")
        for r in ["legacy", "handoff_failed", "writer_denied", "handoff_retrying", "replace_timed_out", "something_new"] {
            let t = ServiceCopy.deferredNote(reason: r)
            check(!t.isEmpty && !t.contains("_"), "\(r): \(t)")
        }
        check(ServiceCopy.deferredNote(reason: "legacy").contains("keep running"), "legacy says the sessions keep running")
    }
    test("AC62 app half: input held across a muyad restart keeps its order, is bounded per session, refuses whole frames") {
        var h = InputHold()
        check(h.hold(1, .raw(Data("ab".utf8))) && h.hold(2, .paste("x")) && h.hold(1, .key(key: "enter", mods: 0, text: nil)), "held")
        let big = String(repeating: "y", count: InputHold.maxPerSession)
        check(!h.hold(1, .paste(big)), "over the bound: refused")
        check(h.hold(2, .paste(String(big.dropFirst(1)))), "another session has its own bound")
        check(!h.hold(2, .raw(Data("z".utf8))), "...which is now full")
        let out = h.drain()
        check(out.map(\.session) == [1, 2, 1, 2], "order kept: \(out.map(\.session))")
        check(out.first?.item == .raw(Data("ab".utf8)) && out[2].item == .key(key: "enter", mods: 0, text: nil), "items kept")
        check(h.isEmpty && h.bytes.isEmpty && h.hold(1, .paste(big)), "drained: bound reset")
    }
    test("the app announces protocol 1.4") {
        check(protoMinor == minorHandoff && minorHandoff == 4 && protoMinor >= minorUpgrade, "minor \(protoMinor)")
    }
}
