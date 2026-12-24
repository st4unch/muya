// The ready-made agents on the Agents page (docs/prd-default-agents.md): Planner, Worker, Verifier, Recheck. One row each with Start and
// Edit, and the window that changes engine, models and instructions of one. The daemon owns the roles and counts their use.

import AppKit

final class BackgroundRoleRow: NSView {
    let role: BackgroundRole
    let start = ModalButton("Start"), edit = ModalButton("Edit")
    private let line = ThemedText.plainHelper("")
    func show(_ config: AgentConfig?) { line.stringValue = role.line { AgentConfigLogic.roleModel($0, config) }; line.toolTip = line.stringValue }
    var text: String { "\(role.name)|\(line.stringValue)" }

    init(_ r: BackgroundRole, onStart: @escaping () -> Void, onEdit: @escaping () -> Void) {
        role = r
        super.init(frame: .zero)
        start.onClick = onStart; edit.onClick = onEdit
        start.setAccessibilityLabel("Start \(r.name)"); edit.setAccessibilityLabel("Edit \(r.name)")
        line.stringValue = r.line; line.textColor = Theme.dynamic(.textFaint)
        let help = ThemedText.plainHelper(r.description)
        for l in [help, line] { l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        let texts = BackgroundAskParts.fill([ThemedText.title(r.name), help, line], spacing: 3)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        for b in [edit, start] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let row = Kit.hstack([texts, edit, start], spacing: 8); row.distribution = .fill
        Kit.pin(row, in: self)
    }
    required init?(coder: NSCoder) { fatalError() }
}

/// "Edit Planner": engine, a model for each engine, instructions.
@MainActor
final class BackgroundRoleForm: NSObject {
    private let role: BackgroundRole, center: BackgroundCenter
    let panel: EditorPanel
    let engine = ThemedSegmented(options: ["Automatic", "Claude", "Pi"])
    let claudeModel: NSTextField, piModel = Kit.field("Pi's default model, or provider/model", label: "Model on Pi")
    /// Fills the field above; free text stays possible.
    let piPick = ThemedSelect(["Choose a model…"])
    private var piPickIDs: [String] = [""]
    private var chatModels: [String] = []
    let text = DialogTextView()
    let save = ModalButton("Save", style: .primary, height: 32), reset = ModalButton("Back to default", height: 32)
    let error = ThemedText.plainHelper("")
    private let engineHelp = ThemedText.plainHelper("")
    var onDone: (() -> Void)?
    private weak var parent: NSWindow?
    private var scrim: ModalScrim?
    private var busy = false

    init(_ r: BackgroundRole, center: BackgroundCenter, room: CGFloat) {
        role = r; self.center = center
        claudeModel = Kit.field("Default: \(r.claudeDefault)", label: "Model on Claude")
        panel = EditorPanel(contentRect: NSRect(x: 0, y: 0, width: 540, height: 560), styleMask: [.titled], backing: .buffered, defer: false)
        super.init()
        panel.title = "Edit \(r.name)"
        panel.onSubmit = { [weak self] in self?.submit() }; panel.onCancel = { [weak self] in self?.close() }
        let cancel = ModalButton("Cancel", height: 32); cancel.onClick = { [weak self] in self?.close() }
        save.onClick = { [weak self] in self?.submit() }
        reset.onClick = { [weak self] in self?.send(["id": r.id]) }; reset.isHidden = !r.changed
        engine.selected = BackgroundRole.engineIDs.firstIndex(of: r.engine) ?? 0
        engine.setAccessibilityLabel("Runs with"); engine.onChange = { [weak self] _ in self?.showEngine() }
        claudeModel.stringValue = r.claudeModel; piModel.stringValue = r.piModel
        for f in [claudeModel, piModel] { f.font = ThemeFont.mono(12) }
        text.string = r.text
        error.textColor = Theme.dynamic(.dangerText); error.isHidden = true
        let frame = ModalFrame.make(title: panel.title, footerLeft: reset, footerRight: [cancel, save], width: 540, height: min(672, max(420, room)))
        frame.add(frame.group("Runs with", engine, helper: engineHelp))
        frame.add(frame.group("Model on Claude", FieldBox(claudeModel)))
        piPick.setAccessibilityLabel("Choose a model for Pi")
        piPick.onChange = { [weak self] i in self?.pickedModel(i) }
        frame.add(frame.group("Model on Pi", BackgroundAskParts.fill([FieldBox(piModel), piPick], spacing: 8)))
        frame.add(frame.group("Instructions", BackgroundAskParts.textArea(text, label: "Instructions", height: 220), helper: ThemedText.plainHelper("What this agent is told before every task.")))
        frame.add(error)
        panel.contentView = frame.root
        showEngine()
        fillChoices()
        center.store.call("background.pi.models") { [weak self] r in
            if case let .success(v) = r { self?.chatModels = BackgroundAgentsLogic.piModels(v); self?.fillChoices() }
        }
    }

    func fillChoices() {
        let custom = AgentConfigLogic.choices(center.config, piInstalled: true)
        let all = [("", "Choose a model…", false)] + chatModels.map { ($0, $0, false) } + custom.map { ($0.id, $0.label, $0.unavailable != nil) }
        piPickIDs = all.map(\.0)
        piPick.titles = all.map(\.1)
        piPick.disabled = Set(all.indices.filter { all[$0].2 })
        piPick.selected = 0
    }
    private func pickedModel(_ i: Int) {
        if i > 0, piPickIDs.indices.contains(i) { piModel.stringValue = piPickIDs[i] }
        piPick.selected = 0
    }

    private func showEngine() { engineHelp.stringValue = engine.selected == 0 ? role.automatic : "Always this one." }

    func present(on window: NSWindow) {
        parent = window; scrim = ModalScrim(over: window) {}
        window.beginSheet(panel) { _ in }
    }
    func close() {
        scrim?.remove(); scrim = nil
        if let p = parent { p.endSheet(panel) } else { panel.close() }
        onDone?()
    }
    private func submit() {
        send(["id": role.id, "engine": BackgroundRole.engineIDs[engine.selected], "claudeModel": claudeModel.stringValue, "piModel": piModel.stringValue, "text": text.string])
    }
    private func send(_ change: [String: Any]) {
        guard !busy else { return }
        busy = true
        center.act("role.set", change) { [weak self] why in
            guard let self else { return }
            self.busy = false; self.error.stringValue = why ?? ""; self.error.isHidden = why == nil
            if why == nil { self.close() }
        }
    }
}
