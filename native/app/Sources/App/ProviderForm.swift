// "Add provider" / "Edit provider" and the review of a provider (docs/prd-agent-model-providers.md §8). A typed key stays
// in its secure field until the daemon took it or the sheet closes; a key of the Password Store never reaches the app.

import AppKit

/// The key and the header values of a form or a review: secure fields, or an entry of the Password Store.
@MainActor
final class ProviderSecretFields: NSView {
    let key: NSSecureTextField = NSSecureTextField()
    let copy = ModalButton("Copy from Password Store", height: 32)
    private let box: FieldBox
    private let note = ThemedText.plainHelper("")
    private(set) var keyFrom: (id: String, label: String)?
    var onPick: (() -> Void)?

    init(_ placeholder: String) {
        key.placeholderString = placeholder
        key.usesSingleLineMode = true
        key.setSpokenLabel("Key")
        box = FieldBox(key)
        super.init(frame: .zero)
        copy.onClick = { [weak self] in self?.onPick?() }
        copy.setContentHuggingPriority(.required, for: .horizontal); copy.setContentCompressionResistancePriority(.required, for: .horizontal)
        let row = Kit.hstack([box, copy], spacing: 8); row.distribution = .fill
        note.isHidden = true
        let col = BackgroundAskParts.fill([row, note], spacing: 4)
        Kit.pin(col, in: self)
    }
    required init?(coder: NSCoder) { fatalError() }

    func pick(_ id: String, _ label: String) {
        keyFrom = (id, label); key.stringValue = ""; key.isEnabled = false
        note.stringValue = "Muya copies the value of \"\(label)\" when you save. The app never sees it."; note.isHidden = false
    }
    func disable(_ why: String) { key.isEnabled = false; copy.isEnabled = false; note.stringValue = why; note.isHidden = false }
    func wipe() { key.stringValue = "" }
    /// Set, empty or from the store; never the value.
    var debug: String { keyFrom != nil ? "from-store" : key.stringValue.isEmpty ? "empty" : "set" }
}

/// Asks which entry of the Password Store holds the key. A locked store is unlocked first: once, so that a store that locks
/// again right away ends in a message and not in a circle.
@MainActor
func pickStoreEntry(on sheet: ConfigSheet, store: Store, fields: ProviderSecretFields, unlocked: Bool = false, fail: @escaping @MainActor (ConfigFailure) -> Void) {
    SSHService(rpc: StoreSSHRpc(store: store)).secrets { [weak sheet, weak fields] state in
        guard let sheet, let fields else { return }
        switch state {
        case let .ready(all) where !all.isEmpty:
            let select = ThemedSelect(all.map { $0.group.isEmpty ? $0.label : "\($0.label) (\($0.group))" })
            select.setAccessibilityLabel("Password Store entry")
            let ask = AskSheet(title: "Copy from Password Store", message: "Choose the entry that holds the key.", accessory: select, confirm: "Use this entry") { [weak fields] in
                guard all.indices.contains(select.selected) else { return }
                let m = all[select.selected]; fields?.pick(m.id, m.label)
            }
            sheet.childSheet = ask
            ask.present(on: sheet.panel)
        case .ready: fail(ConfigFailure("KEY_REQUIRED: The Password Store has no entry yet."))
        case .locked where !unlocked:
            VaultUnlock.run(over: sheet.panel, store: store) { [weak sheet, weak fields] in
                store.background.loadConfig()
                guard let sheet, let fields else { return }
                pickStoreEntry(on: sheet, store: store, fields: fields, unlocked: true, fail: fail)
            }
        case .locked: fail(ConfigFailure("KEY_REQUIRED: The Password Store is locked."))
        case let .failed(why), let .notWired(why): fail(ConfigFailure("KEY_REQUIRED: \(why)"))
        case .loading: break
        }
    }
}

extension ConfigSheet {
    private static var childKey: UInt8 = 0
    /// Keeps a question that stands on this sheet alive.
    var childSheet: ConfigSheet? {
        get { objc_getAssociatedObject(self, &Self.childKey) as? ConfigSheet }
        set { objc_setAssociatedObject(self, &Self.childKey, newValue, .OBJC_ASSOCIATION_RETAIN) }
    }
}

@MainActor
final class ProviderForm: ConfigSheet, NSTextFieldDelegate {
    private let store: Store
    private var center: BackgroundCenter { store.background }
    /// The record the form was opened with; nil = a new provider.
    let original: ModelProviderRecord?
    private let initial: ProviderDraft
    let kind: ThemedSelect, auth = ThemedSelect(["Bearer token", "x-api-key header", "No key"]), network = ThemedSelect(["Automatic (your shell's proxy)", "Direct"])
    private static let auths = ["bearer", "x-api-key", "none"], networks = ["auto", "direct"]
    let name = Kit.field("Company proxy", label: "Name"), address = Kit.field("https://models.example.test/v1", label: "Address")
    let secrets: ProviderSecretFields
    let plain = ThemedCheckbox(), keep = ThemedSwitch()
    private let plainRow: NSStackView, keyGroup: NSView, keepRow: NSView, notPassed = ThemedText.plainHelper("")
    private let headerList = NSStackView(), modelList = NSStackView(), loadedList = NSStackView(), advancedList = NSStackView()
    private var headerRows: [(name: NSTextField, value: NSSecureTextField, box: NSView)] = []
    private var modelRows: [(draft: ModelDraft, id: NSTextField, context: NSTextField, output: NSTextField, reasoning: ThemedCheckbox, images: ThemedCheckbox, box: NSView)] = []
    let addHeader = ModalButton("Add header"), addModel = ModalButton("Add model"), loadModels = ModalButton("Load models"), advancedToggle = ModalButton("Advanced…")
    let test = ModalButton("Test", height: 32), save = ModalButton("Save", style: .primary, height: 32), unlock = ModalButton("Unlock"), cancel = ModalButton("Cancel", height: 32)
    let tests = ProviderTestView()
    private let keyHint = ThemedText.plainHelper("")
    private var errors: [String: NSTextField] = [:]
    private let summary = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    private var compat: [String: CompatValue]
    private var compatSelects: [(field: String, select: ThemedSelect, values: [CompatValue?])] = []
    private(set) var loaded: [(id: String, context: Int?)] = []
    private var loadedChecks: [(id: String, box: ThemedCheckbox)] = []
    private var busy = false
    private var testNote = ""
    /// The check before a save: running, and what the last one found.
    private var checking = false, checked: ProviderCheck?
    let saveOff = ModalButton("Save switched off", height: 32)

