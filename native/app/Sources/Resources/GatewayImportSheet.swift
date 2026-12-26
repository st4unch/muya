import AppKit

@MainActor
final class GatewayImportSheet {
    private let service: ResourcesService
    private let selected: ([String: Any]) -> Void
    private let list = NSStackView()
    private let status = Kit.label("", size: 12, color: Theme.dynamic(.textMuted), lines: 0)
    private var panel: DialogPanel?

    init(service: ResourcesService, selected: @escaping ([String: Any]) -> Void) {
        self.service = service
        self.selected = selected
    }

    func present(on host: NSWindow) {
        let close = ThemedButton("Close")
        close.onClick = { [weak self] in self?.close() }
        let frame = ModalFrame.make(title: "Import MCP Server", footerLeft: NSView(), footerRight: [close],
                                    width: 560, height: 460, onClose: { [weak self] in self?.close() })
        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 8
        frame.add(status)
        frame.add(list)
        let panel = DialogPanel(contentRect: NSRect(x: 0, y: 0, width: 560, height: 460),
                                styleMask: [.borderless], backing: .buffered, defer: false)
        panel.contentView = frame.root
        panel.isReleasedWhenClosed = false
        panel.onCancel = { [weak self] in self?.close() }
        self.panel = panel
        host.beginFittedSheet(panel)
        status.stringValue = "Loading…"
        service.gateway("client_entries", [:]) { [weak self] reply in
            guard let self else { return }
            switch reply {
            case .failure(let error): self.status.stringValue = error.message
            case .success(let payload):
                let value = payload as? [String: Any] ?? [:]
                let entries = value["clients"] as? [[String: Any]] ?? []
                self.status.stringValue = entries.isEmpty ? "No client servers found" : ""
                for entry in entries { self.add(entry) }
                for warning in value["warnings"] as? [[String: String]] ?? [] {
                    self.list.addArrangedSubview(Kit.label(
                        "\((warning["client"] ?? "").capitalized): \(warning["message"] ?? "")",
                        size: 11, color: Theme.dynamic(.dangerText), lines: 0))
                }
            }
        }
    }

    private func add(_ entry: [String: Any]) {
        guard let source = entry["source"] as? [String: Any], let title = source["name"] as? String else { return }
        let client = (source["client"] as? String ?? "").capitalized
        let scope = (source["project"] as? String).map { URL(fileURLWithPath: $0).lastPathComponent } ?? "User"
        let kind = entry["kind"] as? String == "stdio" ? "Local" : "Remote"
        let button = ThemedButton("Move to Muya")
        button.onClick = { [weak self, weak button] in
            guard let self else { return }
            button?.isEnabled = false
            self.service.gateway("client_preview", ["source": source]) { [weak self, weak button] result in
                button?.isEnabled = true
                guard let self else { return }
                switch result {
                case .failure(let error): self.status.stringValue = error.message
                case .success(let payload):
                    guard let proof = payload as? [String: Any] else { return }
                    self.close()
                    self.selected(proof)
                }
            }
        }
        let caption = Kit.label("\(client) · \(scope) · \(kind)", size: 11, color: Theme.dynamic(.textMuted))
        let content = Kit.vstack([Kit.label(title, size: 13, bold: true), caption], spacing: 4)
        let row = Kit.hstack([content, NSView(), button], spacing: 8)
        row.distribution = .fill
        list.addArrangedSubview(row)
        row.translatesAutoresizingMaskIntoConstraints = false
        row.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
    }

    private func close() {
        if let panel { panel.sheetParent?.endSheet(panel) }
        panel = nil
    }
}
