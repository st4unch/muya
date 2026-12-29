// The background agents as the app knows them (docs/prd-background-agents.md, P3): one list for the Agents page and operator requests.
// It reloads when muyad says something changed (`background-changed`), when the connection or the window comes back, and after its own calls. No polling.

import AppKit

@MainActor
final class BackgroundCenter {
    static let changed = Notification.Name("MuyaBackgroundAgentsChanged")
    /// Installing Pi or signing it in moved on.
    nonisolated static let piChanged = Notification.Name("MuyaBackgroundPiChanged")
    /// The configuration of model providers was read again, or a test moved on.
    nonisolated static let configChanged = Notification.Name("MuyaAgentConfigChanged"), testMoved = Notification.Name("MuyaProviderTestMoved")
    unowned let store: Store
    private(set) var agents: [BackgroundAgent] = []
    private(set) var crews: [Crew] = [], runs: [CrewRun] = []
    /// Why the list could not be read, or nil.
    private(set) var problem: String?
    private(set) var loaded = false
    private var revision = 0
    private var coalesce: Timer?
    private var told: Set<String> = []
    /// `background.config.get` of the last time; kept while it is read again or cannot be read.
    private(set) var config: AgentConfig?
    private(set) var configProblem: String?
    private var configRevision = 0
    private var configWanted = false
    /// The one test that runs or ran last, and who asked for it (a provider id, or "form").
    private(set) var test: ProviderTestRun?
    private(set) var testOwner = ""
    private var early: [[String: Any]] = []
    private var starting = 0

