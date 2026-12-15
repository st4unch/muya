import AppKit

@MainActor
final class ModelSearchCard: NSView, NSTextFieldDelegate {
    private struct Selection: Equatable {
        let cli: String
        let model: String
        let effort: String
        let mode: String

        init(cli: String, model: String, effort: String, mode: String) {
            self.cli = cli; self.model = model; self.effort = effort; self.mode = mode
        }

        init?(_ value: Any?) {
            guard let value = value as? [String: String], let cli = value["cli"], let model = value["model"],
                  let effort = value["effort"], let mode = value["mode"] else { return nil }
            self.init(cli: cli, model: model, effort: effort, mode: mode)
        }

        var json: [String: String] { ["cli": cli, "model": model, "effort": effort, "mode": mode] }
    }

    private let service: ResourcesService
    private let cli = ThemedSelect(["Off"])
    private let model = ThemedSelect([])
    private let custom = NSTextField(string: "")
    private let effort = ThemedSelect(["low", "medium", "high", "max"])
    private let mode = ThemedSelect(["Weak matches", "Every search"])
    private let save = ThemedButton("Save", style: .primary)
    private let probe = ThemedButton("Test")
    private let refresh = ThemedButton("Refresh")
    private let status = ThemedText.plainHelper("")
    private let settings = NSStackView()
    private var providers: [String: [String: Any]] = [:]
    private var saved: Selection?
    private var loaded = false
    private var fetching = false
    private var saving = false
    private var testing = false
    private var edited = false

    private static let names = ["claude": "Claude", "codex": "Codex", "opencode": "opencode"]
    private var installed: [String] {
        ["claude", "codex", "opencode"].filter { providers[$0]?["available"] as? Bool == true }
    }
    private var provider: String? {
        installed.indices.contains(cli.selected - 1) ? installed[cli.selected - 1] : nil
    }
    private var draft: Selection? {
        guard let provider else { return nil }
        let id = model.titleOfSelectedItem == "Custom model…" ? (custom.currentEditor()?.string ?? custom.stringValue).trimmingCharacters(in: .whitespacesAndNewlines) : (model.titleOfSelectedItem ?? "")
        guard !id.isEmpty, let level = effort.titleOfSelectedItem else { return nil }
        return Selection(cli: provider, model: id, effort: level, mode: mode.selected == 1 ? "always" : "weak")
    }

    init(service: ResourcesService) {
        self.service = service
        super.init(frame: .zero)
        build()
        render()
    }
    required init?(coder: NSCoder) { fatalError() }

