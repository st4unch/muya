// App half of bringing open sessions to the new version (docs/prd-session-refresh.md): asks muyad which tabs have
// something to do, keeps the answer, and asks before anything restarts.

import AppKit

final class RefreshTracker {
    var rows: [RefreshRow] = []
    var hold = RefreshHold()
    var unsupported = false
    var timer: Timer?
    // Only the answer to the latest question counts.
    var revision = 0
}

extension Store {
    func refreshRow(_ s: SessionModel) -> RefreshRow? { s.uuid.flatMap { u in refresh.rows.first { $0.uuid == u } } }

    /// Every new link: a muyad that did not know the method may have been replaced.
    func refreshKick() {
        refresh.unsupported = false
        refresh.revision += 1
        setRefreshRows([])
        refresh.timer?.invalidate()
        let t = Timer.scheduledTimer(withTimeInterval: RefreshLogic.poll, repeats: true) { [weak self] _ in
            guard let self, self.windowActive else { return }
            self.refreshAsk()
        }
        t.tolerance = RefreshLogic.poll / 5
        refresh.timer = t
        refreshAsk()
    }

    func refreshAsk() {
        guard connected, mockMode || connection != nil, !refresh.unsupported else { return }
        refresh.revision += 1
        let revision = refresh.revision
        call("refresh.status") { [weak self] r in
            guard let self, self.refresh.revision == revision else { return }
            switch r {
            case let .success(v): if let rows = RefreshLogic.parse(v) { self.setRefreshRows(rows) }
            case let .failure(e):
                if describe(e).contains("unknown method") { self.refresh.unsupported = true; self.refresh.timer?.invalidate(); self.setRefreshRows([]) }
            }
        }
    }

    private func setRefreshRows(_ rows: [RefreshRow]) {
        refresh.hold.update(rows, now: ProcessInfo.processInfo.systemUptime)
        let old = refresh.rows
        guard rows != old else { return }
        refresh.rows = rows
        for s in sessions where old.first(where: { $0.uuid == s.uuid }) != refreshRow(s) { delegate?.store(self, didUpdate: s) }
    }

    func refreshAct(_ uuid: String, _ action: RefreshAction, done: (@MainActor (Result<Any, ClientError>) -> Void)? = nil) {
        let method: String, params: [String: Any]
        switch action {
        case .cancel: return
        case .cancelWaiting, .dismiss: (method, params) = ("refresh.cancel", ["uuid": uuid])
        case .whenIdle, .restartNow, .tryAgain: (method, params) = ("refresh.now", ["uuid": uuid, "whenIdle": action == .whenIdle])
        }
        refreshSend(method, params, done: done)
    }

    fileprivate func refreshSend(_ method: String, _ params: [String: Any], done: (@MainActor (Result<Any, ClientError>) -> Void)? = nil) {
        call(method, params) { [weak self] r in
            if case let .failure(e) = r { Toasts.center?.show(title: "Could not restart", message: describe(e), seconds: 8) }
            self?.refreshAsk()
            done?(r)
        }
    }
}

extension Store {
    private static let hiddenKey = "muya.refreshHidden"
    var refreshBar: RefreshBar? { RefreshLogic.bar(refresh.rows, hidden: (prefs.get(Self.hiddenKey) as? String) ?? "") }
    func refreshHide() { prefs.set(Self.hiddenKey, RefreshLogic.target(refresh.rows)); sessions.forEach { delegate?.store(self, didUpdate: $0) } }

    func refreshAll(_ action: RefreshAction) {
        switch action {
        case .whenIdle, .restartNow: refreshSend("refresh.all", ["now": action == .restartNow])
        case .cancelWaiting: refreshSend("refresh.cancel", [:])
        default: break
        }
    }
}

extension MainController {
    func refreshBarPressed() {
        guard let a = store.refreshBar?.button else { return }
        switch a {
        case .restartNow:
            if let d = RefreshLogic.allDialog(store.refresh.rows) {
                Dialogs.shared.choose(over: window, title: d.title, message: d.text, buttons: d.buttons.map { a in (a.title, { [weak self] in self?.store.refreshAll(a) }) })
            } else if let s = store.sessions.first(where: { store.refreshRow($0)?.state == .ready }) { refreshDialog(s) }
        case .tryAgain: if let s = store.sessions.first(where: { store.refreshRow($0)?.state == .failed }) { store.select(s); refreshDialog(s) }
        default: store.refreshAll(a)
        }
    }

    func refreshDialog(_ s: SessionModel) {
        guard let row = store.refreshRow(s), let d = RefreshLogic.dialog(row) else { return }
        Dialogs.shared.choose(over: window, title: d.title, message: d.text, buttons: d.buttons.map { a in (a.title, { [weak self] in self?.store.refreshAct(row.uuid, a) }) })
    }

    func addRefreshItems(to m: NSMenu, for s: SessionModel) {
        guard let row = store.refreshRow(s) else { return }
        for e in RefreshLogic.menu(row) {
            m.addItem(BlockMenuItem(title: e.title) { [weak self] in
                if let a = e.action { self?.store.refreshAct(row.uuid, a) } else { self?.refreshDialog(s) }
            })
        }
    }
}
