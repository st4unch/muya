// Folder access (docs/prd-folder-access.md): the shared model, the Settings rows and the first-run card. Pure logic and the
// pass engine are Sources/Logic/FolderAccess.swift. Nothing here probes on its own: every probe starts from a click
// (Continue, Allow access, Ask again) or, for folders the user already went through, from the app becoming active while this
// card or the Settings window is visible.

import AppKit

/// Delivers one probe answer on the main thread, whichever of the listing and the deadline comes first.
final class FolderProbeOnce: @unchecked Sendable {
    private let lock = NSLock()
    private var sent = false
    private let finish: (FolderProbeResult) -> Void
    init(_ finish: @escaping (FolderProbeResult) -> Void) { self.finish = finish }
    func send(_ r: FolderProbeResult) {
        lock.lock(); let first = !sent; sent = true; lock.unlock()
        if first { DispatchQueue.main.async { self.finish(r) } }
    }
}

@MainActor
final class FolderAccessModel {
    static let shared = FolderAccessModel()
    static let changedNotification = Notification.Name("muya.folderaccess.changed")

    private(set) var store: Store?
    private(set) var record: FolderAccessRecord!
    private(set) var engine: FolderAccessEngine!
    let identity = FolderAccessIdentity(team: PeerVerify.ownTeamID ?? "", bundle: Bundle.main.bundleIdentifier ?? "")

    /// Per-row notes: "Interrupted. Try again." / the fallback sentence.
    enum Note { case interrupted, fallback }
    private(set) var notes: [FolderKind: Note] = [:]
    private(set) var running = false
    private(set) var waiting: FolderKind?
    private(set) var probeLog: [String] = []
    private(set) var runLog: [[String]] = []
    private(set) var openCalls = 0
    private(set) var lastOpenURL = ""
    /// The Folder access card or the Settings window is on screen (a re-read is allowed then).
    var cardVisible: () -> Bool = { false }
    var settingsVisible: () -> Bool = { false }
    /// Shows the "macOS may close running terminals" question; `go` runs when the user confirms.
    var presentConfirm: (_ go: @escaping () -> Void) -> Void = { _ in }
    var liveSessions: () -> Int = { 0 }
    /// Opens a URL; false when macOS cannot.
    var openURL: (String) -> Bool = { s in URL(string: s).map { NSWorkspace.shared.open($0) } ?? false }
    private var token: NSObjectProtocol?

    #if MUYA_TEST_HOOKS
    var ptydOverride: PtydAvailability?
    var liveOverride: Int?
    var simProbe: [String: String] = [:]      // "documents/ptyd" -> "granted" | "hold" | ...
    var simBundle: [String: String] = [:]
    var simRunnerOK: Bool?
    var held: [String: (FolderProbeResult) -> Void] = [:]
    var confirmPending: (() -> Void)?
    /// "documents/ptyd=skipped:<bundle id>" per answered probe.
    private(set) var resultLog: [String] = []
    #endif

    private init() {}

