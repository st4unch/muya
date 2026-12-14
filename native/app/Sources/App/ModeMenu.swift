// The permission-mode menu behind the composer's "Mode: … ▾" chip (src/App.tsx openModeMenu / setModeTo, src/redesign/Composer.tsx).

import AppKit

extension MainController {
    func modeMenu(_ anchor: NSView) {
        guard let s = store.selected, s.exited == nil else { return }
        if s.agentKind == "codex" {
            // Open the agent's own permission picker so its active policy remains authoritative.
            store.sendText("/permissions ")
            return
        }
        if s.agentKind == "opencode" {
            // opencode has two agents it can switch between while running (Tab): Build and Plan. Its ask/accept/bypass
            // permissions are read once at launch, so the menu says so instead of offering a switch that would do nothing.
            let now = s.screen?.mode == "plan" ? "plan" : "build"
            let m = NSMenu(title: "opencode agent")
            let head = NSMenuItem(title: "AGENT", action: nil, keyEquivalent: ""); head.isEnabled = false; m.addItem(head)
            for (id, label) in [("build", "Build"), ("plan", "Plan (read-only)")] {
                let i = BlockMenuItem(title: label) { [weak self] in self?.switchOpencodeAgent(of: s, to: id) }
                i.state = id == now ? .on : .off
                m.addItem(i)
            }
            let note = NSMenuItem(title: "Permissions are fixed at launch", action: nil, keyEquivalent: ""); note.isEnabled = false; m.addItem(note)
            m.popUp(positioning: nil, at: NSPoint(x: 0, y: -4), in: anchor)
            return
        }
        let current = s.screen?.mode ?? "default"
        let m = NSMenu(title: "Permission mode")
        let head = NSMenuItem(title: "PERMISSION MODE", action: nil, keyEquivalent: ""); head.isEnabled = false; m.addItem(head)
        if PermissionModes.isBypass(current) {
            let a = NSMenuItem(title: "Bypass permissions is on", action: nil, keyEquivalent: "")
            a.attributedTitle = NSAttributedString(string: a.title, attributes: [.foregroundColor: Theme.dynamic(.dangerText)]); a.isEnabled = false
            let b = NSMenuItem(title: "Fixed at launch, outside the Shift+Tab cycle", action: nil, keyEquivalent: ""); b.isEnabled = false
            m.addItem(a); m.addItem(b)
        } else {
            for item in PermissionModes.items {
                let i = BlockMenuItem(title: item.label) { [weak self] in self?.switchMode(of: s, to: item.mode) }
                i.state = item.mode == current ? .on : .off
                m.addItem(i)
            }
        }
        m.popUp(positioning: nil, at: NSPoint(x: 0, y: -4), in: anchor)
    }

    /// Tab cycles opencode's primary agents; press until the footer shows `target` (at most 2 presses).
    func switchOpencodeAgent(of s: SessionModel, to target: String, pressed: Int = 0) {
        let before = s.screen?.mode == "plan" ? "plan" : "build"
        guard s.exited == nil, before != target, pressed < 2 else { return }
        store.select(s)
        store.sendText("\t")
        DispatchQueue.main.asyncAfter(deadline: .now() + PermissionModes.settleSeconds) { [weak self] in
            if (s.screen?.mode == "plan" ? "plan" : "build") != target { self?.switchOpencodeAgent(of: s, to: target, pressed: pressed + 1) }
        }
    }

    /// Shift+Tab until the screen shows `target` (at most 4 presses, stops when a press changes nothing).
    func switchMode(of s: SessionModel, to target: String, pressed: Int = 0) {
        let before = s.screen?.mode ?? "default"
        guard s.exited == nil, PermissionModes.shouldPress(current: before, target: target, pressed: pressed) else { return }
        store.select(s)
        store.sendText(PermissionModes.cycleKeys)
        DispatchQueue.main.asyncAfter(deadline: .now() + PermissionModes.settleSeconds) { [weak self] in
            let after = s.screen?.mode ?? "default"
            if PermissionModes.shouldContinue(before: before, after: after) { self?.switchMode(of: s, to: target, pressed: pressed + 1) }
        }
    }
}
