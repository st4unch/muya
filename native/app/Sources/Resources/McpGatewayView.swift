// The Gateway tab (docs/prd-mcp-redesign.md): tool visibility and reply format on the left, model-assisted search on the right, and a footer
// that is always in sight with Reset, Test and Save. Nothing is stored until Save Changes; the rules of the draft are in `McpGatewayDraft`.

import AppKit

/// The settings behind the tab: what the daemon stores, the draft, the model list and the state of a save or test.
@MainActor
final class McpGatewaySettings {
    private let service: ResourcesService
    private(set) var draft = McpGatewayDraft()
    private(set) var providers: [String: [String: Any]] = [:]
    private(set) var modelsLoaded = false, fetching = false, saving = false, testing = false
    /// A custom model without a name cannot be saved.
    var modelComplete = true { didSet { if modelComplete != oldValue { onChange?() } } }
    /// Under the model fields: what the search says about itself, or the last test.
    private(set) var status = "", statusTone = McpTone.neutral
    /// In the footer: the last save.
    private(set) var outcome = "", outcomeTone = McpTone.neutral
    private(set) var unavailable = false
    var onChange: (() -> Void)?
    private var seq = 0

    init(service: ResourcesService) { self.service = service }

    var installed: [String] { McpSearchModel.clis.filter { providers[$0]?["available"] as? Bool == true } }
    var stored: McpGatewayValues? { draft.stored }
    var hasChanges: Bool { draft.isChanged || !modelComplete }
    var canSave: Bool { draft.isChanged && modelComplete && !saving }
    /// Why the model cannot be tested now; nil: it can.
    var testRefusal: String? {
        if saving || testing || !modelsLoaded { return "Busy" }
        if draft.isTouched(.model) || !modelComplete { return "Save first: the test uses the saved model." }
        guard let m = stored?.model else { return "Choose and save a model first." }
        return installed.contains(m.cli) ? nil : "\(McpSearchModel.name(m.cli)) is not available."
    }

    /// `models` false: only what is stored. Listing the models starts the CLIs of Claude, Codex and OpenCode, so it waits until the page is shown.
    func load(refreshModels: Bool = false, models: Bool = true) {
        seq += 1; let mine = seq
        service.gatewayMode { [weak self] r in
            guard let self, mine == self.seq, !self.saving else { return }
            if case let .success(v) = r, let values = McpGatewayValues(v) { self.draft.load(values); self.unavailable = false } else { self.unavailable = true }
            self.onChange?()
            guard models else { return }
            if self.modelsLoaded, !refreshModels { self.loadStatus() } else { self.loadModels(refresh: refreshModels) }
        }
    }

    private func loadModels(refresh: Bool) {
        guard !fetching else { return }
        fetching = true; onChange?()
        service.searchModels(refresh: refresh) { [weak self] r in
            guard let self else { return }
            self.fetching = false
            if case let .success(v) = r, let choices = v as? [String: [String: Any]] { self.providers = choices; self.modelsLoaded = true; self.loadStatus() }
            else { self.say("Could not load the CLI list.", .danger) }
            self.onChange?()
        }
    }

    private func say(_ s: String, _ tone: McpTone = .neutral) { status = s; statusTone = tone }

    private func loadStatus() {
        let saved = stored?.model
        if let saved, providers[saved.cli]?["available"] as? Bool == false {
            let message = providers[saved.cli]?["message"] as? String ?? "The selected CLI is unavailable."
            say("Saved model: \(saved.model). \(message) Select Off and save to disable model search.", .warn); onChange?()
            return
        }
        service.searchStatus { [weak self] r in
            guard let self, !self.draft.isTouched(.model), !self.saving, !self.testing, case let .success(v) = r, let info = v as? [String: Any] else { return }
            if info["paused"] as? Bool == true { self.say("Paused for keyword search. " + (info["message"] as? String ?? ""), .warn) }
            else if let m = info["message"] as? String { self.say(m) }
            else if self.stored?.model == nil { self.say(self.installed.isEmpty ? "No compatible model CLI found." : "") }
            else if !self.status.hasPrefix("Test ") { self.say("Saved.") }
            self.onChange?()
        }
    }

