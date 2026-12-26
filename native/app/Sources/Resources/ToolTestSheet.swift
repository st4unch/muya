// The Test Tool sheet: an input form built from the tool's schema (a raw JSON box when the schema has parameters a form cannot
// show), a preview of the arguments a call would carry (the tool's defaults merged in, explicit values winning, sensitive values
// hidden), a side-effect warning, and an explicit Run. Run goes through `gateway.tool_test`, the daemon's own enforcement path:
// the same enabled check, defaults, approval and audit an agent's call meets. Nothing here runs on selection or save, and no
// argument or result is stored.

import AppKit

@MainActor
final class ToolTestSheet: NSObject, NSTextFieldDelegate, NSTextViewDelegate {
    enum Phase: String { case idle, running, waiting, done, failed }

    private let service: ResourcesService
    private let server: String
    let entry: ToolPolicyEntry
    private let form: [ToolPolicyLogic.ParamField]?
    private var dialog: DialogPanel?
    private var frame: ModalFrame?
    private var textInputs: [String: NSTextField] = [:]
    private var selectInputs: [String: ThemedSelect] = [:]
    private var rawBox: (box: InputFrame, view: NSTextView)?
    private var previewBox: (box: InputFrame, view: NSTextView)?
    private var resultBox: (box: InputFrame, view: NSTextView)?
    private let status = Kit.label("", size: 12, color: Theme.dynamic(.textMuted), lines: 0)
    private let duration = Kit.label("", size: 11, color: Theme.dynamic(.textMuted))
    private let problem = Kit.label("", size: 11, color: Theme.dynamic(.dangerText), lines: 0)
    private let slot = Kit.vstack([], spacing: 8)
    private let run = ThemedButton("Run", style: .primary)
    private let close = ThemedButton("Close")
    private(set) var phase = Phase.idle
    private var request = 0
    private var card: PendingCallCard?
    private var cardError: String?
    private(set) var resultShown = ""
    private(set) var durationShown = ""
    private(set) var errorShown = ""
    var onClosed: (() -> Void)?