    func configure(store: Store) {
        guard self.store == nil else { return }
        self.store = store
        record = FolderAccessRecord(prefs: store.prefs)
        // A signing change makes macOS treat Muya as a new app: statuses from another identity read notAsked again (no probe).
        record.validate(team: identity.team, bundle: identity.bundle)
        engine = FolderAccessEngine(record: record, identity: identity, appBundleID: identity.bundle,
                                    probe: { [unowned self] f, p, done in self.probe(f, p, done) },
                                    run: { [unowned self] argv, done in self.runTccutil(argv, done) },
                                    ptyd: { [unowned self] in self.ptyd })
        engine.onProbe = { [unowned self] f, _ in waiting = f; changed() }
        liveSessions = { [unowned store] in
            #if MUYA_TEST_HOOKS
            if let o = FolderAccessModel.shared.liveOverride { return o }
            #endif
            return store.sessions.filter { $0.exited == nil }.count
        }
        token = NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.activated() }
        }
        FileTreeModel.onListFailure = { path, error in
            DispatchQueue.main.async { MainActor.assumeIsolated { FolderAccessModel.shared.noteListing(path: path, error: error) } }
        }
        changed()
    }

    var ptyd: PtydAvailability {
        #if MUYA_TEST_HOOKS
        if let o = ptydOverride { return o }
        #endif
        return store?.service.ptyd ?? .pending
    }

    var realInstall: Bool {
        #if MUYA_TEST_HOOKS
        if ProcessInfo.processInfo.environment["MUYA_TEST_FOLDER_ACCESS"] != nil { return true }
        #endif
        guard let store else { return false }
        return FolderAccess.realInstall(home: store.home)
    }

    func resetCounters() { probeLog = []; runLog = [] }

    func changed() { NotificationCenter.default.post(name: Self.changedNotification, object: self) }

    func status(_ f: FolderKind) -> FolderStored { record?.status(f) ?? .notAsked }

    // MARK: Probes

    private func probe(_ f: FolderKind, _ p: FolderProcess, _ done: @escaping (FolderProbeResult) -> Void) {
        probeLog.append("\(f.rawValue)/\(p.rawValue)"); if probeLog.count > 400 { probeLog.removeFirst(100) }
        #if MUYA_TEST_HOOKS
        let key = "\(f.rawValue)/\(p.rawValue)"
        let real = done
        let done: (FolderProbeResult) -> Void = { [unowned self] r in resultLog.append("\(key)=\(r.outcome):\(r.bundleID)"); real(r) }
        if let s = simProbe[key] {
            if s == "hold" { held[key] = done; return }
            done(FolderProbeResult(FolderOutcome.parse(s), bundleID: simBundle[key] ?? "")); return
        }
        #endif
        switch p {
        case .app: appProbe(f, done)
        case .ptyd, .muyad:
            guard let store else { done(FolderProbeResult(.interrupted)); return }
            store.call("folder_access.probe", ["folder": f.rawValue, "process": p.rawValue]) { r in
                switch r {
                case let .success(v): done(FolderProbeResult.fromRPC(value: v, error: nil))
                case let .failure(e): done(FolderProbeResult.fromRPC(value: nil, error: describe(e)))
                }
            }
        }
    }

    /// The app's own leg: lists the folder itself on a background thread (it blocks while the macOS dialog is up), with the
    /// 120 s deadline. Only a real install touches the folder: a dev stack, a test build and an e2e build answer `skipped`.
    private func appProbe(_ f: FolderKind, _ done: @escaping (FolderProbeResult) -> Void) {
        #if MUYA_TEST_HOOKS || MUYA_E2E
        done(FolderProbeResult(.skipped)); return
        #else
        guard let store, FolderAccess.realInstall(home: store.home), let home = FolderAccess.passwdHome() else { done(FolderProbeResult(.skipped)); return }
        let path = (home as NSString).appendingPathComponent(f.dirName)
        let once = FolderProbeOnce(done)
        DispatchQueue.global(qos: .userInitiated).async { once.send(FolderProbeResult(FolderAccess.classify(errno: FolderAccess.list(path)))) }
        DispatchQueue.global().asyncAfter(deadline: .now() + FolderAccess.deadline) { once.send(FolderProbeResult(.interrupted)) }
        #endif
    }

    private func runTccutil(_ argv: [String], _ done: @escaping (Bool) -> Void) {
        runLog.append(argv)
        #if MUYA_TEST_HOOKS
        done(simRunnerOK ?? false); return
        #else
        #if MUYA_E2E
        done(false); return
        #else
        guard let store, FolderAccess.realInstall(home: store.home) else { done(false); return }
        nonisolated(unsafe) let finish = done
        DispatchQueue.global(qos: .userInitiated).async {
            let ok = Tccutil.reset(argv)
            DispatchQueue.main.async { finish(ok) }
        }
        #endif
        #endif
    }

    // MARK: Actions

    var canProbe: Bool { ptyd == .speaks && !running }
    var allowEnabled: Bool { canProbe && FolderKind.allCases.contains { [.notAsked, .unknown].contains(status($0)) } }
    var askEnabled: Bool { canProbe && FolderKind.allCases.contains { status($0) == .denied } }
    var allGranted: Bool { FolderKind.allCases.allSatisfy { status($0) == .granted } }
    var fallbackShown: Bool { !notes.filter { $0.value == .fallback }.isEmpty }

    /// Continue (card): all three folders, in order.
    func continuePass() { startPass(FolderKind.allCases) }

    /// Allow access (Settings): exactly the folders nobody answered.
    func allowAccess() { startPass(FolderKind.allCases.filter { [.notAsked, .unknown].contains(status($0)) }) }

    private func startPass(_ folders: [FolderKind]) {
        guard canProbe, engine != nil, !folders.isEmpty else { return }
        for f in folders { notes[f] = nil }
        running = true; changed()
        engine.pass(folders) { [weak self] out in
            guard let self else { return }
            for (f, o) in out where o == .interrupted { notes[f] = .interrupted }
            finish()
        }
    }

    private func finish() { running = false; waiting = nil; changed() }

    /// Ask again for every denied folder: confirmation first when a session is live.
    func askAgain() {
        guard askEnabled else { return }
        let go = { [weak self] in self?.runAskAgain() }
        if liveSessions() > 0 { presentConfirm { go() } } else { go() }
    }

    private func runAskAgain() {
        guard canProbe else { return }
        let folders = FolderKind.allCases.filter { status($0) == .denied }
        for f in folders { notes[f] = nil }
        running = true; changed()
        func next(_ i: Int) {
            guard i < folders.count else { finish(); return }
            engine.askAgain(folders[i]) { [weak self] r in
                guard let self else { return }
                switch r {
                case .fallback: notes[folders[i]] = .fallback
                case .interrupted: notes[folders[i]] = .interrupted
                case .unavailable, .done: break
                }
                next(i + 1)
            }
        }
        next(0)
    }

    func openSettings() {
        openCalls += 1
        let primary = FolderAccess.settingsURL
        lastOpenURL = primary
        if !openURL(primary) { lastOpenURL = FolderAccess.settingsFallbackURL; _ = openURL(FolderAccess.settingsFallbackURL) }
    }

    /// The app became active: re-read the folders that have a completed user-started pass, only while the card or Settings is up.
    private func activated() {
        guard engine != nil, canProbe, cardVisible() || settingsVisible() else { return }
        let folders = FolderKind.allCases.filter { [.granted, .denied].contains(status($0)) && record.passed($0) }
        guard !folders.isEmpty else { return }
        running = true; changed()
        engine.pass(folders) { [weak self] _ in self?.finish() }
    }

    /// A listing of one of the folders that failed in the file tree: EPERM is macOS' own decision, recorded silently.
    func noteListing(path: String, error: Error) {
        guard let e = FolderAccess.posixCode(of: error), e == EPERM, record != nil, let home = FolderAccess.passwdHome() else { return }
        if FolderAccess.passiveDenied(path: path, errno: e, home: home, record: record, identity: identity) != nil { changed() }
    }

    /// Wording of a row's second line.
    func note(_ f: FolderKind) -> String {
        if ptyd != .speaks { return FolderAccess.unavailable }
        if waiting == f && running { return FolderAccess.waiting }
        switch notes[f] { case .interrupted?: return FolderAccess.interruptedText; case .fallback?: return FolderAccess.fallback; case nil: return "" }
    }
}

