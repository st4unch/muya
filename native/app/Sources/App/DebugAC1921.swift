#if MUYA_TEST_HOOKS
// Test hooks of the AC19 restart dialog and the AC21 onboarding screen. Like all debug commands they exist only while
// MUYA_DEBUG_SOCKET is set. The clicks go through the same closures the buttons call; nothing here fakes a result:
//   ac-state                       one line: problem, screens up, phase, compat mode, menu entry
//   ac-sessions                    one line per session: id, pid, folder, hash of the screen text
//   ac-skew on|off                 announce a newer protocol major (a newer app than the running daemon) and reconnect
//   ac-settings stub               count "Open Login Items" clicks instead of opening System Settings
//   ac-click open|later|restart   press a button of the onboarding screen / restart dialog
//   ac-key esc|return              the keys the dialog answers
//   ac-reopen                      the "Restart Background Service…" menu entry
//   ac-dialog                      the dialog's text, session rows and buttons
//   ac-retry / ac-status           what Retry does / the recovery counters, status line and banner
//   fda-state                      Full Disk Access: status, step shown, dismissed pref, button counters
//   fda-set granted|denied|unknown simulate what the probe finds, then re-read
//   fda-show                       show the first-run step regardless of status
//   fda-click open|reveal|notnow   press a button of the step (open/reveal are counted, not performed)
//   ac-window                      window number of the main window (for screencapture)
//   ac-takeover                    PRD update-keeps-sessions P1.6: restart plan, upgrade.begin answer, agents re-registered, pid
//                                  signalled (1.3 path), replace_job events / acks, held input, bytes not delivered, handoff fields
//   ac-upgrade-status              a fresh `upgrade.status` from muyad, raw JSON (the app keeps its own copy too)
//   ac-rpc <method>                a parameterless rpc to muyad, raw JSON answer (verify scripts: debug.updater_exit)
//   ac-replace-ack withhold|send   do not answer / answer again `ptyd.replace_job` (AC12 "gate times out")
//   ac-hold on|off                 hold input as during a muyad restart, then send what was held (AC62 app half)
//   ac-paste-file <path>           paste a file into the selected session through the real input path (AC62)
//   ac-rename <id> <name> | ac-pin <id> | ac-pins   set a name, toggle a pin, list the pinned names (AC11 read-back)
//   history-hash <session id> [tail <n>]  muyad's full history of a session: lines + hash (AC42; needs a test-hooks muyad)
//   ac-claude-titles [state]        run the Claude `/rename` follow-up now (no 20 s wait) / ids of tabs renamed in Muya

import AppKit
import CryptoKit

extension DebugServer {
    func runAC1921(_ cmd: String, _ arg: String) -> String? {
        guard cmd.hasPrefix("ac-") || cmd.hasPrefix("fda-") || cmd == "history-hash" else { return nil }
        return MainActor.assumeIsolated { runAC1921Main(cmd, arg) }
    }

