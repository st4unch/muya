// Parts of the Configuration area (docs/prd-agent-model-providers.md §8): the sheet they all open in, the questions it asks,
// unlocking the Password Store, and the results of a provider test. Built from the form and modal kit of the Agents page.

import AppKit

/// A sheet over the page or over another sheet. ⌘Return saves, Escape cancels, like the other dialogs.
@MainActor
class ConfigSheet: NSObject {
    let panel: EditorPanel
    private var scrim: ModalScrim?
    private weak var parent: NSWindow?
    var onClosed: (() -> Void)?
    let title: String

    init(title: String, width: CGFloat) {
        self.title = title
        panel = EditorPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: 200), styleMask: [.titled], backing: .buffered, defer: false)
        super.init()
        panel.title = title
        panel.setAccessibilityLabel(title)
        panel.autorecalculatesKeyViewLoop = true
    }

    func present(on window: NSWindow, first: NSView? = nil) {
        parent = window
        scrim = ModalScrim(over: window) {}
        window.beginSheet(panel) { _ in }
        if let first { panel.makeFirstResponder(first) }
    }

    func close() {
        wipe()
        scrim?.remove(); scrim = nil
        if let p = parent, panel.sheetParent === p { p.endSheet(panel) } else { panel.orderOut(nil) }
        onClosed?(); onClosed = nil
    }

    /// Empties whatever holds a secret; every way out of the sheet passes here.
    func wipe() {}

    /// How high a sheet may be on this window.
    static func room(_ window: NSWindow?) -> CGFloat { min(672, max(420, window?.contentLayoutRect.height ?? 600)) }
}

/// A question with a Cancel and one action, with an optional control between them.
@MainActor
final class AskSheet: ConfigSheet {
    let message: String
    let confirm: ModalButton
    let accessory: NSView?
    private let cancel = ModalButton("Cancel", height: 32)

    init(title: String, message: String, accessory: NSView? = nil, confirm name: String, danger: Bool = false, scrollLongMessage: Bool = false, explicitConfirm: Bool = false, onConfirm: @escaping () -> Void) {
        self.message = message; self.accessory = accessory
        confirm = explicitConfirm ? RequestButton(name, style: danger ? .danger : .primary, height: 32)
            : ModalButton(name, style: danger ? .danger : .primary, height: 32)
        super.init(title: title, width: 440)
        let text = BackgroundAskParts.text(message, ThemeFont.sans(13), .text)
        text.preferredMaxLayoutWidth = 400
        confirm.onClick = { [weak self] in self?.close(); onConfirm() }
        cancel.onClick = { [weak self] in self?.close() }
        panel.onSubmit = explicitConfirm ? nil : confirm.onClick; panel.onCancel = cancel.onClick
        var height: CGFloat = 56 + 20 + text.sizeThatFits(NSSize(width: 400, height: 10_000)).height + 16 + 61
        if accessory != nil { height += 56 }
        let frame = ModalFrame.make(title: title, footerLeft: NSView(), footerRight: [cancel, confirm], width: 440, height: max(170, min(460, height)))
        if scrollLongMessage, height > 380 {
            frame.add(BackgroundAskParts.box(message, limit: 218, label: title))
        } else { frame.add(text) }
        if let accessory { frame.add(accessory) }
        panel.contentView = frame.root
    }
}

/// Unlocks (or sets up) the Password Store from a sheet: Touch ID when it is set up, else the master password.
@MainActor
enum VaultUnlock {
    private(set) static var sheet: FormSheet?
    private static var checking = false

    static func run(over window: NSWindow, store: Store, done: @escaping @MainActor () -> Void) {
        guard !checking, window.attachedSheet == nil else { return }
        checking = true
        let service = SSHService(rpc: StoreSSHRpc(store: store))
        service.vaultStatus { status in
            if status.unlocked { checking = false; return done() }
            guard status.initialized, status.biometricAvailable else {
                checking = false
                return ask(window, service, create: !status.initialized, done: done)
            }
            service.unlock(biometric: true) { r in
                checking = false
                if case .success = r { done() } else { ask(window, service, create: false, done: done) }
            }
        }
    }