@MainActor
func folderPill(_ pill: ThemedPill, for s: FolderStored) {
    pill.text = s.label
    switch s {
    case .granted:
        pill.fg = Theme.dynamic(.successText); pill.bg = Theme.dynamic(.successBg); pill.border = Theme.dynamic(.successCardBorder); pill.dot = Theme.dynamic(.success)
    case .denied:
        pill.fg = Theme.dynamic(.warningText); pill.bg = Theme.dynamic(.warningBg); pill.border = Theme.dynamic(.warningBorder); pill.dot = Theme.dynamic(.warning)
    case .notAsked, .unknown:
        pill.fg = Theme.dynamic(.textMuted); pill.bg = Theme.dynamic(.bgControl); pill.border = Theme.dynamic(.borderControl); pill.dot = Theme.dynamic(.textMuted)
    }
    pill.setAccessibilityValue(s.label)
}

private func noteField() -> NSTextField {
    let t = ThemedText.helper("")
    t.maximumNumberOfLines = 0; t.preferredMaxLayoutWidth = 300
    t.setAccessibilityElement(true)
    return t
}

/// Settings > Privacy: the Folder access group, above the Full Disk Access rows.
@MainActor
final class FolderAccessSection: NSObject {
    private let model = FolderAccessModel.shared
    private(set) var pills: [FolderKind: ThemedPill] = [:]
    private(set) var notes: [FolderKind: NSTextField] = [:]
    let allowButton = ThemedButton("Allow access")
    let askButton = ThemedButton("Ask again")
    let openButton = ThemedButton("Open Settings")

