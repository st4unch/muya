// WP9 — the "New agent" dialog of today's Muya (src/components/NewAgentModal.tsx): tabs Claude Code / opencode / Terminal,
// WORKSPACE (editable + known folders + Browse), NAME, PERMISSION MODE (Claude), the agents-manager checkbox, BRANCH
// (a git worktree through `claude --worktree`), INITIAL PROMPT and FILES; Cancel / Launch agent. Launch opens a terminal in
// the folder and types the generated command into it, exactly the command the web dialog builds
// (src/lib/agent.ts buildAgentCommand). Rows with nothing behind them in the native app are left out (see the WP9 summary).

import AppKit

final class NewAgentSheet: NSObject {
    unowned let store: Store
    let panel = EditorPanel(contentRect: NSRect(x: 0, y: 0, width: 520, height: 620), styleMask: [.titled], backing: .buffered, defer: false)
    var onClose: (() -> Void)?
    let labsAgent: LabsAgentState
    let onTerminal: () -> Void
    private weak var parent: NSWindow?
    private var scrim: ModalScrim?
    private var frameParts: ModalFrame!

    let kinds = ["Claude Code", "opencode", "Terminal", "Codex"]
    lazy var tabs = IconSegmented(options: kinds)
    let workspace = NSComboBox()
    private let name = Kit.field("Tab name", label: "Agent name")
    private let mode = ThemedSelect(NewAgentCommand.modes.map(\.label), selected: 0)
    private let codexMode = ThemedSelect(NewAgentCommand.codexModes.map(\.label), selected: 0)
    private let ocMode = ThemedSelect(NewAgentCommand.opencodeModes.map(\.label), selected: 0)
    private let ocHint = ThemedText.helper("")
    private let codexManager = NSButton(checkboxWithTitle: "Open the Codex agent command center", target: nil, action: nil)
    private let codexWorktree = NSButton(checkboxWithTitle: "Create an isolated worktree", target: nil, action: nil)
    private let codexHint = ThemedText.helper("")
    private let modeHint = ThemedText.helper("")
    private let manager = NSButton(checkboxWithTitle: "", target: nil, action: nil)
    private let channels = NSButton(checkboxWithTitle: "Load Muya channel", target: nil, action: nil)
    private let channelsHint = ThemedText.helper("")
    /// nil while the daemon is asked, then whether the installed Claude takes the channel flag (agents.channels_supported).
    private var channelsOk: Bool? { didSet { updateChannels() } }
    /// Absolute paths of the CLIs muyad found AND probed (agents.bins); nil = not answered yet. A Finder-launched app and
    /// the daemon's sessions have a minimal PATH, so a bare `claude` would not be found there.
    private var bins: (claude: String?, opencode: String?)?
    private var codexPath: String?
    /// muyad probed the installed opencode and it lists `--standalone` (`agents.bins`): the command then carries it.
    private var opencodeStandalone = false
    /// This sheet's own `agents.bins` answer arrived; opencode's command line is only right (`--standalone`) after it.
    private var binsAnswered = false
    private var afterBins: (() -> Void)?
    private var checkedCodex = false
    private let branch = Kit.field("feature/my-task", label: "Branch")
    private let branchHelper = ThemedText.helper("Creates an isolated git worktree")
    private let prompt = DialogTextView()
    private let filesLabel = ThemedText.helper("")
    private let error = NSTextField(wrappingLabelWithString: "")
    private var files: [String] = []
    var groups: [String: NSView] = [:]
    private var channelsRow: NSStackView!
    let launch = ModalButton("Launch agent", style: .primary, height: 32)

    init(store: Store, workspaces: [String], initial: String, terminalOpened: @escaping () -> Void) {
        self.store = store
        onTerminal = terminalOpened
        labsAgent = LabsAgentState(store: store, initial: initial)
        super.init()
        build(workspaces: workspaces + labsAgent.titles, initial: labsAgent.initial)
    }