    @MainActor
    private func runAC1921Main(_ cmd: String, _ arg: String) -> String? {
        let c = controller, store = c.store, gate = c.serviceGate
        switch cmd {
        case "ac-state":
            let p: String
            switch store.problem { case nil: p = "none"; case .needsApproval?: p = "approval"; case .versionSkew?: p = "skew"; case let .staleService(st)?: p = "stale(\(st.program) \(st.verdict))"; case let .brokenBundles(r)?: p = "bundles(\(r.copies.count) copies spawnFailed=\(r.spawnFailed))"; case let .unreachable(m)?: p = "unreachable(\(m))" }
            let r = gate.restart
            return "connected=\(store.connected) problem=\(p) onboarding=\(gate.onboarding != nil ? "shown" : "hidden") restart=\(r != nil ? "shown" : "hidden") "
                + "phase=\(store.service.phase.text.isEmpty ? "idle" : store.service.phase.text) restarting=\(store.restarting) compat=\(store.service.speak != nil) "
                + "menu=\(gate.hasMenuItem) settingsCalls=\(gate.openSettingsCalls) sessions=\(store.sessions.count)"
                + " plan=\(store.service.takeoverPlan.map { "\($0)" } ?? "none") held=\(store.inputHold.items.count) replaceJobs=\(store.service.replaceJobs) replaceAcks=\(store.service.replaceAcks)"
        case "ac-takeover":
            let sv = store.service, h = sv.handoff
            let begin = sv.beginReply.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys]) }.map { String(decoding: $0, as: UTF8.self) } ?? "-"
            return "plan=\(sv.takeoverPlan.map { "\($0)" } ?? "none") begin=\(begin) reregistered=\(sv.lastReregistered?.joined(separator: ",") ?? "-") signalled=\(sv.signalled.map(String.init) ?? "-") "
                + "replaceJobs=\(sv.replaceJobs) replaceAcks=\(sv.replaceAcks) holding=\(sv.holdingInput) held=\(store.inputHold.items.count) heldTotal=\(sv.heldTotal) heldBytes=\(store.inputHold.bytes.values.reduce(0, +)) notDelivered=\(sv.notDelivered) "
                + "ptydBusy=\(store.ptydBusy) deferred=\(h.deferred) deferredReason=\(h.deferredReason ?? "-") replaceRequired=\(h.replaceRequired) unverified=\(h.unverified) inProgress=\(h.inProgress ?? "-")"
        case "ac-upgrade-status", "ac-rpc":
            guard let conn = store.connection else { return "error: not connected" }
            switch Store.blockingCall(conn, cmd == "ac-rpc" ? arg : "upgrade.status", timeout: 40) {
            case let .success(v): return (try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys])).map { String(decoding: $0, as: UTF8.self) } ?? "error: unreadable"
            case let .failure(e): return "error: \(e)"
            }
        case "ac-replace-ack":
            store.service.withholdReplaceAck = arg == "withhold"
            return "ok"
        case "ac-hold":
            if arg == "on" { store.service.holdingInput = true } else { store.drainHeldInput() }
            return "ok"
        case "ac-paste-file":
            // Pastes a file's text into the selected session through the real input path (a line on the debug socket is capped at 64 KiB).
            guard let d = FileManager.default.contents(atPath: arg), let t = String(data: d, encoding: .utf8) else { return "error: ac-paste-file <path to a UTF-8 file>" }
            store.paste(t)
            return "ok bytes=\(d.count) held=\(store.inputHold.items.count) holding=\(store.service.holdingInput)"
        case "ac-rename":
            let w = arg.split(separator: " ", maxSplits: 1)
            guard w.count == 2, let id = UInt64(w[0]), let s = store.sessions.first(where: { $0.id == id }) else { return "error: ac-rename <id> <name>" }
            store.rename(s, to: String(w[1])); return "ok"
        case "ac-pin":
            guard let id = UInt64(arg), let s = store.sessions.first(where: { $0.id == id }) else { return "error: ac-pin <id>" }
            c.togglePin(s); return "ok"
        case "ac-pins": return c.pinnedNames().joined(separator: ",")
        case "ac-claude-titles":
            if arg == "state" { return "renamed=" + store.sessions.filter { store.ui.renamed.contains($0.uiKey) }.map { "\($0.id)" }.joined(separator: ",") }
            store.followClaudeTitles(force: true); return "ok"
        case "history-hash":
            // muyad's full history text for a session (debug.history, a test-hooks daemon): "lines=<n> hash=<h>".
            let w = arg.split(separator: " ")
            guard let id = w.first.flatMap({ UInt64($0) }), let conn = store.connection else { return "error: history-hash <session id> [tail <lines>]" }
            var params: [String: Any] = ["id": id]
            if w.count > 2, w[1] == "tail", let n = Int(w[2]) { params["tail"] = n }
            switch Store.blockingCall(conn, "debug.history", params, timeout: 30) {
            case let .success(v):
                let d = v as? [String: Any] ?? [:]
                let tail = (d["tail"] as? String).map { "\n" + $0 } ?? ""
                return "lines=\(d["lines"] ?? "?") hash=\(d["hash"] ?? "?")" + tail
            case let .failure(e): return "error: \(e)"
            }
        case "ac-sessions":
            return store.sessions.map { s in
                let digest = SHA256.hash(data: Data(s.replica.visibleText().utf8)).prefix(8).map { String(format: "%02x", $0) }.joined()
                return "\(s.id)\t\(s.pid)\t\(s.cwd)\t\(digest)"
            }.joined(separator: "\n")
        case "ac-skew":
            store.service.simulatedAppMajor = arg == "on" ? 2 : nil
            store.connection?.close() // the daemon's connection drops; the reconnect announces the new major
            return "ok"
        case "ac-settings":
            gate.openSettings = {}
            return "ok"
        case "ac-click":
            switch arg {
            case "open": guard let o = gate.onboarding else { return "error: no onboarding screen" }; o.openButton.onClick?(); return "ok"
            case "later": guard let r = gate.restart else { return "error: no restart dialog" }; r.later.onClick?(); return "ok"
            case "restart", "done": guard let r = gate.restart else { return "error: no restart dialog" }; r.restart.onClick?(); return "ok"
            default: return "error: open|later|restart"
            }
        case "ac-key":
            guard let o = gate.restart ?? gate.onboarding else { return "error: nothing shown" }
            let code: UInt16 = arg == "esc" ? 53 : 36
            guard let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: c.window.windowNumber, context: nil, characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: code) else { return "error" }
            o.keyDown(with: e)
            return "ok"
        case "ac-reopen":
            gate.reopenRestart(); return "ok"
        case "ac-dialog":
            guard let r = gate.restart else { return "none" }
            return "body=\(r.bodyText) | rows=" + r.keptRows.map { "\($0.title) [\($0.detail)]" }.joined(separator: "; ") + " | buttons=\(r.later.isHidden ? "" : r.later.title)/\(r.restart.title) | progress=\(store.service.phase.text)"
        case "ac-retry": store.retryService(); return "ok"   // what a page's Retry button does
        case "ac-status": return "status=\(store.service.statusText ?? "-") attempts=\(store.service.attempts) failures=\(store.service.failures) banner=\(c.banner.stringValue)"
        case "fda-state":
            let m = FDAModel.shared
            return "status=\(m.status.label) step=\(gate.fdaStep != nil ? "shown" : "hidden") dismissed=\(store.prefs.bool(FullDiskAccess.dismissedKey)) open=\(m.openCalls) reveal=\(m.revealCalls)"
        case "fda-set":
            FDAModel.shared.simulate(arg); FDAModel.shared.openPane = {}; FDAModel.shared.revealHelpers = {}
            return "ok"
        case "fda-show": gate.showFullDiskAccess(); return "ok"
        case "fda-click":
            switch arg {
            case "open": guard let v = gate.fdaStep else { return "error: no step" }; v.openButton.onClick?(); return "ok"
            case "reveal": guard let v = gate.fdaStep else { return "error: no step" }; v.revealButton.onClick?(); return "ok"
            case "notnow": guard let v = gate.fdaStep else { return "error: no step" }; v.notNowButton.onClick?(); return "ok"
            default: return "error: open|reveal|notnow"
            }
        case "ac-window": return "\(c.window.windowNumber)"
        default: return nil
        }
    }
}
#endif
