// The dialog that changes the master password, and the notice that stays on the Password Store page
// (docs/prd-vault-change-password.md). Texts, checks and the outcome are in ChangeMasterPassword.swift.

import AppKit

/// A warning that stays until its reason is gone, unlike the page's one-line message.
@MainActor
final class VaultNoticeView: NSView {
    private let label = Kit.label("", size: 12, color: Theme.dynamic(.warningText), lines: 0)

    init() {
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        label.translatesAutoresizingMaskIntoConstraints = false
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        addSubview(label)
        NSLayoutConstraint.activate([
            label.topAnchor.constraint(equalTo: topAnchor, constant: 10), label.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10),
            label.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12), label.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
        ])
        isHidden = true
        setAccessibilityElement(true); setAccessibilityRole(.staticText)
    }

    required init?(coder: NSCoder) { fatalError() }

    var text: String? {
        didSet { label.stringValue = text ?? ""; isHidden = text == nil; setAccessibilityLabel(text); needsDisplay = true }
    }

    override func layout() {
        label.preferredMaxLayoutWidth = max(0, bounds.width - 24)
        super.layout()
    }

    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 10, yRadius: 10)
        Theme.dynamic(.warningBg).setFill(); path.fill()
        Theme.dynamic(.warningBorder).setStroke(); path.lineWidth = 1; path.stroke()
    }

    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

extension SSHHubPage {
    /// Works on an open and on a locked store; it stays as it is.
    func changeMasterPassword() {
        let f = FormSheet(title: ChangeMasterPassword.title, subtitle: ChangeMasterPassword.notices.map { "• \($0)" }.joined(separator: "\n"), fields: [
            FormField(id: "current", title: "Current master password", kind: .secure),
            FormField(id: "new", title: "New master password", helper: "A long passphrase is stronger.", kind: .secure),
            FormField(id: "again", title: "Repeat new password", kind: .secure),
        ], primary: "Change password")
        f.validate = { v in ChangeMasterPassword.errors(current: v["current"] ?? "", new: v["new"] ?? "", again: v["again"] ?? "") }
        f.onSubmit = { [weak self, weak f] v in
            guard let self, let f else { return }
            let current = SecretBuffer(v["current"] ?? ""), new = SecretBuffer(v["new"] ?? "")
            f.clearSecure()
            f.busyText = ChangeMasterPassword.changing
            MasterPasswordChange(service: self.service).run(current: current, new: new, still: { f.busyText = ChangeMasterPassword.stillChanging }, late: { self.masterPasswordChange(answeredLate: $0) }) { self.masterPasswordChange(ended: $0, in: f) }
        }
        present(f)
    }

    /// The dialog is gone by now, and another form may be open: only the notice and the page's message follow.
    private func masterPasswordChange(answeredLate outcome: ChangeMasterPassword.Outcome) {
        vaultPane.notice.answered()
        switch outcome {
        case let .changed(text, warning): vaultPane.showMessage(text, error: warning)
        case let .notChanged(message): vaultPane.showMessage("The master password was not changed. \(message)", error: true)
        case .unconfirmed: break
        }
        reloadAll()
    }

    private func masterPasswordChange(ended outcome: ChangeMasterPassword.Outcome, in f: FormSheet) {
        f.busyText = nil
        vaultPane.notice.ended(outcome)
        switch outcome {
        case let .notChanged(message):
            let r = ChangeMasterPassword.refusal(message)
            return f.showErrors(r.fields, general: r.general)
        case let .changed(text, warning): vaultPane.showMessage(text, error: warning)
        case .unconfirmed: vaultPane.showMessage("", error: false)
        }
        closeForm()
        reloadAll()
    }
}
