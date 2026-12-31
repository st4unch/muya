// The one place the SSH page touches the app's Store: its rpc over muyad, and the Connect hand-off.

import AppKit

/// Adapter: the SSH page's rpc over the app's Store (replies already arrive on the main thread).
@MainActor
final class StoreSSHRpc: SSHRpc {
    unowned let store: Store
    init(store: Store) { self.store = store }
    func call(_ method: String, _ params: [String: Any], done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        let closed = store.connection?.isClosed == true
        store.call(method, params) { r in
            switch r {
            case let .success(v): done(.success(v))
            case let .failure(e):
                let kind: RpcFailure.Kind = { switch e { case .server(code: "rpc", _): .refused; case .notConnected: .neverSent; default: closed ? .neverSent : .noAnswer } }()
                done(.failure(RpcFailure(message: describe(e), kind: kind)))
            }
        }
    }
}

/// Tells the daemon that the operator uses Muya (it also counts input in other apps itself: muyad `vault_idle`), and refreshes the page when the daemon says it locked or was unlocked (`muya://vault-locked`, `muya://vault-unlocked`).
@MainActor
final class VaultIdleBridge: NSObject {
    private weak var store: Store?
    private weak var hub: SSHHubPage?
    private var lastPing = Date.distantPast
    private var monitor: Any?
    /// One ping per 20 s is plenty for a 15-minute limit.
    static let pingEvery: TimeInterval = 20

    init(store: Store, hub: SSHHubPage) {
        self.store = store; self.hub = hub
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(daemonEvent(_:)), name: Store.eventNotification, object: store)
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.mouseMoved, .leftMouseDown, .rightMouseDown, .keyDown, .scrollWheel]) { [weak self] e in
            MainActor.assumeIsolated { self?.interaction() }
            return e
        }
    }

    func interaction(now: Date = Date()) {
        guard now.timeIntervalSince(lastPing) >= Self.pingEvery else { return }
        lastPing = now
        store?.call("vault.activity") { _ in }
    }

    @objc private func daemonEvent(_ n: Notification) {
        switch n.userInfo?["name"] as? String {
        case "muya://vault-locked": hub?.vaultWasLocked()
        case "muya://vault-unlocked": hub?.vaultWasUnlocked()
        default: break
        }
    }
}

enum SSHPageFactory {
    nonisolated(unsafe) private static var bridge: VaultIdleBridge?
    /// The page wired to the running app: rpc over the Store, Connect opens a terminal session that runs `ssh`.
    /// Called from MainController (main thread, not annotated), hence assumeIsolated.
    /// `showTerminal` brings the Control page up: a Connect that only selected the tab left the operator on the SSH page,
    /// thinking nothing opened (classic switched to the terminal, App.tsx openSshServer).
    static func make(store: Store, showTerminal: @escaping () -> Void = {}) -> SSHHubPage {
        return MainActor.assumeIsolated {
            let hub = SSHHubPage(rpc: StoreSSHRpc(store: store), terminalSize: { (store.grid.cols, store.grid.rows) }, focusSession: { id in
                store.selectWhenAdopted(id)
                showTerminal()
            })
            bridge = VaultIdleBridge(store: store, hub: hub)
            return hub
        }
    }
}
