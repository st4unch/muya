import AppKit

/// The MCP page's server data and the actions on a server. It is not drawn: `McpServersView` lists `serverRows` and the
/// inspector calls the actions here; the Gateway tab shows `replyFormatContent`. Every load and reply ends in `onChange`.
@MainActor
final class GatewayManager: NSObject {
    let service: ResourcesService
    /// The window the sheets and confirmations attach to (the page's window).
    var hostWindow: () -> NSWindow? = { nil }
    private var window: NSWindow? { hostWindow() }
    private(set) var notice = ""
    private let replyFormats = ["toon", "json"]
    private let replyFormatPicker = ThemedSegmented(options: ["TOON", "JSON"])
    private let replyFormatError = Kit.label("", size: 12, color: Theme.dynamic(.dangerText), lines: 0)
    private var replyFormat: String?
    private var savingReplyFormat = false
    private var replyFormatSave = 0
    var replyFormatState: String { savingReplyFormat ? "saving" : replyFormat ?? "unavailable" }
    private var revision = 0
    private(set) var records: [[String: Any]] = []
    private(set) var editor: GatewayServerEditor?
    private(set) var auditSheet: GatewayAuditSheet?
    private var importSheet: GatewayImportSheet?
    private(set) var hooksSheet: GatewayHooksSheet?
    private var healthRequested = false
    private var health: [McpHealthKey: String] = [:]
    private(set) var clientRows: [[String: Any]] = []
    /// True until the first `servers` reply (or its failure) arrived.
    private(set) var loading = true
    private(set) var loadError: String?
    /// The servers, clients or notice changed: the lists redraw.
    var onChange: (() -> Void)?
    /// The Reply format row of the Gateway tab (a title, the TOON / JSON switch and its error line).
    private(set) var replyFormatContent: NSView = NSView()

    /// The built-in entry, the managed servers and the other clients' servers, in the list's stable order.
    var serverRows: [McpRow] { McpPageLogic.rows(servers: records, clients: clientRows, health: health) }

