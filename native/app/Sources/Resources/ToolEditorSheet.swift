// The tool editor of the Tools tab: one tool of one managed server. Original and effective name and description side by side,
// an alias, the model-facing description, Enabled, Ask every time, parameter defaults and the read-only input schema.
// Saving or resetting writes only this tool's policy through the daemon (`gateway.tool_policy_save` / `tool_policy_reset`);
// nothing here ever calls the tool, and the server itself is never modified.

import AppKit

@MainActor
final class ToolEditorSheet: NSObject, NSTextFieldDelegate, NSTextViewDelegate {
    private let service: ResourcesService
    private let server: String
    private(set) var entry: ToolPolicyEntry
    private let all: [ToolPolicyEntry]
    private let fields: [ToolPolicyLogic.ParamField]
    private let complex: [String]
    /// The policy was saved or reset (the reply of the daemon).
    var onChanged: (() -> Void)?
    /// Test Tool was asked for (the editor stays open behind it).
    var onTest: ((ToolPolicyEntry) -> Void)?
    var onClosed: (() -> Void)?

    private var dialog: DialogPanel?
    private var frame: ModalFrame?
    private let alias = NSTextField(string: "")
    private let aliasNote = ThemedText.helper(ToolPolicyLogic.aliasRule)
    private var descriptionBox: (box: InputFrame, view: NSTextView)?
    private let enabled = ThemedSwitch(isOn: true)
    private let ask = ThemedSwitch(isOn: false)
    private var textInputs: [String: NSTextField] = [:]
    private var selectInputs: [String: ThemedSelect] = [:]
    private let effectiveName = Kit.label("", size: 13, color: Theme.dynamic(.text), lines: 1)
    private let effectiveDescription = Kit.label("", size: 12, color: Theme.dynamic(.text), lines: 0)
    private let status = Kit.label("", size: 11, color: Theme.dynamic(.dangerText), lines: 0)
    private let save = ThemedButton("Save", style: .primary)
    private let cancel = ThemedButton("Cancel")
    private let reset = ThemedButton("Reset to Original", style: .danger)
    private let test = ThemedButton("Test Tool…")
    private let keep = ThemedButton("Keep Settings")
    private let confirm = ThemedButton("Reset to Original", style: .danger)
    private(set) var saving = false
    private(set) var confirmingReset = false
    private var descriptionText = ""

    init(service: ResourcesService, server: String, entry: ToolPolicyEntry, among all: [ToolPolicyEntry]) {
        self.service = service; self.server = server; self.entry = entry; self.all = all
        let p = ToolPolicyLogic.parameters(of: entry.inputSchema)
        fields = p.fields; complex = p.complex
        super.init()
        alias.stringValue = entry.alias ?? ""
        alias.placeholderString = entry.name
        alias.setSpokenLabel("Alias")
        alias.delegate = self
        descriptionText = entry.descriptionOverride ?? entry.description
        enabled.isOn = entry.enabled; ask.isOn = entry.ask
        enabled.setAccessibilityLabel("Enabled"); ask.setAccessibilityLabel("Ask every time")
        enabled.onChange = { [weak self] _ in self?.edited() }
        ask.onChange = { [weak self] _ in self?.edited() }
    }

    // MARK: Presenting

