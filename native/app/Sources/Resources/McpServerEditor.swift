// Add and Edit MCP Server (docs/prd-mcp-redesign.md, AC-16/17): the form, then a review of what the daemon will store. Typing and reviewing
// start nothing; Add stores the reviewed definition with its hash, and Muya connects to the server only then.

import AppKit

@MainActor
final class McpServerEditor: NSObject {
    private let service: ResourcesService
    private let editing: Bool, origin: [String: Any]?
    /// Whether the page already lists a server of this name.
    private let listed: (String) -> Bool
    private let completed: (Result<Any, RpcFailure>) -> Void
    private let dialog: McpDialog
    private(set) var form: McpServerForm
    private var preview: [String: Any]?
    private var busy = false, saving = false, closed = false, revealed = false
    /// Problems are shown from the first Review on, then they follow the typing.
    private var checked = false
    private var taken: String?
    private var argumentsJSON: String?
    private var advanced: Bool, wasRevealed = false, reviewedAt: TimeInterval = 0
    private var errors: [String: NSTextField] = [:]
    private var entries: [String]?
    private var next: ModalButton!, back: ModalButton!, commit: ModalButton!, cancel: ModalButton!

    init(service: ResourcesService, definition: [String: Any]?, listed: @escaping (String) -> Bool, completed: @escaping (Result<Any, RpcFailure>) -> Void) {
        self.service = service; self.listed = listed; self.completed = completed
        editing = definition != nil; origin = definition?["importedFrom"] as? [String: Any]
        form = McpServerForm(definition ?? [:]); advanced = form.usesAdvanced
        dialog = McpDialog(title: definition == nil ? "Add MCP Server" : "Edit MCP Server", icon: .server, steps: ["Configuration", "Review"], width: 560, height: 620)
        super.init()
        cancel = McpUI.button("Cancel") { [weak self] in self?.close() }
        back = McpUI.button("Back") { [weak self] in self?.preview = nil; self?.showForm() }
        next = McpUI.button("Review", style: .primary) { [weak self] in self?.review() }
        commit = McpUI.button(editing ? "Save Changes" : "Add Server", style: .primary) { [weak self] in self?.save() }
        dialog.onCancel = { [weak self] in self?.close() }
        dialog.onDefault = { [weak self] in guard let self else { return }; if self.preview == nil { self.review() } else if ProcessInfo.processInfo.systemUptime - self.reviewedAt > 0.6 { self.save() } }   // the second press of a double ⌘Return must not allow what nobody has read
    }

    func present(on host: NSWindow) {
        showForm()
        dialog.present(on: host)
        service.vaultEntries { [weak self] names in self?.entries = names }
    }
    private func close() { guard !saving else { return }; closed = true; preview = nil; dialog.close() }

    // MARK: The form

    private func field(_ key: String, _ value: String, _ label: String, placeholder: String = "", mono: Bool = false, _ set: @escaping (inout McpServerForm, String) -> Void) -> McpField {
        McpField(value, placeholder: placeholder, label: label, mono: mono) { [weak self] s in
            guard let self else { return }
            set(&self.form, s)
            if key == "name" { self.taken = nil }
            self.showProblems()
        }
    }
    private func error(_ key: String) -> NSTextField { let l = McpForm.error(); errors[key] = l; return l }

    /// A name of a Password Store entry: typed, or picked from the names when the store is open. The value never comes here.
    private func entry(_ key: String, _ value: String, _ label: String, _ set: @escaping (inout McpServerForm, String) -> Void) -> NSView {
        let f = field(key, value, label, placeholder: "Password Store entry", set)
        var pick: ModalButton!
        pick = McpUI.icon(.key, "Choose a Password Store entry") { [weak self, weak f] in
            guard let self, let f else { return }
            let items: [NSMenuItem] = (self.entries ?? []).isEmpty
                ? [McpMenuItem(self.entries == nil ? "The Password Store is locked. Unlock it on the SSH page, or type the name." : "The Password Store has no entries yet.", enabled: false) {}]
                : self.entries!.map { n in McpMenuItem(n, on: n == f.stringValue) { f.stringValue = n; f.onText?(n) } }
            McpUI.popUp(items, under: pick)
        }
        let s = Kit.hstack([McpForm.box(f), pick], spacing: 4); s.distribution = .fill
        return s
    }

