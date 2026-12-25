// "Import" (docs/prd-agent-model-providers.md §7.8): what Codex, opencode and Claude Code already use, as drafts to open in
// the provider form, and what was left out with the reason. Every text here comes from their files and is shown as plain text.

import AppKit

@MainActor
final class ImportSheet: ConfigSheet {
    private let column = NSStackView()
    let done = ModalButton("Close", height: 32)
    /// A draft was chosen; the sheet is closed by then.
    var onUse: ((ImportDraft) -> Void)?
    private(set) var uses: [(name: String, button: ModalButton)] = []
    private var lines: [String] = []

    init(store: Store, window: NSWindow?) {
        super.init(title: "Import", width: 560)
        let frame = ModalFrame.make(title: "Import", footerLeft: NSView(), footerRight: [done], width: 560, height: Self.room(window))
        column.orientation = .vertical; column.alignment = .leading; column.spacing = 16
        frame.add(column)
        panel.contentView = frame.root
        done.onClick = { [weak self] in self?.close() }
        panel.onCancel = done.onClick
        show([line("Looking at what Codex, opencode and Claude Code use…")])
        store.call("background.config.import") { [weak self] r in
            guard let self else { return }
            switch r {
            case let .success(v):
                guard let found = ImportResult(reply: v) else { return self.show([self.line("The answer could not be read.", .dangerText)]) }
                self.list(found)
            case let .failure(e): self.show([self.line(ConfigFailure(describe(e)).sentence, .dangerText)])
            }
        }
    }

    private func line(_ s: String, _ token: Theme.Token = .text, _ font: NSFont = ThemeFont.sans(12)) -> NSTextField {
        lines.append(s)
        return BackgroundAskParts.text(s, font, token)
    }
    private func show(_ views: [NSView]) {
        column.arrangedSubviews.forEach { column.removeArrangedSubview($0); $0.removeFromSuperview() }
        for v in views { column.addArrangedSubview(v); v.widthAnchor.constraint(equalTo: column.widthAnchor).isActive = true }
    }

    private func list(_ found: ImportResult) {
        lines = []; uses = []
        var views: [NSView] = [line("Keys are not copied. Pick an entry to check it and enter its key; nothing is saved before that.", .textFaint)]
        for c in found.clients {
            let drafts = found.drafts.filter { $0.client == c.client }, skipped = found.skipped.filter { $0.client == c.client }
            let title = ImportResult.title(c.client), words = ImportResult.words(c.result)
            lines.append("\(title): \(words)")
            let head = Kit.hstack([ThemedText.title(title), BackgroundAskParts.spacer(), ThemedText.plainHelper(words)], spacing: 8)
            head.distribution = .fill
            var rows: [NSView] = [head]
            rows += drafts.map(row)
            rows += skipped.map { line("Left out: \($0.name). \($0.reason)", .textFaint) }
            views.append(ModalLayout.rowsBox(rows, inset: NSEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)))
        }
        show(views)
    }

    private func row(_ d: ImportDraft) -> NSView {
        let name = ThemedText.title(d.name)
        name.lineBreakMode = .byTruncatingTail; name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        lines.append(d.name)
        let address = line(d.baseUrl, .textFaint, ThemeFont.mono(11))
        address.lineBreakMode = .byCharWrapping
        let models = d.models.isEmpty ? "No model named. Add one before saving." : d.models.map(\.id).joined(separator: ", ")
        let key = d.needsKey ? "Needs a key" + (d.keyHint.isEmpty ? "" : " (\(d.keyHint))") + "." : "Needs no key."
        let texts = BackgroundAskParts.fill([name, address, line(models), line(key, .textFaint)], spacing: 3)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let use = ModalButton("Set up…", style: .primary, label: "Set up \(d.name)")
        use.setContentHuggingPriority(.required, for: .horizontal); use.setContentCompressionResistancePriority(.required, for: .horizontal)
        use.onClick = { [weak self] in
            guard let self else { return }
            let then = self.onUse
            self.close()
            then?(d)
        }
        uses.append((d.name, use))
        let row = Kit.hstack([texts, use], spacing: 12); row.distribution = .fill
        return row
    }

    func debugScroll() {
        panel.contentView?.layoutSubtreeIfNeeded()
        if let last = column.arrangedSubviews.last { last.scrollToVisible(last.bounds) }
    }
    var debugState: [String: Any] { ["texts": lines, "uses": uses.map(\.name), "links": ProviderReview.links(panel.contentView)] }
}