    override init() {
        super.init()
        allowButton.onClick = { [weak self] in MainActor.assumeIsolated { self?.model.allowAccess() } }
        askButton.onClick = { [weak self] in MainActor.assumeIsolated { self?.model.askAgain() } }
        openButton.onClick = { [weak self] in MainActor.assumeIsolated { self?.model.openSettings() } }
        allowButton.setAccessibilityLabel("Ask macOS for access to the folders not asked yet")
        askButton.setAccessibilityLabel("Reset Muya's answer for a denied folder and ask macOS again")
        openButton.setAccessibilityLabel("Open Files and Folders in System Settings")
        for f in FolderKind.allCases {
            let p = ThemedPill("", fg: Theme.dynamic(.textMuted), bg: Theme.dynamic(.bgControl), border: Theme.dynamic(.borderControl), dot: Theme.dynamic(.textMuted))
            p.setAccessibilityLabel("\(f.title) folder access")
            pills[f] = p; notes[f] = noteField()
        }
        NotificationCenter.default.addObserver(self, selector: #selector(changed), name: FolderAccessModel.changedNotification, object: nil)
        changed()
    }

    @objc func changed() {
        for f in FolderKind.allCases {
            folderPill(pills[f]!, for: model.status(f))
            let n = model.note(f); notes[f]!.stringValue = n; notes[f]!.isHidden = n.isEmpty; notes[f]!.setAccessibilityValue(n)
        }
        for (b, on) in [(allowButton, model.allowEnabled), (askButton, model.askEnabled)] { b.isEnabled = on; b.alphaValue = on ? 1 : 0.45 }
        let primary = model.fallbackShown
        openButton.style = primary ? .primary : .ghost
        allowButton.style = .ghost; askButton.style = .ghost
    }

    func blocks() -> [NSView] {
        let buttons = Kit.hstack([allowButton, askButton, openButton], spacing: 8)
        var rows = [ModalLayout.settingRow(title: "Ask macOS", helper: FolderAccess.rowsHelper, control: buttons, controlBelow: true)]
        for f in FolderKind.allCases {
            // One compact row per folder: name left, status right; the note (when there is one) is the helper line under the name.
            rows.append(ModalLayout.settingRow(title: f.title, helper: nil, helperField: notes[f]!, control: pills[f]!))
        }
        return [ThemedText.label(FolderAccess.title), ModalLayout.rowsBox(rows)]
    }

    func reload() { changed() }
}

/// The first-run / once-after-update card.
final class FolderAccessCard: ModalOverlay {
    let continueButton = ThemedButton("Continue", style: .primary)
    let notNowButton = ThemedButton("Not now")
    private var pills: [FolderKind: ThemedPill] = [:]
    private var notes: [FolderKind: NSTextField] = [:]
    private var rowViews: [FolderKind: NSView] = [:]
    /// The visible note's width as a percentage of its row's width (debug state); -1 when the note is hidden.
    func noteWidthPercent(_ f: FolderKind) -> Int {
        layoutSubtreeIfNeeded()
        guard let n = notes[f], !n.isHidden, let r = rowViews[f], r.frame.width > 0 else { return -1 }
        return Int(n.frame.width / r.frame.width * 100)
    }
    var onContinue: (() -> Void)?
    var onAskAgain: (() -> Void)?
    private(set) var mode = FolderCardMode.continuePass
    /// One label per text, the other hidden (a stack view drops it from the layout): the label keeps the attributes and wrapping width it
    /// was built with. Re-assigning stringValue on a built label lost them (the last line clipped on the VM run).
    private let body = ModalOverlay.paragraph(FolderAccess.cardBody)
    private let bodyAskAgain = ModalOverlay.paragraph(FolderAccess.cardBodyAskAgain)
    var bodyText: String { (mode == .askAgain ? bodyAskAgain : body).stringValue }
    /// The visible body shows all its text: the height its text needs at the frame's width fits the frame (debug state).
    var bodyFits: Bool {
        layoutSubtreeIfNeeded()
        let l = mode == .askAgain ? bodyAskAgain : body
        guard let cell = l.cell, l.frame.width > 0 else { return false }
        return cell.cellSize(forBounds: NSRect(x: 0, y: 0, width: l.frame.width, height: 10_000)).height <= l.frame.height + 1
    }
    var onNotNow: (() -> Void)?
    var onDone: (() -> Void)?
    /// The visible texts (debug socket).
    var pillTexts: [FolderKind: String] { pills.mapValues(\.text) }
    var noteTexts: [FolderKind: String] { notes.mapValues(\.stringValue) }

