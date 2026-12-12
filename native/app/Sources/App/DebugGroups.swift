#if MUYA_TEST_HOOKS
// Test-hook commands of terminal groups (PRD terminal-groups §7); only while MUYA_DEBUG_SOCKET is set. Each drives the method the menu
// item, the sheet's confirm or the header press calls.
//   tgroup-state                    groups=[GID|c0/c1|live member ids|%-encoded name;…] enabled=0/1
//   tgroup-rows                     one line per list row: section / group / split / card
//   tgroup-menu <id>                the three items of the session menu for a session
//   tgroup-header-menu <gid>        titles of the header's context menu
//   tgroup-create <name> <id>…      create a group (NAME has no spaces; `_` reads as a space)   tgroup-add <id> <gid>
//   tgroup-remove <id>              tgroup-rename <gid> <text>   tgroup-ungroup <gid>   tgroup-toggle <gid>
//   tgroup-sheet open <id> | state | tick <unit> | name <text> | confirm | cancel   the Group sheet (unit = session id or s:<split id>)
//   tgroup-filter <index>           leave an agents filter tab selected (0 All, 1 Waiting …)
//   tgroup-ax <gid>                 role / label / expanded of the header view

import AppKit

extension DebugServer {
    func runGroups(_ cmd: String, _ arg: String) -> String? {
        guard cmd.hasPrefix("tgroup-") else { return nil }
        return MainActor.assumeIsolated { runGroupsMain(cmd, arg) }
    }

    @MainActor
    private func runGroupsMain(_ cmd: String, _ arg: String) -> String {
        let c = controller, store = c.store
        let w = arg.split(separator: " ", omittingEmptySubsequences: true).map(String.init)
        func session(_ s: String?) -> SessionModel? { s.flatMap { UInt64($0) }.flatMap { id in store.sessions.first { $0.id == id } } }
        func result(_ err: String?) -> String { err.map { "error: \($0)" } ?? "ok" }
        func enc(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? s }
        switch cmd {
        case "tgroup-state":
            let g = store.loadTerminalGroups().map { g in
                "\(g.id)|c\(g.collapsed ? 1 : 0)|" + store.sessions.filter { g.keys.contains(SplitModel.key($0)) }.map { String($0.id) }.joined(separator: ",") + "|" + enc(g.name)
            }.joined(separator: ";")
            return "groups=[\(g)] enabled=\(c.tgroupsEnabled ? 1 : 0)"
        case "tgroup-rows": return c.agentsPanel.debugRows().joined(separator: "\n")
        case "tgroup-menu":
            guard let s = session(w.first) else { return "error: no session" }
            let m = c.sessionMenu(for: s)
            func item(_ t: String) -> NSMenuItem? { m.items.first { $0.title == t } }
            func on(_ i: NSMenuItem?) -> String { (i?.isEnabled ?? false) ? "on" : "off" }
            let add = item("Add to group")
            let names = add?.submenu?.items.map(\.title).joined(separator: ",") ?? ""
            return "Group…:\(on(item("Group…")))|Add to group:\(on(add))[\(names)]|Remove from group:\(item("Remove from group") == nil ? "absent" : "present")"
        case "tgroup-header-menu": return c.tgroupHeaderMenu(w.first ?? "").items.map(\.title).joined(separator: "|")
        case "tgroup-create":
            guard w.count >= 2 else { return "error: tgroup-create NAME ID…" }
            let ss = w.dropFirst().compactMap { session($0) }
            guard ss.count == w.count - 1 else { return "error: no such session" }
            return result(c.createTerminalGroup(name: w[0].replacingOccurrences(of: "_", with: " "), sessions: ss))
        case "tgroup-add":
            guard w.count == 2, let s = session(w[0]) else { return "error: tgroup-add ID GID" }
            return result(c.addToTerminalGroup(s, gid: w[1]))
        case "tgroup-remove":
            guard let s = session(w.first) else { return "error: no session" }
            c.removeFromTerminalGroup(s); return "ok"
        case "tgroup-rename":
            guard let gid = w.first else { return "error: tgroup-rename GID TEXT" }
            return result(c.renameTerminalGroup(gid, to: arg.dropFirst(gid.count).trimmingCharacters(in: .whitespaces)))
        case "tgroup-ungroup": c.ungroupTerminalGroup(w.first ?? ""); return "ok"
        case "tgroup-toggle": c.toggleTerminalGroup(w.first ?? ""); return "ok"
        case "tgroup-sheet":
            let sub = w.first ?? "", rest = arg.dropFirst(sub.count).trimmingCharacters(in: .whitespaces)
            switch sub {
            case "open":
                guard let s = session(rest.split(separator: " ").first.map(String.init)) else { return "error: no session" }
                return result(c.openGroupSheet(for: s))
            case "state": return Dialogs.shared.groupSheetState()
            case "tick": return Dialogs.shared.groupSheetTick(rest)
            case "name": return Dialogs.shared.groupSheetName(rest)
            case "confirm": return Dialogs.shared.groupSheetConfirm()
            case "cancel": Dialogs.shared.groupSheetCancel(); return "ok"
            default: return "error: tgroup-sheet open|state|tick|name|confirm|cancel"
            }
        case "tgroup-filter": c.agentsPanel.debugSetFilter(Int(w.first ?? "") ?? -1); return "ok"
        case "tgroup-ax":
            c.agentsPanel.reloadNow()
            return c.agentsPanel.debugAX(w.first ?? "") ?? "error: no such group header"
        default: return "error: unknown tgroup command"
        }
    }
}
#endif