    private func build() {
        let card = ThemedBox(.card)
        let title = ThemedText.title("Model-assisted search")
        let note = ThemedText.plainHelper("Each model call uses your plan or API quota. It sends the query and candidate tool names and descriptions to the model provider.")
        let buttons = Kit.hstack([save, probe, refresh], spacing: 6)
        let content = NSStackView(views: [title, cli, settings, buttons, status, note])
        content.orientation = .vertical; content.alignment = .leading; content.spacing = 7
        settings.orientation = .vertical; settings.alignment = .leading; settings.spacing = 5
        for view in [ThemedText.label("Model"), model, custom, ThemedText.label("Effort"), effort, ThemedText.label("When to use model"), mode] {
            settings.addArrangedSubview(view)
        }
        custom.placeholderString = "Claude model ID"
        custom.font = ThemeFont.sans(12)
        custom.textColor = Theme.dynamic(.text)
        custom.backgroundColor = Theme.dynamic(.bgInput)
        custom.delegate = self
        for (control, label) in [(cli, "Model search CLI"), (model, "Model"), (effort, "Effort"), (mode, "When to use model")] {
            control.setAccessibilityLabel(label)
        }
        custom.setAccessibilityLabel("Custom model ID")
        cli.onChange = { [weak self] _ in self?.editProvider() }
        model.onChange = { [weak self] _ in self?.edit() }
        effort.onChange = { [weak self] _ in self?.edit() }
        mode.onChange = { [weak self] _ in self?.edit() }
        save.onClick = { [weak self] in self?.saveSelection() }
        probe.onClick = { [weak self] in self?.testSelection() }
        refresh.onClick = { [weak self] in self?.load(refresh: true) }
        content.translatesAutoresizingMaskIntoConstraints = false
        card.translatesAutoresizingMaskIntoConstraints = false
        addSubview(card); card.addSubview(content)
        for view in [cli, settings, status, note] as [NSView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            view.widthAnchor.constraint(equalTo: content.widthAnchor).isActive = true
        }
        for view in [model, custom, effort, mode] as [NSView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            view.widthAnchor.constraint(equalTo: settings.widthAnchor).isActive = true
        }
        NSLayoutConstraint.activate([
            card.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
            card.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
            card.topAnchor.constraint(equalTo: topAnchor, constant: 6),
            card.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -6),
            content.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 12),
            content.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -12),
            content.topAnchor.constraint(equalTo: card.topAnchor, constant: 10),
            content.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -10),
        ])
    }

    func load(refresh: Bool = false) {
        guard !fetching, !saving, !testing else { return }
        if loaded && !refresh { loadStatus(); return }
        fetching = true
        service.searchModels(refresh: refresh) { [weak self] result in
            guard let self else { return }
            guard case let .success(value) = result, let choices = value as? [String: [String: Any]] else {
                self.fetching = false
                self.status.stringValue = "Could not load the CLI list."
                self.render()
                return
            }
            self.providers = choices
            self.service.gatewayMode { [weak self] result in
                guard let self else { return }
                self.fetching = false
                if case let .success(value) = result, let prefs = value as? [String: Any] {
                    self.saved = Selection(prefs["mcpSearchModel"])
                    self.loaded = true
                    self.edited = false
                    self.applySaved()
                    self.loadStatus()
                } else {
                    self.status.stringValue = "Could not read search settings."
                    self.render()
                }
            }
        }
        render()
    }

    private func applySaved() {
        cli.titles = ["Off"] + installed.compactMap { Self.names[$0] }
        if let saved, !installed.contains(saved.cli) {
            cli.titles.append((Self.names[saved.cli] ?? saved.cli) + " unavailable")
            cli.selected = cli.titles.count - 1
        } else {
            cli.selected = saved.flatMap { installed.firstIndex(of: $0.cli) }.map { $0 + 1 } ?? 0
        }
        populateModels(preferred: saved?.model)
        populateEffort(preferred: saved?.effort)
        mode.selected = saved?.mode == "always" ? 1 : 0
        render()
    }

    private func populateModels(preferred: String? = nil) {
        var ids = provider.flatMap { providers[$0]?["models"] as? [String] } ?? []
        if provider == "claude" {
            ids.append("Custom model…")
        } else if let preferred, !ids.contains(preferred) {
            ids.insert(preferred, at: 0)
        }
        model.titles = ids
        model.selected = preferred.flatMap { ids.firstIndex(of: $0) }
            ?? (preferred != nil && provider == "claude" ? ids.count - 1 : 0)
        custom.stringValue = preferred ?? ""
    }

    private func loadStatus() {
        if let saved, providers[saved.cli]?["available"] as? Bool == false {
            let message = providers[saved.cli]?["message"] as? String ?? "The selected CLI is unavailable."
            status.stringValue = "Saved model: \(saved.model). \(message) Select Off and save to disable model search."
            render()
            return
        }
        service.searchStatus { [weak self] result in
            guard let self, !self.edited, !self.saving, !self.testing,
                  case let .success(value) = result, let info = value as? [String: Any] else { return }
            if info["paused"] as? Bool == true {
                self.status.stringValue = "Paused for keyword search. " + (info["message"] as? String ?? "")
            } else if let message = info["message"] as? String {
                self.status.stringValue = message
            } else if self.saved == nil {
                self.status.stringValue = self.installed.isEmpty ? "No compatible model CLI found." : ""
            } else if !self.status.stringValue.hasPrefix("Test ") {
                self.status.stringValue = "Saved."
            }
            self.render()
        }
    }

    private func editProvider() {
        populateModels()
        populateEffort()
        edit()
    }

    private func populateEffort(preferred: String? = nil) {
        var levels = ["low", "medium", "high"]
        if provider == "claude" { levels += ["xhigh", "max"] }
        if provider == "codex" { levels += ["xhigh", "max", "ultra"] }
        if provider == "opencode" { levels.insert("minimal", at: 0) }
        if let preferred, !levels.contains(preferred) { levels.append(preferred) }
        effort.titles = levels
        effort.selected = levels.firstIndex(of: preferred ?? "low") ?? 0
    }

    private func edit() { edited = true; status.stringValue = ""; render() }
    func controlTextDidChange(_ notification: Notification) {
        edit()
    }

    private func render() {
        let busy = fetching || saving || testing
        let valid = cli.selected == 0 || draft != nil
        for control in [cli, model, custom, effort, mode] as [NSControl] {
            control.isEnabled = loaded && !busy
        }
        settings.isHidden = provider == nil
        custom.isHidden = model.titleOfSelectedItem != "Custom model…"
        save.isEnabled = loaded && !busy && valid && edited && draft != saved
        probe.isEnabled = loaded && !busy && saved != nil && provider != nil && draft == saved
        refresh.isEnabled = !busy
        status.isHidden = status.stringValue.isEmpty
    }

    func saveSelection() {
        guard save.isEnabled, cli.selected == 0 || draft != nil else { return }
        saving = true
        let requested = draft
        service.saveSearchModel(requested?.json) { [weak self] result in
            guard let self else { return }
            self.saving = false
            if case let .success(value) = result, let prefs = value as? [String: Any], Selection(prefs["mcpSearchModel"]) == requested {
                self.saved = requested
                self.edited = false
                self.status.stringValue = requested == nil ? "Model search is off." : "Saved."
            } else {
                self.status.stringValue = "Could not save search settings."
            }
            self.render()
        }
        render()
    }

    func testSelection() {
        guard probe.isEnabled else { return }
        testing = true
        status.stringValue = "Testing…"
        service.testSearchModel { [weak self] result in
            guard let self else { return }
            self.testing = false
            if case let .success(value) = result, let test = value as? [String: Any], let ms = test["ms"] as? Int {
                self.status.stringValue = test["ok"] as? Bool == true
                    ? "Test passed in \(ms) ms."
                    : "Test failed in \(ms) ms. " + (test["message"] as? String ?? "")
            } else {
                self.status.stringValue = "Could not test the selected model."
            }
            self.render()
        }
        render()
    }

    #if MUYA_TEST_HOOKS
    func debugPick(cli name: String, model id: String, mode when: String) -> Bool {
        guard let cliIndex = installed.firstIndex(of: name), cli.isEnabled else { return false }
        cli.selected = cliIndex + 1; editProvider()
        guard let modelIndex = model.titles.firstIndex(of: id) else { return false }
        model.selected = modelIndex; mode.selected = when == "always" ? 1 : 0
        edit(); saveSelection(); return true
    }

    func debugOff() {
        cli.selected = 0; editProvider(); saveSelection()
    }

    var debugState: String {
        "loaded=\(loaded) cli=\(saved?.cli ?? "-") model=\(saved?.model ?? "-") mode=\(saved?.mode ?? "-") selection=\(cli.titleOfSelectedItem ?? "-")\n\(status.stringValue)"
    }
    #endif
}
