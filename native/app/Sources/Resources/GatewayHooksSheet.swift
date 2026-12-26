import AppKit

@MainActor
final class GatewayHooksSheet {
    private let service: ResourcesService
    private let onChange: () -> Void
    private let body = NSStackView()
    private let status = Kit.label("", size: 12, color: Theme.dynamic(.dangerText), lines: 0)
    private var panel: DialogPanel?

    init(service: ResourcesService, onChange: @escaping () -> Void) {
        self.service = service
        self.onChange = onChange
    }

    func present(on host: NSWindow) {
        let close = ThemedButton("Close")
        close.onClick = { [weak self] in self?.close() }
        let frame = ModalFrame.make(title: "Client Audit Hooks", footerLeft: NSView(), footerRight: [close],
                                    width: 520, height: 350, onClose: { [weak self] in self?.close() })
        frame.add(ThemedText.helper("Record client MCP calls after they happen. Calls still go through when Muya is offline."))
        body.orientation = .vertical
        body.spacing = 14
        body.alignment = .leading
        frame.add(body)
        frame.add(status)
        frame.add(ThemedText.helper("Client settings can disable these hooks. opencode MCP calls are not audited."))
        let panel = DialogPanel(contentRect: NSRect(x: 0, y: 0, width: 520, height: 350),
                                styleMask: [.borderless], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.contentView = frame.root
        panel.onCancel = { [weak self] in self?.close() }
        self.panel = panel
        host.beginFittedSheet(panel)
        load()
    }

    func close() {
        if let panel { panel.sheetParent?.endSheet(panel) }
        panel = nil
    }

    private func load() {
        service.gateway("client_hooks", [:]) { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure(let error): self.status.stringValue = error.message
            case .success(let response):
                self.status.stringValue = ""
                for row in self.body.arrangedSubviews {
                    self.body.removeArrangedSubview(row)
                    row.removeFromSuperview()
                }
                let rows = (response as? [String: Any])?["hooks"] as? [[String: Any]] ?? []
                for row in rows { self.add(row) }
            }
        }
    }

    private func add(_ entry: [String: Any]) {
        guard let client = entry["client"] as? String else { return }
        let enabled = entry["enabled"] as? Bool == true
        let subtitle: String?
        if entry["disabledByClient"] as? Bool == true {
            subtitle = "Disabled in client settings"
        } else if client == "codex" {
            subtitle = "Review and trust the installed hook in Codex with /hooks."
        } else {
            subtitle = nil
        }
        let toggle = ThemedSwitch(isOn: enabled)
        toggle.setAccessibilityLabel("Audit \(client.capitalized) MCP calls")
        toggle.onChange = { [weak self, weak toggle] value in
            toggle?.isOn = enabled
            self?.change(client, enabled: value)
        }
        let row = Kit.row(title: client.capitalized, helper: subtitle, control: toggle)
        body.addArrangedSubview(row)
        row.translatesAutoresizingMaskIntoConstraints = false
        row.widthAnchor.constraint(equalTo: body.widthAnchor).isActive = true
    }

    private func change(_ client: String, enabled: Bool) {
        service.gateway("client_hook_preview", ["client": client, "enabled": enabled]) { [weak self] reply in
            guard let self, let panel = self.panel else { return }
            switch reply {
            case .failure(let error): self.status.stringValue = error.message
            case .success(let payload):
                guard let info = payload as? [String: Any], let hash = info["definitionHash"] as? String else { return }
                let file = info["settings"] as? String ?? "client settings"
                let action = enabled ? "Enable" : "Disable"
                let message = enabled
                    ? "Add Muya's PostToolUse hook to \(file). It records MCP server, tool and outcome, plus duration when the client supplies it."
                    : "Remove Muya's PostToolUse hook from \(file) and stop recording this client's MCP calls."
                Dialogs.shared.confirm(over: panel, title: "\(action) \(client.capitalized) Audit",
                                       message: message, confirmTitle: action) { [weak self] in
                    self?.save(client, enabled: enabled, hash: hash)
                }
            }
        }
    }

    #if MUYA_TEST_HOOKS
    func debugChange(_ client: String, enabled: Bool) {
        change(client, enabled: enabled)
    }
    #endif

    private func save(_ client: String, enabled: Bool, hash: String) {
        let params: [String: Any] = ["client": client, "enabled": enabled, "consentHash": hash]
        service.gateway("client_hook_configure", params) { [weak self] reply in
            switch reply {
            case .success:
                self?.load()
                self?.onChange()
            case .failure(let error): self?.status.stringValue = error.message
            }
        }
    }
}
