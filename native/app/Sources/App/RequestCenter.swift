import AppKit

@MainActor
final class RequestCenter: NSObject {
    static let changed = Notification.Name("MuyaOperatorRequestsChanged")
    unowned let background: BackgroundCenter
    private var service: ResourcesService?
    private var serverRows: [[String: Any]] = []
    private var calls: [ToolPolicyLogic.PendingCall] = []
    private var revision = 0
    private var order = RequestLogic.Order()
    private var errors: [String: String] = [:]
    private var busy: Set<String> = []
    private var answered: Set<String> = []
    private var expiry: Timer?
    private var lookup: [String: OperatorRequest] = [:]
    private(set) var requests: [OperatorRequest] = []
    var review: ((OperatorRequest) -> Void)?
    var standingConfirmation: AskSheet?
    var unlockStore: (() -> Void)?
    var extraAction: ((OperatorRequest, String) -> Void)?
    private var afterLoad: [(Bool, Bool) -> Void] = []
    private var arrived: [String: Date] = [:]
    /// Where the host of a proposal is, by the version that was looked up.
    private var places: [String: String] = [:]
    /// When the list last changed, and cards may have moved.
    private(set) var changedAt: Date?

    init(background: BackgroundCenter) {
        self.background = background
        super.init()
        let nc = NotificationCenter.default
        nc.addObserver(self, selector: #selector(rebuild), name: BackgroundCenter.changed, object: background)
        nc.addObserver(self, selector: #selector(rebuild), name: BackgroundCenter.configChanged, object: nil)
        nc.addObserver(self, selector: #selector(noticed(_:)), name: .gatewayNotice, object: nil)
        nc.addObserver(self, selector: #selector(windowFocused), name: NSWindow.didBecomeKeyNotification, object: nil)
        rebuild()
    }

    func connect(_ service: ResourcesService) {
        self.service = service
        load()
        background.loadConfig()
    }

    @objc private func noticed(_ note: Notification) {
        if let id = note.userInfo?["requestArrived"] as? String {
            arrived[id] = arrived[id] ?? Date()
        }
        load()
    }
    @objc private func windowFocused() { load() }

    func load(then done: ((Bool, Bool) -> Void)? = nil) {
        guard let service else { done?(false, false); return }
        if let done { afterLoad.append(done) }
        revision += 1
        let current = revision
        service.gateway("servers", [:]) { [weak self] reply in
            guard let self, revision == current else { return }
            let serversRead: Bool
            if case .success(let value) = reply, let rows = (value as? [String: Any])?["servers"] as? [[String: Any]] {
                serverRows = rows; serversRead = true
            } else { serversRead = false }
            // Publish both results together so the initial snapshot is ordered across servers and calls.
            service.gateway("calls_pending", [:]) { [weak self] reply in
                guard let self, revision == current else { return }
                let callsRead: Bool
                if case .success(let value) = reply { calls = ToolPolicyLogic.parseCalls(value); callsRead = true }
                else { callsRead = false }
                self.rebuild()
                let callbacks = afterLoad; afterLoad.removeAll(); callbacks.forEach { $0(serversRead, callsRead) }
            }
        }
    }

    func who(_ session: String) -> String? {
        guard !session.isEmpty else { return nil }
        if session.hasPrefix("background:") {
            return background.agents.first { $0.id == String(session.dropFirst("background:".count)) }?.name
        }
        let tab = RequestLogic.tab(session)
        return background.store.sessions.first { String($0.id) == tab ?? session || $0.screen?.agentSessionId == session }?.name
    }

    @objc func rebuild() {
        let live = ToolPolicyLogic.live(calls, now: Date())
        let servers = serverRows.compactMap { row -> OperatorRequest? in
            RequestLogic.server(row, who: who)
        }
        let providers = background.configProblem == nil && background.config?.readOnly == nil ? (background.config?.providers ?? []).filter { $0.approval == "pending" } : []
        let next = servers + live.map { RequestLogic.call($0, who: who) } + background.questions + providers.map { RequestLogic.provider($0, place: places[$0.rev], who: who) }
            + [RequestLogic.storeWait(background.agents)].compactMap { $0 }
        places = places.filter { rev, _ in providers.contains { $0.rev == rev } }
        let ids = Set(next.map(\.id))
        errors = errors.filter { ids.contains($0.key) }
        answered = answered.intersection(next.map(Self.version))
        // Events can arrive before the next snapshot. Retire their hints once the request resolves.
        let gone = Set(requests.map(\.id)).subtracting(ids)
        for id in gone { arrived[id] = nil }
        lookup = [:]
        for var r in next where !answered.contains(Self.version(r)) {
            r.error = errors[r.id] ?? r.error
            lookup[r.id] = r
        }
        let updated = order.update(next.filter { lookup[$0.id] != nil }.map { ($0.id, $0.created ?? arrived[$0.id] ?? $0.expires?.addingTimeInterval(-45)) }).compactMap { lookup[$0] }
        defer { scheduleExpiry(live) }
        guard updated != requests else { return }
        requests = updated
        changedAt = Date()
        publish()
    }

    private func publish() { NotificationCenter.default.post(name: Self.changed, object: self) }
    func testRequest(server: String, tool: String) -> OperatorRequest? {
        calls.lazy.filter { $0.server == server && $0.tool == tool && $0.session == "muya-app" }
            .compactMap { self.lookup["call:" + $0.id] }.first
    }
    func request(_ id: String) -> OperatorRequest? { lookup[id] }
    func isBusy(_ id: String) -> Bool { busy.contains(id) }
    /// A request that changed after the answer is a new one.
    private static func version(_ r: OperatorRequest) -> String { r.id + "#" + r.hash }

    /// Only after the operator pressed Approve. On the internet the approval goes on, as the card said; any other
    /// place is shown first and needs another press.
    private func lookUp(_ r: OperatorRequest) {
        begin(r.id)
        background.configure("place", ["id": r.target], reload: false) { [weak self] v, e in
            guard let self else { return }
            let place = (v as? [String: Any])?["place"] as? String
            places[r.hash] = place
            if place == "internet" { busy.remove(r.id); answerProvider(r, allow: true); return }
            finish(r, error: place.map { "The address leads to: \(AgentConfigLogic.place($0)). Look at the request again." } ?? e?.sentence ?? "The address could not be looked up.")
        }
    }

    /// The same steps as in the form: a check with exactly what was shown, then the approval that names this check.
    private func answerProvider(_ r: OperatorRequest, allow: Bool) {
        guard allow else {
            begin(r.id)
            background.configure("reject", ["id": r.target]) { [weak self] _, e in self?.finish(r, error: e?.sentence) }
            return
        }
        guard let p = background.config?.provider(r.target), p.rev == r.hash else { load(); return }
        guard let place = places[r.hash] else { lookUp(r); return }
        begin(r.id)
        var params: [String: Any] = ["id": r.target, "shown": r.hash, "place": place, "provider": [String: Any]()]
        if p.auth != "none", let entry = p.suggestedKey { params["keyFrom"] = entry }
        background.configure("check", params, reload: false) { [weak self] v, e in
            guard let self else { return }
            let check = v.flatMap(ProviderCheck.init(reply:))
            guard let check, check.passed else {
                finish(r, error: (e?.sentence ?? check?.why ?? "The answer of the check could not be read.") + " Open Review to change it.")
                return
            }
            params["checkId"] = check.id
            background.configure("approve", params) { [weak self] _, e in self?.finish(r, error: e?.sentence) }
        }
    }

    private func scheduleExpiry(_ calls: [ToolPolicyLogic.PendingCall]) {
        expiry?.invalidate(); expiry = nil
        guard let next = calls.compactMap(\.expiresAt).min() else { return }
        expiry = Timer.scheduledTimer(withTimeInterval: max(0.01, next.timeIntervalSinceNow), repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.rebuild() }
        }
    }

    func canAlwaysAllow(_ r: OperatorRequest) -> Bool {
        guard !isBusy(r.id), let current = lookup[r.id], let scope = r.standingScope else { return false }
        return current.hash == r.hash && current.standingScope == scope
    }

    func answer(_ r: OperatorRequest, allow: Bool, standing: Bool = false) {
        guard !isBusy(r.id), allow ? r.approveTitle != nil : r.rejectTitle != nil else { return }
        if standing && !(allow && canAlwaysAllow(r)) { return }
        if let ask = r.toolRequest {
            guard lookup[r.id]?.toolRequest == ask else { return }
            begin(r.id)
            background.act(allow ? "tools_approve" : "tools_reject", ask.answerParams) { [weak self] why in
                self?.finish(r, error: why)
            }
            return
        }
        if r.kind == .ask {
            guard let agent = r.owner else { return }
            begin(r.id)
            background.act("answer", ["id": agent, "askId": r.hash, "allow": allow]) { [weak self] why in
                self?.finish(r, error: why)
            }
            return
        }
        if r.kind == .provider { return answerProvider(r, allow: allow) }
        guard let service else { return }
        var params: [String: Any]
        let method: String
        switch r.kind {
        case .server:
            method = allow ? "server_approve" : "server_reject"
            params = allow ? ["name": r.target, "consentHash": r.hash] : ["name": r.target]
        case .call:
            method = "call_decide"
            params = ["id": r.target, "hash": r.hash, "allow": allow]
        default: return
        }
        if standing { params["allow"] = true }
        begin(r.id)
        service.gateway(method, params) { [weak self] result in
            guard let self else { return }
            defer { if standing { NotificationCenter.default.post(name: .gatewayRulesChanged, object: nil) } }
            switch result {
            case .success:
                finish(r, error: nil)
                let info = r.kind == .server ? ["body": "\(allow ? "Approved" : "Rejected") \(r.name)."] : ["callDecided": r.target]
                NotificationCenter.default.post(name: .gatewayNotice, object: nil, userInfo: info)
            case .failure(let error):
                if allow, error.message.hasPrefix("vault_locked"), let unlockStore {
                    // Nothing was approved. The dialog says why; the card stays as it was for the next press.
                    busy.remove(r.id); errors[r.id] = nil
                    rebuild(); publish()
                    unlockStore()
                } else { finish(r, error: error.message) }
                load()
            }
        }
    }

    private func begin(_ id: String) { busy.insert(id); publish() }
    private func finish(_ r: OperatorRequest, error: String?) {
        busy.remove(r.id)
        errors[r.id] = error.map(RequestLogic.sentence)
        if error == nil { answered.insert(Self.version(r)) }
        rebuild()
        publish()
    }

    #if MUYA_TEST_HOOKS
    var debugCalls: [[String: Any]] {
        ToolPolicyLogic.live(calls, now: Date()).filter { lookup["call:" + $0.id] != nil }.map {
            ["id": $0.id, "server": $0.server, "tool": $0.tool, "alias": $0.alias, "session": $0.session, "arguments": $0.arguments, "hash": $0.hash,
             "expires": ToolPolicyLogic.expiryText($0, now: Date()), "error": errors["call:" + $0.id] ?? ""]
        }
    }
    #endif
}