    // MARK: Changes

    func edit(_ change: (inout McpGatewayDraft) -> Void) {
        let before = draft
        change(&draft)
        guard draft != before else { return }
        outcome = ""
        if draft.isTouched(.model) != before.isTouched(.model) || draft.shown?.model != before.shown?.model { say("") }
        onChange?()
    }
    func reset() { draft.reset(); modelComplete = true; outcome = ""; say(""); onChange?(); if modelsLoaded { loadStatus() } }

    func save(_ done: ((Bool) -> Void)? = nil) {
        guard canSave else { done?(!draft.isChanged); return }
        saving = true; outcome = ""
        // A reply to an older read must not put the old values back.
        seq += 1
        let sent = draft
        onChange?()
        service.savePreferences(sent.parameters) { [weak self] r in
            guard let self else { return }
            self.saving = false
            var failed: [McpGatewayDraft.Field] = McpGatewayDraft.Field.allCases.filter(sent.isTouched), why = ""
            switch r {
            case let .success(v): failed = self.draft.saved(sent, reply: v)
            case let .failure(e): why = " " + e.message
            }
            if failed.isEmpty { self.outcome = "Saved"; self.outcomeTone = .ok }
            else { self.outcome = "Could not save the \(McpGatewayDraft.names(failed)).\(why)"; self.outcomeTone = .danger }
            if sent.isTouched(.model), !failed.contains(.model) { self.say(self.stored?.model == nil ? "Model search is off." : "Saved.") }
            self.onChange?()
            done?(failed.isEmpty)
        }
    }

    func test() {
        guard testRefusal == nil else { return }
        testing = true; say("Testing…"); onChange?()
        service.testSearchModel { [weak self] r in
            guard let self else { return }
            self.testing = false
            if case let .success(v) = r, let t = v as? [String: Any], let ms = t["ms"] as? Int {
                let ok = t["ok"] as? Bool == true
                self.say(ok ? "Test passed in \(ms) ms." : "Test failed in \(ms) ms. " + (t["message"] as? String ?? ""), ok ? .ok : .danger)
            } else { self.say("Could not test the selected model.", .danger) }
            self.onChange?()
        }
    }
}

@MainActor
final class McpGatewayView: NSView, NSTextFieldDelegate {
    let settings: McpGatewaySettings
    /// Two columns from this width on, one below it.
    static let twoColumns: CGFloat = 980
    var onChange: (() -> Void)?

    private let mode = ThemedSegmented(options: ["Full", "Compact"]), format = ThemedSegmented(options: ["TOON", "JSON"])
    private let modeText = McpUI.text(""), modeForeign = McpUI.text("", tone: .warn), formatForeign = McpUI.text("", tone: .warn), modelForeign = McpUI.text("", tone: .warn)
    private let warning = McpCallout(GatewayCardLogic.helperText), unavailable = McpCallout(GatewayCardLogic.modeUnavailableText + ". Muya's service did not answer.", tone: .danger)
    private var provider: ThemedSelect!, model: ThemedSelect!, effort: ThemedSelect!, when: ThemedSelect!
    private let custom = NSTextField(string: ""), status = McpUI.text("")
    private var customGroup: NSView!, modelGroups: [NSView] = []
    private var refresh: ModalButton!, reset: ModalButton!, probe: ModalButton!, save: ModalButton!
    private let footerText = Kit.label("", size: 12, color: Theme.dynamic(.textMuted)), footerDot = McpStatusDot(.warn)
    let scroll = NSScrollView()
    private let doc = ModalDocView(), left = Kit.vstack([], spacing: 12), right = Kit.vstack([], spacing: 12)
    private var wideLayout: [NSLayoutConstraint] = [], narrowLayout: [NSLayoutConstraint] = []
    private var isWide: Bool?
    private static let customTitle = "Custom model…"

