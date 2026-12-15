import AppKit

@MainActor
final class GatewayManager: NSView {
    let service: ResourcesService
    private let rows = NSStackView()
    private let message = Kit.label("", size: 12, color: Theme.dynamic(.textMuted), lines: 0)
    private let add = ThemedButton("Add Server", style: .primary)
    private let audit = ThemedButton("Audit")
    private let hooks = ThemedButton("Client Audit")
    private let importButton = ThemedButton("Import")
    private let replyFormats = ["toon", "json"]
    private let replyFormatPicker = ThemedSegmented(options: ["TOON", "JSON"])
    private let replyFormatError = Kit.label("", size: 12, color: Theme.dynamic(.dangerText), lines: 0)
    private var replyFormat: String?
    private var savingReplyFormat = false
    private var replyFormatSave = 0
    var replyFormatState: String { savingReplyFormat ? "saving" : replyFormat ?? "unavailable" }
    private var revision = 0
    private var switches: [String: ThemedSwitch] = [:]
    private(set) var records: [[String: Any]] = []
    private(set) var editor: GatewayServerEditor?
    private(set) var auditSheet: GatewayAuditSheet?
    private var importSheet: GatewayImportSheet?
    private(set) var hooksSheet: GatewayHooksSheet?
    private var healthRequested = false
    private struct ClaudeServer: Hashable {
        let name: String
        let project: String?
    }
    private var health: [ClaudeServer: String] = [:]
    private(set) var clientRows: [[String: Any]] = []