    private func remove(_ label: String, _ act: @escaping () -> Void) -> ModalButton { McpUI.icon(.trash, label) { [weak self] in act(); self?.showForm(keepScroll: true) } }
    private func add(_ title: String, focus: String, _ act: @escaping () -> Void) -> NSView {
        let b = McpUI.button(title, .plus) { [weak self] in act(); self?.showForm(keepScroll: true, focus: focus) }
        return McpUI.line([b])
    }

    private func pairs(_ list: [McpServerForm.Pair], key: String, what: String, placeholder: String, addTitle: String, _ change: @escaping ((inout [McpServerForm.Pair]) -> Void) -> Void) -> NSView {
        var rows: [NSView] = []
        for (i, p) in list.enumerated() {
            let n = field("\(key).\(i)", p.name, "\(what) \(i + 1) name", placeholder: placeholder, mono: true) { _, s in change { $0[i].name = s } }
            n.identifier = NSUserInterfaceItemIdentifier("\(key).\(i)")
            let nameBox = McpForm.box(n), value = entry("\(key).\(i)", p.entry, "\(what) \(i + 1) Password Store entry") { _, s in change { $0[i].entry = s } }
            let line = Kit.hstack([nameBox, value, remove("Remove \(what.lowercased()) \(i + 1)") { change { $0.remove(at: i) } }], spacing: 6); line.distribution = .fill
            nameBox.widthAnchor.constraint(equalTo: line.widthAnchor, multiplier: 0.38).isActive = true
            rows.append(McpUI.column([line, error("\(key).\(i)")], spacing: 4))
        }
        if list.isEmpty { rows.append(error("\(key).0")) }
        rows.append(add(addTitle, focus: "\(key).\(list.count)") { change { $0.append(.init()) } })
        return McpUI.column(rows, spacing: 6)
    }

    private func arguments() -> NSView {
        let json = argumentsJSON != nil
        let turn = McpUI.button(json ? "Edit as Rows" : "Edit as JSON") { [weak self] in
            guard let self else { return }
            if let text = self.argumentsJSON {
                guard let list = McpServerForm.arguments(json: text) else { self.checked = true; return self.showProblems() }
                self.form.arguments = list; self.argumentsJSON = nil
            } else { self.argumentsJSON = self.form.argumentsJSON }
            self.showForm(keepScroll: true)
        }
        turn.quiet = true
        var rows: [NSView] = []
        if let text = argumentsJSON {
            let f = McpField(text, placeholder: #"["--port", "8080"]"#, label: "Arguments as JSON", mono: true) { [weak self] s in
                self?.argumentsJSON = s
                if let list = McpServerForm.arguments(json: s) { self?.form.arguments = list }
                self?.showProblems()
            }
            rows = [McpForm.box(f), error("args")]
        } else {
            for (i, a) in form.arguments.enumerated() {
                let f = field("arg.\(i)", a.text, "Argument \(i + 1)", placeholder: a.keepEmpty ? "(empty argument)" : "Argument", mono: true) { $0.arguments[i].text = $1 }
                f.identifier = NSUserInterfaceItemIdentifier("arg.\(i)")
                let line = Kit.hstack([McpForm.box(f), remove("Remove argument \(i + 1)") { [weak self] in self?.form.arguments.remove(at: i) }], spacing: 6); line.distribution = .fill
                rows.append(line)
            }
            rows.append(add("Add Argument", focus: "arg.\(form.arguments.count)") { [weak self] in self?.form.arguments.append(.init()) })
        }
        return McpForm.group("Arguments", McpUI.column(rows, spacing: 6), help: json ? "A JSON list of texts." : nil, accessory: turn)
    }

    private func showForm(keepScroll: Bool = false, focus: String? = nil) {
        errors = [:]
        var v: [NSView] = []
        let name = field("name", form.name, "Server name", placeholder: "my-server") { $0.name = $1 }
        name.isEditable = !editing; name.identifier = NSUserInterfaceItemIdentifier("name")
        if editing { name.textColor = Theme.dynamic(.textMuted) }
        let nameBox = McpForm.box(name)
        if editing { name.textColor = Theme.dynamic(.textMuted); name.toolTip = "The name of a server cannot be changed" }
        v.append(McpForm.group("Name", nameBox, error: error("name")))
        let kind = ThemedSegmented(options: ["Local Command", "Remote URL"]); kind.selected = form.remote ? 1 : 0; kind.keyboard = true; kind.setAccessibilityLabel("Transport")
        kind.drawIcon = { i, ctx, color in (i == 0 ? GlyphIcon.terminal : .globe).draw(in: ctx, size: 14, color: color, stroke: 1.75) }
        kind.onChange = { [weak self] i in self?.form.remote = i == 1; self?.advanced = self?.form.usesAdvanced ?? false; self?.showForm() }
        v.append(McpForm.group("Transport", McpUI.line([kind]), help: form.remote ? "A server that runs elsewhere and is reached over HTTP." : "A program that Muya starts on this Mac."))
        if form.remote { remoteFields(&v) } else { localFields(&v) }
        dialog.show(step: 0, v, keepScroll: keepScroll)
        dialog.foot([cancel, next]); dialog.say("")
        showProblems()
        if let focus, let f = find(focus) { dialog.panel?.makeFirstResponder(f); dialog.reveal(f) }
        else if !keepScroll { dialog.panel?.initialFirstResponder = editing ? nil : name }
    }
    private func find(_ id: String) -> NSView? {
        func walk(_ v: NSView) -> NSView? { if v.identifier?.rawValue == id { return v }; for s in v.subviews { if let f = walk(s) { return f } }; return nil }
        return walk(dialog.root)
    }