    /// The form was opened from an import and saved.
    var onImported: (() -> Void)?

    init(_ p: ModelProviderRecord?, imported: ImportDraft? = nil, store: Store, window: NSWindow?) {
        self.store = store; original = p
        let draft = p.map(ProviderDraft.init) ?? imported.map(ProviderDraft.init) ?? ProviderDraft()
        initial = draft; compat = draft.compat
        kind = ThemedSelect(ProviderKind.allCases.map(\.title), selected: draft.kind.rawValue)
        let hasKey = p != nil && p?.state != "needs_key"
        secrets = ProviderSecretFields(hasKey ? AgentConfigLogic.keyStoredHint : "API key")
        plainRow = Kit.hstack([plain, ThemedText.title("Send the key without encryption")], spacing: 8)
        let keyHolder = NSView(), keepHolder = NSView()
        keyGroup = keyHolder; keepRow = keepHolder
        super.init(title: p == nil ? "Add provider" : "Edit provider", width: 560)
        let frame = ModalFrame.make(title: title, footerLeft: unlock, footerRight: [cancel, save], width: 560, height: Self.room(window))
        for f in [name, address] { f.delegate = self }
        address.font = ThemeFont.mono(12)
        name.stringValue = draft.name; address.stringValue = draft.baseUrl
        auth.selected = Self.auths.firstIndex(of: draft.auth) ?? 0; network.selected = Self.networks.firstIndex(of: draft.network) ?? 0
        plain.isOn = draft.plainHttp; keep.isOn = draft.keepWhileLocked
        // It lives in the vault: unknown while that is locked, so it is not shown as off and cannot be changed.
        keep.isEnabled = p == nil || p?.keepWhileLocked != nil
        kind.setAccessibilityLabel("Type"); auth.setAccessibilityLabel("Sign-in"); network.setAccessibilityLabel("Network")
        plain.setAccessibilityLabel("Send the key without encryption"); keep.setSpokenLabel("Keep usable while the Password Store is locked")
        kind.onChange = { [weak self] _ in self?.pickedKind() }
        auth.onChange = { [weak self] _ in self?.showRows() }
        secrets.onPick = { [weak self] in guard let self else { return }; pickStoreEntry(on: self, store: store, fields: self.secrets) { [weak self] e in self?.report(e) } }
        // A key that is missing in the vault is only entered through the review.
        if p?.state == "needs_key" { secrets.disable("This provider has no key. Enter it with Review.") }

        frame.add(frame.group("Type", kind))
        frame.add(frame.group("Name", BackgroundAskParts.fill([FieldBox(name), error("name")], spacing: 4)))
        frame.add(frame.group("Address", BackgroundAskParts.fill([FieldBox(address), error("baseUrl"), plainRow, error("plainHttp")], spacing: 4)))
        keyHint.stringValue = imported.map { $0.keyHint.isEmpty ? "" : $0.keyHint.prefix(1).uppercased() + $0.keyHint.dropFirst() + "." } ?? ""
        keyHint.isHidden = keyHint.stringValue.isEmpty
        let k = BackgroundAskParts.fill([ThemedText.label("Key"), secrets, keyHint, error("key")], spacing: 8)
        Kit.pin(BackgroundAskParts.fill([frame.group("Sign-in", BackgroundAskParts.fill([auth, error("auth")], spacing: 4)), k], spacing: 20), in: keyHolder)
        keyRows = k
        frame.add(keyHolder)
        Kit.pin(ModalLayout.rowsBox([ModalLayout.settingRow(title: "Keep usable while the Password Store is locked", helper: AgentConfigLogic.keepHelp, control: keep)]), in: keepHolder)
        frame.add(keepHolder)
        let envNames = p?.envNames ?? draft.envNames
        notPassed.stringValue = "Not passed to Pi agents: " + envNames.joined(separator: ", ")
        notPassed.isHidden = envNames.isEmpty
        frame.add(notPassed)
        frame.add(frame.group("Network", BackgroundAskParts.fill([network, error("network")], spacing: 4)))
        for s in [headerList, modelList, loadedList, advancedList] { s.orientation = .vertical; s.alignment = .leading; s.spacing = 8 }
        loadedList.spacing = 6
        addHeader.onClick = { [weak self] in self?.addHeaderRow(HeaderDraft()) }
        frame.add(frame.group("Extra headers", BackgroundAskParts.fill([headerList, leading(addHeader), error("headers")], spacing: 8)))
        addModel.onClick = { [weak self] in self?.addModelRow(ModelDraft()) }
        loadModels.onClick = { [weak self] in self?.load() }
        frame.add(frame.group("Models", BackgroundAskParts.fill([modelList, leading(Kit.hstack([addModel, loadModels], spacing: 8)), loadedList, error("models")], spacing: 8)))
        advancedList.isHidden = true
        advancedToggle.onClick = { [weak self] in guard let self else { return }; self.advancedList.isHidden.toggle(); self.advancedToggle.title = self.advancedList.isHidden ? "Advanced…" : "Hide advanced" }
        frame.add(BackgroundAskParts.fill([leading(advancedToggle), advancedList, error("compat")], spacing: 8))
        test.onClick = { [weak self] in self?.runTest() }
        tests.onCancel = { [weak self] in self?.center.cancelTest() }
        tests.onApply = { [weak self] s in self?.applySuggestion(s) }
        frame.add(frame.group("Test", BackgroundAskParts.fill([leading(test), tests], spacing: 8), helper: ThemedText.plainHelper("Sends a few small requests to the server, and lets Pi run one command when it is installed.")))
        saveOff.isHidden = true
        saveOff.onClick = { [weak self] in self?.submit(closeAgents: false, off: true) }
        frame.add(BackgroundAskParts.fill([summary, leading(saveOff)], spacing: 8))
        summary.isHidden = true
        for d in draft.headers { addHeaderRow(d) }
        for m in draft.models { addModelRow(m) }
        if draft.models.isEmpty { addModelRow(ModelDraft()) }
        buildAdvanced()
        panel.contentView = frame.root
        save.onClick = { [weak self] in self?.submit(closeAgents: false) }
        cancel.onClick = { [weak self] in self?.close() }
        unlock.onClick = { [weak self] in self?.unlockStore() }
        unlock.isHidden = center.config?.vault == "unlocked"
        unlock.title = center.config?.vault == "missing" ? "Set up Password Store" : "Unlock"
        panel.onSubmit = save.onClick; panel.onCancel = cancel.onClick
        NotificationCenter.default.addObserver(self, selector: #selector(testMoved), name: BackgroundCenter.testMoved, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(configMoved), name: BackgroundCenter.configChanged, object: nil)
        showRows()
    }

    private var keyRows = NSView()

    private func leading(_ v: NSView) -> NSView {
        let row = Kit.hstack([v, BackgroundAskParts.spacer()], spacing: 0)
        v.setContentHuggingPriority(.required, for: .horizontal)
        return row
    }
    private func error(_ id: String) -> NSTextField {
        let t = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
        t.isHidden = true
        t.setAccessibilityLabel("\(id) error")
        errors[id] = t
        return t
    }
    private func showErrors(_ all: [String: String], general: String = "") {
        saveOff.isHidden = true
        for (id, label) in errors { label.stringValue = all[id] ?? ""; label.isHidden = all[id] == nil }
        let rest = ([general] + all.filter { errors[$0.key] == nil }.map(\.value).sorted()).filter { !$0.isEmpty }
        summary.stringValue = rest.joined(separator: "\n"); summary.isHidden = rest.isEmpty
        if let first = ["name", "baseUrl", "key", "headers", "models"].first(where: { all[$0] != nil }), let v = errors[first] { v.scrollToVisible(v.bounds.insetBy(dx: 0, dy: -60)) }
        else if !rest.isEmpty { panel.contentView?.layoutSubtreeIfNeeded(); summary.scrollToVisible(summary.bounds) }
    }
    func report(_ e: ConfigFailure) { e.field.isEmpty ? showErrors([:], general: e.sentence) : showErrors([e.field: e.sentence]) }

    @objc private func configMoved() {
        unlock.isHidden = center.config?.vault == "unlocked"
        if !keep.isEnabled, let id = original?.id, let kept = center.config?.provider(id)?.keepWhileLocked { keep.isOn = kept; keep.isEnabled = true }
        showRows()
    }
    private func unlockStore() {
        VaultUnlock.run(over: panel, store: store) { [weak self] in self?.center.loadConfig(); self?.showErrors([:]) }
    }

    private func pickedKind() {
        let k = ProviderKind(rawValue: kind.selected) ?? .openai
        auth.selected = Self.auths.firstIndex(of: k.auth) ?? 0
        if k == .anthropic && address.stringValue.trimmed.isEmpty { address.stringValue = "https://api.anthropic.com" }
        buildAdvanced(); showRows()
    }
    private func showRows() {
        let noKey = Self.auths[auth.selected] == "none"
        keyRows.isHidden = noKey
        keepRow.isHidden = noKey && headerRows.isEmpty
        let http = address.stringValue.trimmed.lowercased().hasPrefix("http://")
        plainRow.isHidden = !http
    }
    func controlTextDidChange(_ obj: Notification) {
        guard obj.object as? NSTextField === address else { return }
        showRows()
    }

    // MARK: Headers and models

    private func addHeaderRow(_ d: HeaderDraft) {
        let n = Kit.field("x-team", label: "Header name"), v = NSSecureTextField()
        n.stringValue = d.name; n.font = ThemeFont.mono(12); v.stringValue = d.value; v.usesSingleLineMode = true
        v.placeholderString = original?.headerNames.contains(d.name) == true ? "Leave empty to keep" : "Value"
        v.setSpokenLabel("Header value")
        let remove = ModalButton("", icon: .close, height: 28, iconOnly: true, label: "Remove header")
        let a = FieldBox(n, width: nil), b = FieldBox(v)
        let row = Kit.hstack([a, b, remove], spacing: 8); row.distribution = .fill
        a.widthAnchor.constraint(equalTo: b.widthAnchor).isActive = true
        headerList.addArrangedSubview(row); row.widthAnchor.constraint(equalTo: headerList.widthAnchor).isActive = true
        headerRows.append((n, v, row))
        remove.onClick = { [weak self, weak row] in
            guard let self, let row else { return }
            self.headerRows.removeAll { $0.box === row }; self.headerList.removeArrangedSubview(row); row.removeFromSuperview(); self.showRows()
        }
        showRows()
    }
    private func addModelRow(_ d: ModelDraft) {
        let id = Kit.field("model-name", label: "Model name"), context = Kit.field("128000", label: "Context window, tokens"), output = Kit.field("16384", label: "Longest answer, tokens")
        id.stringValue = d.id; context.stringValue = d.context; output.stringValue = d.output
        for f in [id, context, output] { f.font = ThemeFont.mono(12) }
        let reasoning = ThemedCheckbox(on: d.reasoning), images = ThemedCheckbox(on: d.images)
        reasoning.setAccessibilityLabel("Reasoning"); images.setAccessibilityLabel("Takes images")
        let remove = ModalButton("", icon: .close, height: 28, iconOnly: true, label: "Remove model")
        func captioned(_ caption: String, _ f: NSTextField, _ width: CGFloat) -> NSView {
            let s = Kit.vstack([ThemedText.plainHelper(caption), FieldBox(f, width: width)], spacing: 2)
            s.widthAnchor.constraint(equalToConstant: width).isActive = true
            return s
        }
        let idBox = FieldBox(id)
        let idColumn = BackgroundAskParts.fill([ThemedText.plainHelper("Name"), idBox], spacing: 2)
        let limits = Kit.hstack([idColumn, captioned("Context", context, 90), captioned("Longest answer", output, 90)], spacing: 8, alignment: .bottom)
        limits.distribution = .fill
        let checks = Kit.hstack([reasoning, ThemedText.plainHelper("Reasoning"), images, ThemedText.plainHelper("Takes images"), BackgroundAskParts.spacer(), remove], spacing: 6)
        checks.setCustomSpacing(16, after: checks.arrangedSubviews[1])
        let box = ThemedBox(.rows)
        Kit.pin(BackgroundAskParts.fill([limits, checks], spacing: 6), in: box, insets: NSEdgeInsets(top: 8, left: 10, bottom: 8, right: 10))
        modelList.addArrangedSubview(box); box.widthAnchor.constraint(equalTo: modelList.widthAnchor).isActive = true
        modelRows.append((d, id, context, output, reasoning, images, box))
        remove.onClick = { [weak self, weak box] in
            guard let self, let box else { return }
            self.modelRows.removeAll { $0.box === box }; self.modelList.removeArrangedSubview(box); box.removeFromSuperview(); self.syncLoaded()
        }
    }

    private func load() {
        let d = draft
        let problems = d.problems(original, needModels: false)
        guard problems.isEmpty else { return showErrors(problems) }
        showErrors([:]); loadModels.isEnabled = false; loadModels.title = "Loading…"
        var params = d.testParams(original)
        // The list of a saved record is asked without the model rows of a half-filled form.
        if var p = params["provider"] as? [String: Any] { p["models"] = nil; params["provider"] = p }
        if original == nil, var p = params["provider"] as? [String: Any], (p["name"] as? String ?? "").isEmpty { p["name"] = nil; params["provider"] = p }
        center.configure("models", params, reload: false) { [weak self] v, e in
            guard let self else { return }
            self.loadModels.isEnabled = true; self.loadModels.title = "Load models"
            if let e { return self.report(ConfigFailure(e.code == "NOT_FOUND" ? e.sentence : "\(e.code.isEmpty ? "" : e.code + ": ")\(e.sentence)")) }
            let list = (v as? [String: Any])?["models"] as? [[String: Any]] ?? []
            self.showLoaded(list.compactMap { m in (m["id"] as? String).map { ($0, (m["contextWindow"] as? NSNumber)?.intValue) } })
        }
    }
    private func showLoaded(_ all: [(String, Int?)]) {
        loaded = all.map { (id: $0.0, context: $0.1) }
        loadedList.arrangedSubviews.forEach { loadedList.removeArrangedSubview($0); $0.removeFromSuperview() }
        loadedChecks = []
        loadedList.addArrangedSubview(ThemedText.plainHelper(all.isEmpty ? "The server lists no models." : "The server lists \(all.count) model\(all.count == 1 ? "" : "s"). Tick the ones to use."))
        for (id, context) in all.prefix(200) {
            let box = ThemedCheckbox(on: modelRows.contains { $0.id.stringValue.trimmed == id })
            box.setAccessibilityLabel("Use \(id)")
            let label = BackgroundAskParts.text(id, ThemeFont.mono(12), .text)
            label.lineBreakMode = .byTruncatingMiddle; label.maximumNumberOfLines = 1
            let row = Kit.hstack([box, label], spacing: 8)
            row.distribution = .fill
            loadedList.addArrangedSubview(row); row.widthAnchor.constraint(equalTo: loadedList.widthAnchor).isActive = true
            box.onChange = { [weak self] on in self?.tick(id, context, on) }
            loadedChecks.append((id, box))
        }
    }
    private func tick(_ id: String, _ context: Int?, _ on: Bool) {
        if on {
            // The first empty row is filled before a new one is made.
            if let r = modelRows.first(where: { $0.id.stringValue.trimmed.isEmpty }) { r.id.stringValue = id; if let context { r.context.stringValue = String(context) } }
            else { addModelRow(ModelDraft(id: id, context: context ?? 128_000)) }
        } else {
            for r in modelRows where r.id.stringValue.trimmed == id { modelList.removeArrangedSubview(r.box); r.box.removeFromSuperview() }
            modelRows.removeAll { $0.id.stringValue.trimmed == id }
        }
    }
    private func syncLoaded() { for (id, box) in loadedChecks { box.isOn = modelRows.contains { $0.id.stringValue.trimmed == id } } }

    // MARK: Advanced

    private func buildAdvanced() {
        let api = (ProviderKind(rawValue: kind.selected) ?? .openai).api
        advancedList.arrangedSubviews.forEach { advancedList.removeArrangedSubview($0); $0.removeFromSuperview() }
        compatSelects = []
        advancedList.addArrangedSubview(ThemedText.plainHelper("What this server expects. Leave a setting at its default unless the test says otherwise."))
        for c in AgentConfigLogic.compats(api: api) {
            let values: [CompatValue?] = [nil] + (c.words.isEmpty ? [.flag(true), .flag(false)] : c.words.map(CompatValue.word))
            let select = ThemedSelect(values.map { $0?.text ?? "Default (\(c.start))" }, selected: values.firstIndex(of: compat[c.field]) ?? 0)
            select.setAccessibilityLabel(c.field)
            select.onChange = { [weak self] i in self?.compat[c.field] = values[i] }
            select.widthAnchor.constraint(equalToConstant: 180).isActive = true
            let name = BackgroundAskParts.text(c.field, ThemeFont.mono(11), .text)
            name.lineBreakMode = .byTruncatingMiddle; name.maximumNumberOfLines = 1
            name.toolTip = c.field
            let row = Kit.hstack([name, select], spacing: 8); row.distribution = .fill
            advancedList.addArrangedSubview(row); row.widthAnchor.constraint(equalTo: advancedList.widthAnchor).isActive = true
            compatSelects.append((c.field, select, values))
        }
    }

    // MARK: Test and save

    var draft: ProviderDraft {
        var d = ProviderDraft()
        d.source = initial.source; d.envNames = initial.envNames
        d.name = name.stringValue; d.kind = ProviderKind(rawValue: kind.selected) ?? .openai; d.auth = Self.auths[auth.selected]
        d.baseUrl = address.stringValue; d.network = Self.networks[network.selected]; d.plainHttp = plain.isOn
        d.headers = headerRows.map { HeaderDraft(name: $0.name.stringValue, value: $0.value.stringValue) }
        d.models = modelRows.filter { !($0.id.stringValue.trimmed.isEmpty) || modelRows.count > 1 }.map { r in
            var m = r.draft
            m.id = r.id.stringValue; m.context = r.context.stringValue; m.output = r.output.stringValue; m.reasoning = r.reasoning.isOn; m.images = r.images.isOn
            return m
        }
        d.compat = compat
        d.key = secrets.key.stringValue; d.keyFrom = secrets.keyFrom?.id
        d.keepWhileLocked = keep.isOn
        return d
    }

    private func runTest() {
        let d = draft
        let problems = d.problems(original)
        guard problems.isEmpty else { return showErrors(problems) }
        showErrors([:]); testNote = ""; checked = nil
        center.startTest("form", d.testParams(original)) { [weak self] e in self?.report(e) }
    }
    private func applySuggestion(_ s: ProviderTestRun.Suggestion) {
        compat[s.field] = s.value
        buildAdvanced()
        runTest()
    }
    @objc private func testMoved() {
        tests.show(center.testOwner == "form" ? center.test : checked?.run, note: testNote)
        test.isEnabled = center.test?.done != false && !checking
    }

    /// `off`: stored switched off, without a server that works.
    private func submit(closeAgents: Bool, off: Bool = false) {
        guard !busy else { return }
        let d = draft
        let problems = d.problems(original)
        guard problems.isEmpty else { return showErrors(problems) }
        showErrors([:]); busy = true; save.isEnabled = false
        guard !off, !closeAgents, d.needsCheck(original) else { return store(d, closeAgents: closeAgents, off: off) }
        center.forgetTest("form")
        checked = nil; checking = true; save.title = "Checking…"; testMoved()
        var ask = d.testParams(original)
        if let original { ask["shown"] = original.rev; ask["provider"] = ask["provider"] ?? [String: Any]() }
        center.configure("check", ask, reload: false) { [weak self] v, e in
            guard let self, self.checking else { return }
            self.checking = false; self.save.title = "Save"
            @MainActor func stay() { self.busy = false; self.save.isEnabled = true; self.testMoved() }
            if let e { stay(); return self.refused(e) }
            guard let c = v.flatMap(ProviderCheck.init(reply:)) else { stay(); return self.report(ConfigFailure("The answer of the check could not be read.")) }
            self.checked = c
            guard c.passed else {
                stay(); self.report(ConfigFailure(c.why)); self.saveOff.reveal()
                return
            }
            self.testMoved()
            self.store(d, closeAgents: false, off: false)
        }
    }
    private func refused(_ e: ConfigFailure) {
        if e.code == "VAULT_LOCKED" || e.code == "VAULT_MISSING" { unlock.isHidden = false; unlock.title = e.code == "VAULT_MISSING" ? "Set up Password Store" : "Unlock" }
        report(e)
    }
    private func store(_ d: ProviderDraft, closeAgents: Bool, off: Bool) {
        var params = d.saveParams(original, closeAgents: closeAgents)
        if off, var p = params["provider"] as? [String: Any] { p["enabled"] = false; params["provider"] = p }
        if let checked { params["checkId"] = checked.id }
        // Opened while locked and unlocked since: the record it is compared with does not know the option.
        if let original, original.keepWhileLocked == nil, keep.isEnabled, d.auth != "none" || !d.headers.isEmpty { params["keepWhileLocked"] = keep.isOn }
        center.configure("save", params) { [weak self] _, e in
            guard let self else { return }
            self.busy = false; self.save.isEnabled = true
            guard let e else { if self.initial.source != "manual" && self.original == nil { self.onImported?() }; return self.close() }
            if e.code == "IN_USE" {
                let ask = AskSheet(title: "Agents use this provider", message: "Still used by \(e.users). They are closed so that the change can be saved.", confirm: "Close them and save", danger: true) { [weak self] in self?.submit(closeAgents: true, off: off) }
                self.childSheet = ask
                return ask.present(on: self.panel)
            }
            self.refused(e)
        }
    }

    override func wipe() {
        secrets.wipe()
        for r in headerRows { r.value.stringValue = "" }
        NotificationCenter.default.removeObserver(self)
        center.forgetTest("form")
        if checking { checking = false; center.endCheck() }
    }

    /// What the form shows, secure fields as set or empty only.
    var debugState: [String: Any] {
        ["title": title, "kind": kind.titleOfSelectedItem ?? "", "name": name.stringValue, "address": address.stringValue, "auth": Self.auths[auth.selected], "network": Self.networks[network.selected],
         "key": secrets.debug, "keyHint": secrets.key.placeholderAttributedString?.string ?? secrets.key.placeholderString ?? "", "keyEnabled": secrets.key.isEnabled, "keep": keep.isOn, "keepEnabled": keep.isEnabled, "keepShown": !keepRow.isHidden, "plainShown": !plainRow.isHidden,
         "headers": headerRows.map { ["name": $0.name.stringValue, "value": $0.value.stringValue.isEmpty ? "empty" : "set"] },
         "models": modelRows.map { "\($0.id.stringValue)|\($0.context.stringValue)|\($0.output.stringValue)" },
         "loaded": loaded.map(\.id), "notPassed": notPassed.isHidden ? "" : notPassed.stringValue,
         "errors": errors.compactMapValues { $0.isHidden ? nil : $0.stringValue }, "summary": summary.isHidden ? "" : summary.stringValue, "test": tests.text,
         "off": !saveOff.isHidden, "offInView": saveOff.isInView, "save": save.title, "compat": compat.mapValues(\.text), "advanced": !advancedList.isHidden, "keyLine": keyHint.isHidden ? "" : keyHint.stringValue]
    }
    func debugScroll(_ to: String) {
        let views: [String: NSView] = ["name": name, "key": secrets, "models": modelList, "test": tests, "advanced": advancedList, "headers": headerList]
        if let v = views[to] { panel.contentView?.layoutSubtreeIfNeeded(); v.scrollToVisible(v.bounds) }
    }
    func debugAdd(header: (String, String)) { addHeaderRow(HeaderDraft(name: header.0, value: header.1)) }
    func debugModel(_ row: Int, _ value: String) { if row >= modelRows.count { addModelRow(ModelDraft(id: value)) } else { modelRows[row].id.stringValue = value; syncLoaded() } }
    func debugTick(_ id: String) -> Bool {
        guard let c = loadedChecks.first(where: { $0.id == id }) else { return false }
        c.box.isOn.toggle(); c.box.onChange?(c.box.isOn); return true
    }
}

/// The review of a provider that waits: where it sends its work first, then the key, then Approve or the way out.
@MainActor
final class ProviderReview: ConfigSheet {
    private let store: Store
    private var center: BackgroundCenter { store.background }
    let record: ModelProviderRecord
    private(set) var place = "unknown"
    private let placeLine = BackgroundAskParts.text("Currently resolves to: checking…", ThemeFont.sans(12), .text)
    private let warning = BackgroundAskParts.text(AgentConfigLogic.thisMacWarning, ThemeFont.sans(12), .warningText)
    let secrets = ProviderSecretFields("API key")
    private var headerFields: [(name: String, field: NSSecureTextField)] = []
    let keep = ThemedSwitch(), plain = ThemedCheckbox()
    private var plainRow = NSStackView()
    /// The proposal changed under the open sheet: the page reads it again and opens the review anew.
    var onChanged: ((ModelProviderRecord) -> Void)?
    let approve = ModalButton("Approve", style: .primary, height: 32), reject: ModalButton, cancel = ModalButton("Cancel", height: 32), unlock = ModalButton("Unlock")
    private let error = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    private var busy = false
    var onRemove: ((ModelProviderRecord) -> Void)?
    private var shownTexts: [String] = []
    let saveOff = ModalButton("Save switched off")
    private var checking = false
    private let suggested = BackgroundAskParts.text("", ThemeFont.sans(12), .text)

