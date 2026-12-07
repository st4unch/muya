#if MUYA_TEST_HOOKS
// verify-session-identity.sh reads the uuid-keyed UI state (PRD update-keeps-sessions P3.6) through these. Command list:
// docs/prd-verify/step-output-phase-3-partB.md.

import AppKit
import CryptoKit

extension DebugServer {
    func runIdentity(_ cmd: String, _ arg: String) -> String? {
        guard ["ui-sessions", "ui-file", "ui-migration", "ui-gc", "ui-move", "splits", "pins", "scope", "split-state"].contains(cmd) else { return nil }
        return MainActor.assumeIsolated { runIdentityMain(cmd, arg) }
    }

    @MainActor
    private func runIdentityMain(_ cmd: String, _ arg: String) -> String? {
        let c = controller, store = c.store
        func name(_ key: String) -> String { store.sessions.first { $0.uiKey == key }?.name ?? "-" }
        switch cmd {
        case "ui-sessions":
            return store.sessions.enumerated().map { i, s in
                "\(s.id)\t\(s.uuid ?? "-")\t\(s.uiKey)\t\(s.name)\t\(store.isPinned(s) ? 1 : 0)\t\(s.openedBy ?? "-")\t\(i)\t\(store.selected === s ? "*" : "-")"
            }.joined(separator: "\n")
        case "ui-file":
            store.saveUINow()
            guard let d = try? Data(contentsOf: store.uiFile.url) else { return "exists=0 path=\(store.uiFile.url.path)" }
            let sha = SHA256.hash(data: d).map { String(format: "%02x", $0) }.joined()
            return "exists=1 sha=\(sha) path=\(store.uiFile.url.path)\n" + String(decoding: d, as: UTF8.self)
        case "ui-migration":
            return "state=\(store.uiMigrated ? "done" : "waiting") marker=\(store.ui.migrated ?? "-") readonly=\(store.uiFile.readOnly) status=\(store.uiStatus) gc=\(store.uiGCReport)"
        case "ui-gc":
            // One pass now, with the same inputs the restore tick hands it.
            guard let conn = store.connection else { return "error: not connected" }
            guard case let .success(reg) = Store.blockingCall(conn, "sessions.registry", timeout: 10) else { return "error: no registry answer" }
            let st = Store.blockingCall(conn, "restore.status", timeout: 10)
            let s: RestoreStatus? = { if case let .success(v) = st { return RestoreStatus.parse(v) }; return nil }()
            let restoring = s.map { $0.pending > 0 || $0.running || $0.inFlight > 0 } ?? true
            store.uiRegistryAnswer(reg, restoring: restoring, placeholders: Set(store.restore.placeholders.map(\.uuid)))
            return store.uiGCReport
        case "ui-move":   // ui-move <from id> <to id>: the agent list's drag-to-reorder
            let w = arg.split(separator: " ").compactMap { UInt64($0) }
            guard w.count == 2, let a = store.sessions.first(where: { $0.id == w[0] }), let b = store.sessions.first(where: { $0.id == w[1] }) else { return "error: ui-move <from> <to>" }
            store.moveSession(a, to: b); return "ok"
        case "splits":
            return c.splitModel.groups.map { g in "\(g.id)\t\(g.keys.joined(separator: ","))\t\(g.keys.map(name).joined(separator: ","))" }.joined(separator: "\n")
        case "pins":
            return store.sessions.filter { store.isPinned($0) }.map { "\($0.uiKey)\t\($0.name)" }.joined(separator: "\n")
        case "scope":
            return "scope=\(store.selectedRoot ?? "all") sessions=\(store.scopedSessions.map(\.name).joined(separator: ","))"
        case "split-state":
            // Older scripts read `id:pid` keys from here; a uuid key is shown as its live session's `id:pid`.
            guard let raw = runSplit(cmd, arg), let a = raw.range(of: "groups=["), let b = raw.range(of: "] zoom=", range: a.upperBound ..< raw.endIndex) else { return nil }
            let shown = c.splitModel.groups.map { g in "\(g.id)=" + g.keys.map { k in store.sessions.first { $0.uiKey == k }.map { "\($0.id):\($0.pid)" } ?? k }.joined(separator: ",") }.joined(separator: ";")
            return raw.replacingCharacters(in: a.upperBound ..< b.lowerBound, with: shown)
        default: return nil
        }
    }
}
#endif
