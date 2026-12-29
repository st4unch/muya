// The only place the Resources page and the slash popover touch the app's MainController.

import AppKit

enum ResourcesPageFactory {
    static func makeModel(controller c: MainController) -> ResourcesModel {
        MainActor.assumeIsolated { ResourcesModel(service: c.resourcesService) }
    }

    /// Called from MainController (main thread, not annotated), hence assumeIsolated.
    static func make(controller c: MainController, scope: ResourcesScope = .resources) -> ResourcesPage {
        MainActor.assumeIsolated {
            let page = ResourcesPage(service: c.resourcesService, model: c.resourcesModel, requests: c.store.background.requests, scope: scope)
            page.openTerminal = { [unowned c] name, command, launch in
                c.showPage(nil)
                c.store.openShell(cwd: c.store.home, name: name, typing: command, launch: launch)
            }
            page.openCodex = { [unowned c] name, prompt in
                c.store.codexCLI { [weak c] bin in
                    guard let c, let bin else { return }
                    c.showPage(nil)
                    let mode = c.store.prefs.string("codexPermissionMode")
                    let base = NewAgentCommand.codexBase(path: bin, mode: mode, noDaemon: c.store.codexNoDaemon)
                    c.store.openShell(cwd: c.store.home, name: name, typing: "\(base) -- \(NewAgentCommand.singleQuote(prompt))", agent: "codex", launch: .codex(mode: mode))
                }
            }
            page.openOpencode = { [unowned c] name, prompt in
                c.store.call("agents.bins") { [weak c] result in
                    guard let c, case let .success(value) = result, let bin = (value as? [String: Any])?["opencode"] as? String else { return }
                    c.showPage(nil)
                    let mode = c.store.prefs.string("opencodePermissionMode")
                    let base = NewAgentCommand.opencodeBase(path: bin, mode: mode, standalone: ((value as? [String: Any])?["opencodeStandalone"] as? Bool) == true)
                    c.store.openShell(cwd: c.store.home, name: name, typing: "\(base) --prompt \(NewAgentCommand.singleQuote(prompt))", agent: "opencode", launch: .opencode(mode: mode))
                }
            }
            page.permissionMode = { [unowned c] in c.store.permissionMode }
            page.claudeProgram = { [unowned c] in c.store.claudeProgram }
            page.report = { [unowned c] text in
                // Today's page shows an alert; a sheet-less line in the log keeps the debug runs unblocked.
                if ProcessInfo.processInfo.environment["MUYA_DEBUG_SOCKET"] != nil { print("resources: \(text)"); return }
                let a = NSAlert(); a.messageText = text; a.addButton(withTitle: "OK"); a.beginSheetModal(for: c.window)
            }
            return page
        }
    }
}

extension MainController {
    func wireSlash() {
        MainActor.assumeIsolated {
            slashPopover.onPick = { [weak self] name in self?.store.sendText("/\(name) ") }
            slashPopover.onClose = { [weak self] in self?.restoreFocus() }
        }
    }

    /// ⌘/: the commands of the agent in the selected terminal (Claude unless the terminal says otherwise),
    /// built-ins at once, project / user commands and skills when the daemon answers.
    @objc func toggleSlash() {
        MainActor.assumeIsolated {
            if slashPopover.isOpen { slashPopover.close(); return }
            hideViewer()
            let agent = store.selected?.agentKind ?? "claude"
            slashPopover.open(agent: agent, loading: agent != "codex")
            guard agent != "codex" else { return }
            resourcesService.slashDisk(agent: agent, cwd: store.workFolder) { [weak self] disk in
                guard let self, self.slashPopover.isOpen else { return }
                self.slashPopover.update(agent: agent, disk: disk)
            }
        }
    }
}
