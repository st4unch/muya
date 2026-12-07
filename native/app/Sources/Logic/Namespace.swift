// D17 (PRD update-keeps-sessions): the e2e variant (`-D MUYA_E2E`, scripts/bundle.sh only) has its own launchd namespace
// at compile time, so a test build can never name, register or boot out a production job.

import Foundation

public enum MuyaNamespace {
    #if MUYA_E2E
    public static let muyadLabel = "com.staunch.muya.e2e.muyad", ptydLabel = "com.staunch.muya.e2e.ptyd"
    public static let schedulerLabel = "com.staunch.muya.e2e.scheduler"
    #else
    public static let muyadLabel = "com.staunch.muya.muyad", ptydLabel = "com.staunch.muya.ptyd"
    public static let schedulerLabel = "com.staunch.muya.scheduler"
    #endif

    public static func plist(_ label: String) -> String { label + ".plist" }

    /// The app's muyad socket. The e2e root is too deep for `sockaddr_un` under `Library/…`, so its sockets sit in `run/`.
    public static func socketPath(home: String) -> String {
        #if MUYA_E2E
        return home + "/run/muyad.sock"
        #else
        return home + "/Library/Application Support/Muya/muyad.sock"
        #endif
    }

    public static func passwdHome() -> String? {
        guard let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir else { return nil }
        let s = String(cString: dir)
        return s.isEmpty ? nil : s
    }

    /// Same rule as `muya_peer::real_home_refusal`: equality after resolving symlinks, never a prefix (the root is under it).
    public static func refusesHome(_ home: String?, passwdHome: String?) -> Bool {
        guard let home, !home.isEmpty, home.hasPrefix("/"), let passwdHome else { return true }
        func norm(_ p: String) -> String {
            guard let r = realpath(p, nil) else { return (p as NSString).standardizingPath }
            defer { free(r) }
            return String(cString: r)
        }
        return norm(home) == norm(passwdHome)
    }
}
