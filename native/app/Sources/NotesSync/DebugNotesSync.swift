#if MUYA_TEST_HOOKS
// Debug commands of the "Notes vault sync" sheet (P3). Each one drives the handler a real click or edit reaches.

import AppKit

extension DebugServer {
    func runNotesSync(_ cmd: String, _ arg: String) -> String? {
        MainActor.assumeIsolated { runNotesSyncMain(cmd, arg) }
    }

    @MainActor
    private func runNotesSyncMain(_ cmd: String, _ arg: String) -> String? {
        let s = controller.settings
        let words = arg.split(separator: " ", maxSplits: 2, omittingEmptySubsequences: true).map(String.init)
        func panel(_ f: (NotesSyncPanel) -> String) -> String { s.notesSyncPanel.map(f) ?? "error: panel is not open" }
        switch cmd {
        case "notes-sync-open":
            s.show(); s.showNotesSync()
            return s.notesSyncPanel == nil ? "error: panel did not open" : "ok"
        // The delegate's activation path without taking the operator's keyboard focus.
        case "notes-sync-activated": NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp); return "ok"
        case "notes-sync-close": return panel { $0.close(); return "ok" }
        case "notes-sync-snap": return panel { $0.snapshot }
        case "notes-sync-set":
            guard words.count >= 2 else { return "error: usage: notes-sync-set <key> <value>" }
            let value = arg.dropFirst(words[0].count).trimmingCharacters(in: .whitespaces)
            return panel { $0.debugSet(words[0], value) }
        case "notes-sync-device":
            guard words.count == 3 else { return "error: usage: notes-sync-device <spki_hash> sync|addrs <value>" }
            return panel { $0.debugDevice(words[0], words[1], words[2]) }
        case "notes-sync-review":
            guard let h = words.first else { return "error: usage: notes-sync-review <spki_hash>" }
            return panel { $0.debugDevice(h, "review", "") }
        case "notes-sync-now": return panel { $0.debugSyncNow(); return "ok" }
        case "notes-sync-conflicts": return panel { $0.debugConflicts(); return "ok" }
        case "notes-sync-done": return panel { $0.debugDone(); return "ok" }
        default: return nil
        }
    }
}
#endif