    init(service: ResourcesService) {
        self.service = service
        super.init()
        let formatTitle = "MCP tool reply format"
        replyFormatPicker.setAccessibilityLabel(formatTitle)
        replyFormatPicker.onChange = { [weak self] i in
            guard let self else { return }
            self.pickReplyFormat(self.replyFormats[i])
        }
        let formatHelp = ThemedText.helper("TOON uses fewer tokens. JSON restores structured replies.")
        let formatRow = ModalLayout.settingRow(title: formatTitle, helper: nil, helperField: formatHelp,
                                              control: replyFormatPicker)
        let formatContent = Kit.vstack([formatRow, replyFormatError], spacing: 4)
        NSLayoutConstraint.activate([
            formatRow.widthAnchor.constraint(equalTo: formatContent.widthAnchor),
            formatHelp.trailingAnchor.constraint(equalTo: replyFormatPicker.leadingAnchor, constant: -16),
        ])
        replyFormatContent = formatContent
        refreshReplyFormat()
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
        let saved = replyFormatSave
        service.gatewayMode { [weak self] reply in
            guard let self, self.revision == request, self.replyFormatSave == saved, !self.savingReplyFormat else { return }
            self.replyFormat = self.format(from: reply)
            self.refreshReplyFormat()
        }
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

    private func format(from reply: Result<Any, RpcFailure>) -> String? {
        guard case let .success(value) = reply,
              let prefs = value as? [String: Any],
              let format = prefs["mcpReplyFormat"] as? String,
              replyFormats.contains(format) else { return nil }
        return format
    }

    func pickReplyFormat(_ requested: String) {
        guard replyFormats.contains(requested), !savingReplyFormat, replyFormat != nil else {
            refreshReplyFormat()
            return
        }
        savingReplyFormat = true
        replyFormatSave += 1
        replyFormatError.stringValue = ""
        refreshReplyFormat()
        service.setMCPReplyFormat(requested) { [weak self] reply in
            guard let self else { return }
            self.savingReplyFormat = false
            if let saved = self.format(from: reply), saved == requested {
                self.replyFormat = saved
            } else {
                self.replyFormatError.stringValue = "Could not save the MCP tool reply format."
            }
            self.refreshReplyFormat()
        }
    }

    private func refreshReplyFormat() {
        replyFormatPicker.selected = replyFormat.flatMap { replyFormats.firstIndex(of: $0) } ?? 0
        replyFormatPicker.isEnabled = !savingReplyFormat && replyFormat != nil
        replyFormatPicker.alphaValue = replyFormatPicker.isEnabled ? 1 : 0.5
        replyFormatError.isHidden = replyFormatError.stringValue.isEmpty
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
        let form = GatewayServerEditor(service: service, definition: definition) { [weak self] in
            self?.apply($0)
            self?.load()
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

    func openImport() {
        guard let window, window.attachedSheet == nil else { return }
        let sheet = GatewayImportSheet(service: service) { [weak self, weak window] proof in
            guard let self, let window, let definition = proof["definition"] as? [String: Any],
                  let source = proof["source"] as? [String: Any] else { return }
            let form = GatewayServerEditor(service: self.service, definition: definition, importSource: source) { [weak self] in
                self?.apply($0)
                self?.load()
            }
            self.editor = form
            form.present(on: window)
            form.showConsent(proof)
        }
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

@MainActor
final class GatewayServerEditor: NSObject {
    private let service: ResourcesService
    private let completed: (Result<Any, RpcFailure>) -> Void
    private let editing: Bool
    private var dialog: DialogPanel?
    private let importSource: [String: Any]?
    private let originalSource: [String: Any]?
    private var preview: [String: Any]?
    private var previewing = false
    private let name = NSTextField(string: "")
    private let address = NSTextField(string: "")
    private let args = NSTextField(string: "[]")
    private let paths = NSTextField(string: "[]")
    private let mappings = NSTextField(string: "{}")
    private let sandbox = ThemedSwitch(isOn: true)
    private let kind = ThemedSegmented(options: ["Local Command", "Remote URL"])
    private let auth = NSPopUpButton()
    private let issuer = NSTextField(string: "")
    private let clientID = NSTextField(string: "")
    private let secretRef = NSTextField(string: "")
    private let callbackPort = NSTextField(string: "")
    private let review = ThemedButton("Review", style: .primary)
    private let commit = ThemedButton("Add", style: .primary)
    private let back = ThemedButton("Back")
    private let status = Kit.label("", size: 11, color: Theme.dynamic(.dangerText), lines: 0)
    private var frame: ModalFrame?

    init(service: ResourcesService, definition: [String: Any]?, importSource: [String: Any]? = nil,
         completed: @escaping (Result<Any, RpcFailure>) -> Void) {
        self.service = service
        self.completed = completed
        editing = definition != nil
        self.importSource = importSource
        originalSource = definition?["importedFrom"] as? [String: Any]
        super.init()
        auth.target = self
        auth.action = #selector(authenticationChanged)
        auth.addItems(withTitles: ["None", "Bearer", "Custom Headers", "Basic", "OAuth", "URL parameter"])
        set(definition ?? [:])
    }

    func present(on host: NSWindow) {
        let cancel = ThemedButton("Cancel")
        cancel.onClick = { [weak self] in self?.close() }
        back.onClick = { [weak self] in self?.showForm() }
        review.onClick = { [weak self] in self?.requestReview() }
        commit.onClick = { [weak self] in self?.save() }
        kind.onChange = { [weak self] _ in self?.showForm() }
        let width: CGFloat = 540
        let height: CGFloat = 490
        let frame = ModalFrame.make(title: editing ? "Edit MCP Server" : "Add MCP Server",
                                    footerLeft: status, footerRight: [cancel, back, review, commit],
                                    width: width, height: height, onClose: { [weak self] in self?.close() })
        self.frame = frame
        let panel = DialogPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
                                styleMask: [.borderless], backing: .buffered, defer: false)
        panel.contentView = frame.root
        panel.isReleasedWhenClosed = false
        panel.onCancel = { [weak self] in self?.close() }
        dialog = panel
        showForm()
        host.beginFittedSheet(panel)
    }

    private func close() {
        guard let dialog else { return }
        dialog.sheetParent?.endSheet(dialog)
        self.dialog = nil
        frame = nil
    }

    @objc private func authenticationChanged() { showForm() }

    private func showForm() {
        guard let frame else { return }
        clear(frame)
        preview = nil
        previewing = false
        review.isHidden = false
        commit.isHidden = true
        commit.isEnabled = false
        back.isHidden = true
        status.stringValue = ""
        let remote = kind.selected == 1
        frame.add(frame.group("Server name", FieldBox(name)))
        frame.add(frame.group("Transport", kind))
        frame.add(frame.group(remote ? "Endpoint URL" : "Command", FieldBox(address)))
        if remote {
            frame.add(frame.group("Authentication", FieldBox(auth)))
            if auth.indexOfSelectedItem == 4 {
                frame.add(frame.group("OAuth issuer", FieldBox(issuer), helper: ThemedText.helper("Optional for a provider that registers clients automatically.")))
                frame.add(frame.group("Client ID", FieldBox(clientID)))
                frame.add(frame.group("Client secret in Password Store", FieldBox(secretRef)))
                frame.add(frame.group("Callback port", FieldBox(callbackPort)))
            }
            if auth.indexOfSelectedItem != 0 {
                let help = auth.indexOfSelectedItem == 4
                    ? "Optional JSON for a pre-registered Password Store reference or an HTTPS client metadata document."
                    : "Bearer uses vaultRef. Basic uses usernameRef and passwordRef. Custom Headers uses an array named headers. URL parameter uses param and vaultRef."
                frame.add(frame.group("Authentication options", FieldBox(mappings), helper: ThemedText.helper(help)))
            }
        } else {
            frame.add(frame.group("Arguments", FieldBox(args), helper: ThemedText.helper("JSON array of strings")))
            frame.add(frame.group("Environment variables", FieldBox(mappings), helper: ThemedText.helper("JSON object mapping environment names to vault names")))
            frame.add(Kit.hstack([Kit.label("Sandbox"), NSView(), sandbox], spacing: 8))
            frame.add(frame.group("Allowed read paths", FieldBox(paths), helper: ThemedText.helper("JSON array of absolute paths")))
        }
    }

    private func clear(_ frame: ModalFrame) {
        for row in frame.body.arrangedSubviews {
            frame.body.removeArrangedSubview(row)
            row.removeFromSuperview()
        }
    }

    private func parse<T>(_ value: String, as: T.Type) -> T? {
        guard let data = value.data(using: .utf8) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? T
    }

    private func json(_ value: Any) -> String {
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    private func set(_ definition: [String: Any]) {
        name.stringValue = definition["name"] as? String ?? ""
        name.isEditable = !editing
        let remote = definition["kind"] as? String == "remote"
        kind.selected = remote ? 1 : 0
        address.stringValue = definition[remote ? "url" : "command"] as? String ?? ""
        args.stringValue = json(definition["args"] ?? [String]())
        let sandboxSettings = definition["sandbox"] as? [String: Any]
        sandbox.isOn = sandboxSettings?["enabled"] as? Bool ?? true
        paths.stringValue = json(sandboxSettings?["paths"] ?? [String]())
        if remote {
            var spec = definition["auth"] as? [String: Any] ?? [:]
            let method = spec.removeValue(forKey: "method") as? String ?? "none"
            let names = ["none", "bearer", "headers", "basic", "oauth", "query"]
            auth.selectItem(at: names.firstIndex(of: method) ?? 0)
            if method == "oauth" {
                var options = spec["options"] as? [String: Any] ?? [:]
                if let manual = options.removeValue(forKey: "manual") as? [String: Any] {
                    issuer.stringValue = manual["issuer"] as? String ?? ""
                    clientID.stringValue = manual["clientId"] as? String ?? ""
                    secretRef.stringValue = manual["clientSecretRef"] as? String ?? ""
                }
                if let port = options.removeValue(forKey: "callbackPort") as? Int {
                    callbackPort.stringValue = String(port)
                }
                mappings.stringValue = json(options)
            } else {
                mappings.stringValue = json(spec)
            }
        } else {
            let refs = definition["envRefs"] as? [[String: String]] ?? []
            var values: [String: String] = [:]
            for entry in refs {
                if let name = entry["name"], let reference = entry["vaultRef"] { values[name] = reference }
            }
            mappings.stringValue = json(values)
        }
    }

    private func definition() -> [String: Any]? {
        guard var result = fieldsDefinition() else { return nil }
        if let originalSource { result["importedFrom"] = originalSource }
        return result
    }

    private func fieldsDefinition() -> [String: Any]? {
        let nameText = name.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nameText.isEmpty, !address.stringValue.isEmpty else { return nil }
        if kind.selected == 1 {
            guard var fields = parse(mappings.stringValue, as: [String: Any].self) else { return nil }
            let methods = ["none", "bearer", "headers", "basic", "oauth", "query"]
            let index = auth.indexOfSelectedItem
            guard methods.indices.contains(index) else { return nil }
            let method = methods[index]
            if method == "oauth" {
                if !issuer.stringValue.isEmpty || !clientID.stringValue.isEmpty || !secretRef.stringValue.isEmpty {
                    guard !issuer.stringValue.isEmpty, !clientID.stringValue.isEmpty else { return nil }
                    var manual = ["issuer": issuer.stringValue, "clientId": clientID.stringValue]
                    if !secretRef.stringValue.isEmpty { manual["clientSecretRef"] = secretRef.stringValue }
                    fields["manual"] = manual
                }
                if !callbackPort.stringValue.isEmpty {
                    guard let port = Int(callbackPort.stringValue), (1024...65535).contains(port) else { return nil }
                    fields["callbackPort"] = port
                }
            } else if method == "none" {
                fields = [:]
            }
            var options = method == "oauth" ? ["options": fields] as [String: Any] : fields
            options["method"] = method
            return ["name": nameText, "kind": "remote", "url": address.stringValue, "auth": options]
        }
        guard let argv = parse(args.stringValue, as: [String].self),
              let allow = parse(paths.stringValue, as: [String].self),
              let variables = parse(mappings.stringValue, as: [String: String].self) else { return nil }
        let refs = variables.sorted { $0.key < $1.key }.map { ["name": $0.key, "vaultRef": $0.value] }
        return ["name": nameText, "kind": "stdio", "command": address.stringValue, "args": argv,
                "envRefs": refs, "sandbox": ["enabled": sandbox.isOn, "paths": allow]]
    }

    private func requestReview() {
        guard !previewing, let definition = definition() else {
            status.stringValue = "Check the name, endpoint and JSON fields."
            return
        }
        previewing = true
        review.isEnabled = false
        service.gateway("server_preview", ["definition": definition]) { [weak self] result in
            guard let self, self.dialog != nil else { return }
            self.previewing = false
            self.review.isEnabled = true
            switch result {
            case .failure(let error): self.status.stringValue = error.message
            case .success(let reply):
                guard let proof = reply as? [String: Any] else { return }
                self.showConsent(proof)
            }
        }
    }

    func showConsent(_ proof: [String: Any]) {
        guard let frame, let config = proof["definition"] as? [String: Any],
              proof["definitionHash"] is String else { return }
        clear(frame)
        preview = proof
        review.isHidden = true
        commit.isHidden = false
        commit.isEnabled = true
        back.isHidden = importSource != nil
        status.stringValue = ""
        frame.add(ThemedText.label("Allow \(config["name"] as? String ?? "this server")"))
        let remote = config["kind"] as? String == "remote"
        let executable = remote ? (config["url"] as? String ?? "") : (config["command"] as? String ?? "")
        frame.add(Kit.label(executable, size: 12, lines: 0))
        if let args = config["args"] as? [String], !args.isEmpty {
            frame.add(Kit.label("Arguments: \(json(args))", size: 12, lines: 0))
        }
        let environment = (config["envRefs"] as? [[String: String]] ?? [])
            .compactMap { item -> String? in
                guard let name = item["name"], let reference = item["vaultRef"] else { return nil }
                return "\(name) from \(reference)"
            }
        if !environment.isEmpty { frame.add(Kit.label(environment.joined(separator: "\n"), size: 12, lines: 0)) }
        if let auth = config["auth"] as? [String: Any], let method = auth["method"] as? String {
            let options = auth["options"] as? [String: Any] ?? [:]
            let refs = ["vaultRef", "usernameRef", "passwordRef"].compactMap { auth[$0] as? String }
                + ["preRegisteredRef", "manualClientRef"].compactMap { options[$0] as? String }
                + [(options["manual"] as? [String: Any])?["clientSecretRef"] as? String].compactMap { $0 }
            let headers = (auth["headers"] as? [[String: String]] ?? []).compactMap {
                item -> String? in
                guard let name = item["name"], let reference = item["vaultRef"] else { return nil }
                return "\(name) from \(reference)"
            }
            let names = (refs + headers).joined(separator: "\n")
            frame.add(Kit.label("Authentication: \(method.capitalized)\(names.isEmpty ? "" : "\n" + names)", size: 12, lines: 0))
        }
        if let settings = config["sandbox"] as? [String: Any], let paths = settings["paths"] as? [String], !paths.isEmpty {
            frame.add(Kit.label("Additional read paths:\n\(paths.joined(separator: "\n"))", size: 12, lines: 0))
        }
        frame.add(Kit.label("This server can use the network.", size: 12, lines: 0))
        if proof["unsandboxed"] as? Bool == true {
            frame.add(Kit.label("Sandbox disabled. This process can read and write files accessible to your account.",
                                size: 12, color: Theme.dynamic(.dangerText), lines: 0))
        }
    }

    private func save() {
        guard commit.isEnabled, let proof = preview, let hash = proof["definitionHash"],
              let definition = proof["definition"] else { return }
        commit.isEnabled = false
        let method = importSource == nil ? "server_save" : "client_move"
        let parameters: [String: Any] = importSource.map { ["source": $0, "consentHash": hash] }
            ?? ["definition": definition, "consentHash": hash]
        service.gateway(method, parameters) { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error):
                self.status.stringValue = error.message
                self.commit.isEnabled = true
            case .success:
                self.close()
                self.completed(result)
            }
        }
    }

    #if MUYA_TEST_HOOKS
    var debugState: String { "reviewed=\(preview != nil) addEnabled=\(commit.isEnabled) open=\(dialog != nil) error=\(status.stringValue)" }
    func debugFill(_ definition: [String: Any]) { set(definition); showForm() }
    func debugReview() { review.onClick?() }
    func debugConfirm() { commit.onClick?() }
    #endif
}
