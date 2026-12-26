import AppKit

/// The MCP page's server data and the actions on a server. It is not drawn: `McpServersView` lists `serverRows` and the
/// inspector calls the actions here. Every load and reply ends in `onChange`.
@MainActor
final class GatewayManager: NSObject {
    let service: ResourcesService
    /// The window the sheets and confirmations attach to (the page's window).
    var hostWindow: () -> NSWindow? = { nil }
    private var window: NSWindow? { hostWindow() }
    private(set) var notice = ""
    private var revision = 0
    private(set) var records: [[String: Any]] = []
    private(set) var editor: McpServerEditor?
    private(set) var auditSheet: GatewayAuditSheet?
    private(set) var importSheet: McpImportSheet?
    private(set) var hooksSheet: GatewayHooksSheet?
    private var healthRequested = false
    private var health: [McpHealthKey: String] = [:]
    private(set) var clientRows: [[String: Any]] = []
    /// True until the first `servers` reply (or its failure) arrived.
    private(set) var loading = true
    private(set) var loadError: String?
    /// The servers, clients or notice changed: the lists redraw.
    var onChange: (() -> Void)?
    /// The built-in entry, the managed servers and the other clients' servers, in the list's stable order.
    var serverRows: [McpRow] { McpPageLogic.rows(servers: records, clients: clientRows, health: health) }

