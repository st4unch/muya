import AppKit

/// The menu bar icon.
///
/// With "Keep running when the window is closed" on (the default), the red close button only hides the window — the icon is
/// what says Muya is still there, and brings it back or quits it. Classic had exactly this, with the same panda and the same
/// three items (docs/prd-menubar-icon.md, src-tauri/src/lib.rs `build_tray`); Muya 5 shipped without it until 5.0.8 (L107).
final class MenuBarItem: NSObject {
    /// The menu, in order; "-" is the separator. The live menu is built from this, and `verify-menubar.sh` reads it back.
    static let titles = ["Open Muya", "Settings…", "-", "Quit Muya"]

    private var item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private weak var controller: MainController?
    /// A stable name, so macOS keeps this item's place and visibility across launches (the default "Item-0" is shared with
    /// whichever copy of the bundle created an item first).
    static let autosaveName = "muya.menubar"

    init(controller: MainController) {
        self.controller = controller
        super.init()
        configure()
    }

    /// An update starts the new copy hidden (.accessory) while the old copy of the same bundle still owns an icon. Once the
    /// new copy has taken over — final activation policy, old copy gone — the icon is created afresh, so the item the user
    /// sees is the one made in the state Muya really runs in. Exactly one item exists afterwards.
    private(set) var builds = 1
    func rebuild() {
        builds += 1
        NSStatusBar.system.removeStatusItem(item)
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        configure()
    }

    private func configure() {
        item.autosaveName = MenuBarItem.autosaveName
        item.button?.image = MenuBarItem.icon()
        item.button?.image?.isTemplate = false // the panda is black and white on purpose; a template would flatten it to a blob
        if item.button?.image == nil { item.button?.title = AppInfo.name } // the bundle lost its icon: still reachable
        item.button?.toolTip = AppInfo.name
        item.button?.setAccessibilityLabel(AppInfo.name)
        let menu = NSMenu()
        for title in MenuBarItem.titles {
            if title == "-" { menu.addItem(.separator()); continue }
            let it = menu.addItem(withTitle: title, action: nil, keyEquivalent: "")
            it.target = self
            switch title {
            case "Open Muya": it.action = #selector(openMuya)
            case "Settings…": it.action = #selector(openSettings)
            default: it.action = #selector(quitMuya)
            }
        }
        item.menu = menu
    }

    /// The 44 px panda classic used, drawn at the menu bar's 18 pt so macOS does not scale it up.
    private static func icon() -> NSImage? {
        guard let url = Bundle.main.url(forResource: "MenuBarIcon", withExtension: "png"),
              let image = NSImage(contentsOf: url) else { return nil }
        image.size = NSSize(width: 18, height: 18)
        return image
    }

    @objc func openMuya() { controller?.showMainWindow() }
    @objc func openSettings() { controller?.showMainWindow(); controller?.openSettings() }
    /// An ordinary quit: `applicationShouldTerminate` still offers to save open files.
    @objc func quitMuya() { NSApp.terminate(nil) }

    #if MUYA_TEST_HOOKS
    /// Debug socket: what the menu bar shows, and clicking one of its items.
    var describe: String {
        let shown = item.button?.window != nil && item.isVisible
        return "icon=\(item.button?.image == nil ? "none" : "panda") shown=\(shown ? "yes" : "no") items=\(MenuBarItem.titles.joined(separator: "|"))"
    }
    /// What AppKit itself reports for the item, to tell "never created" from "created but not on screen".
    var truth: String {
        let b = item.button, w = b?.window
        let f = b.flatMap { btn in w?.convertToScreen(btn.convert(btn.bounds, to: nil)) } ?? .zero
        let occluded = w.map { $0.occlusionState.contains(.visible) ? "visible" : "occluded" } ?? "nowindow"
        return "item=yes isVisible=\(item.isVisible) button=\(b != nil ? "yes" : "no") window=\(w != nil ? "yes" : "no") windowVisible=\(w?.isVisible == true ? "yes" : "no") occlusion=\(occluded) frame=\(Int(f.origin.x)),\(Int(f.origin.y)),\(Int(f.width)),\(Int(f.height)) image=\(b?.image != nil ? "yes" : "no") builds=\(builds) policy=\(NSApp.activationPolicy().rawValue)"
    }
    func click(_ title: String) -> String {
        guard let it = item.menu?.items.first(where: { $0.title == title }), let action = it.action else { return "no such item: \(title)" }
        NSApp.sendAction(action, to: it.target, from: it)
        return "ok"
    }
    #endif
}