    init(settings: McpGatewaySettings) {
        self.settings = settings
        super.init(frame: .zero)
        build()
        settings.onChange = { [weak self] in self?.render(); self?.onChange?() }
        render()
    }
    required init?(coder: NSCoder) { fatalError() }

    private func card(_ title: String, _ help: String, accessory: NSView? = nil, _ views: [NSView]) -> NSView {
        let box = ThemedBox(.card)
        let head = McpUI.line([ThemedText.title(title)])
        if let accessory { head.addArrangedSubview(accessory) }
        // Titles stand on one line across the columns, with a button beside them or not.
        head.heightAnchor.constraint(equalToConstant: 20).isActive = true
        let s = McpUI.column([McpUI.column([head, McpUI.text(help)], spacing: 3)] + views, spacing: 12)
        box.addSubview(s)
        NSLayoutConstraint.activate([s.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 16), s.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -16), s.topAnchor.constraint(equalTo: box.topAnchor, constant: 14), s.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -16)])
        return box
    }

    private func group(_ title: String, _ control: NSView) -> NSView {
        let l = Kit.label(title, size: 12, color: Theme.dynamic(.textMuted))
        let s = McpUI.column([control], spacing: 5); s.insertArrangedSubview(l, at: 0)
        return s
    }

    private func build() {
        for (s, label) in [(mode, "Tool visibility"), (format, "Tool reply format")] { s.keyboard = true; s.setAccessibilityLabel(label) }
        mode.onChange = { [weak self] i in self?.settings.edit { $0.set(mode: GatewayCardLogic.modes[i]) } }
        format.onChange = { [weak self] i in self?.settings.edit { $0.set(format: i == 1 ? "json" : "toon") } }
        func pick(_ label: String, _ titles: [String], _ change: @escaping () -> Void) -> ThemedSelect {
            let s = ThemedSelect(titles); s.setAccessibilityLabel(label); s.keyboard = true; s.onChange = { _ in change() }
            s.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            return s
        }
        provider = pick("Provider", ["Off"]) { [weak self] in self?.populateModels(nil); self?.populateEffort(nil); self?.edited() }
        model = pick("Model", [""]) { [weak self] in guard let self else { return }; if self.isCustom { self.custom.stringValue = "" }; self.edited(); if self.isCustom { self.window?.makeFirstResponder(self.custom) } }
        effort = pick("Effort", ["low"]) { [weak self] in self?.edited() }
        when = pick("When to use the model", ["Weak matches", "Every search"]) { [weak self] in self?.edited() }
        custom.placeholderString = "Claude model ID"; custom.font = ThemeFont.sans(13); custom.textColor = Theme.dynamic(.text); custom.delegate = self
        custom.setAccessibilityLabel("Custom model ID")
        refresh = McpUI.icon(.refresh, "Look for model CLIs and their models again") { [weak self] in self?.settings.load(refreshModels: true) }

        func pair(_ a: NSView, _ b: NSView) -> NSView { let s = Kit.hstack([a, b], spacing: 12, alignment: .top); s.distribution = .fillEqually; return s }
        customGroup = group("Model ID", FieldBox(custom))
        let effortGroup = group("Effort", effort), whenGroup = group("When", when), modelGroup = group("Model", model)
        modelGroups = [modelGroup, effortGroup, whenGroup]

        McpUI.fill(left, card("Tool Visibility", "Choose how many Muya tools agents see directly in a session.", [McpUI.line([mode]), modeText, modeForeign, warning, McpUI.text(GatewayCardLogic.appliesText)]))
        McpUI.fill(left, card("Tool Reply Format", "TOON uses fewer tokens. JSON restores structured replies.", [McpUI.line([format]), formatForeign]))
        McpUI.fill(right, card("Model-Assisted Search", "A model ranks the tools an agent searches for, on top of the keyword search.", accessory: refresh, [
            pair(group("Provider", provider), modelGroup), customGroup, pair(effortGroup, whenGroup), modelForeign, status,
            McpCallout("Each model call uses your plan or API quota. It sends the query and candidate tool names and descriptions to the model provider.", tone: .neutral, icon: .shieldCheck),
        ]))

        scroll.documentView = doc; scroll.hasVerticalScroller = true; scroll.drawsBackground = false; scroll.borderType = .noBorder; scroll.setAccessibilityLabel("Gateway settings")
        reset = McpUI.button("Reset Changes", help: "Back to the saved settings") { [weak self] in self?.settings.reset() }
        probe = McpUI.button("Test Configuration", .cable) { [weak self] in self?.settings.test() }
        save = McpUI.button("Save Changes", style: .primary) { [weak self] in self?.settings.save() }
        footerText.lineBreakMode = .byTruncatingTail; footerText.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); footerText.setAccessibilityLabel("Settings state")
        let gap = NSView(); gap.setContentHuggingPriority(NSLayoutConstraint.Priority(1), for: .horizontal)
        let footer = Kit.hstack([reset, footerDot, footerText, gap, probe, save], spacing: 8); footer.distribution = .fill
        let rule = ModalRule()
        for v in [unavailable, left, right] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; doc.addSubview(v) }
        doc.translatesAutoresizingMaskIntoConstraints = false
        for v in [scroll, rule, footer] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; addSubview(v) }
        let top = unavailable.topAnchor.constraint(equalTo: doc.topAnchor, constant: 14)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: topAnchor), scroll.leadingAnchor.constraint(equalTo: leadingAnchor), scroll.trailingAnchor.constraint(equalTo: trailingAnchor), scroll.bottomAnchor.constraint(equalTo: rule.topAnchor),
            rule.leadingAnchor.constraint(equalTo: leadingAnchor), rule.trailingAnchor.constraint(equalTo: trailingAnchor), rule.bottomAnchor.constraint(equalTo: footer.topAnchor),
            footer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16), footer.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16), footer.bottomAnchor.constraint(equalTo: bottomAnchor), footer.heightAnchor.constraint(equalToConstant: 52),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor), doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            top, unavailable.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: 16), unavailable.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -16),
            left.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: 16), doc.bottomAnchor.constraint(greaterThanOrEqualTo: left.bottomAnchor, constant: 16), doc.bottomAnchor.constraint(greaterThanOrEqualTo: right.bottomAnchor, constant: 16),
        ])
        shownTop = left.topAnchor.constraint(equalTo: unavailable.bottomAnchor, constant: 12)
        hiddenTop = left.topAnchor.constraint(equalTo: doc.topAnchor, constant: 14)
        let half = left.widthAnchor.constraint(equalTo: right.widthAnchor), cap = left.widthAnchor.constraint(lessThanOrEqualToConstant: 720)
        let fill = right.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -16); fill.priority = .defaultHigh
        wideLayout = [right.topAnchor.constraint(equalTo: left.topAnchor), right.leadingAnchor.constraint(equalTo: left.trailingAnchor, constant: 14), half, cap, fill]
        narrowLayout = [left.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -16), right.topAnchor.constraint(equalTo: left.bottomAnchor, constant: 12),
                        right.leadingAnchor.constraint(equalTo: left.leadingAnchor), right.trailingAnchor.constraint(equalTo: left.trailingAnchor)]
        arrange(1200)
    }
    private var shownTop: NSLayoutConstraint!, hiddenTop: NSLayoutConstraint!

    override func setFrameSize(_ size: NSSize) { super.setFrameSize(size); if size.width > 0 { arrange(size.width) } }
    private func arrange(_ width: CGFloat) {
        let wide = width >= Self.twoColumns
        guard wide != isWide, !wideLayout.isEmpty else { return }
        isWide = wide
        NSLayoutConstraint.deactivate(wide ? narrowLayout : wideLayout); NSLayoutConstraint.activate(wide ? wideLayout : narrowLayout)
    }

    // MARK: The model fields

    private var isCustom: Bool { model.titleOfSelectedItem == Self.customTitle }
    private var cli: String? { settings.installed.indices.contains(provider.selected - 1) ? settings.installed[provider.selected - 1] : nil }
    /// What the fields say; nil while a custom model has no name.
    private var chosen: McpSearchModel?? {
        guard let cli else { return .some(nil) }
        let id = isCustom ? (custom.currentEditor()?.string ?? custom.stringValue).trimmingCharacters(in: .whitespacesAndNewlines) : model.titleOfSelectedItem ?? ""
        guard !id.isEmpty, let level = effort.titleOfSelectedItem else { return nil }
        return .some(McpSearchModel(cli: cli, model: id, effort: level, mode: when.selected == 1 ? "always" : "weak"))
    }

    private func edited() {
        if let c = chosen { settings.modelComplete = true; settings.edit { $0.set(model: c) } } else { settings.modelComplete = false }
        render()
    }
    func controlTextDidChange(_ notification: Notification) { edited() }

    private func populateModels(_ preferred: String?) {
        var ids = cli.flatMap { settings.providers[$0]?["models"] as? [String] } ?? []
        if cli == "claude" { ids.append(Self.customTitle) } else if let preferred, !ids.contains(preferred) { ids.insert(preferred, at: 0) }
        model.titles = ids.isEmpty ? [""] : ids
        model.selected = preferred.flatMap { ids.firstIndex(of: $0) } ?? (preferred != nil && cli == "claude" ? ids.count - 1 : 0)
        if custom.currentEditor() == nil { custom.stringValue = preferred ?? "" }
    }
    private func populateEffort(_ preferred: String?) {
        var levels = ["low", "medium", "high"]
        if cli == "claude" { levels += ["xhigh", "max"] }
        if cli == "codex" { levels += ["xhigh", "max", "ultra"] }
        if cli == "opencode" { levels.insert("minimal", at: 0) }
        if let preferred, !levels.contains(preferred) { levels.append(preferred) }
        effort.titles = levels; effort.selected = levels.firstIndex(of: preferred ?? "low") ?? 0
    }

    /// Puts the model fields on what the draft holds, unless they already say it.
    private func showModel(_ m: McpSearchModel?) {
        var titles = ["Off"] + settings.installed.map(McpSearchModel.name)
        let gone = m.map { !settings.installed.contains($0.cli) } ?? false
        if let m, gone { titles.append(McpSearchModel.name(m.cli) + " unavailable") }
        if provider.titles == titles, settings.modelComplete, let c = chosen, c == m, !gone { return }
        if !settings.modelComplete, provider.titles == titles { return }
        provider.titles = titles
        provider.selected = gone ? titles.count - 1 : m.flatMap { x in settings.installed.firstIndex(of: x.cli) }.map { $0 + 1 } ?? 0
        populateModels(m?.model); populateEffort(m?.effort); when.selected = m?.mode == "always" ? 1 : 0
    }

    private func render() {
        let s = settings, v = s.draft.shown, ready = v != nil && !s.saving
        mode.selected = v?.mode == "compact" ? 1 : 0; format.selected = v?.format == "json" ? 1 : 0
        for c in [mode, format] { c.isEnabled = ready; c.alphaValue = ready ? 1 : 0.5 }
        modeText.stringValue = v?.mode == "compact" ? "Compact: agents see a short list and find every other tool by searching for it." : "Full: every Muya tool is listed in each session, which takes more of its context."
        for (l, f) in [(modeForeign, McpGatewayDraft.Field.mode), (formatForeign, .format), (modelForeign, .model)] { l.stringValue = s.draft.changedElsewhere(f) ?? ""; l.isHidden = l.stringValue.isEmpty }
        unavailable.isHidden = !s.unavailable
        NSLayoutConstraint.deactivate([s.unavailable ? hiddenTop : shownTop]); NSLayoutConstraint.activate([s.unavailable ? shownTop : hiddenTop])
        if s.modelsLoaded { showModel(v?.model ?? nil) }
        let on = ready && s.modelsLoaded && !s.fetching && !s.testing
        for c in [provider, model, effort, when] as [NSControl] { c.isEnabled = on; c.alphaValue = on ? 1 : 0.5 }
        custom.isEnabled = on
        for g in modelGroups { g.alphaValue = cli == nil ? 0.45 : 1 }
        if cli == nil { for c in [model, effort, when] as [NSControl] { c.isEnabled = false } }
        customGroup.isHidden = cli == nil || !isCustom
        let text = !s.modelComplete ? "Enter the ID of the model." : s.fetching && !s.modelsLoaded ? "Looking for model CLIs…" : s.status
        status.stringValue = text; status.isHidden = text.isEmpty; status.textColor = (s.modelComplete ? s.statusTone : .warn).color
        refresh.isEnabled = !s.fetching && !s.saving && !s.testing

        let changed = s.hasChanges
        let (word, tone): (String, McpTone) = s.saving ? ("Saving…", .neutral) : !s.outcome.isEmpty ? (s.outcome, s.outcomeTone) : changed ? ("Unsaved changes", .warn) : ("", .neutral)
        footerText.stringValue = word; footerText.textColor = tone.color; footerText.toolTip = word; footerDot.tone = tone; footerDot.isHidden = word.isEmpty || s.saving
        reset.isEnabled = changed && !s.saving
        probe.isEnabled = s.testRefusal == nil; probe.title = s.testing ? "Testing…" : "Test Configuration"
        probe.toolTip = s.testRefusal ?? "Asks the saved model once. This uses your plan or API quota."
        save.isEnabled = s.canSave; save.title = s.saving ? "Saving…" : "Save Changes"
    }

    /// Scrolls the model search into view (live checks).
    func revealModelSearch() { window?.layoutIfNeeded(); doc.scrollToVisible(right.frame) }

    #if MUYA_TEST_HOOKS
    func debugPick(cli name: String, model id: String, mode: String) -> Bool {
        guard let i = settings.installed.firstIndex(of: name), settings.modelsLoaded, !settings.saving else { return false }
        provider.selected = i + 1; populateModels(nil); populateEffort(nil)
        guard let m = model.titles.firstIndex(of: id) else { return false }
        model.selected = m; when.selected = mode == "always" ? 1 : 0
        edited(); return true
    }
    func debugOff() { provider.selected = 0; populateModels(nil); populateEffort(nil); edited() }
    var debugState: String {
        let m = settings.stored?.model
        return "loaded=\(settings.modelsLoaded && settings.stored != nil) cli=\(m?.cli ?? "-") model=\(m?.model ?? "-") mode=\(m?.mode ?? "-") selection=\(provider.titleOfSelectedItem ?? "-")\n\(settings.status)"
    }
    var debugInfo: [String: Any] {
        window?.layoutIfNeeded()
        var narrowest: CGFloat = 9999
        func walk(_ v: NSView) { if v.isHidden { return }; if let l = v as? WrappingLabel, l.stringValue.count > 30 { narrowest = min(narrowest, l.frame.width) }; v.subviews.forEach(walk) }
        walk(doc)
        return ["columns": isWide == true ? 2 : 1, "narrowestText": Int(narrowest), "changed": settings.draft.isChanged, "save": save.isEnabled, "reset": reset.isEnabled, "test": probe.isEnabled,
                "testHelp": probe.toolTip ?? "", "state": footerText.stringValue, "foreign": [modeForeign, formatForeign, modelForeign].filter { !$0.isHidden }.map(\.stringValue),
                "shownMode": mode.selected == 1 ? "compact" : "full", "shownFormat": format.selected == 1 ? "json" : "toon", "status": status.stringValue, "texts": McpUI.debugTexts(self)]
    }
    #endif
}