    private func disclosure(_ content: @escaping () -> NSView) -> McpDisclosure {
        let d = McpDisclosure("Advanced", open: advanced, content: content)
        d.onToggle = { [weak self] on in self?.advanced = on; self?.showProblems() }
        return d
    }

    private func localFields(_ v: inout [NSView]) {
        v.append(McpForm.group("Command", McpForm.box(field("address", form.command, "Command", placeholder: "npx", mono: true) { $0.command = $1 }), help: "The program alone; its arguments go below.", error: error("address")))
        v.append(arguments())
        v.append(McpForm.group("Environment", pairs(form.environment, key: "env", what: "Variable", placeholder: "API_KEY", addTitle: "Add Variable") { [weak self] edit in guard let self else { return }; edit(&self.form.environment) },
                               help: "Each value comes from an entry of the Password Store when the server starts. Muya never shows it here."))
        v.append(disclosure { [weak self] in
            guard let self else { return NSView() }
            let box = ThemedSwitch(isOn: self.form.sandbox); box.keyboard = true; box.setAccessibilityLabel("Sandbox")
            let warn = McpCallout(McpConsent.unsandboxed, tone: .danger); warn.isHidden = self.form.sandbox
            box.onChange = { [weak self, weak warn] on in self?.form.sandbox = on; warn?.isHidden = on }
            var rows: [NSView] = []
            for (i, p) in self.form.paths.enumerated() {
                let f = self.field("path.\(i)", p.text, "Read path \(i + 1)", placeholder: "/path/to/folder", mono: true) { $0.paths[i].text = $1 }
                f.identifier = NSUserInterfaceItemIdentifier("path.\(i)")
                let line = Kit.hstack([McpForm.box(f), self.remove("Remove read path \(i + 1)") { [weak self] in self?.form.paths.remove(at: i) }], spacing: 6); line.distribution = .fill
                rows.append(McpUI.column([line, self.error("path.\(i)")], spacing: 4))
            }
            rows.append(self.add("Add Path", focus: "path.\(self.form.paths.count)") { [weak self] in self?.form.paths.append(.init()) })
            return McpUI.column([ModalLayout.settingRow(title: "Sandbox", helper: "Keeps the server away from your files.", control: box), warn,
                                 McpForm.group("Additional read paths", McpUI.column(rows, spacing: 6), help: "Folders the server may read in spite of the sandbox.")], spacing: 12)
        })
    }

