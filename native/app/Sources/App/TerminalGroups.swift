// Terminal groups of the agent list (PRD terminal-groups): the controller side. Every action loads the stored groups, asks
// `TerminalGroupLogic` for the next ones, stores them (`Store.saveTerminalGroups` runs `absorb`) and reloads the list.

import AppKit

extension MainController {
    /// "Group…" and "Add to group" need a uuid-keyed, writable `session-ui.json` (no uuid daemon, or a newer schema, means no groups).
    var tgroupsEnabled: Bool { store.uiMigrated && !Store.disableUUID && !store.uiFile.readOnly }

    /// A session stands for its whole stored split: every key of the unit (stored panes, live or not).
    func tgroupKeys(of s: SessionModel) -> [String] {
        let k = SplitModel.key(s)
        return SplitLogic.groupOf(store.loadGroups(), k)?.keys ?? [k]
    }

    func tgroupOf(_ s: SessionModel) -> TerminalGroup? { TerminalGroupLogic.groupOf(store.loadTerminalGroups(), SplitModel.key(s)) }

    private func commitTGroups(_ next: [TerminalGroup]) {
        store.saveTerminalGroups(next)
        agentsPanel.reload()
    }

    /// The sheet's confirm path (Phase 2) and `tgroup-create`. Returns nil on success, else the reason.
    @discardableResult
    func createTerminalGroup(name: String, sessions: [SessionModel]) -> String? {
        guard tgroupsEnabled else { return "terminal groups are unavailable (no uuid keys or a read-only session-ui.json)" }
        var keys: [String] = []
        for s in sessions { keys += tgroupKeys(of: s) }
        guard let next = TerminalGroupLogic.create(store.loadTerminalGroups(), name: name, keys: keys, newId: UUID().uuidString.lowercased()) else {
            return "needs a name and at least one terminal"
        }
        commitTGroups(next)
        return nil
    }

    /// "Add to group": the session's unit joins group `gid` and leaves any other.
    @discardableResult
    func addToTerminalGroup(_ s: SessionModel, gid: String) -> String? {
        guard tgroupsEnabled else { return "terminal groups are unavailable (no uuid keys or a read-only session-ui.json)" }
        var groups = store.loadTerminalGroups()
        guard groups.contains(where: { $0.id == gid }) else { return "no such group" }
        var changed = false
        for k in tgroupKeys(of: s) { if let n = TerminalGroupLogic.add(groups, key: k, to: gid) { groups = n; changed = true } }
        if changed { commitTGroups(groups) }
        return nil
    }

    func removeFromTerminalGroup(_ s: SessionModel) {
        commitTGroups(TerminalGroupLogic.removeUnit(store.loadTerminalGroups(), key: SplitModel.key(s), splits: store.loadGroups()))
    }

    @discardableResult
    func renameTerminalGroup(_ gid: String, to name: String) -> String? {
        guard let next = TerminalGroupLogic.rename(store.loadTerminalGroups(), id: gid, to: name) else { return "no such group or empty name" }
        commitTGroups(next)
        return nil
    }

    func ungroupTerminalGroup(_ gid: String) { commitTGroups(TerminalGroupLogic.ungroup(store.loadTerminalGroups(), id: gid)) }
    func toggleTerminalGroup(_ gid: String) { commitTGroups(TerminalGroupLogic.toggle(store.loadTerminalGroups(), id: gid)) }

    func renameTerminalGroupDialog(_ gid: String) {
        guard let g = store.loadTerminalGroups().first(where: { $0.id == gid }) else { return }
        Dialogs.shared.rename(over: window, title: "Rename group", current: g.name) { [weak self] name in self?.renameTerminalGroup(gid, to: name) }
    }

    /// "Ungroup" says how many terminals it releases when some members sit outside the active workspace scope.
    func tgroupHeaderMenu(_ gid: String) -> NSMenu {
        let m = NSMenu()
        guard let g = store.loadTerminalGroups().first(where: { $0.id == gid }) else { return m }
        let inScope = Set(store.scopedSessions.map { SplitModel.key($0) })
        let title = g.keys.allSatisfy(inScope.contains) ? "Ungroup" : "Ungroup (\(g.keys.count) terminals)"
        m.addItem(BlockMenuItem(title: "Rename group…") { [weak self] in self?.renameTerminalGroupDialog(gid) })
        m.addItem(BlockMenuItem(title: title) { [weak self] in self?.ungroupTerminalGroup(gid) })
        return m
    }

    /// The three items after "Schedule…" of the session menu. "Group…" opens the sheet (Phase 2); it is a no-op until then.
    func addTerminalGroupItems(to m: NSMenu, for s: SessionModel) {
        let on = tgroupsEnabled
        let groups = store.loadTerminalGroups()
        let mine = TerminalGroupLogic.groupOf(groups, SplitModel.key(s))
        let g = BlockMenuItem(title: "Group…") { [weak self] in self?.openGroupSheet(for: s) }
        g.isEnabled = on
        m.addItem(g)
        let others = groups.filter { $0.id != mine?.id }
        let add = NSMenuItem(title: "Add to group", action: nil, keyEquivalent: "")
        let sub = NSMenu()
        for t in others { sub.addItem(BlockMenuItem(title: t.name) { [weak self] in self?.addToTerminalGroup(s, gid: t.id) }) }
        add.submenu = sub
        add.isEnabled = on && !others.isEmpty
        m.addItem(add)
        if mine != nil { m.addItem(BlockMenuItem(title: "Remove from group") { [weak self] in self?.removeFromTerminalGroup(s) }) }
    }

    /// The Group sheet arrives in Phase 2.
    func openGroupSheet(for s: SessionModel) {}
}