    func present(on host: NSWindow) {
        cancel.onClick = { [weak self] in self?.close() }
        save.onClick = { [weak self] in self?.submit() }
        reset.onClick = { [weak self] in self?.askReset() }
        test.onClick = { [weak self] in self?.askTest() }
        keep.onClick = { [weak self] in self?.showForm() }
        confirm.onClick = { [weak self] in self?.performReset() }
        let width: CGFloat = 700, height: CGFloat = 680
        let frame = ModalFrame.make(title: "Edit Tool · \(entry.name)", footerLeft: status,
                                    footerRight: [reset, test, cancel, save, keep, confirm],
                                    width: width, height: height, onClose: { [weak self] in self?.close() })
        self.frame = frame
        status.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        status.preferredMaxLayoutWidth = 230
        let panel = DialogPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height), styleMask: [.borderless], backing: .buffered, defer: false)
        panel.contentView = frame.root
        panel.isReleasedWhenClosed = false
        panel.onCancel = { [weak self] in self?.close() }
        panel.onDefault = { [weak self] in if self?.confirmingReset == false { self?.submit() } }
        dialog = panel
        showForm()
        host.beginFittedSheet(panel)
    }

    func close() {
        guard let dialog else { return }
        dialog.sheetParent?.endSheet(dialog)
        dialog.orderOut(nil)
        self.dialog = nil; frame = nil
        onClosed?()
    }

    var window: NSWindow? { dialog }

    // MARK: Form

    private func clear(_ frame: ModalFrame) {
        for row in frame.body.arrangedSubviews { frame.body.removeArrangedSubview(row); row.removeFromSuperview() }
    }

    private func column(_ title: String, _ views: [NSView]) -> NSView {
        let s = Kit.vstack([ThemedText.label(title)] + views, spacing: 6)
        for v in views { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: s.widthAnchor).isActive = true }
        return s
    }

    private func comparison() -> NSView {
        let originalName = Kit.label(entry.name, size: 13, color: Theme.dynamic(.text), lines: 1)
        originalName.font = ThemeFont.mono(13); originalName.lineBreakMode = .byTruncatingMiddle
        effectiveName.font = ThemeFont.mono(13); effectiveName.lineBreakMode = .byTruncatingMiddle
        let originalDescription = Kit.label(entry.description.isEmpty ? "No description" : entry.description, size: 12, color: Theme.dynamic(.textMuted), lines: 0)
        originalDescription.preferredMaxLayoutWidth = 290
        effectiveDescription.preferredMaxLayoutWidth = 290
        for l in [originalDescription, effectiveDescription] { l.maximumNumberOfLines = 6; l.lineBreakMode = .byTruncatingTail }
        let left = column("Original", [originalName, originalDescription])
        let right = column("Effective", [effectiveName, effectiveDescription])
        let row = Kit.hstack([left, right], spacing: 20, alignment: .top)
        row.distribution = .fillEqually
        let box = ThemedBox(.rows)
        Kit.pin(row, in: box, insets: NSEdgeInsets(top: 14, left: 14, bottom: 14, right: 14))
        box.translatesAutoresizingMaskIntoConstraints = false
        return box
    }

    private func showForm() {
        guard let frame else { return }
        confirmingReset = false
        clear(frame)
        textInputs = [:]; selectInputs = [:]
        frame.add(comparison())

        frame.add(frame.group("Alias", FieldBox(alias), helper: aliasNote))
        let box = ToolTextBox.make(text: descriptionText, mono: false, height: 96, editable: true, label: "Model-facing description")
        box.view.delegate = self
        descriptionBox = box
        frame.add(frame.group("Model-facing description", box.box,
                              helper: ThemedText.helper("Agents read this text to decide when to call the tool. Keeping the server's own text stores nothing.")))

        let toggles = ModalLayout.rowsBox([
            ModalLayout.settingRow(title: "Enabled", helper: "When off, agents cannot call this tool by its alias or its original name. Takes effect at once.", control: enabled),
            ModalLayout.settingRow(title: "Ask every time", helper: "Each call waits for your answer on this page, bound to the exact arguments. No answer means no call.", control: ask),
        ])
        frame.add(toggles)

        frame.add(ThemedText.label("Parameter defaults"))
        frame.add(defaultsBlock())

        let schema = ToolTextBox.make(text: ToolPolicyLogic.prettyJSON(entry.inputSchema), mono: true, height: 150, editable: false, label: "Input schema (read-only)")
        frame.add(frame.group("Input schema (read-only)", schema.box,
                              helper: ThemedText.helper("What the server declares. Muya never changes it.")))
        refreshEffective()
        status.stringValue = ""
        reset.isHidden = !entry.hasOverrides; test.isHidden = false; cancel.isHidden = false; save.isHidden = false
        keep.isHidden = true; confirm.isHidden = true
        save.isEnabled = true
        dialog?.makeFirstResponder(alias)
    }

    private func defaultsBlock() -> NSView {
        var rows: [NSView] = []
        for f in fields {
            let control: NSView
            let help = [f.typeLabel, f.required ? "required" : nil, f.sensitive ? "looks like a credential, so Muya never stores a default for it" : nil,
                        f.summary.isEmpty ? nil : f.summary].compactMap { $0 }.joined(separator: " · ")
            switch f.kind {
            case .enumeration, .boolean:
                var options = ["No default"]
                if case .enumeration(let o) = f.kind { options += o } else { options += ["true", "false"] }
                let sel = ThemedSelect(options)
                sel.setAccessibilityLabel("Default for \(f.name)")
                let stored = ToolPolicyLogic.text(for: entry.defaults[f.name])
                sel.selected = options.firstIndex(of: stored) ?? 0
                sel.widthAnchor.constraint(equalToConstant: 180).isActive = true
                sel.isEnabled = !f.sensitive
                sel.onChange = { [weak self] _ in self?.edited() }
                selectInputs[f.name] = sel
                control = sel
            default:
                let tf = f.sensitive ? NSSecureTextField(string: "") : NSTextField(string: ToolPolicyLogic.text(for: entry.defaults[f.name]))
                tf.placeholderString = f.sensitive ? "Never stored" : "No default"
                tf.setSpokenLabel("Default for \(f.name)")
                tf.isEnabled = !f.sensitive
                tf.delegate = self
                textInputs[f.name] = tf
                control = FieldBox(tf, width: 180)
            }
            let title = ThemedText.title(f.name)
            title.font = ThemeFont.mono(13, .semibold)
            title.lineBreakMode = .byTruncatingMiddle
            let h = ThemedText.helper(help)
            h.maximumNumberOfLines = 0; h.preferredMaxLayoutWidth = 330
            h.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
            let col = Kit.vstack([title, h], spacing: 4)
            col.setContentHuggingPriority(.defaultLow, for: .horizontal)
            control.setContentHuggingPriority(.required, for: .horizontal); control.setContentCompressionResistancePriority(.required, for: .horizontal)
            let row = Kit.hstack([col, control], spacing: 16, alignment: .top)
            row.distribution = .fill
            rows.append(row)
        }
        if !complex.isEmpty {
            let l = ThemedText.plainHelper("Not editable here (the parameter is not a simple type): \(complex.joined(separator: ", ")).")
            rows.append(l)
        }
        if rows.isEmpty {
            return ThemedText.plainHelper("This tool has no parameters, so there is nothing to give a default.")
        }
        return ModalLayout.rowsBox(rows)
    }

    // MARK: Live updates

    func controlTextDidChange(_ obj: Notification) { edited() }
    func textDidChange(_ notification: Notification) {
        descriptionText = descriptionBox?.view.string ?? descriptionText
        edited()
    }

    /// A message about an earlier attempt no longer applies once the form changes.
    private func edited() {
        if !confirmingReset { status.stringValue = "" }
        refreshEffective()
    }

    private func aliasProblem() -> String? { ToolPolicyLogic.aliasProblem(alias.stringValue, tool: entry.name, among: all) }

    private func currentDescription() -> String { descriptionBox?.view.string ?? descriptionText }

    private func refreshEffective() {
        let a = alias.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let problem = aliasProblem()
        effectiveName.stringValue = problem == nil && !a.isEmpty ? a : entry.name
        let d = currentDescription().trimmingCharacters(in: .whitespacesAndNewlines)
        effectiveDescription.stringValue = d.isEmpty ? entry.description : d
        aliasNote.stringValue = problem ?? ToolPolicyLogic.aliasRule
        aliasNote.textColor = Theme.dynamic(problem == nil ? .textFaint : .dangerText)
    }

    // MARK: Reading the form

    private func defaultTexts() -> [String: String] {
        var out: [String: String] = [:]
        for (name, tf) in textInputs { out[name] = tf.stringValue }
        for (name, sel) in selectInputs { out[name] = sel.selected == 0 ? "" : (sel.titleOfSelectedItem ?? "") }
        return out
    }

    /// The body to save, or the first thing wrong with the form.
    private func body() -> (body: [String: Any]?, error: String?) {
        if let problem = aliasProblem() { return (nil, problem) }
        let defaults = ToolPolicyLogic.defaults(fields: fields, texts: defaultTexts())
        if let error = defaults.error { return (nil, error) }
        // A stored default for a parameter the form cannot show (a complex type) is kept as it is, never dropped by a save.
        var kept = defaults.defaults
        for (k, v) in entry.defaults where complex.contains(k) { kept[k] = v }
        return (ToolPolicyLogic.policyBody(alias: alias.stringValue, description: currentDescription(), original: entry.description,
                                           enabled: enabled.isOn, ask: ask.isOn, defaults: kept), nil)
    }

    /// True when the form differs from what is saved.
    var isDirty: Bool {
        guard let b = body().body else { return true }
        let saved = ToolPolicyLogic.policyBody(alias: entry.alias ?? "", description: entry.descriptionOverride ?? entry.description, original: entry.description,
                                               enabled: entry.enabled, ask: entry.ask, defaults: entry.defaults)
        return NSDictionary(dictionary: b) != NSDictionary(dictionary: saved)
    }

    // MARK: Save, reset, test

    func submit() {
        guard !saving, !confirmingReset else { return }
        let (policy, error) = body()
        guard let policy else { status.stringValue = error ?? "The form is not valid."; return }
        saving = true; save.isEnabled = false; status.stringValue = ""
        service.gateway("tool_policy_save", ["name": server, "tool": entry.name, "policy": policy]) { [weak self] reply in
            guard let self else { return }
            self.saving = false; self.save.isEnabled = true
            switch reply {
            case .failure(let e): self.status.stringValue = Self.serverMessage(e.message)
            case .success:
                self.onChanged?()
                self.close()
            }
        }
    }

    private func askReset() {
        guard let frame, entry.hasOverrides else { return }
        confirmingReset = true
        clear(frame)
        let lines = ToolPolicyLogic.resetChanges(entry)
        frame.add(ThemedText.title("Reset \(entry.name) to its original settings?"))
        frame.add(ThemedText.plainHelper("Only this tool's settings are removed. The server and its other tools are not touched. These things change:"))
        let rows: [NSView] = lines.map { l in
            let t = Kit.label("•  " + l, size: 13, color: Theme.dynamic(.text), lines: 0)
            t.preferredMaxLayoutWidth = 620
            return t
        }
        frame.add(ModalLayout.rowsBox(rows))
        status.stringValue = ""
        reset.isHidden = true; test.isHidden = true; cancel.isHidden = true; save.isHidden = true
        keep.isHidden = false; confirm.isHidden = false
        confirm.isEnabled = true
    }

    private func performReset() {
        guard confirmingReset, !saving else { return }
        saving = true; confirm.isEnabled = false
        service.gateway("tool_policy_reset", ["name": server, "tool": entry.name]) { [weak self] reply in
            guard let self else { return }
            self.saving = false; self.confirm.isEnabled = true
            switch reply {
            case .failure(let e): self.status.stringValue = Self.serverMessage(e.message)
            case .success:
                self.onChanged?()
                self.close()
            }
        }
    }

    private func askTest() {
        if isDirty {
            status.stringValue = "Save your changes first: a test runs with the saved settings."
            return
        }
        onTest?(entry)
    }

    static func serverMessage(_ raw: String) -> String {
        raw.hasPrefix("bad: ") ? String(raw.dropFirst(5)) : raw
    }

    // MARK: Test hooks

    #if MUYA_TEST_HOOKS
    func debugSet(field: String, value: String) -> String {
        switch field {
        // Each field goes through the same path as typing, so an earlier error clears as it does for the operator.
        case "alias": alias.stringValue = value; edited(); return "ok"
        case "description": descriptionBox?.view.string = value; descriptionText = value; edited(); return "ok"
        case "enabled": enabled.isOn = value == "true"; edited(); return "ok"
        case "ask": ask.isOn = value == "true"; edited(); return "ok"
        default:
            guard field.hasPrefix("default:") else { return "error: field alias|description|enabled|ask|default:<param>" }
            let name = String(field.dropFirst(8))
            if let tf = textInputs[name] { tf.stringValue = value; edited(); return "ok" }
            if let sel = selectInputs[name] {
                if value.isEmpty { sel.selected = 0; edited(); return "ok" }
                guard let i = sel.titles.firstIndex(of: value) else { return "error: options are \(sel.titles.joined(separator: ", "))" }
                sel.selected = i; edited(); return "ok"
            }
            return "error: no such parameter"
        }
    }
    func debugSave() { submit() }
    /// Scrolls the sheet's body to its top or end (so a screenshot can show the defaults and the schema).
    func debugScroll(end: Bool) {
        guard let view = frame?.root.subviews.compactMap({ $0 as? NSScrollView }).first, let doc = view.documentView else { return }
        doc.layoutSubtreeIfNeeded()
        let y = end ? max(0, doc.frame.height - view.contentView.bounds.height) : 0
        view.contentView.scroll(to: NSPoint(x: 0, y: y)); view.reflectScrolledClipView(view.contentView)
    }
    func debugReset() { askReset() }
    func debugResetConfirm() { performReset() }
    func debugTest() { askTest() }
    var debugState: [String: Any] {
        var texts = defaultTexts()
        for f in fields where f.sensitive { texts[f.name] = nil }
        return ["tool": entry.name, "alias": alias.stringValue, "aliasProblem": aliasProblem() ?? "", "description": currentDescription(),
                "enabled": enabled.isOn, "ask": ask.isOn, "defaults": texts, "message": status.stringValue, "saving": saving, "confirmingReset": confirmingReset,
                "resetLines": ToolPolicyLogic.resetChanges(entry), "effectiveName": effectiveName.stringValue, "effectiveDescription": effectiveDescription.stringValue,
                "originalName": entry.name, "dirty": isDirty, "sensitive": fields.filter(\.sensitive).map(\.name)]
    }
    #endif
}