    init(service: ResourcesService, server: String, entry: ToolPolicyEntry) {
        self.service = service; self.server = server; self.entry = entry
        form = ToolPolicyLogic.testForm(schema: entry.inputSchema)
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(noticed), name: .gatewayNotice, object: nil)
    }

    // MARK: Presenting

    func present(on host: NSWindow) {
        run.onClick = { [weak self] in self?.start() }
        close.onClick = { [weak self] in self?.dismiss() }
        let width: CGFloat = 640, height: CGFloat = 720
        let frame = ModalFrame.make(title: "Test Tool · \(entry.effectiveName)", footerLeft: problem, footerRight: [close, run],
                                    width: width, height: height, onClose: { [weak self] in self?.dismiss() })
        self.frame = frame
        problem.preferredMaxLayoutWidth = 330
        let panel = DialogPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height), styleMask: [.borderless], backing: .buffered, defer: false)
        panel.contentView = frame.root
        panel.isReleasedWhenClosed = false
        panel.onCancel = { [weak self] in self?.dismiss() }
        dialog = panel
        build(frame)
        host.beginFittedSheet(panel)
        refreshPreview()
    }

    func dismiss() {
        guard let dialog else { return }
        request += 1   // an answer that arrives later is ignored
        dialog.sheetParent?.endSheet(dialog)
        dialog.orderOut(nil)
        self.dialog = nil; frame = nil
        onClosed?()
    }

    var window: NSWindow? { dialog }

    private func build(_ frame: ModalFrame) {
        let warning = ToolPolicyLogic.sideEffectWarning(entry)
        let warn = Kit.label(warning, size: 13, bold: true, color: Theme.dynamic(entry.destructive ? .dangerText : (entry.readOnly ? .textMuted : .warningText)), lines: 0)
        warn.preferredMaxLayoutWidth = 590
        frame.add(warn)
        var notes = ["Runs with this tool's saved settings, through the same path agents use. Nothing is stored: not the arguments, not the result."]
        if entry.ask { notes.append("This tool asks every time. Answer the request that appears below after you press Run.") }
        if !entry.enabled { notes.append("This tool is turned off, so the test will be refused until you turn it on.") }
        for n in notes { let h = ThemedText.plainHelper(n); frame.add(h) }
        // What is happening now, and the approval of this very call, sit above the form so neither is below the fold.
        status.preferredMaxLayoutWidth = 590
        status.isHidden = true
        frame.add(status)
        slot.translatesAutoresizingMaskIntoConstraints = false
        slot.isHidden = true
        frame.add(slot)

        if let form {
            let rows: [NSView] = form.map(row(for:))
            frame.add(ModalLayout.rowsBox(rows))
        } else {
            let raw = ToolTextBox.make(text: "{\n}", mono: true, height: 120, editable: true, label: "Arguments as JSON")
            raw.view.delegate = self
            rawBox = raw
            frame.add(frame.group("Arguments (JSON object)", raw.box,
                                  helper: ThemedText.helper("This tool has parameters the form cannot show. Type the arguments as one JSON object.")))
        }
        let preview = ToolTextBox.make(text: "", mono: true, height: 90, editable: false, label: "Arguments that will be sent")
        previewBox = preview
        frame.add(frame.group("Arguments that will be sent", preview.box,
                              helper: ThemedText.helper("Defaults are filled in; a value you type always wins, including false and 0. Sensitive values are hidden here.")))
        let result = ToolTextBox.make(text: "", mono: true, height: 150, editable: false, label: "Result")
        resultBox = result
        frame.add(frame.group("Result", result.box, helper: duration))
    }

    private func row(for f: ToolPolicyLogic.ParamField) -> NSView {
        let control: NSView
        switch f.kind {
        case .boolean, .enumeration:
            var options = ["Not set"]
            if case .enumeration(let o) = f.kind { options += o } else { options += ["true", "false"] }
            let sel = ThemedSelect(options)
            sel.setAccessibilityLabel("Value of \(f.name)")
            sel.widthAnchor.constraint(equalToConstant: 200).isActive = true
            sel.onChange = { [weak self] _ in self?.refreshPreview() }
            selectInputs[f.name] = sel
            control = sel
        default:
            let tf: NSTextField = f.sensitive ? NSSecureTextField(string: "") : NSTextField(string: "")
            tf.placeholderString = entry.defaults[f.name].map { "Default: \(ToolPolicyLogic.text(for: $0))" } ?? "Not set"
            tf.setSpokenLabel("Value of \(f.name)")
            tf.delegate = self
            textInputs[f.name] = tf
            control = FieldBox(tf, width: 200)
        }
        let title = ThemedText.title(f.name + (f.required ? " *" : ""))
        title.font = ThemeFont.mono(13, .semibold); title.lineBreakMode = .byTruncatingMiddle
        let help = [f.typeLabel, f.sensitive ? "hidden in the preview" : nil, f.summary.isEmpty ? nil : f.summary].compactMap { $0 }.joined(separator: " · ")
        let h = ThemedText.helper(help)
        h.maximumNumberOfLines = 0; h.preferredMaxLayoutWidth = 300
        h.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let col = Kit.vstack([title, h], spacing: 4)
        col.setContentHuggingPriority(.defaultLow, for: .horizontal)
        control.setContentHuggingPriority(.required, for: .horizontal); control.setContentCompressionResistancePriority(.required, for: .horizontal)
        let r = Kit.hstack([col, control], spacing: 16, alignment: .top)
        r.distribution = .fill
        return r
    }

    // MARK: Arguments

    func controlTextDidChange(_ obj: Notification) { refreshPreview() }
    func textDidChange(_ notification: Notification) { refreshPreview() }

    private func texts() -> [String: String] {
        var out: [String: String] = [:]
        for (n, tf) in textInputs { out[n] = tf.stringValue }
        for (n, sel) in selectInputs { out[n] = sel.selected == 0 ? "" : (sel.titleOfSelectedItem ?? "") }
        return out
    }

    /// The explicit arguments typed now, or why they are not valid.
    func arguments() -> (arguments: [String: Any], error: String?) {
        if let form { return ToolPolicyLogic.testArguments(fields: form, texts: texts()) }
        return ToolPolicyLogic.rawArguments(rawBox?.view.string ?? "")
    }

    private func refreshPreview() {
        let (args, error) = arguments()
        problem.stringValue = error ?? ""
        run.isEnabled = error == nil && phase != .running && phase != .waiting
        previewBox?.view.string = error == nil ? ToolPolicyLogic.preview(explicit: args, defaults: entry.defaults) : ""
    }

    private func setStatus(_ text: String, _ token: Theme.Token) {
        status.stringValue = text; status.textColor = Theme.dynamic(token)
        status.isHidden = text.isEmpty
    }

    /// The modal's own scroll view: the card or the result may lie outside what is shown.
    private func scroll(toEnd: Bool) {
        guard let view = frame?.root.subviews.compactMap({ $0 as? NSScrollView }).first, let doc = view.documentView else { return }
        doc.layoutSubtreeIfNeeded()
        let y = toEnd ? max(0, doc.frame.height - view.contentView.bounds.height) : 0
        view.contentView.scroll(to: NSPoint(x: 0, y: y)); view.reflectScrolledClipView(view.contentView)
    }

    // MARK: Run

    func start() {
        guard phase != .running, phase != .waiting else { return }
        let (args, error) = arguments()
        guard error == nil else { problem.stringValue = error ?? ""; return }
        request += 1
        let mine = request
        phase = entry.ask ? .waiting : .running
        setStatus(entry.ask ? "Waiting for approval… Answer the request below. No answer means the tool is not called." : "Running…", entry.ask ? .warningText : .textMuted)
        errorShown = ""; resultShown = ""; durationShown = ""
        resultBox?.view.string = ""; duration.stringValue = ""
        run.isEnabled = false
        service.gateway("tool_test", ["name": server, "tool": entry.name, "arguments": args]) { [weak self] reply in
            guard let self, mine == self.request else { return }
            self.clearCard()
            switch reply {
            case .failure(let e):
                self.phase = .failed
                self.errorShown = ToolPolicyLogic.testErrorText(e.message)
                self.setStatus(self.errorShown, .dangerText)
            case .success(let value):
                let d = value as? [String: Any]
                let result = d?["result"]
                self.phase = .done
                self.resultShown = ToolPolicyLogic.resultText(result)
                self.durationShown = ToolPolicyLogic.durationText(d?["durationMs"])
                self.resultBox?.view.string = self.resultShown.isEmpty ? "(the tool returned no text)" : self.resultShown
                self.duration.stringValue = self.durationShown.isEmpty ? "" : "Finished in \(self.durationShown)"
                let failed = ToolPolicyLogic.resultFailed(result)
                self.setStatus(failed ? "The tool reported an error." : "The tool answered.", failed ? .dangerText : .successText)
                self.scroll(toEnd: true)
            }
            self.refreshPreview()
        }
    }

    // MARK: The approval of this very call

    @objc private func noticed() {
        guard phase == .waiting else { return }
        let mine = request
        service.gateway("calls_pending", [:]) { [weak self] reply in
            guard let self, mine == self.request, self.phase == .waiting, case .success(let v) = reply else { return }
            let call = ToolPolicyLogic.live(ToolPolicyLogic.parseCalls(v), now: Date()).first { $0.server == self.server && $0.tool == self.entry.name }
            guard let call else { return }
            if self.card?.call.id == call.id { return }
            self.show(call)
        }
    }

    private func show(_ call: ToolPolicyLogic.PendingCall) {
        clearCard()
        let c = PendingCallCard(call: call, heading: "Approve this test call to \(call.title)?", error: cardError)
        c.setWidth(590)
        c.onDecide = { [weak self, weak c] allow in
            c?.setBusy(true)
            self?.service.gateway("call_decide", ["id": call.id, "hash": call.hash, "allow": allow]) { [weak self] reply in
                if case .failure(let e) = reply { self?.cardError = e.message; self?.show(call) }
            }
        }
        card = c
        c.translatesAutoresizingMaskIntoConstraints = false
        slot.addArrangedSubview(c)
        c.widthAnchor.constraint(equalTo: slot.widthAnchor).isActive = true
        slot.isHidden = false
        scroll(toEnd: false)
    }

    private func clearCard() {
        card = nil
        for v in slot.arrangedSubviews { slot.removeArrangedSubview(v); v.removeFromSuperview() }
        slot.isHidden = true
    }

    // MARK: Test hooks

    #if MUYA_TEST_HOOKS
    func debugSetArguments(_ object: [String: Any]) -> String {
        if form != nil {
            for (k, v) in object {
                let text = ToolPolicyLogic.text(for: v)
                if let tf = textInputs[k] { tf.stringValue = text } else if let sel = selectInputs[k] {
                    guard let i = sel.titles.firstIndex(of: text) else { return "error: \(k) options are \(sel.titles.joined(separator: ", "))" }
                    sel.selected = i
                } else { return "error: no such parameter \(k)" }
            }
        } else {
            rawBox?.view.string = ToolPolicyLogic.prettyJSON(object)
        }
        refreshPreview()
        return "ok"
    }
    func debugRun() { start() }
    func debugPressCard(approve: Bool) -> Bool {
        guard let card else { return false }
        (approve ? card.approve : card.deny).onClick?()
        return true
    }
    var debugState: [String: Any] {
        ["tool": entry.name, "phase": phase.rawValue, "form": form != nil, "preview": previewBox?.view.string ?? "", "result": resultShown, "duration": durationShown,
         "error": errorShown, "status": status.stringValue, "problem": problem.stringValue, "warning": ToolPolicyLogic.sideEffectWarning(entry),
         "card": card != nil, "ask": entry.ask, "runEnabled": run.isEnabled]
    }
    #endif
}