    private func remoteFields(_ v: inout [NSView]) {
        v.append(McpForm.group("Endpoint URL", McpForm.box(field("address", form.url, "Endpoint URL", placeholder: "https://mcp.example.com/mcp", mono: true) { $0.url = $1 }), error: error("address")))
        let auth = ThemedSelect(McpServerForm.Auth.allCases.map(\.title), selected: McpServerForm.Auth.allCases.firstIndex(of: form.auth) ?? 0)
        auth.keyboard = true; auth.setAccessibilityLabel("Authentication")
        auth.onChange = { [weak self] i in self?.form.auth = McpServerForm.Auth.allCases[i]; self?.advanced = self?.form.usesAdvanced ?? false; self?.showForm(keepScroll: true) }
        v.append(McpForm.group("Authentication", auth))
        func secret(_ title: String, _ key: String, _ value: String, help: String? = nil, _ set: @escaping (inout McpServerForm, String) -> Void) { v.append(McpForm.group(title, entry(key, value, title, set), help: help, error: error(key))) }
        func plain(_ title: String, _ key: String, _ value: String, placeholder: String = "", help: String? = nil, _ set: @escaping (inout McpServerForm, String) -> Void) {
            v.append(McpForm.group(title, McpForm.box(field(key, value, title, placeholder: placeholder, mono: true, set)), help: help, error: error(key)))
        }
        switch form.auth {
        case .none: break
        case .bearer: secret("Token", "token", form.token) { $0.token = $1 }
        case .query:
            plain("URL parameter", "parameter", form.parameter, placeholder: "api_key") { $0.parameter = $1 }
            secret("Value", "token", form.token, help: "Addresses end up in logs more easily than headers. Use this only when the server offers nothing else.") { $0.token = $1 }
        case .basic:
            secret("User name", "username", form.username) { $0.username = $1 }
            secret("Password", "password", form.password) { $0.password = $1 }
        case .headers:
            v.append(McpForm.group("Headers", pairs(form.headers, key: "header", what: "Header", placeholder: "X-API-Key", addTitle: "Add Header") { [weak self] edit in guard let self else { return }; edit(&self.form.headers) },
                                   help: "Each value comes from an entry of the Password Store."))
        case .oauth:
            v.append(McpCallout("After the server is added, Log In opens the provider's page in your browser.", tone: .neutral, icon: .globe))
            plain("OAuth issuer", "issuer", form.issuer, placeholder: "https://login.example.com", help: "Only for a client of your own. Leave these three empty when the provider registers clients automatically.") { $0.issuer = $1 }
            plain("Client ID", "clientID", form.clientID) { $0.clientID = $1 }
            secret("Client secret", "clientSecret", form.clientSecret) { $0.clientSecret = $1 }
            v.append(disclosure { [weak self] in
                guard let self else { return NSView() }
                return McpUI.column([
                    McpForm.group("Callback port", McpForm.box(self.field("callbackPort", self.form.callbackPort, "Callback port", placeholder: "Chosen by Muya", mono: true) { $0.callbackPort = $1 }), error: self.error("callbackPort")),
                    McpForm.group("Other options", McpForm.box(self.field("oauthOptions", self.form.oauthOptions, "Other OAuth options", placeholder: "{}", mono: true) { $0.oauthOptions = $1 }),
                                  help: "A JSON object, for a pre-registered Password Store reference or an HTTPS client metadata document.", error: self.error("oauthOptions")),
                ], spacing: 12)
            })
        }
    }

    private var problems: [String: String] {
        var p = form.problems
        if let argumentsJSON, !form.remote, McpServerForm.arguments(json: argumentsJSON) == nil { p["args"] = "This is not a JSON list of texts." }
        if let taken { p["name"] = taken }
        return p
    }
    private func showProblems() {
        let p = checked ? problems : taken.map { ["name": $0] } ?? [:]
        for (k, l) in errors { l.stringValue = p[k] ?? ""; l.isHidden = p[k] == nil }
        dialog.say(p.isEmpty ? "" : p.count == 1 ? "One field needs a look." : "\(p.count) fields need a look.")
    }

    // MARK: Review and save

    /// `server_save` would replace a server of the same name, with its tools and its login. Only the daemon's "not_found" means the name is free;
    /// that also covers a server that was moved back to its client, which no list shows.
    private func nameIsFree(_ then: @escaping (Bool) -> Void) {
        if editing { return then(true) }
        let name = form.name.trimmingCharacters(in: .whitespacesAndNewlines)
        service.gateway("tool_policies", ["name": name]) { [weak self] r in
            guard let self, !self.closed else { return }
            switch r {
            case let .failure(e) where e.message.hasPrefix("not_found"): then(true)
            case let .failure(e): self.busy = false; self.enable(); self.dialog.say(e.message)
            case .success:
                self.taken = self.listed(name) ? "Muya already has a server named \(name)." : "Muya still knows a server named \(name) that was moved back to its client. Choose another name."
                then(false)
            }
        }
    }
    private func enable() { next.isEnabled = !busy; back.isEnabled = !saving; cancel.isEnabled = !saving; commit.isEnabled = !saving && readable }
    /// All of the definition is on view, or was after Reveal.
    private var readable: Bool { preview.map { wasRevealed || McpConsent.hiddenParts($0) == 0 } ?? false }

