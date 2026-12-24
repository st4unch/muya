// The background agents as the app knows them (docs/prd-background-agents.md, P3): one list for the Agents page and the Control page's bar.
// It reloads when muyad says something changed (`background-changed`), when the connection or the window comes back, and after its own calls. No polling.

import AppKit

@MainActor
final class BackgroundCenter {
    static let changed = Notification.Name("MuyaBackgroundAgentsChanged")
    /// Installing Pi or signing it in moved on.
    nonisolated static let piChanged = Notification.Name("MuyaBackgroundPiChanged")
    unowned let store: Store
    private(set) var agents: [BackgroundAgent] = []
    private(set) var crews: [Crew] = [], runs: [CrewRun] = []
    /// Why the list could not be read, or nil.
    private(set) var problem: String?
    private(set) var loaded = false
    private var revision = 0
    private var coalesce: Timer?
    private var told: Set<String> = []

    nonisolated init(store: Store) {
        self.store = store
        NotificationCenter.default.addObserver(forName: Store.eventNotification, object: store, queue: .main) { [weak self] n in
            if n.userInfo?["name"] as? String == "background-pi-changed" { NotificationCenter.default.post(name: BackgroundCenter.piChanged, object: nil) }
            if n.userInfo?["name"] as? String == "background-crews-changed" { MainActor.assumeIsolated { self?.loadCrews() } }
            guard n.userInfo?["name"] as? String == "background-changed" else { return }
            MainActor.assumeIsolated { self?.soon() }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.didBecomeKeyNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.load() }
        }
    }

    var asks: [BackgroundAsk] { agents.flatMap(\.asks) }

    /// A working agent changes many times in a row: one reload for the burst. The timer is not pushed back, so a steady stream still shows.
    private func soon() {
        guard coalesce == nil else { return }
        coalesce = Timer.scheduledTimer(withTimeInterval: 0.15, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.coalesce = nil; self?.load() }
        }
    }

    func load() {
        revision += 1
        let request = revision
        store.call("background.list") { [weak self] r in
            guard let self, self.revision == request else { return }
            switch r {
            case let .success(v): self.apply(BackgroundAgent.parse(v), problem: nil)
            // Without the daemon nothing can be answered: no stale cards.
            case let .failure(e): self.apply([], problem: describe(e))
            }
            self.store.evaluateAutoAllow()
        }
        loadCrews()
    }

    private var crewRevision = 0, knowsRuns = false
    func loadCrews() {
        crewRevision += 1
        let request = crewRevision
        store.call("background.crews") { [weak self] r in
            guard let self, self.crewRevision == request, case let .success(v) = r else { return }   // an older daemon has none
            let crews = Crew.parse(v), runs = CrewRun.parse(v)
            if self.knowsRuns { CrewsLogic.news(self.runs, runs).forEach(self.store.notifier.crewNews) }
            self.knowsRuns = true
            guard crews != self.crews || runs != self.runs else { return }
            self.crews = crews; self.runs = runs
            NotificationCenter.default.post(name: Self.changed, object: self)
        }
    }

    private func apply(_ next: [BackgroundAgent], problem p: String?) {
        guard next != agents || p != problem || !loaded else { return }
        loaded = true; agents = next; problem = p
        let open = Set(asks.map { "\($0.agentID)/\($0.id)" })
        for a in asks where !told.contains("\(a.agentID)/\(a.id)") { store.notifier.backgroundAsk(a) }
        told = open
        NotificationCenter.default.post(name: Self.changed, object: self)
    }

    /// One operator action; `done` gets the reason when it failed.
    func act(_ method: String, _ params: [String: Any], _ done: @escaping @MainActor (String?) -> Void) {
        store.call("background." + method, params) { [weak self] r in
            if case let .failure(e) = r { done(describe(e)) } else { done(nil) }
            self?.load()
        }
    }
}
