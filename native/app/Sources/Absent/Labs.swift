import AppKit

struct LabsStoreState {}
struct LabsCopyState {}
struct LabsUI {
    init(store: Store) {}
    static func railIcon(_ target: RailTarget) -> ThemeIconDef? { nil }
}

extension Store {
    func resetLabs() {}
    func handleLabsEvent(_ name: String) {}
    func labsDidAdoptTerminal(_ terminal: StartedTerminal) {}
    func refreshLabs() {}
}

extension MainController {
    var labsPages: [(String, PageView)] { [] }
    var labsRailActive: RailTarget? { nil }
    var usesLabFiles: Bool { false }
    var labWorkspaceRows: [WorkspaceMenuLogic.Row]? { nil }
    var labWorkspaceChip: String? { nil }

    func makeNewAgentSheet(workspaces: [String], initial: String) -> NewAgentSheet {
        NewAgentSheet(store: store, workspaces: workspaces, initial: initial, terminalOpened: {})
    }
    func showExtraRailPage(_ target: RailTarget) {}
    func wireLabs() {}
    func filesTreeView() -> NSView { files.view }
    func dismissLabsFlow() {}
    func addLabsViewMenu(_ menu: NSMenu) {}
    func syncLabFiles() {}
    func walkLabFiles(_ event: NSEvent) -> Bool { false }
    func isLabFile(_ path: String) -> Bool { false }
    func updateOpenFiles() {
        sidebar?.openFiles.paths = openFilePaths
        sidebar?.openFiles.current = viewerPath
    }
    func openLabFile(_ path: String, revealInList: Bool) -> Bool { false }
    func forgetLabFile(_ path: String, clearViewer: Bool) {}
    func labFilePaletteItems() -> [PaletteItem]? { nil }
    func labsPaletteItems() -> [PaletteItem] { [] }
    func runLabsPalette(_ item: PaletteItem) -> Bool { false }
}

extension ViewerPane {
    func clearLabCopy() {}
}

struct LabsAgentState {
    var titles: [String] { [] }
    let initial: String
    var workspaceLabel: String { "Workspace folder" }
    var opening: Bool { false }
    init(store: Store, initial: String) { self.initial = initial }
}

extension NewAgentSheet {
    var labAgentCommand: String? { nil }
    var labAgentDebug: String { "" }
    func agentKindIndex(_ index: Int) -> Int { index }
    func agentTabIndex(_ kind: Int) -> Int? { kind }
    func configureLabAgent() -> Bool { false }
    func launchLabAgent(orReject path: String) -> Bool { false }
}

#if MUYA_TEST_HOOKS
extension DebugServer {
    @MainActor func runLabs(_ cmd: String, _ arg: String) -> String? { nil }
}
#endif
