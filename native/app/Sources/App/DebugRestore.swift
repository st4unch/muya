#if MUYA_TEST_HOOKS
// Part D (verify-durable-restore.sh) drives the restore UI through these; presses go through the views' own closures
// so a test cannot pass on a path the operator never takes. Command list: docs/prd-verify/step-output-phase-2.md.

import AppKit

extension DebugServer {
    func runRestore(_ cmd: String, _ arg: String) -> String? {
        guard cmd == "state" || cmd.hasPrefix("restore-") else { return nil }
        return MainActor.assumeIsolated { runRestoreMain(cmd, arg) }
    }

    @MainActor
    private func runRestoreMain(_ cmd: String, _ arg: String) -> String? {
        let c = controller, store = c.store, r = store.restore
        switch cmd {
        case "state":
            guard arg == "restore" else { return nil }
            return r.line ?? ""
        case "restore-list":
            c.agentsPanel.reloadNow()
            let live = store.scopedSessions, held = c.agentsPanel.placeholderRows.map(\.placeholder)
            let names = live.map(\.name) + held.map(\.name)
            return "count=\(RestoreLogic.listCount(live: live.count, placeholders: held.count)) live=\(live.count) placeholders=\(held.count) names=\(names.joined(separator: "|"))"
        case "restore-now":
            c.agentsPanel.reloadNow()
            guard let b = c.agentsPanel.restoreNowButton, b.superview != nil, !b.isHidden else { return "error: Restore now is not shown" }
            b.onClick?()
            return "ok"
        case "restore-close":
            c.agentsPanel.reloadNow()
            guard let row = c.agentsPanel.placeholderRows.first(where: { $0.placeholder.uuid == arg }) else { return "error: no placeholder \(arg)" }
            row.onClose?()
            return "ok"
        case "restore-state":
            let s = r.status
            return "known=\(r.known) unsupported=\(r.unsupported) pending=\(s?.pending ?? -1) done=\(s?.done ?? -1) total=\(s?.total ?? -1) offered=\(s?.offered ?? false) "
                + "suspended=\(s?.suspended ?? false) running=\(s?.running ?? false) inFlight=\(s?.inFlight ?? 0) cause=\(s?.cause ?? "-") output=\(s?.output ?? "-") "
                + "failed=\(s?.failed.count ?? 0) placeholders=\(r.placeholders.count) begins=\(r.begins) nows=\(r.nows) ticks=\(r.ticks) annotations=\(r.annotations) lastError=\(r.lastError ?? "-")"
        case "restore-open", "restore-open-codex":
            let w = arg.split(separator: " ", maxSplits: 1).map(String.init)
            guard w.count == 2 else { return "error: \(cmd) <cwd> <command>" }
            let before = Set(store.sessions.map(\.id))
            store.openShell(cwd: w[0], name: (w[0] as NSString).lastPathComponent, typing: w[1], agent: cmd == "restore-open-codex" ? "codex" : nil)
            guard let s = store.sessions.first(where: { !before.contains($0.id) }) else { return "error: not opened" }
            return "ok \(s.id)"
        case "restore-open-opencode":   // <cwd> <mode> <session id>: an opencode tab started the way the New agent sheet starts one
            let w = arg.split(separator: " ").map(String.init)
            guard w.count == 3 else { return "error: restore-open-opencode <cwd> <mode> <id>" }
            let before = Set(store.sessions.map(\.id))
            store.openShell(cwd: w[0], name: (w[0] as NSString).lastPathComponent, typing: NewAgentCommand.opencodeBase(mode: w[1], resume: w[2]), agent: "opencode", launch: .opencode(mode: w[1], resume: w[2]))
            guard let s = store.sessions.first(where: { !before.contains($0.id) }) else { return "error: not opened" }
            return "ok \(s.id)"
        case "restore-keylaunch":   // ⌘⇧C on the selected tab, through the terminal's own key action
            return c.terminal.performKeyAction(KeyChord(keyCode: 8, chars: "c", cmd: true, shift: true)) ? "ok" : "error: no key action"
        case "restore-annotations":
            func fmt(_ l: AgentLaunch?) -> String { l.map { "\($0.kind)/\($0.mode ?? "-")/\($0.agentId ?? "-")" } ?? "-" }
            return store.sessions.map { "\($0.id)\t\($0.uuid ?? "-")\t\(fmt($0.agentLaunch))\t\(fmt($0.annotated))\t\($0.screen?.agentSessionId ?? "-")" }.joined(separator: "\n")
        default: return nil
        }
    }
}
#endif