    private static func ask(_ window: NSWindow, _ service: SSHService, create: Bool, done: @escaping @MainActor () -> Void) {
        guard window.attachedSheet == nil else { return }
        var fields = [FormField(id: "master", title: "Master password", helper: create ? "Protects every secret in the store. There is no way to recover it." : "The password you chose when you created the Password Store.", kind: .secure)]
        if create { fields.append(FormField(id: "again", title: "Repeat it", kind: .secure)) }
        let f = FormSheet(title: create ? "Create password store" : "Unlock Password Store", fields: fields, primary: create ? "Create" : "Unlock")
        sheet = f
        f.validate = { v in
            if (v["master"] ?? "").isEmpty { return [FieldError(field: "master", message: "Type the master password")] }
            if create, v["master"] != v["again"] { return [FieldError(field: "again", message: "The two passwords differ")] }
            return []
        }
        f.onSubmit = { [weak f] v in
            guard let f else { return }
            let master = SecretBuffer(v["master"] ?? "")
            f.clearSecure()
            let finish: @MainActor (Result<Void, RpcFailure>) -> Void = { r in
                switch r {
                case .success: f.close(); sheet = nil; done()
                case let .failure(e): f.showErrors([], general: "\(e.message) — type the password again to retry.")
                }
            }
            if create { service.createStore(master: master, finish) } else { service.unlock(master: master) { finish($0.map { _ in () }) } }
        }
        f.present(on: window)
    }
}

/// The four checks of a test, one line each, with Cancel while it runs and the suggested change as a button.
@MainActor
final class ProviderTestView: NSView {
    let cancel = ModalButton("Cancel test"), apply = ModalButton("Apply and test again", style: .primary)
    private let column = NSStackView()
    private(set) var run: ProviderTestRun?
    private(set) var note = ""

    var onCancel: (() -> Void)?
    var onApply: ((ProviderTestRun.Suggestion) -> Void)?

    init() {
        super.init(frame: .zero)
        column.orientation = .vertical; column.alignment = .leading; column.spacing = 4
        Kit.pin(column, in: self)
        cancel.onClick = { [weak self] in self?.onCancel?() }
        apply.onClick = { [weak self] in if let s = self?.run?.suggestion { self?.onApply?(s) } }
        isHidden = true
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel("Test results")
    }
    required init?(coder: NSCoder) { fatalError() }

    /// `note`: why it did not start, or nil.
    func show(_ run: ProviderTestRun?, note: String = "") {
        guard run != self.run || note != self.note else { return }
        self.run = run; self.note = note
        column.arrangedSubviews.forEach { column.removeArrangedSubview($0); $0.removeFromSuperview() }
        isHidden = run == nil && note.isEmpty
        func add(_ v: NSView) { v.translatesAutoresizingMaskIntoConstraints = false; column.addArrangedSubview(v); if !(v is ModalButton) { v.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true } }
        if !note.isEmpty { add(BackgroundAskParts.text(note, ThemeFont.sans(12), .dangerText)) }
        guard let run else { return }
        for n in run.lines.keys.sorted() {
            let l = run.lines[n]!
            let word = ["running": "running…", "passed": "passed", "failed": "failed", "skipped": "skipped"][l.outcome] ?? l.outcome
            let token: Theme.Token = l.outcome == "passed" ? .successText : l.outcome == "failed" ? .dangerText : .textMuted
            add(BackgroundAskParts.text("\(ProviderTestRun.names[n] ?? "Check \(n)"): \(word)", ThemeFont.sans(12, .semibold), token))
            if !l.text.isEmpty { add(BackgroundAskParts.text(l.text)) }
        }
        if run.lines.isEmpty && !run.done { add(BackgroundAskParts.text("Starting the test…")) }
        if let s = run.suggestion {
            apply.title = "Use \(s.value.text) for \(s.field) and test again"
            apply.setAccessibilityLabel(apply.title)
            add(apply)
        }
        if !run.done { add(cancel) }
    }

    var text: String { isHidden ? "" : column.arrangedSubviews.compactMap { ($0 as? NSTextField)?.stringValue ?? ($0 as? ModalButton)?.title }.joined(separator: "\n") }
}
