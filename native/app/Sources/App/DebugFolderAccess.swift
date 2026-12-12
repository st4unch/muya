#if MUYA_TEST_HOOKS
// Test hooks of the Folder access feature (docs/prd-folder-access.md). Like all debug commands they exist only while MUYA_DEBUG_SOCKET
// is set and only in test-hooks builds (scripts/check-no-test-hooks.sh knows the prefix). Nothing here fakes a result of the logic:
// the clicks go through the same closures the buttons call; only the three probes and the tccutil runner can be replaced.
//
//   folder-access-state                one line: card, pills, notes, button states, offered flag, counters, ptyd, confirmation
//   folder-access-results              "documents/ptyd=skipped:<bundle id>,..." per answered probe
//   folder-access-show                 show the card regardless of the offer rule
//   folder-access-forget | -mark-offered   clear / set folderAccessOffered
//   folder-access-fda-undismiss        let the Full Disk Access step come back (AC15 cases)
//   folder-access-log                  the recorded probe calls, "documents/ptyd,documents/muyad,..."
//   folder-access-runs                 the recorded tccutil argv lists
//   folder-access-reset                clear both counters
//   folder-access-set <folder> <status> [passive]   write a stored status (passive: no completed user-started pass)
//   folder-access-sim <folder> <process> <status> [bundle id]   answer that probe with <status> (hold = never, until released); `clear` drops all
//   folder-access-release <folder> <process> <status> [bundle id]   answer a held probe
//   folder-access-live <n>|clear      how many live sessions Ask again sees
//   folder-access-runner ok|fail       what a simulated tccutil call returns (the real runner is never used by a hooks build)
//   folder-access-ptyd speaks|tooold|unknown|pending|clear   what the app believes about ptyd's protocol
//   folder-access-script <a,b,c>|clear   the next upgrade.status answers of the offer's re-asks (unknown|speaks|tooold), then the real call
//   folder-access-learn unknown|speaks|tooold   what learnPtyd does with an upgrade.status answer (the real learn path, no override)
//   folder-access-sync                 what a service sync does: offer the card if due
//   folder-access-click card continue|notnow|done|askagain | settings allow|ask|open | confirm ok|cancel
//   folder-access-key esc|return       the card's keys
//   folder-access-activate             the app becomes active
//   folder-access-stubopen on|off      count "Open Settings" instead of opening System Settings
//   folder-access-prefs                the stored record per folder
//   folder-access-flush                write the prefs now (before a relaunch)
//   folder-access-snap <path>          screenshot of the card

import AppKit

extension DebugServer {
    func runFolderAccess(_ cmd: String, _ arg: String) -> String? {
        guard cmd.hasPrefix("folder-access-") else { return nil }
        return MainActor.assumeIsolated { runFolderAccessMain(cmd, arg) }
    }