    init(service: ResourcesService) {
        self.service = service
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(notice(_:)), name: .gatewayNotice, object: nil)
    }

    @objc private func notice(_ notification: Notification) {
        if let body = notification.userInfo?["body"] as? String {
            note(body)
            load()
        }
    }

    /// What the notice is: something to look at, or only word that a thing was done.
    private(set) var noticeTone = McpTone.warn
    func note(_ text: String, tone: McpTone = .warn) {
        notice = text; noticeTone = tone
        onChange?()
    }

    func load(refreshHealth: Bool = false) {
        revision += 1
        let request = revision
        service.gateway("servers", [:]) { [weak self] reply in
            guard let self, self.revision == request else { return }
            if case let .failure(error) = reply { self.loading = false; self.loadError = error.message }
            self.apply(reply)
        }
        service.gateway("client_entries", [:]) { [weak self] reply in
            guard let self, self.revision == request else { return }
            if case let .success(value) = reply {
                self.clientRows = (value as? [String: Any])?["clients"] as? [[String: Any]] ?? []
                self.onChange?()
                if refreshHealth || !self.healthRequested { self.refreshClientHealth() }
            }
        }
    }

    // MARK: Test Connection

    /// The last test of a server, by row key. It lives as long as the page.
    struct TestResult: Equatable { var running = false, tone = McpTone.neutral, text = "", at = Date() }
    private(set) var tests: [String: TestResult] = [:]

    /// A server Muya runs is asked for its tools, which starts it when it is not running. For Claude's servers Claude is asked.
    func test(_ r: McpRow) {
        guard tests[r.key]?.running != true, McpTableLogic.actions(r).contains(.test) else { return }
        tests[r.key] = TestResult(running: true, text: "Testing…"); onChange?()
        func done(_ tone: McpTone, _ text: String) { tests[r.key] = TestResult(tone: tone, text: text) }
        if r.kind == .client {
            refreshClientHealth { [weak self] error in
                guard let self else { return }
                let project = r.clientSource?["project"] as? String
                if let error { done(.danger, error) }
                else if let raw = self.health[McpHealthKey(name: r.name, project: project)] { let s = McpPageLogic.healthStatus(raw); done(s.tone, "Claude reports: \(s.text).") }
                else { done(.neutral, "Claude did not report on this server.") }
                self.onChange?()
            }
            return
        }
        service.gateway("server_discover", ["name": r.name]) { [weak self] reply in
            guard let self else { return }
            switch reply {
            case .failure(let e): done(.danger, e.message); self.load()
            case .success(let v):
                let entry = ((v as? [String: Any])?["servers"] as? [[String: Any]])?.first { ($0["definition"] as? [String: Any])?["name"] as? String == r.name }
                let n = entry?["toolCount"] as? Int ?? 0, tools = "\(n) tool\(n == 1 ? "" : "s")"
                // The daemon leaves a server that runs alone and stops one it started for this.
                if entry?["status"] as? String == "running" { done(.neutral, "Already running. It was not contacted again. \(tools) known.") } else { done(.ok, "Connected. It offers \(tools).") }
                self.apply(reply)
            }
            self.onChange?()
        }
    }

    /// The definition with everything that looks like a credential hidden. Entries of the Password Store appear by name only.
    func copyConfiguration(_ r: McpRow) {
        guard let d = r.definition else { return }
        McpUI.put(McpTableLogic.json(McpTableLogic.safeDefinition(d)))
        note("The configuration of \(r.name) was copied. Check for credentials before sharing.", tone: .neutral)
    }

    private func refreshClientHealth(done: @escaping (String?) -> Void = { _ in }) {
        guard clientRows.contains(where: { ($0["source"] as? [String: Any])?["client"] as? String == "claude" }) else { return done(nil) }
        healthRequested = true
        service.gateway("client_health", [:]) { [weak self] reply in
            guard let self else { return }
            guard case let .success(value) = reply, let payload = value as? [String: Any], let rows = payload["health"] as? [[String: String]] else {
                if case let .failure(e) = reply { done(e.message) } else { done("Claude's answer could not be read.") }
                return
            }
            self.health = rows.reduce(into: [:]) { result, row in
                if let name = row["name"], let status = row["status"] {
                    result[McpHealthKey(name: name, project: row["project"])] = status
                }
            }
            done(nil)
            self.onChange?()
        }
    }

    func apply(_ reply: Result<Any, RpcFailure>) {
        switch reply {
        case .failure(let error): note(error.message)
        case .success(let value):
            guard let payload = value as? [String: Any] else { return }
            loading = false
            loadError = nil
            records = payload["servers"] as? [[String: Any]] ?? []
            if let warning = payload["discoveryWarning"] as? String, !warning.isEmpty { notice = warning; noticeTone = .warn }
            onChange?()
        }
    }

    /// "Connects to <host>" or "Runs <program> <args>", then the vault secret NAMES it wants and how each is sent.
    static func wantsText(_ wants: [String: Any]) -> String {
        var lines: [String] = []
        if let host = wants["host"] as? String {
            let network = (wants["network"] as? String).map { " (\($0))" } ?? ""
            lines.append("Connects to \(host)\(network)")
        } else if let program = wants["program"] as? String {
            let args = (wants["args"] as? [String] ?? []).joined(separator: " ")
            lines.append("Runs \(program)\(args.isEmpty ? "" : " " + args)")
        }
        let secrets = (wants["secrets"] as? [[String: Any]] ?? []).compactMap { item -> String? in
            guard let name = item["name"] as? String, let how = item["sendAs"] as? String else { return nil }
            return "\(name) (\(how))"
        }
        lines.append(secrets.isEmpty ? "Wants no vault secret" : "Wants vault secret: " + secrets.joined(separator: ", "))
        return lines.joined(separator: "\n")
    }

    private func clientStatus(_ item: [String: Any]) -> String {
        guard let source = item["source"] as? [String: Any],
              let sourceName = source["name"] as? String,
              let client = source["client"] as? String else { return "" }
        let kind = item["kind"] as? String == "stdio" ? "Local command" : "Remote"
        let scope = (source["project"] as? String).map { "Local · " + URL(fileURLWithPath: $0).lastPathComponent } ?? "User"
        var pieces = ["Managed by " + client.capitalized, scope, kind]
        if item["enabled"] as? Bool == false {
            pieces.append("Disabled")
        } else if client == "claude", let status = health[McpHealthKey(name: sourceName, project: source["project"] as? String)] {
            pieces.append(status.replacingOccurrences(of: "_", with: " ").capitalized)
        }
        if client == "opencode" {
            pieces.append("Calls are not audited")
        } else if item["audited"] as? Bool == true {
            pieces.append("Audit hook installed")
        }
        return pieces.joined(separator: " · ")
    }

    func openHooks() {
        guard let window, window.attachedSheet == nil else { return }
        let sheet = GatewayHooksSheet(service: service) { [weak self] in self?.load() }
        hooksSheet = sheet
        sheet.present(on: window)
    }

    /// The switch of a managed server. `done(false)` lets the row put its switch back; the error is the page notice.
    func setEnabled(_ name: String, _ enabled: Bool, done: @escaping (Bool) -> Void = { _ in }) {
        service.gateway("server_enabled", ["name": name, "enabled": enabled]) { [weak self] reply in
            if case .failure = reply { done(false) } else { done(true) }
            self?.apply(reply)
            self?.load()
        }
    }

    /// The switch of a Codex or OpenCode entry. Same contract as `setEnabled`.
    func setClientEnabled(_ source: [String: Any], _ enabled: Bool, done: @escaping (Bool) -> Void = { _ in }) {
        service.gateway("client_toggle", ["source": source, "enabled": enabled]) { [weak self] reply in
            switch reply {
            case .failure(let error):
                done(false)
                self?.note(error.message)
            case .success:
                done(true)
                self?.load()
            }
        }
    }

    func remove(_ name: String) {
        guard let window else { return }
        Dialogs.shared.confirm(over: window, title: "Remove MCP Server",
                               message: "Remove \(name) from the gateway?", confirmTitle: "Remove", danger: true) { [weak self] in
            self?.service.gateway("server_remove", ["name": name]) { [weak self] in self?.apply($0) }
        }
    }

    func login(_ name: String) {
        service.gateway("oauth_start", ["name": name]) { [weak self] result in
            switch result {
            case .failure(let error): self?.note(error.message)
            case .success(let value):
                guard let info = value as? [String: Any], let raw = info["authorizationUrl"] as? String,
                      let url = URL(string: raw), ["https", "http"].contains(url.scheme ?? "") else { return }
                NSWorkspace.shared.open(url)
                self?.note("Finish signing in in your browser.")
            }
        }
    }

    func edit(_ definition: [String: Any]?) {
        guard let window, window.attachedSheet == nil else { return }
        let listed = { [weak self] (name: String) in self?.records.contains { ($0["definition"] as? [String: Any])?["name"] as? String == name } ?? false }
        let form = McpServerEditor(service: service, definition: definition, listed: listed) { [weak self] reply in
            guard let self else { return }
            // A server that could not be reached is stored all the same; the daemon's sentence says so.
            if case let .success(v) = reply, (v as? [String: Any])?["discoveryWarning"] as? String == nil { self.notice = definition == nil ? "The server was added and Muya reached it." : "The changes were saved and Muya reached the server."; self.noticeTone = .ok }
            self.apply(reply)
            self.load()
        }
        editor = form
        form.present(on: window)
    }

    func moveBack(_ name: String) {
        guard let window else { return }
        Dialogs.shared.confirm(over: window, title: "Move Server Back",
                               message: "The client will manage this server. When credentials are needed, its connection will use Muya's unlocked Password Store.",
                               confirmTitle: "Move Back") { [weak self] in
            self?.service.gateway("client_restore", ["name": name]) { [weak self] reply in
                self?.apply(reply)
            }
        }
    }

    /// `source`: the server whose menu asked for it; its review opens at once.
    func openImport(_ source: [String: Any]? = nil) {
        guard let window, window.attachedSheet == nil else { return }
        let sheet = McpImportSheet(service: service, source: source, servers: { [weak self] in self?.records ?? [] }) { [weak self] in self?.load() }
        importSheet = sheet
        sheet.present(on: window)
    }

    func openAudit() {
        guard let window, window.attachedSheet == nil else { return }
        let view = GatewayAuditSheet(service: service)
        auditSheet = view
        view.present(on: window)
    }

    #if MUYA_TEST_HOOKS
    var debugNotice: String { notice }
    var debugClients: String {
        clientRows.map { item in
            let source = item["source"] as? [String: Any]
            return "\(source?["name"] ?? ""): \(clientStatus(item))"
        }.joined(separator: "\n")
    }
    /// Flips the switch of the managed server `name` through the same call the row's switch makes.
    func debugToggle(_ name: String) -> Bool {
        guard let entry = records.first(where: { ($0["definition"] as? [String: Any])?["name"] as? String == name }) else { return false }
        setEnabled(name, entry["enabled"] as? Bool != true)
        return true
    }
    #endif
}
