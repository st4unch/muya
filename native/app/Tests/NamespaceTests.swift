// D17: which launchd namespace this build names, and the e2e real-home guard (PRD update-keeps-sessions P4.1).

import Foundation

func runNamespaceTests() {
    test("launchd labels come from exactly one namespace") {
        let labels = LegacyJobs.serviceLabels + [LegacyJobs.schedulerLabel, ServiceTakeover.muyadLabel, ServiceTakeover.ptydLabel]
        let plists = [LegacyJobs.schedulerPlist, ServiceTakeover.muyadPlist, ServiceTakeover.ptydPlist]
        #if MUYA_E2E
        check(labels.allSatisfy { $0.hasPrefix("com.staunch.muya.e2e.") }, "every e2e label is in the e2e namespace")
        check(MuyaNamespace.socketPath(home: "/r") == "/r/run/muyad.sock", "e2e socket under the root's run/")
        #else
        check(LegacyJobs.serviceLabels == ["com.staunch.muya.muyad", "com.staunch.muya.ptyd"], "production service labels")
        check(LegacyJobs.schedulerLabel == "com.staunch.muya.scheduler", "production scheduler label")
        check(!labels.contains { $0.contains(".e2e") }, "no production label names the e2e namespace")
        check(MuyaNamespace.socketPath(home: "/h") == "/h/Library/Application Support/Muya/muyad.sock", "production socket unchanged")
        #endif
        check(plists == [LegacyJobs.schedulerLabel + ".plist", ServiceTakeover.muyadLabel + ".plist", ServiceTakeover.ptydLabel + ".plist"], "plist = label + .plist")
        check(ServiceRecovery.deadAgents(muyadSocket: "/nonexistent/m.sock", ptydSocket: "/nonexistent/p.sock") == [ServiceTakeover.ptydPlist, ServiceTakeover.muyadPlist], "recovery names this build's plists")
    }

    test("the e2e guard refuses the real home and accepts a state root") {
        let base = NSTemporaryDirectory() + "muya-ns-\(getpid())"
        let real = base + "/real", root = real + "/Library/Application Support/MuyaE2E/home", link = base + "/link"
        try FileManager.default.createDirectory(atPath: root, withIntermediateDirectories: true)
        try? FileManager.default.removeItem(atPath: link)
        try FileManager.default.createSymbolicLink(atPath: link, withDestinationPath: real)
        defer { try? FileManager.default.removeItem(atPath: base) }
        // Negative controls: every spelling of the real home, unset / empty / relative HOME, no passwd entry.
        check(MuyaNamespace.refusesHome(real, passwdHome: real), "real home")
        check(MuyaNamespace.refusesHome(real + "/", passwdHome: real), "real home with a trailing slash")
        check(MuyaNamespace.refusesHome(link, passwdHome: real), "a symlink to the real home")
        check(MuyaNamespace.refusesHome(nil, passwdHome: real), "unset HOME")
        check(MuyaNamespace.refusesHome("", passwdHome: real), "empty HOME")
        check(MuyaNamespace.refusesHome("rel/home", passwdHome: real), "relative HOME")
        check(MuyaNamespace.refusesHome(root, passwdHome: nil), "unreadable passwd home")
        check(!MuyaNamespace.refusesHome(root, passwdHome: real), "the state root under the real home is not refused")
        check(!MuyaNamespace.refusesHome(base, passwdHome: real), "an unrelated directory is not refused")
        check(MuyaNamespace.passwdHome()?.hasPrefix("/") == true, "passwd home readable")
    }
}