    private func build(workspaces: [String], initial: String) {
        panel.title = "New agent"
        panel.onSubmit = { [weak self] in self?.launchTapped() }
        panel.onCancel = { [weak self] in self?.cancelTapped() }
        tabs.target = self; tabs.action = #selector(kindChanged); tabs.selected = 0
        tabs.setSpokenLabel("Agent type")
        workspace.addItems(withObjectValues: workspaces); workspace.stringValue = initial; workspace.completes = false   // the inline-completion popup swallowed the first click on Launch after typing a path
        workspace.placeholderString = "/path/to/project"; workspace.setSpokenLabel(labsAgent.workspaceLabel)
        workspace.font = ThemeFont.mono(13)
        // Opens on Settings > Default permission mode; a different pick here is for this session only and is never written back.
        mode.plain = true; mode.selected = mode.titles.firstIndex(of: NewAgentCommand.mode(for: store.permissionMode).label) ?? 0
        mode.onChange = { [weak self] _ in self?.kindChanged() }; mode.setSpokenLabel("Permission mode")
        manager.target = self; manager.action = #selector(kindChanged); manager.setSpokenLabel("Open the agents manager instead")
        branch.font = ThemeFont.mono(12); name.delegate = nil
        prompt.isRichText = false; prompt.font = ThemeFont.mono(12); prompt.textColor = Theme.dynamic(.text); prompt.drawsBackground = false
        prompt.insertionPointColor = Theme.dynamic(.text)
        prompt.isAutomaticQuoteSubstitutionEnabled = false; prompt.isAutomaticDashSubstitutionEnabled = false
        prompt.textContainerInset = NSSize(width: 6, height: 8); prompt.isVerticallyResizable = true; prompt.autoresizingMask = [.width]
        prompt.setAccessibilityLabel("Initial prompt")
        let promptScroll = NSScrollView(); promptScroll.documentView = prompt; promptScroll.hasVerticalScroller = true
        promptScroll.drawsBackground = false; promptScroll.borderType = .noBorder; promptScroll.scrollerStyle = .overlay
        let promptFrame = InputFrame(); promptFrame.translatesAutoresizingMaskIntoConstraints = false
        Kit.pin(promptScroll, in: promptFrame, insets: NSEdgeInsets(top: 1, left: 1, bottom: 1, right: 1))
        promptFrame.heightAnchor.constraint(equalToConstant: 96).isActive = true
        error.font = ThemeFont.sans(12); error.textColor = Theme.dynamic(.dangerText); error.maximumNumberOfLines = 0; error.isHidden = true

        let browse = ModalButton("Browse", icon: .folderOpen, height: 32, label: "Choose the workspace folder"); browse.onClick = { [weak self] in self?.browse() }
        let addFiles = ModalButton("Add files…", icon: .plus, height: 32, label: "Add files to mention in the prompt"); addFiles.onClick = { [weak self] in self?.addFiles() }
        let cancel = ModalButton("Cancel", height: 32); cancel.onClick = { [weak self] in self?.cancelTapped() }
        launch.onClick = { [weak self] in self?.launchTapped() }
        let hint = ThemedText.helper("⌘ Enter to launch"); hint.setContentCompressionResistancePriority(.required, for: .horizontal)
        let f = ModalFrame.make(title: "New agent", footerLeft: hint, footerRight: [cancel, launch], width: 520, height: 620)
        frameParts = f

        let wsRow = Kit.hstack([FieldBox(workspace), browse], spacing: 8); wsRow.distribution = .fill
        let managerRow = Kit.hstack([manager, { let t = NSTextField(labelWithString: ""); t.attributedStringValue = NSAttributedString(string: "Open the agents manager instead  ", attributes: [.font: ThemeFont.sans(13), .foregroundColor: Theme.dynamic(.text)]); return t }(), { let t = NSTextField(labelWithString: "claude agents"); t.font = ThemeFont.mono(12); t.textColor = Theme.dynamic(.textMuted); return t }()], spacing: 4)
        channels.target = self; channels.action = #selector(kindChanged); channels.setSpokenLabel("Load Muya channel")
        channels.attributedTitle = NSAttributedString(string: "Load Muya channel", attributes: [.font: ThemeFont.sans(13), .foregroundColor: Theme.dynamic(.text)])
        channelsRow = Kit.vstack([channels, channelsHint], spacing: 8)
        let modeBlock = Kit.vstack([FieldBox(mode), modeHint, managerRow, channelsRow], spacing: 8)
        for v in modeBlock.arrangedSubviews { v.translatesAutoresizingMaskIntoConstraints = false }
        FieldBoxFill.fill(modeBlock)
        codexMode.plain = true
        codexMode.selected = codexMode.titles.firstIndex(of: NewAgentCommand.codexMode(for: store.prefs.string("codexPermissionMode")).label) ?? 0
        codexMode.onChange = { [weak self] _ in self?.kindChanged() }
        codexMode.setSpokenLabel("Codex permissions")
        for control in [codexManager, codexWorktree] { control.target = self; control.action = #selector(kindChanged) }
        let codexBlock = Kit.vstack([FieldBox(codexMode), codexHint, codexManager, codexWorktree], spacing: 8)
        FieldBoxFill.fill(codexBlock)
        ocMode.plain = true
        ocMode.selected = ocMode.titles.firstIndex(of: NewAgentCommand.opencodeMode(for: store.prefs.string("opencodePermissionMode")).label) ?? 0
        ocMode.onChange = { [weak self] _ in self?.kindChanged() }
        for n in [NSControl.textDidChangeNotification, NSComboBox.selectionDidChangeNotification] {
            NotificationCenter.default.addObserver(forName: n, object: workspace, queue: .main) { [weak self] _ in MainActor.assumeIsolated { self?.kindChanged() } }
        }
        ocMode.setSpokenLabel("opencode permissions")
        let ocBlock = Kit.vstack([FieldBox(ocMode), ocHint], spacing: 8)
        FieldBoxFill.fill(ocBlock)
        let filesRow = Kit.hstack([addFiles, filesLabel], spacing: 10)

        f.body.spacing = 16   // NewAgentModal.tsx: body gap 16, group gap 6 + the label's line (modalKit's Group uses 20 / 8)
        func grp(_ label: String, _ control: NSView, helper: NSView? = nil) -> NSView { let g = f.group(label, control, helper: helper); (g as? NSStackView)?.spacing = 9; return g }
        f.add(tabs)
        let g1 = grp("Workspace", wsRow); f.add(g1)
        let nameGroup = grp("Name (optional)", FieldBox(name)); groups["name"] = nameGroup; f.add(nameGroup)
        groups["browse"] = browse
        let g3 = grp("Permission mode", modeBlock); groups["mode"] = g3; f.add(g3)
        let ocGroup = grp("Permission mode", ocBlock); groups["ocmode"] = ocGroup; f.add(ocGroup)
        let codexGroup = grp("Codex options", codexBlock); groups["codex"] = codexGroup; f.add(codexGroup)
        let g4 = grp("Branch (optional)", FieldBox(branch), helper: branchHelper); groups["branch"] = g4; f.add(g4)
        let g5 = grp("Initial prompt (optional)", promptFrame); groups["prompt"] = g5; f.add(g5)
        let g6 = grp("Files", filesRow); groups["files"] = g6; f.add(g6)
        f.add(error)
        panel.contentView = f.root
        panel.setAccessibilityLabel("New agent")
        updateChannels()
        kindChanged()
        // The store already has the answer (any sheet opened after the first second): no wait at all.
        if store.agentBinsAnswered { binsAnswered = true; opencodeStandalone = store.opencodeStandalone }
        store.call("agents.bins") { [weak self] r in
            if case let .success(v) = r, let d = v as? [String: Any] { self?.bins = (d["claude"] as? String, d["opencode"] as? String); self?.opencodeStandalone = (d["opencodeStandalone"] as? Bool) == true }
            // Answer or failure: either way the wait ends (a failed probe leaves the plain command, as before).
            self?.binsAnswered = true
            let w = self?.afterBins; self?.afterBins = nil; w?()
        }
        store.codexCLI { [weak self] path in
            guard let self else { return }
            self.codexPath = path
            self.checkedCodex = true
            self.kindChanged()
        }
        store.call("agents.channels_supported") { [weak self] r in
            if case let .success(v) = r, (v as? Bool) == true { self?.channelsOk = true } else { self?.channelsOk = false }
        }
    }

    private func updateChannels() {
        channels.isEnabled = channelsOk == true
        if channelsOk != true { channels.state = .off }
        channelsHint.stringValue = channelsOk == false ? "Your Claude Code version does not support channels" : "Messages from other sessions and paired Macs arrive inside the chat instead of being typed into the terminal"
        channelsHint.maximumNumberOfLines = 0
        kindChanged()
    }

    var kind: Int { agentKindIndex(tabs.selected) }
    private var pickedMode: NewAgentCommand.Mode { NewAgentCommand.modes.first { $0.label == mode.titleOfSelectedItem } ?? NewAgentCommand.mode(for: store.permissionMode) }

    @objc func kindChanged() {
        if configureLabAgent() { return }
        let claude = kind == 0, terminal = kind == 2, codex = kind == 3
        let managerOnly = (claude && manager.state == .on) || (codex && codexManager.state == .on)
        groups["codex"]?.isHidden = !codex
        groups["ocmode"]?.isHidden = kind != 1
        ocHint.stringValue = NewAgentCommand.opencodeModes[ocMode.selected].hint
        codexMode.isEnabled = codexManager.state != .on
        codexWorktree.isEnabled = codexManager.state != .on
        codexHint.stringValue = NewAgentCommand.codexModes[codexMode.selected].hint
        groups["mode"]?.isHidden = !claude
        channelsRow?.isHidden = manager.state == .on
        let m = pickedMode
        modeHint.stringValue = manager.state == .on ? "Not used by the agents manager" : m.hint
        groups["branch"]?.isHidden = !(claude || kind == 1)
        refreshBranch()
        groups["prompt"]?.isHidden = terminal || managerOnly
        groups["files"]?.isHidden = terminal || managerOnly
        launch.title = "Launch agent"
        launch.isEnabled = !labsAgent.opening && (!codex || checkedCodex)
    }

    /// Claude and opencode both take a Branch. Muya makes the worktree for opencode (which has no flag for it), so the field needs a git folder.
    private func refreshBranch() {
        guard kind == 1 else { branch.isEnabled = true; branchHelper.stringValue = "Creates an isolated git worktree"; return }
        let ws = (workspace.stringValue.trimmingCharacters(in: .whitespaces) as NSString).expandingTildeInPath
        let ok = !LabsLogic.isFolder((ws as NSString).resolvingSymlinksInPath) && GitFolder.isRepo(ws)
        branch.isEnabled = ok
        if !ok { branch.stringValue = "" }
        branchHelper.stringValue = ok ? "Muya creates an isolated git worktree and starts opencode in it" : "Branch needs a git repository. This folder is not one."
    }

    private func browse() {
        let p = NSOpenPanel(); p.title = "Select workspace folder"; p.canChooseDirectories = true; p.canChooseFiles = false; p.allowsMultipleSelection = false
        p.beginSheetModal(for: panel) { [weak self] r in if r == .OK, let u = p.url { self?.workspace.stringValue = u.path; self?.kindChanged() } }
    }

    private func addFiles() {
        let p = NSOpenPanel(); p.title = "Select file(s)"; p.canChooseFiles = true; p.canChooseDirectories = false; p.allowsMultipleSelection = true
        p.beginSheetModal(for: panel) { [weak self] r in
            guard r == .OK, let self else { return }
            self.files += p.urls.map(\.path)
            self.filesLabel.stringValue = self.files.map { ($0 as NSString).lastPathComponent }.joined(separator: ", ")
        }
    }

    /// The command Launch would type (empty for Terminal) — shown by the test hook.
    var command: String {
        if let command = labAgentCommand { return command }
        let m = kind == 3 ? NewAgentCommand.codexModes[codexMode.selected] : kind == 1 ? NewAgentCommand.opencodeModes[ocMode.selected] : pickedMode
        return NewAgentCommand.build(kind: kind, mode: m.value, agentsManager: (kind == 3 ? codexManager : manager).state == .on, branch: branch.stringValue, prompt: prompt.string, files: files, channels: channels.state == .on && channelsOk == true, claudePath: bins?.claude, opencodePath: bins?.opencode, codexPath: codexPath, codexWorktree: codexWorktree.state == .on, opencodeStandalone: opencodeStandalone, codexNoDaemon: store.codexNoDaemon)
    }

    /// The facts of `command`, from the same selections (a manager line carries no mode flag).
    var agentLaunch: AgentLaunch? {
        switch kind {
        case 0: return manager.state == .on ? AgentLaunch(kind: "claude", mode: nil, agentId: nil) : .claude(mode: pickedMode.value)
        case 1: return .opencode(mode: NewAgentCommand.opencodeModes[ocMode.selected].value)
        case 3: return .codex(mode: codexManager.state == .on ? nil : NewAgentCommand.codexModes[codexMode.selected].value)
        default: return nil
        }
    }

    func present(on window: NSWindow) {
        parent = window
        panel.contentView?.layoutSubtreeIfNeeded()
        if let hc = frameParts.root.constraints.first(where: { $0.firstAttribute == .height }) {
            let natural = 56 + frameParts.body.fittingSize.height + 32 + 61
            hc.constant = min(natural, ((window.contentView?.bounds.height ?? 732) * 0.85).rounded())
            panel.setContentSize(NSSize(width: 520, height: hc.constant))
        }
        scrim = ModalScrim(over: window, alpha: 0.38) {}   // beginSheet dims the window once more (~20 %): together they come to today's 50 %
        window.beginFittedSheet(panel)
        // toasts stay under the dialog (they used to be lifted above it and covered its tabs)
        panel.makeFirstResponder(workspace)
        workspace.currentEditor()?.selectedRange = NSRange(location: workspace.stringValue.count, length: 0)   // focused, not select-all
    }

    @objc func cancelTapped() { close() }

    func close() {
        scrim?.remove(); scrim = nil
        if let p = parent { p.endSheet(panel) } else { panel.close() }
        onClose?()
    }

    /// The message sits at the end of the form, which a small window clips: scroll it into view.
    func showError(_ message: String) {
        error.stringValue = message; error.isHidden = false
        panel.contentView?.layoutSubtreeIfNeeded()
        error.scrollToVisible(error.bounds)
    }

    func launchTapped() {
        guard !labsAgent.opening else { return }
        error.isHidden = true
        let ws = (workspace.stringValue.trimmingCharacters(in: .whitespaces) as NSString).expandingTildeInPath
        guard !launchLabAgent(orReject: ws) else { return }
        var isDir: ObjCBool = false
        guard !ws.isEmpty, FileManager.default.fileExists(atPath: ws, isDirectory: &isDir), isDir.boolValue else {
            showError("That folder doesn't exist.")
            panel.makeFirstResponder(workspace); return
        }
        if kind == 3 {
            guard checkedCodex else { return }
            guard codexPath != nil else { showError("Codex CLI was not found. Install it, then try again."); return }
        }
        if let b = bins {
            if kind == 0 && b.claude == nil { showError("Claude Code was not found on this Mac (or it is too old). Install it from claude.com/claude-code, then try again."); return }
            if kind == 1 && b.opencode == nil { showError("opencode was not found on this Mac. Install it, then try again."); return }
        }
        if kind == 1 && !binsAnswered && !store.mockMode {
            // The installed opencode's flags are not known yet: wait for the answer (async, never block), then launch with the right line.
            launch.isEnabled = false
            afterBins = { [weak self] in self?.launch.isEnabled = true; self?.launchTapped() }
            return
        }
        error.isHidden = true
        let cmd = command
        let title = name.stringValue.trimmingCharacters(in: .whitespaces)
        if kind == 3 {
            let fallback = URL(fileURLWithPath: ws).lastPathComponent
            store.openShell(cwd: ws, name: title.isEmpty ? fallback : title, typing: cmd, agent: "codex", launch: agentLaunch)
        } else if kind == 1 {
            let fallback = URL(fileURLWithPath: ws).lastPathComponent
            let b = branch.stringValue.trimmingCharacters(in: .whitespaces)
            guard !b.isEmpty else {
                store.openShell(cwd: ws, name: title.isEmpty ? fallback : title, typing: cmd, agent: "opencode", launch: agentLaunch)
                close(); return
            }
            // opencode has no worktree flag: Muya makes the worktree (same helper and .env copy as Claude's) and starts opencode inside it.
            // The shell's folder is the worktree, so a restart reopens it there.
            launch.isEnabled = false
            store.call("agents.create_worktree", ["cwd": ws, "branch": b]) { [weak self] r in
                guard let self else { return }
                switch r {
                case .success(let v):
                    guard let wt = v as? String else { self.launch.isEnabled = true; self.showError("Could not create the worktree."); return }
                    self.store.openShell(cwd: wt, name: title.isEmpty ? b : title, typing: cmd, agent: "opencode", launch: self.agentLaunch)
                    self.close()
                case .failure(let e):
                    self.launch.isEnabled = true
                    self.showError(GitFolder.worktreeMessage(describe(e), branch: b))
                }
            }
            return
        } else {
            let s = store.spawn(cwd: ws, name: title.isEmpty ? nil : title)
            if !cmd.isEmpty { store.sendText(cmd + "\n") }
            if let s, kind == 0 { store.noteAgentLaunch(s, launch: agentLaunch, command: cmd) }
        }
        close()
    }

    #if MUYA_TEST_HOOKS
    /// Test hook: sets a field the way typing would.
    func debugSet(_ field: String, _ value: String) -> Bool {
        switch field {
        case "kind":
            guard let i = ["claude", "opencode", "terminal", "codex"].firstIndex(of: value), let index = agentTabIndex(i) else { return false }
            tabs.selected = index
        case "workspace": workspace.stringValue = value
        case "name": name.stringValue = value
        case "mode": guard let i = mode.titles.firstIndex(of: value) else { return false }; mode.selected = i
        case "manager": (kind == 3 ? codexManager : manager).state = value == "on" ? .on : .off
        case "opencode-mode": guard let i = ocMode.titles.firstIndex(of: value) else { return false }; ocMode.selected = i
        case "codex-mode": guard let i = codexMode.titles.firstIndex(of: value) else { return false }; codexMode.selected = i
        case "codex-worktree": codexWorktree.state = value == "on" ? .on : .off
        case "channels": channels.state = value == "on" && channelsOk == true ? .on : .off
        case "branch": branch.stringValue = value
        case "prompt": prompt.string = value
        default: return false
        }
        kindChanged(); return true
    }

    func debugState() -> String { "branchVisible=\(!(groups["branch"]?.isHidden ?? true)) branchEnabled=\(branch.isEnabled) branchHelp=[\(branchHelper.stringValue)] error=[\(error.isHidden ? "" : error.stringValue)] ocModes=\(NewAgentCommand.opencodeModes.map(\.label).joined(separator: ",")) channelsOk=\(channelsOk.map(String.init(describing:)) ?? "nil") kind=\(kind) workspace=\(workspace.stringValue)\(labAgentDebug) command=\(command) error=\(error.isHidden ? "" : error.stringValue)" }
    #endif
}

/// Makes every arranged subview of a vertical stack span its width.
enum FieldBoxFill {
    static func fill(_ s: NSStackView) { for v in s.arrangedSubviews { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: s.widthAnchor).isActive = true } }
}