    @MainActor
    private func runFolderAccessMain(_ cmd: String, _ arg: String) -> String? {
        let c = controller, store = c.store, gate = c.serviceGate, m = FolderAccessModel.shared
        let a = arg.split(separator: " ").map(String.init)
        func folder(_ s: String?) -> FolderKind? { s.flatMap(FolderKind.init(rawValue:)) }
        switch cmd {
        case "folder-access-state":
            let sec = c.settings.folderAccess
            let pills = FolderKind.allCases.map { "\($0.rawValue)=\((sec.pills[$0]?.text ?? "-").replacingOccurrences(of: " ", with: "_"))" }.joined(separator: ",")
            let notes = FolderKind.allCases.map { "\($0.rawValue)=\(sec.notes[$0]?.stringValue.replacingOccurrences(of: " ", with: "_") ?? "")" }.joined(separator: ",")
            let card = gate.folderStep
            let cardPills = card.map { k in FolderKind.allCases.map { "\($0.rawValue)=\((k.pillTexts[$0] ?? "-").replacingOccurrences(of: " ", with: "_"))" }.joined(separator: ",") } ?? "-"
            let cardNotes = card.map { k in FolderKind.allCases.map { "\($0.rawValue)=\((k.noteTexts[$0] ?? "").replacingOccurrences(of: " ", with: "_"))" }.joined(separator: ",") } ?? "-"
            return "card=\(card != nil ? "shown" : "hidden") offered=\(m.record.offered ? 1 : 0) ptyd=\(m.ptyd) asks=\(store.service.ptydAsks) running=\(m.running ? 1 : 0) probes=\(m.probeLog.count) runs=\(m.runLog.count) "
                + "pills=\(pills) notes=\(notes) allow=\(sec.allowButton.isEnabled ? 1 : 0) ask=\(sec.askButton.isEnabled ? 1 : 0) open=\(sec.openButton.style == .primary ? "primary" : "ghost") "
                + "fallback=\(m.fallbackShown ? 1 : 0) cardPills=\(cardPills) cardNotes=\(cardNotes) cardPrimary=\(card?.continueButton.title.replacingOccurrences(of: " ", with: "_") ?? "-") "
                + "cardBody=\(card?.bodyText.replacingOccurrences(of: " ", with: "_") ?? "-") cardBodyFits=\(card.map { $0.bodyFits ? 1 : 0 } ?? -1) cardNoteWidth=\(card.map { k in FolderKind.allCases.map { "\($0.rawValue)=\(k.noteWidthPercent($0))" }.joined(separator: ",") } ?? "-") cardSecondary=\(card?.notNowButton.title.replacingOccurrences(of: " ", with: "_") ?? "-") cardPrimaryOn=\(card.map { $0.continueButton.isEnabled ? 1 : 0 } ?? -1) confirm=\(m.confirmPending != nil ? "pending" : "none") openCalls=\(m.openCalls) openURL=\(m.lastOpenURL.isEmpty ? "-" : m.lastOpenURL) "
                + "fda=\(gate.fdaStep != nil ? "shown" : "hidden")"
        case "folder-access-results": return m.resultLog.isEmpty ? "-" : m.resultLog.joined(separator: ",")
        case "folder-access-show": gate.showFolderAccess(); return "ok"
        case "folder-access-forget": m.record.setOffered(false); return "ok"
        case "folder-access-mark-offered": m.record.markOffered(); return "ok"
        case "folder-access-fda-undismiss": store.prefs.set(FullDiskAccess.dismissedKey, false); return "ok"
        case "folder-access-raw": return store.service.ptydRaw
        case "folder-access-log": return m.probeLog.isEmpty ? "-" : m.probeLog.joined(separator: ",")
        case "folder-access-runs": return m.runLog.isEmpty ? "-" : m.runLog.map { $0.joined(separator: " ") }.joined(separator: ";")
        case "folder-access-reset": m.resetCounters(); return "ok"
        case "folder-access-set":
            guard let f = folder(a.first), a.count >= 2, let s = FolderStored(rawValue: a[1]) else { return "error: <folder> <status> [passive]" }
            m.record.write(f, s, team: m.identity.team, bundle: m.identity.bundle, passed: a.count > 2 ? false : true)
            m.changed(); return "ok"
        case "folder-access-sim":
            if arg == "clear" { m.simProbe = [:]; m.simBundle = [:]; return "ok" }
            guard let f = folder(a.first), a.count >= 3, FolderProcess(rawValue: a[1]) != nil else { return "error: <folder> <process> <status> [bundle]" }
            m.simProbe["\(f.rawValue)/\(a[1])"] = a[2]; if a.count > 3 { m.simBundle["\(f.rawValue)/\(a[1])"] = a[3] }
            return "ok"
        case "folder-access-release":
            guard let f = folder(a.first), a.count >= 3 else { return "error: <folder> <process> <status> [bundle]" }
            let key = "\(f.rawValue)/\(a[1])"
            guard let done = m.held.removeValue(forKey: key) else { return "error: nothing held for \(key)" }
            done(FolderProbeResult(FolderOutcome.parse(a[2]), bundleID: a.count > 3 ? a[3] : ""))
            return "ok"
        case "folder-access-live": m.liveOverride = Int(arg); return "ok"
        case "folder-access-runner": m.simRunnerOK = arg == "ok"; return "ok"
        case "folder-access-ptyd":
            switch arg {
            case "speaks": m.ptydOverride = .speaks
            case "tooold": m.ptydOverride = .tooOld
            case "unknown": m.ptydOverride = .unknown
            case "pending": m.ptydOverride = .pending
            default: m.ptydOverride = nil
            }
            m.changed(); return "ok"
        case "folder-access-script": store.service.ptydScript = arg == "clear" ? [] : arg.split(separator: ",").map(String.init); store.service.ptydAsks = 0; return "ok"
        case "folder-access-learn":
            let v: Any = arg == "speaks" ? ["ptyd": ["major": 1, "minor": 5, "build": "t"]] : arg == "tooold" ? ["ptyd": ["major": 1, "minor": 4, "build": "t"]] : ["ptyd": NSNull()]
            store.learnPtyd(.success(v)); return "ok"
        case "folder-access-sync": gate.offerFolderAccessIfNeeded(); gate.offerFullDiskAccessIfNeeded(); return "ok"
        case "folder-access-click":
            switch a.prefix(2).joined(separator: " ") {
            case "card continue", "card done", "card askagain":
                guard let k = gate.folderStep else { return "error: no card" }
                // In Ask again mode Done is the secondary button.
                if a[1] == "done", k.mode == .askAgain { k.notNowButton.onClick?() } else { k.continueButton.onClick?() }
                return "ok"
            case "card notnow": guard let k = gate.folderStep else { return "error: no card" }; k.notNowButton.onClick?(); return "ok"
            case "settings allow":
                let b = c.settings.folderAccess.allowButton; guard b.isEnabled else { return "error: disabled" }; b.onClick?(); return "ok"
            case "settings ask":
                let b = c.settings.folderAccess.askButton; guard b.isEnabled else { return "error: disabled" }; b.onClick?(); return "ok"
            case "settings open": c.settings.folderAccess.openButton.onClick?(); return "ok"
            case "confirm ok":
                guard let go = m.confirmPending else { return "error: no confirmation" }; m.confirmPending = nil; Dialogs.shared.dismiss(); go(); return "ok"
            case "confirm cancel":
                guard m.confirmPending != nil else { return "error: no confirmation" }; m.confirmPending = nil; Dialogs.shared.dismiss(); return "ok"
            default: return "error: card continue|notnow|done|askagain | settings allow|ask|open | confirm ok|cancel"
            }
        case "folder-access-key":
            guard let k = gate.folderStep else { return "error: no card" }
            if arg == "esc" { k.onEscape?() } else { k.onReturn?() }
            return "ok"
        case "folder-access-activate":
            NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp); return "ok"
        case "folder-access-stubopen": m.openURL = arg == "on" ? { _ in true } : { s in URL(string: s).map { NSWorkspace.shared.open($0) } ?? false }; return "ok"
        case "folder-access-prefs":
            return FolderKind.allCases.map { "\($0.rawValue)=\(m.record.status($0).rawValue)/passed=\(m.record.passed($0) ? 1 : 0)" }.joined(separator: " ") + " offered=\(m.record.offered ? 1 : 0)"
        case "folder-access-flush": store.flushPrefs(); return "ok"
        case "folder-access-snap":
            guard let k = gate.folderStep else { return "error: no card" }
            _ = k; return DebugSnap.snapshot(c.window, to: arg)
        default: return nil
        }
    }
}
#endif
