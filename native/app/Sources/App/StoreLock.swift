// Whether the Password Store is locked, for the strip at the bottom of the Control page. No polling: it asks when the
// daemon says so (`muya://vault-locked`, `muya://vault-unlocked`), after a connection, and when a window comes back.

import AppKit

@MainActor
final class StoreLock {
    nonisolated static let changed = Notification.Name("MuyaStoreLockChanged")
    /// There is a store and it is locked. False while nobody knows, and when this Mac has no store yet.
    private(set) var isLocked = false
    private unowned let store: Store
    private var asked = 0

    nonisolated init(store: Store) {
        self.store = store
        let nc = NotificationCenter.default
        nc.addObserver(forName: Store.eventNotification, object: store, queue: .main) { [weak self] n in
            guard let name = n.userInfo?["name"] as? String, name == "muya://vault-locked" || name == "muya://vault-unlocked" else { return }
            MainActor.assumeIsolated { self?.load() }
        }
        for name in [InventoryLogic.connectedNotification, NSWindow.didBecomeKeyNotification] {
            nc.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in MainActor.assumeIsolated { self?.load() } }
        }
    }

    func load() {
        asked += 1
        let mine = asked
        SSHService(rpc: StoreSSHRpc(store: store)).readVaultStatus { [weak self] r in
            // An answer that a later question overtook says nothing any more; without an answer the last one stands.
            guard let self, mine == self.asked, case let .success(st) = r else { return }
            let now = st.initialized && !st.unlocked
            guard now != self.isLocked else { return }
            self.isLocked = now
            NotificationCenter.default.post(name: StoreLock.changed, object: nil)
        }
    }
}