    init() {
        super.init(width: 480)
        setAccessibilityLabel(FolderAccess.cardTitle)
        continueButton.onClick = { [weak self] in self?.pressedPrimary() }
        notNowButton.onClick = { [weak self] in
            guard let self else { return }
            if mode == .askAgain { onDone?() } else { onNotNow?() }   // in Ask again mode the secondary button reads Done
        }
        // The label's own height must be its text's height at the card's wrap width, whatever the font: a stack view sized it for two lines.
        for l in [body, bodyAskAgain] {
            let h = ceil(l.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: l.preferredMaxLayoutWidth, height: 10_000)).height ?? 0)
            if h > 0 { l.heightAnchor.constraint(equalToConstant: h).isActive = true }
            l.widthAnchor.constraint(equalToConstant: l.preferredMaxLayoutWidth).isActive = true
        }
        var rows: [NSView] = []
        for f in FolderKind.allCases {
            let p = ThemedPill("", fg: Theme.dynamic(.textMuted), bg: Theme.dynamic(.bgControl), border: Theme.dynamic(.borderControl), dot: Theme.dynamic(.textMuted))
            let n = noteField()
            pills[f] = p; notes[f] = n
            let title = ThemedText.title(f.title)
            let spacer = NSView(); spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
            let row = Kit.vstack([Kit.hstack([title, spacer, p], spacing: 8), n], spacing: 2)
            n.widthAnchor.constraint(equalTo: row.widthAnchor).isActive = true   // the note spans name + pill, not just the name column
            rowViews[f] = row
            rows.append(row)
        }
        let box = ThemedBox(.rows)
        let list = Kit.vstack(rows, spacing: 10)
        list.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(list)
        NSLayoutConstraint.activate([
            list.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 14), list.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -14),
            list.topAnchor.constraint(equalTo: box.topAnchor, constant: 12), list.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -12),
        ])
        for r in rows { r.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true }
        let spacer = NSView(); spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        fill([
            Self.header(icon: .settingsRail, color: .accent, title: FolderAccess.cardTitle),
            body, bodyAskAgain,
            box,
            Kit.hstack([spacer, notNowButton, continueButton], spacing: 8),
        ])
        onReturn = { [weak self] in self?.pressedPrimary() }
        onEscape = { [weak self] in self?.onNotNow?() }   // Esc closes the card even while a dialog is pending
        refresh()
        NotificationCenter.default.addObserver(self, selector: #selector(refresh), name: FolderAccessModel.changedNotification, object: nil)
    }
    required init?(coder: NSCoder) { fatalError() }

    private func pressedPrimary() {
        guard continueButton.isEnabled else { return }
        switch mode { case .done: onDone?(); case .askAgain: onAskAgain?(); case .continuePass: onContinue?() }
    }

    @MainActor @objc func refresh() {
        let m = FolderAccessModel.shared
        for f in FolderKind.allCases {
            folderPill(pills[f]!, for: m.status(f))
            let n = m.note(f); notes[f]!.stringValue = n; notes[f]!.isHidden = n.isEmpty
        }
        mode = FolderAccess.cardMode(FolderKind.allCases.map(m.status))
        body.isHidden = mode == .askAgain; bodyAskAgain.isHidden = mode != .askAgain
        switch mode {
        case .done: continueButton.title = "Done"; notNowButton.title = "Not now"
        case .askAgain: continueButton.title = "Ask again"; notNowButton.title = "Done"
        case .continuePass: continueButton.title = "Continue"; notNowButton.title = "Not now"
        }
        let on = mode == .done || m.canProbe
        continueButton.isEnabled = on; continueButton.alphaValue = on ? 1 : 0.45
    }
}