    nonisolated init(store: Store) {
        self.store = store
        NotificationCenter.default.addObserver(forName: Store.eventNotification, object: store, queue: .main) { [weak self] n in
            if n.userInfo?["name"] as? String == "background-pi-changed" { NotificationCenter.default.post(name: BackgroundCenter.piChanged, object: nil) }
            // The idle lock tells only about the store.
            if let name = n.userInfo?["name"] as? String, name == "background-config-changed" || name == "muya://vault-locked" { MainActor.assumeIsolated { self?.configMoved() } }
            if n.userInfo?["name"] as? String == "background-config-test", let raw = n.userInfo?["payload"] as? String {
                MainActor.assumeIsolated { self?.testEvent(raw) }
            }
            if n.userInfo?["name"] as? String == "background-crews-changed" { MainActor.assumeIsolated { self?.loadCrews() } }
            guard n.userInfo?["name"] as? String == "background-changed" else { return }
            MainActor.assumeIsolated { self?.soon() }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.didBecomeKeyNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.load() }
        }
    }

    lazy var requests = RequestCenter(background: self)

    var asks: [BackgroundAsk] { agents.flatMap(\.asks) }
    var questions: [OperatorRequest] {
        asks.map(RequestLogic.ask) + agents.compactMap { agent in
            agent.toolRequest.map { RequestLogic.tools($0, sinceMs: agent.toolWaitSinceMs) }
        }
    }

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
        let open = questions
        for request in open where !told.contains(request.id) { store.notifier.backgroundAsk(request) }
        told = Set(open.map(\.id))
        NotificationCenter.default.post(name: Self.changed, object: self)
    }

    // MARK: Model providers (docs/prd-agent-model-providers.md)

    private func configMoved() { if configWanted { loadConfig() } }

    /// The whole reply of one agent; nil when this `muyad` cannot say it.
    func readReply(_ id: String, _ done: @escaping @MainActor (String?) -> Void) {
        store.call("background.get", ["id": id]) { r in
            if case let .success(v) = r { done((v as? [String: Any])?["lastReply"] as? String) } else { done(nil) }
        }
    }

    private var configWaiters: [() -> Void] = []

    /// Asking also starts Claude Code once, so it runs when something shows the answer, never on a timer.
    func loadConfig(_ then: (() -> Void)? = nil) {
        configWanted = true
        configRevision += 1
        if let then { configWaiters.append(then) }
        let request = configRevision
        store.call("background.config.get") { [weak self] r in
            guard let self else { return }
            // A superseded answer is dropped; who waits is told when the newest one is in.
            guard self.configRevision == request else { return }
            let waiters = self.configWaiters; self.configWaiters = []
            defer { waiters.forEach { $0() } }
            switch r {
            case let .success(v): if let c = AgentConfig(reply: v) { self.config = c; self.configProblem = nil } else { self.configProblem = "The answer could not be read." }
            case let .failure(e): self.configProblem = ConfigFailure(describe(e)).sentence
            }
            NotificationCenter.default.post(name: Self.configChanged, object: self)
        }
    }

    /// One `background.config.*` call; the list is read again afterwards.
    func configure(_ method: String, _ params: [String: Any], reload: Bool = true, _ done: @escaping @MainActor (Any?, ConfigFailure?) -> Void) {
        store.call("background.config." + method, params) { [weak self] r in
            switch r {
            case let .success(v): done(v, nil)
            case let .failure(e): done(nil, ConfigFailure(describe(e)))
            }
            if reload { self?.loadConfig() }
        }
    }

    /// Starts a test; `refused` when the daemon did not take it.
    func startTest(_ owner: String, _ params: [String: Any], refused: @escaping @MainActor (ConfigFailure) -> Void) {
        starting += 1; early = []
        test = ProviderTestRun(testId: ""); testOwner = owner
        NotificationCenter.default.post(name: Self.testMoved, object: self)
        let turn = starting
        store.call("background.config.test", params) { [weak self] r in
            guard let self else { return }
            guard turn == self.starting else {
                // Closed before the test had a name: it must not go on alone.
                if case let .success(v) = r, let id = (v as? [String: Any])?["testId"] as? String {
                    self.store.call("background.config.testCancel", ["testId": id]) { _ in }
                }
                return
            }
            switch r {
            case let .success(v):
                var run = ProviderTestRun(testId: (v as? [String: Any])?["testId"] as? String ?? "")
                self.early.forEach { run.apply($0) }
                self.test = run
            case let .failure(e): self.test = nil; refused(ConfigFailure(describe(e)))
            }
            self.early = []
            NotificationCenter.default.post(name: Self.testMoved, object: self)
        }
    }
    func cancelTest() {
        guard let id = test?.testId, !id.isEmpty, test?.done == false else { return }
        store.call("background.config.testCancel", ["testId": id]) { _ in }
    }
    /// The sheet that waited for a check is gone: an empty id means the operator's own one.
    func endCheck() { store.call("background.config.testCancel", ["testId": ""]) { _ in } }
    func forgetTest(_ owner: String) {
        guard testOwner == owner else { return }
        cancelTest(); test = nil; testOwner = ""; starting += 1
        NotificationCenter.default.post(name: Self.testMoved, object: self)
    }
    /// A test ends with its daemon, which then says nothing more.
    func dropTest() {
        guard test?.done == false else { return }
        test = nil; testOwner = ""; starting += 1
        NotificationCenter.default.post(name: Self.testMoved, object: self)
    }
    private func testEvent(_ raw: String) {
        guard let e = (try? JSONSerialization.jsonObject(with: Data(raw.utf8))) as? [String: Any], var run = test else { return }
        // Events can arrive before the answer that names the test.
        if run.testId.isEmpty { early.append(e); return }
        guard run.apply(e) else { return }
        test = run
        NotificationCenter.default.post(name: Self.testMoved, object: self)
    }

    /// One operator action; `done` gets the reason when it failed.
    func act(_ method: String, _ params: [String: Any], _ done: @escaping @MainActor (String?) -> Void) {
        store.call("background." + method, params) { [weak self] r in
            if case let .failure(e) = r { done(describe(e)) } else { done(nil) }
            self?.load()
        }
    }
}
