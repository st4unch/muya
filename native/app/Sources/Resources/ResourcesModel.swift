// The loaded data of the Resources and MCP pages (PRD ui5016 D4): one model, two pages. It owns the `resources.list`
// result, the inventory snapshot and its mode, the load sequence number and the daemon-event / connect observers, so one
// daemon event costs one RPC and one parse. A page keeps its own tab, query, compare, selection and render-skip state and
// runs its own `render()` when the model says it changed.

import AppKit

@MainActor
final class ResourcesModel {
    private let service: ResourcesService
    private(set) var resources = ClaudeResources()
    private(set) var loading = false
    private(set) var error: String?
    private(set) var inventory: InventorySnapshot?
    private(set) var inventoryMode: InventoryMode = .inventory
    private(set) var inventoryLoading = false
    private(set) var inventoryError: String?
    /// The Workspace filter is shared by both pages (PRD C1/AS14).
    private(set) var workspace: String?
    /// `resources.inventory` loads started (the `inv-perf` test hook reads it).
    private(set) var loads = 0
    /// The raw answers `inv-raw` fetched (debug only reads them).
    var rawReplies: [String: String] = [:]
    private var inventorySeq = 0
    private var changeHandlers: [() -> Void] = []
    private var connectHandlers: [() -> Void] = []

    init(service: ResourcesService) {
        self.service = service
        reload()
        loadInventory()
        let nc = NotificationCenter.default
        nc.addObserver(self, selector: #selector(daemonEvent(_:)), name: Store.eventNotification, object: nil)
        nc.addObserver(self, selector: #selector(daemonConnected), name: InventoryLogic.connectedNotification, object: nil)
    }

    /// A page asks to hear about every change of the model (it then renders) and about a (re)connect to the daemon.
    func observe(change: @escaping () -> Void, connect: @escaping () -> Void) { changeHandlers.append(change); connectHandlers.append(connect) }
    private func notify() { for h in changeHandlers { h() } }

    func reload() {
        loading = true; error = nil; notify()
        service.list { [weak self] r in
            guard let self else { return }
            self.loading = false
            switch r {
            case let .success(res): self.resources = res
            case let .failure(e): self.error = e.message
            }
            self.notify()
        }
    }

    /// Loads `resources.inventory`; the legacy `reload()` above is untouched. A reply replaces the model whatever its generation.
    func loadInventory() {
        inventorySeq += 1; loads += 1; let seq = inventorySeq
        inventoryLoading = inventory == nil
        service.inventory { [weak self] r in
            guard let self, seq == self.inventorySeq else { return }
            self.inventoryLoading = false
            switch r {
            case let .success(snap):
                self.inventoryMode = InventoryLogic.mode(errorMessage: nil, enabled: snap.enabled)
                self.inventoryError = nil
                self.inventory = self.inventoryMode == .inventory ? snap : nil
            case let .failure(e):
                self.inventoryMode = InventoryLogic.mode(errorMessage: e.message, enabled: nil)
                if self.inventoryMode == .inventory { self.inventoryError = e.message } else { self.inventory = nil }
            }
            self.notify()
        }
    }

    /// The Refresh button: a manual scan; the change event (or this reply's number) brings the new rows.
    func refreshInventory() {
        guard inventoryMode == .inventory else { loadInventory(); return }
        service.inventoryRefresh { [weak self] r in
            guard let self else { return }
            switch r {
            case let .success(g): if !InventoryLogic.skipsReload(refreshReply: g, held: self.inventory?.generation) { self.loadInventory() }
            case let .failure(e): self.inventoryMode = InventoryLogic.mode(errorMessage: e.message, enabled: nil); self.loadInventory()
            }
        }
    }

    func setWorkspace(_ root: String?) { workspace = root; notify() }

    func fetchRaw(_ name: String) {
        rawReplies[name] = nil
        service.raw(name == "list" ? "resources.list" : "resources.inventory") { [weak self] r in
            switch r { case let .success(t): self?.rawReplies[name] = t; case let .failure(e): self?.rawReplies[name] = "error: \(e.message)" }
        }
    }

    @objc private func daemonEvent(_ n: Notification) {
        guard let name = n.userInfo?["name"] as? String, InventoryLogic.reloads(onEvent: name) else { return }
        loadInventory()
    }

    @objc private func daemonConnected() { loadInventory(); for h in connectHandlers { h() } }
}