    init(service: ResourcesService) {
        self.service = service
        super.init(frame: .zero)
        rows.orientation = .vertical
        rows.alignment = .leading
        rows.spacing = 10
        let title = Kit.label("MCP Servers", size: 16, bold: true)
        let spacer = NSView()
        spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let tools = Kit.hstack([title, spacer, importButton, hooks, audit, add], spacing: 8)
        tools.distribution = .fill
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
        let formatBox = ModalLayout.rowsBox([formatContent])
        refreshReplyFormat()
        let content = Kit.vstack([tools, formatBox, message, rows], spacing: 14)
        content.alignment = .leading
        for view in [tools, formatBox, message, rows] {
            view.translatesAutoresizingMaskIntoConstraints = false
            view.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
        }
        let document = ModalDocView()
        document.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(content)
        content.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            content.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 18),
            content.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -18),
            content.topAnchor.constraint(equalTo: document.topAnchor, constant: 16),
            content.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -16),
        ])
        let scroll = Kit.scroll(document, label: "MCP Servers")
        addSubview(scroll)
        scroll.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            scroll.leadingAnchor.constraint(equalTo: leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: trailingAnchor),
            scroll.topAnchor.constraint(equalTo: topAnchor),
            scroll.bottomAnchor.constraint(equalTo: bottomAnchor),
            document.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
        ])
        add.onClick = { [weak self] in self?.edit(nil) }
        audit.onClick = { [weak self] in self?.openAudit() }
        hooks.onClick = { [weak self] in self?.openHooks() }
        importButton.onClick = { [weak self] in self?.openImport() }
        NotificationCenter.default.addObserver(self, selector: #selector(notice(_:)), name: .gatewayNotice, object: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    @objc private func notice(_ notification: Notification) {
        if let body = notification.userInfo?["body"] as? String {
            note(body)
            load()
        }
    }

    func note(_ text: String) {
        message.stringValue = text
        message.isHidden = text.isEmpty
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
            self.apply(reply)
        }
        service.gateway("client_entries", [:]) { [weak self] reply in
            guard let self, self.revision == request else { return }
            if case let .success(value) = reply {
                self.clientRows = (value as? [String: Any])?["clients"] as? [[String: Any]] ?? []
                self.render()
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

    private func refreshClientHealth() {
        guard clientRows.contains(where: { ($0["source"] as? [String: Any])?["client"] as? String == "claude" }) else { return }
        healthRequested = true
        service.gateway("client_health", [:]) { [weak self] reply in
            guard let self, case let .success(value) = reply,
                  let payload = value as? [String: Any], let rows = payload["health"] as? [[String: String]] else { return }
            self.health = rows.reduce(into: [:]) { result, row in
                if let name = row["name"], let status = row["status"] {
                    result[ClaudeServer(name: name, project: row["project"])] = status
                }
            }
            self.render()
        }
    }

    func apply(_ reply: Result<Any, RpcFailure>) {
        switch reply {
        case .failure(let error): note(error.message)
        case .success(let value):
            guard let payload = value as? [String: Any] else { return }
            records = payload["servers"] as? [[String: Any]] ?? []
            if let warning = payload["discoveryWarning"] as? String, !warning.isEmpty { note(warning) }
            render()
        }
    }

    private func render() {
        for row in rows.arrangedSubviews {
            rows.removeArrangedSubview(row)
            row.removeFromSuperview()
        }
        switches.removeAll()
        let local = Kit.label("Muya", size: 13, bold: true)
        let builtin = Kit.label("Built-in MCP tools", size: 11, color: Theme.dynamic(.textMuted))
        appendCard([local, builtin])
        for entry in records {
            guard let definition = entry["definition"] as? [String: Any],
                  let name = definition["name"] as? String else { continue }
            let status = entry["status"] as? String ?? "idle"
            let auth = (entry["auth"] as? String ?? "none").replacingOccurrences(of: "_", with: " ")
            let kind = definition["kind"] as? String == "remote" ? "Remote" : "Local"
            let state = status.replacingOccurrences(of: "_", with: " ").capitalized
            let count = entry["toolCount"] as? Int ?? 0
            let title = Kit.label(name, size: 13, bold: true)
            let toolLabel = count == 1 ? "1 tool" : "\(count) tools"
            let summary = Kit.label("\(kind) · \(state) · \(auth.capitalized) · \(toolLabel)", size: 11, color: Theme.dynamic(.textMuted))
            let expiry = entry["tokenExpiry"] as? String
            let last = entry["lastCall"] as? String
            let agent = (entry["addedBy"] as? [String: Any])?["session"] as? String
            let details = [agent.map { "Added by agent \(String($0.prefix(12)))" }, expiry.map { "Expires \($0)" }, last.map { "Last call \($0)" }].compactMap { $0 }.joined(separator: "  ·  ")
            let toggle = ThemedSwitch(isOn: entry["enabled"] as? Bool == true)
            toggle.setAccessibilityLabel("Enable \(name)")
            toggle.onChange = { [weak self] on in self?.setEnabled(name, on) }
            switches[name] = toggle
            let edit = ThemedButton("Edit", style: .ghost)
            edit.onClick = { [weak self] in self?.edit(definition) }
            let remove = ThemedButton("Remove", style: .ghost)
            remove.onClick = { [weak self] in self?.remove(name) }
            var actions: [NSView] = [edit, remove, toggle]
            let wants = entry["wants"] as? [String: Any]
            let waiting = entry["pending"] as? Bool == true
            if waiting {
                // An agent added this server: it does nothing until the operator approves exactly what is shown.
                let approve = ThemedButton("Approve", style: .primary)
                approve.onClick = { [weak self] in
                    let hash = (entry["consent"] as? [String: Any])?["definitionHash"] as? String ?? ""
                    self?.service.gateway("server_approve", ["name": name, "consentHash": hash]) { [weak self] reply in
                        self?.apply(reply)
                        self?.load()
                    }
                }
                let reject = ThemedButton("Reject", style: .ghost)
                reject.onClick = { [weak self] in
                    self?.service.gateway("server_reject", ["name": name]) { [weak self] in self?.apply($0) }
                }
                actions = [reject, approve]
            }
            if definition["importedFrom"] != nil {
                let move = ThemedButton("Move Back", style: .ghost)
                move.onClick = { [weak self] in self?.moveBack(name) }
                actions.insert(move, at: 0)
            }
            if auth == "oauth" && status != "disabled" {
                let login = ThemedButton("Log In", style: .ghost)
                login.onClick = { [weak self] in self?.login(name) }
                actions.insert(login, at: 0)
            }
            let line = Kit.hstack([title, NSView()] + actions, spacing: 8)
            line.distribution = .fill
            var fields: [NSView] = [line, summary]
            if entry["unsandboxed"] as? Bool == true {
                fields.append(Kit.label("Sandbox disabled", size: 11, color: Theme.dynamic(.dangerText)))
            }
            if waiting, let wants {
                fields.append(Kit.label("Waiting for your approval. Nothing is connected or started until you approve.", size: 11, color: Theme.dynamic(.dangerText), lines: 0))
                fields.append(Kit.label(Self.wantsText(wants), size: 11, color: Theme.dynamic(.textMuted), lines: 0))
            }
            if !details.isEmpty {
                fields.append(Kit.label(details, size: 11, color: Theme.dynamic(.textMuted), lines: 0))
            }
            appendCard(fields, primary: line)
        }
        for item in clientRows { addClient(item) }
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

    private func appendCard(_ fields: [NSView], primary: NSView? = nil) {
        let body = Kit.vstack(fields, spacing: 4)
        if let primary {
            primary.translatesAutoresizingMaskIntoConstraints = false
            primary.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
        }
        let card = ThemedBox(.card)
        Kit.pin(body, in: card, insets: NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12))
        rows.addArrangedSubview(card)
        card.translatesAutoresizingMaskIntoConstraints = false
        card.widthAnchor.constraint(equalTo: rows.widthAnchor).isActive = true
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
        } else if client == "claude", let status = health[ClaudeServer(name: sourceName, project: source["project"] as? String)] {
            pieces.append(status.replacingOccurrences(of: "_", with: " ").capitalized)
        }
        if client == "opencode" {
            pieces.append("Calls are not audited")
        } else if item["audited"] as? Bool == true {
            pieces.append("Audit hook installed")
        }
        return pieces.joined(separator: " · ")
    }

    private func addClient(_ item: [String: Any]) {
        guard let source = item["source"] as? [String: Any],
              let name = source["name"] as? String, let client = source["client"] as? String else { return }
        let title = Kit.label(name, size: 13, bold: true)
        let summary = Kit.label(clientStatus(item), size: 11, color: Theme.dynamic(.textMuted), lines: 0)
        if client == "codex" || (client == "opencode" && item["enabled"] is Bool) {
            let on = item["enabled"] as? Bool ?? true
            let toggle = ThemedSwitch(isOn: on)
            toggle.setAccessibilityLabel("Enable \(name)")
            toggle.onChange = { [weak self, weak toggle] enabled in
                self?.service.gateway("client_toggle", ["source": source, "enabled": enabled]) { [weak self, weak toggle] reply in
                    switch reply {
                    case .failure(let error):
                        toggle?.isOn = on
                        self?.note(error.message)
                    case .success:
                        self?.load()
                    }
                }
            }
            let line = Kit.hstack([title, NSView(), toggle], spacing: 8)
            line.distribution = .fill
            appendCard([line, summary], primary: line)
        } else {
            appendCard([title, summary])
        }
    }

    func openHooks() {
        guard let window, window.attachedSheet == nil else { return }
        let sheet = GatewayHooksSheet(service: service) { [weak self] in self?.load() }
        hooksSheet = sheet
        sheet.present(on: window)
    }

    private func setEnabled(_ name: String, _ enabled: Bool) {
        service.gateway("server_enabled", ["name": name, "enabled": enabled]) { [weak self] reply in
            self?.apply(reply)
            self?.load()
        }
    }

    private func remove(_ name: String) {
        guard let window else { return }
        Dialogs.shared.confirm(over: window, title: "Remove MCP Server",
                               message: "Remove \(name) from the gateway?", confirmTitle: "Remove", danger: true) { [weak self] in
            self?.service.gateway("server_remove", ["name": name]) { [weak self] in self?.apply($0) }
        }
    }

    private func login(_ name: String) {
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

    private func moveBack(_ name: String) {
        guard let window else { return }
        Dialogs.shared.confirm(over: window, title: "Move Server Back",
                               message: "The client will manage this server. When credentials are needed, its connection will use Muya's unlocked Password Store.",
                               confirmTitle: "Move Back") { [weak self] in
            self?.service.gateway("client_restore", ["name": name]) { [weak self] reply in
                self?.apply(reply)
            }
        }
    }

    private func openImport() {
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
    var debugNotice: String { message.stringValue }
    var debugClients: String {
        clientRows.map { item in
            let source = item["source"] as? [String: Any]
            return "\(source?["name"] ?? ""): \(clientStatus(item))"
        }.joined(separator: "\n")
    }
    func debugToggle(_ name: String) -> Bool {
        guard let control = switches[name] else { return false }
        control.isOn.toggle()
        control.onChange?(control.isOn)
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
        host.beginSheet(panel)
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