    init(_ p: ModelProviderRecord, notice: String = "", store: Store, window: NSWindow?) {
        self.store = store; record = p
        reject = ModalButton(p.approval == "pending" ? "Reject" : "Remove provider", style: .danger, height: 32)
        super.init(title: "Review \(p.name)", width: 560)
        let frame = ModalFrame.make(title: "Review \(p.name)", footerLeft: reject, footerRight: [cancel, approve], width: 560, height: Self.room(window))
        func line(_ s: String, _ font: NSFont = ThemeFont.sans(12), _ token: Theme.Token = .text) -> NSTextField { shownTexts.append(s); return BackgroundAskParts.text(s, font, token) }
        let address = line(p.baseUrl, ThemeFont.mono(13))
        address.isSelectable = true; address.lineBreakMode = .byCharWrapping; address.setAccessibilityLabel("Address")
        warning.isHidden = true
        let proposed = p.approval == "pending"
        if !notice.isEmpty { frame.add(line(notice, ThemeFont.sans(13), .warningText)) }
        plain.setAccessibilityLabel("Send the key without encryption")
        plainRow = Kit.hstack([plain, ThemedText.title("Send the key without encryption")], spacing: 8)
        plainRow.isHidden = true
        var about: [NSView] = [address, placeLine, warning, plainRow]
        if p.plainHttp { about.append(line("The key is sent without encryption.", ThemeFont.sans(12), .warningText)) }
        frame.add(frame.group("Sends its work and your key to", BackgroundAskParts.fill(about, spacing: 6)))
        frame.add(line(BackgroundAsk.visible(AgentConfigLogic.waitingText(p))))
        if proposed { frame.add(line(AgentConfigLogic.agentText, ThemeFont.sans(12), .textFaint)) }
        if !p.note.isEmpty { frame.add(frame.group(proposed ? "Note from the agent" : "Note from the proposer", line(BackgroundAsk.visible(String(p.note.prefix(200)))))) }
        let kind = ProviderKind.of(api: p.api, baseUrl: p.baseUrl)
        let sign = p.auth == "none" ? "no key" : p.auth == "bearer" ? "bearer token" : "x-api-key header"
        frame.add(frame.group("Settings", line("\(kind.title)  ·  \(sign)  ·  \(p.network == "direct" ? "direct" : "your shell's proxy")")))
        frame.add(frame.group("Models", line(p.models.map(\.id).joined(separator: "\n"), ThemeFont.mono(12))))
        if p.auth != "none" {
            secrets.onPick = { [weak self] in guard let self else { return }; pickStoreEntry(on: self, store: store, fields: self.secrets) { [weak self] e in self?.fail(e) } }
            suggested.stringValue = AgentConfigLogic.suggestedKeyLine(p) ?? ""; suggested.isHidden = p.suggestedKey == nil
            frame.add(frame.group("Key", BackgroundAskParts.fill([suggested, secrets], spacing: 6), helper: ThemedText.plainHelper("Enter it again, even if it was stored before. A stored key is never filled in.")))
        }
        for header in p.headerNames {
            let v = NSSecureTextField(); v.usesSingleLineMode = true; v.placeholderString = "Value"; v.setSpokenLabel("Value of \(header)")
            headerFields.append((header, v))
            frame.add(frame.group("Header \(header)", FieldBox(v)))
        }
        keep.setSpokenLabel("Keep usable while the Password Store is locked"); keep.isOn = p.keepWhileLocked ?? false
        if p.auth != "none" || !p.headerNames.isEmpty {
            frame.add(ModalLayout.rowsBox([ModalLayout.settingRow(title: "Keep usable while the Password Store is locked", helper: AgentConfigLogic.keepHelp, control: keep)]))
        }
        error.isHidden = true
        unlock.isHidden = true; unlock.onClick = { [weak self] in self?.unlockStore() }
        saveOff.isHidden = true; saveOff.onClick = { [weak self] in self?.submit(off: true) }
        frame.add(BackgroundAskParts.fill([error, Kit.hstack([unlock, saveOff, BackgroundAskParts.spacer()], spacing: 8)], spacing: 6))
        panel.contentView = frame.root
        approve.onClick = { [weak self] in self?.submit() }
        cancel.onClick = { [weak self] in self?.close() }
        reject.onClick = { [weak self] in self?.turnDown() }
        panel.onSubmit = approve.onClick; panel.onCancel = cancel.onClick
        approve.isEnabled = false
        lookUp()
    }

    /// The one moment the name is looked up: the operator asked for the review.
    private func lookUp() {
        center.configure("place", ["id": record.id], reload: false) { [weak self] v, e in
            guard let self else { return }
            self.place = AgentConfigLogic.place((v as? [String: Any])?["place"] as? String ?? "unknown")
            self.placeLine.stringValue = "Currently resolves to: \(self.place)"
            self.warning.isHidden = self.place != "this Mac"
            self.plainRow.isHidden = !AgentConfigLogic.needsPlainTick(self.record, place: self.place)
            self.approve.isEnabled = e == nil
            self.useSuggested()
            if let e { self.fail(e) }
        }
    }
    /// The entry the agent named is chosen in advance, but never for an address on this Mac: any program can listen there.
    private func useSuggested() {
        let p = center.config?.provider(record.id) ?? record
        guard record.auth != "none", let entry = p.suggestedKey, entry == record.suggestedKey else { return }
        suggested.stringValue = AgentConfigLogic.suggestedKeyLine(p) ?? ""
        if p.suggestedKeyName.isEmpty { unlock.isHidden = center.config?.vaultLocked != true; return }
        guard ["internal network", "internet"].contains(place), secrets.keyFrom == nil, secrets.key.stringValue.isEmpty else { return }
        secrets.pick(entry, p.suggestedKeyName)
    }
    private func fail(_ e: ConfigFailure) {
        saveOff.isHidden = true
        error.stringValue = e.field == "plainHttp" ? "Tick \"Send the key without encryption\" to use this address, or reject it." : e.sentence; error.isHidden = false
        unlock.isHidden = e.code != "VAULT_LOCKED" && e.code != "VAULT_MISSING"
        unlock.title = e.code == "VAULT_MISSING" ? "Set up Password Store" : "Unlock"
        panel.contentView?.layoutSubtreeIfNeeded(); error.scrollToVisible(error.bounds)
    }
    private func unlockStore() {
        VaultUnlock.run(over: panel, store: store) { [weak self] in self?.error.isHidden = true; self?.unlock.isHidden = true; self?.center.loadConfig { self?.useSuggested() } }
    }

    private func submit(off: Bool = false) {
        guard !busy, approve.isEnabled else { return }
        var edits: [String: Any] = !plainRow.isHidden && plain.isOn ? ["plainHttp": true] : [:]
        if off { edits["enabled"] = false }
        var params: [String: Any] = ["id": record.id, "shown": record.rev, "place": place, "provider": edits]
        if record.auth != "none" {
            if let from = secrets.keyFrom { params["keyFrom"] = from.id } else if !secrets.key.stringValue.isEmpty { params["key"] = secrets.key.stringValue }
        }
        let headers = Dictionary(headerFields.filter { !$0.field.stringValue.isEmpty }.map { ($0.name, $0.field.stringValue) }, uniquingKeysWith: { $1 })
        if !headers.isEmpty { params["headers"] = headers }
        let ask = params   // the check takes no more than this
        if keep.isOn != (record.keepWhileLocked ?? false) { params["keepWhileLocked"] = keep.isOn }
        // The daemon takes an approval without a key, and the provider would go on waiting for one.
        if record.state == "needs_key" || record.state == "pending" {
            if record.auth != "none" && params["key"] == nil && params["keyFrom"] == nil { return fail(ConfigFailure("KEY_REQUIRED: Enter the key, or copy it from the Password Store.")) }
            if headers.count < record.headerNames.count { return fail(ConfigFailure("KEY_REQUIRED: Enter a value for every header.")) }
        }
        busy = true; approve.isEnabled = false; error.isHidden = true; saveOff.isHidden = true
        guard !off, record.enabled else { return send(params) }
        checking = true; approve.title = "Checking…"
        center.configure("check", ask, reload: false) { [weak self] v, e in
            guard let self, self.checking else { return }
            self.checking = false; self.approve.title = "Approve"
            if let c = v.flatMap(ProviderCheck.init(reply:)), c.passed { params["checkId"] = c.id; return self.send(params) }
            self.busy = false; self.approve.isEnabled = true
            if e?.code == "CHANGED" { self.onChanged?(self.record); return }
            self.fail(e ?? ConfigFailure(v.flatMap(ProviderCheck.init(reply:))?.why ?? "The answer of the check could not be read."))
            if e == nil { self.saveOff.reveal() } else { self.saveOff.isHidden = true }
        }
    }
    private func send(_ params: [String: Any]) {
        center.configure("approve", params) { [weak self] _, e in
            guard let self else { return }
            self.busy = false; self.approve.isEnabled = true
            guard let e else { return self.close() }
            if e.code == "CHANGED" { self.onChanged?(self.record) } else { self.fail(e) }
        }
    }
    private func turnDown() {
        if record.approval != "pending" { close(); onRemove?(record); return }
        center.configure("reject", ["id": record.id]) { [weak self] _, e in if let e { self?.fail(e) } else { self?.close() } }
    }

    /// Text runs that a click would follow; agent text must give none.
    static func links(_ v: NSView?) -> Int {
        guard let v else { return 0 }
        var n = 0
        if let t = v as? NSTextField { let s = t.attributedStringValue; s.enumerateAttribute(.link, in: NSRange(location: 0, length: s.length)) { value, _, _ in if value != nil { n += 1 } } }
        return v.subviews.reduce(n) { $0 + links($1) }
    }
    func debugScroll(_ to: String) {
        panel.contentView?.layoutSubtreeIfNeeded()
        let v: NSView = to == "bottom" ? error.superview ?? error : secrets
        v.scrollToVisible(v.bounds)
    }
    func debugHeaders(_ value: String) { for h in headerFields { h.field.stringValue = value } }

    override func wipe() {
        secrets.wipe()
        for h in headerFields { h.field.stringValue = "" }
        if checking { checking = false; center.endCheck() }
    }

    var debugState: [String: Any] {
        ["title": title, "address": record.baseUrl, "place": placeLine.stringValue, "warning": warning.isHidden ? "" : warning.stringValue, "key": secrets.debug,
         "off": !saveOff.isHidden, "offInView": saveOff.isInView, "suggested": suggested.isHidden ? "" : suggested.stringValue, "approve": approve.isEnabled, "reject": reject.title, "plainShown": !plainRow.isHidden, "links": Self.links(panel.contentView), "error": error.isHidden ? "" : error.stringValue, "texts": shownTexts,
         "headers": headerFields.map { ["name": $0.name, "value": $0.field.stringValue.isEmpty ? "empty" : "set"] }]
    }
}

private extension ModalButton {
    /// Shows a button that a failure brings up, and scrolls to it: it stands below the text, out of sight in a small window.
    func reveal() {
        isHidden = false
        window?.contentView?.layoutSubtreeIfNeeded()
        scrollToVisible(bounds.insetBy(dx: 0, dy: -12))
    }
    var isInView: Bool { !isHiddenOrHasHiddenAncestor && visibleRect.height >= bounds.height - 1 }
}
