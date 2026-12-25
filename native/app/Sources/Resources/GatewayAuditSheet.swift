import AppKit

@MainActor
final class GatewayAuditSheet {
    private let service: ResourcesService
    private let fields = ["server", "tool", "session", "outcome"]
    private let inputs = (0..<4).map { _ in NSTextField(string: "") }
    private let rows = NSStackView()
    private var panel: DialogPanel?
    private var sequence = 0
    private(set) var records: [[String: Any]] = []

    init(service: ResourcesService) { self.service = service }

    func present(on host: NSWindow) {
        let close = ThemedButton("Close")
        let filter = ThemedButton("Filter", style: .primary)
        close.onClick = { [weak self] in self?.close() }
        filter.onClick = { [weak self] in self?.load() }
        let frame = ModalFrame.make(title: "Gateway Audit", footerLeft: NSView(), footerRight: [close, filter],
                                    width: 650, height: 550, onClose: { [weak self] in self?.close() })
        let controls = zip(fields, inputs).map { (name, input) in
            input.setAccessibilityLabel(name.capitalized)
            input.target = filter
            input.action = #selector(NSControl.performClick(_:))
            return frame.group(name.capitalized, FieldBox(input))
        }
        let search = Kit.hstack(controls, spacing: 8)
        search.distribution = .fillEqually
        frame.add(search)
        frame.add(ThemedText.helper("Searches the latest 2 MiB of audit records. Response previews are kept in memory."))
        rows.orientation = .vertical
        rows.alignment = .leading
        rows.spacing = 8
        frame.add(rows)
        let panel = DialogPanel(contentRect: NSRect(x: 0, y: 0, width: 650, height: 550), styleMask: [.borderless],
                                backing: .buffered, defer: false)
        panel.contentView = frame.root
        panel.isReleasedWhenClosed = false
        panel.onCancel = { [weak self] in self?.close() }
        self.panel = panel
        host.beginFittedSheet(panel)
        load()
    }

    func close() {
        if let panel { panel.sheetParent?.endSheet(panel) }
        panel = nil
    }

    func load() {
        sequence += 1
        let request = sequence
        let values = Dictionary(uniqueKeysWithValues: zip(fields, inputs).compactMap { (name, field) -> (String, String)? in
            let value = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            return value.isEmpty ? nil : (name, value)
        })
        service.gateway("audit_query", ["filters": values, "limit": 80]) { [weak self] result in
            guard let self, self.sequence == request else { return }
            for row in self.rows.arrangedSubviews {
                self.rows.removeArrangedSubview(row)
                row.removeFromSuperview()
            }
            switch result {
            case .failure(let error):
                self.records = []
                self.rows.addArrangedSubview(Kit.label(error.message, size: 12, color: Theme.dynamic(.dangerText)))
            case .success(let value):
                self.records = (value as? [String: Any])?["records"] as? [[String: Any]] ?? []
                if self.records.isEmpty {
                    self.rows.addArrangedSubview(Kit.label("No matching calls", size: 12, color: Theme.dynamic(.textMuted)))
                }
                for record in self.records { self.add(record) }
            }
        }
    }

    private func add(_ record: [String: Any]) {
        let server = record["server"] as? String ?? "muya"
        let tool = record["tool"] as? String ?? ""
        let outcome = record["outcome"] as? String ?? ""
        let timestamp = record["ts"] as? String ?? ""
        let summary = Kit.label("\(server)   \(tool)   \(outcome)   \(timestamp)", size: 11, lines: 0)
        let details = ThemedButton("Details", style: .ghost)
        let text = Kit.label("", size: 11, color: Theme.dynamic(.textMuted), lines: 0)
        text.isHidden = true
        let args = (record["argsSummary"] as? [String: Any] ?? [:]).keys.sorted().joined(separator: ", ")
        let duration = (record["durationMs"] as? Int).map { "\($0) ms" } ?? "duration unavailable"
        let session = record["session"] as? String ?? ""
        let bytes = (record["resultBytes"] as? Int).map { "   \($0) response bytes" } ?? ""
        text.stringValue = "Session \(session.isEmpty ? "unverified" : session)   \(duration)\(bytes)\nArguments: \(args.isEmpty ? "none" : args)"
        if let client = record["managed_by"] as? String {
            text.stringValue += "\nManaged by \(client.capitalized)"
        }
        if let sample = record["resultPreview"] as? String, !sample.isEmpty {
            text.stringValue += "\n" + sample
        }
        details.onClick = { [weak text] in
            guard let text else { return }
            text.isHidden.toggle()
        }
        let line = Kit.hstack([summary, NSView(), details], spacing: 8)
        line.distribution = .fill
        let group = Kit.vstack([line, text], spacing: 4)
        rows.addArrangedSubview(group)
        group.translatesAutoresizingMaskIntoConstraints = false
        group.widthAnchor.constraint(equalTo: rows.widthAnchor).isActive = true
    }

    #if MUYA_TEST_HOOKS
    func debugFilter(_ values: [String: String]) {
        for (name, field) in zip(fields, inputs) { field.stringValue = values[name] ?? "" }
        load()
    }
    #endif
}