    private func review() {
        guard !busy, preview == nil else { return }
        checked = true
        guard problems.isEmpty, let definition = form.definition(importedFrom: origin) else {
            if let k = problems.keys.first, k.hasPrefix("path.") || ["callbackPort", "oauthOptions"].contains(k), !advanced { advanced = true; showForm(keepScroll: true) }
            showProblems()
            if let first = errors.filter({ !$0.value.isHidden }).values.min(by: { $0.convert(.zero, to: dialog.body).y > $1.convert(.zero, to: dialog.body).y }) { dialog.reveal(first) }
            return
        }
        busy = true; enable(); dialog.say("")
        nameIsFree { [weak self] free in
            guard let self else { return }
            guard free else { self.busy = false; self.enable(); return self.showProblems() }
            self.service.gateway("server_preview", ["definition": definition]) { [weak self] r in
                guard let self, !self.closed else { return }
                self.busy = false; self.enable()
                switch r {
                case let .failure(e): self.dialog.say(e.message)
                case let .success(v):
                    guard let proof = v as? [String: Any], proof["definition"] is [String: Any], proof["definitionHash"] is String else { return self.dialog.say("The answer of Muya's service could not be read.") }
                    self.preview = proof; self.revealed = false; self.wasRevealed = false; self.reviewedAt = ProcessInfo.processInfo.systemUptime; self.showReview()
                }
            }
        }
    }

    private func showReview() {
        guard let preview else { return }
        let show = McpUI.button(revealed ? "Hide" : "Reveal", revealed ? .eyeOff : .eye, help: "Arguments and addresses hide what looks like a credential") { [weak self] in self?.reveal() }
        let head = McpUI.line([McpUI.text(editing ? "Muya stores this and uses it from the next start of the server." : "Check what you allow.")]); head.addArrangedSubview(show)
        var v = [head] + McpForm.consent(preview, reveal: revealed)
        v.append(McpUI.text(editing ? "Muya connects to the server when you save and reads its tool list." : McpConsent.connects))
        dialog.show(step: 1, v, spacing: 12, keepScroll: revealed)
        dialog.foot([cancel, back, commit]); enable()
    }

    private func reveal() { revealed.toggle(); if revealed { wasRevealed = true }; showReview() }

    private func save() {
        guard !saving, readable, let proof = preview, let hash = proof["definitionHash"], let definition = proof["definition"] else { return }
        saving = true; enable(); commit.title = editing ? "Saving…" : "Adding…"; dialog.say("")
        func ended(_ message: String) { saving = false; commit.title = editing ? "Save Changes" : "Add Server"; enable(); dialog.say(message) }
        // Asked again: the name may have been taken while the review was open.
        busy = false
        let store = { [weak self] in
            guard let self else { return }
            self.service.gateway("server_save", ["definition": definition, "consentHash": hash]) { [weak self] r in
                guard let self else { return }
                switch r {
                case let .failure(e): ended(e.message + (e.kind == .noAnswer ? " It may have been stored; look at the list before you try again." : ""))
                case .success: self.saving = false; self.preview = nil; self.close(); self.completed(r)
                }
            }
        }
        guard !editing else { return store() }
        service.gateway("tool_policies", ["name": (definition as? [String: Any])?["name"] ?? form.name]) { [weak self] r in
            guard let self else { return }
            if case let .failure(e) = r { if e.message.hasPrefix("not_found") { store() } else { ended(e.message) }; return }
            self.taken = "Muya already has a server named \(self.form.name)."
            self.preview = nil; ended(""); self.showForm()
        }
    }

    #if MUYA_TEST_HOOKS
    var debugState: String { "reviewed=\(preview != nil) addEnabled=\(preview != nil && commit.isEnabled) open=\(dialog.panel != nil) error=\(dialog.status.stringValue)" }
    func debugFill(_ definition: [String: Any]) { form = McpServerForm(definition); advanced = form.usesAdvanced; argumentsJSON = nil; checked = false; taken = nil; preview = nil; showForm() }
    func debugReview() { review() }
    func debugDefault() { dialog.onDefault?() }
    func debugConfirm() { save() }
    func debugBack() { preview = nil; showForm() }
    func debugJSON(_ on: Bool) { argumentsJSON = on ? form.argumentsJSON : nil; showForm() }
    func debugReveal() { reveal() }
    func debugAdvanced() { advanced.toggle(); showForm() }
    func debugClose() { close() }
    var debugInfo: [String: Any] {
        return ["open": dialog.panel != nil, "step": preview == nil ? "form" : "review", "texts": McpUI.debugTexts(dialog.root), "errors": errors.filter { !$0.value.isHidden }.mapValues(\.stringValue), "footer": dialog.footerVisible, "advanced": advanced, "status": dialog.status.stringValue]
    }
    var debugPanel: NSWindow? { dialog.panel }
    #endif
}
