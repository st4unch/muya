// The "Notes vault sync" sheet over Settings. Text rules and decisions (what is enabled, what is sent) live in
// NotesSyncLogic.swift so the tests cover them; every control applies at once and then reloads the truth.

import AppKit

private final class SyncPanelRoot: NSView {
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) { Theme.dynamic(.bgPanel).setFill(); bounds.fill() }
    override func viewDidChangeEffectiveAppearance() { needsDisplay = true }
}

private final class SyncPanelWindow: NSWindow {
    var onCancel: (() -> Void)?
    override func cancelOperation(_ sender: Any?) { onCancel?() }
}

/// A text the other Mac can influence: one line, cut with an ellipsis.
private func oneLine(_ f: NSTextField) -> NSTextField {
    f.lineBreakMode = .byTruncatingTail; f.maximumNumberOfLines = 1
    f.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    return f
}

/// The kit's switch, segmented and select draw no disabled look of their own, and ignore `isEnabled` on click: handlers check it too.
private func dim(_ c: NSControl, _ on: Bool, fades: Bool = true) { c.isEnabled = on; if fades { c.alphaValue = on ? 1 : 0.5 } }

/// The field with keyboard focus keeps what the operator is typing across a reload.
private func isEditing(_ f: NSTextField) -> Bool { (f.window?.firstResponder as? NSText)?.delegate === f }

private func inputBox(_ tf: NSTextField, width: CGFloat?) -> InputFrame {
    tf.font = ThemeFont.mono(12); tf.textColor = Theme.dynamic(.text); tf.isBordered = false; tf.drawsBackground = false; tf.focusRingType = .none
    tf.usesSingleLineMode = true; tf.lineBreakMode = .byTruncatingTail; tf.translatesAutoresizingMaskIntoConstraints = false
    let box = InputFrame(); box.translatesAutoresizingMaskIntoConstraints = false; box.addSubview(tf)
    var cs = [tf.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 10), tf.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -10),
              tf.centerYAnchor.constraint(equalTo: box.centerYAnchor), box.heightAnchor.constraint(equalToConstant: 32)]
    if let width { cs.append(box.widthAnchor.constraint(equalToConstant: width)) }
    NSLayoutConstraint.activate(cs)
    return box
}

/// One paired Mac. Reused across reloads so a reload never takes the focus out of its address field.
@MainActor
private final class SyncDeviceRow: NSObject, NSTextFieldDelegate {
    let view = Kit.vstack([], spacing: 8)
    private(set) var device: SyncDevice
    var onToggle: ((String, Bool) -> Void)?
    var onAddrs: ((String, String) -> Void)?
    var onReview: ((SyncDevice) -> Void)?
    /// Set by typing, cleared when the text is sent or dropped: an untouched field is never written back.
    private var dirty = false
    private let title = oneLine(ThemedText.title(""))
    private let line = oneLine(ThemedText.helper(""))
    private let addrs = NSTextField()
    private let toggle = ThemedSwitch()
    private let warning = oneLine(ThemedText.helper(""))
    private let review = ModalButton("Review…", height: 28)
    private let warningRow = Kit.hstack([], spacing: 8)

    init(_ d: SyncDevice) {
        device = d
        super.init()
        warning.textColor = Theme.dynamic(.warningText)
        review.setContentHuggingPriority(.required, for: .horizontal)
        let spacer = NSView(); spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        warningRow.setViews([warning, spacer, review], in: .leading)
        let texts = Kit.vstack([title, line], spacing: 4)
        texts.translatesAutoresizingMaskIntoConstraints = false
        texts.widthAnchor.constraint(equalToConstant: 160).isActive = true
        addrs.placeholderString = "host:port"; addrs.delegate = self
        let box = inputBox(addrs, width: nil)
        box.setContentHuggingPriority(.defaultLow, for: .horizontal)
        toggle.setContentHuggingPriority(.required, for: .horizontal)
        let top = Kit.hstack([texts, box, toggle], spacing: 10)
        view.setViews([top, warningRow], in: .leading)
        for v in [top, warningRow] { v.translatesAutoresizingMaskIntoConstraints = false; v.widthAnchor.constraint(equalTo: view.widthAnchor).isActive = true }
        toggle.onChange = { [weak self] on in
            MainActor.assumeIsolated {
                guard let self else { return }
                guard self.toggle.isEnabled else { self.toggle.isOn = self.device.inGroup; return }   // the kit flips a disabled switch too
                self.onToggle?(self.device.spkiHash, on)
            }
        }
        review.onClick = { [weak self] in MainActor.assumeIsolated { guard let self, self.review.isEnabled else { return }; self.onReview?(self.device) } }
        update(d, live: true)
    }

    func update(_ d: SyncDevice, live: Bool) {
        device = d
        title.stringValue = d.name
        line.stringValue = NotesSyncText.deviceLine(d)
        if !isEditing(addrs) { addrs.stringValue = d.addrs.joined(separator: ", ") }
        if !live { dirty = false }
        toggle.isOn = d.inGroup
        toggle.setAccessibilityLabel("Sync with \(d.name)"); addrs.setSpokenLabel("Addresses of \(d.name)")
        review.setAccessibilityLabel("Review deletions from \(d.name)")
        warning.stringValue = NotesSyncText.pendingLine(d) ?? ""
        warningRow.isHidden = d.needsDeleteConfirm == nil
        dim(toggle, live); dim(addrs, live); dim(review, live, fades: false)
    }

    var snapshot: String {
        let n = device.needsDeleteConfirm.map(String.init) ?? "none"
        return "device \(device.spkiHash.prefix(8)): name=\(device.name); line=\(line.stringValue); sync=\(toggle.isOn ? "on" : "off"); addrs=\(addrs.stringValue); pending=\(n); pending_line=\(warningRow.isHidden ? "" : warning.stringValue)"
    }

    func discardEdit() { dirty = false }

    func controlTextDidChange(_ obj: Notification) { dirty = true }

    func controlTextDidEndEditing(_ obj: Notification) {
        if dirty, addrs.isEnabled { dirty = false; onAddrs?(device.spkiHash, addrs.stringValue); return }
        dirty = false
        addrs.stringValue = device.addrs.joined(separator: ", ")
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
        if sel == #selector(NSResponder.insertNewline(_:)) { control.window?.makeFirstResponder(nil); return true }
        return false
    }

#if MUYA_TEST_HOOKS
    // Debug hooks: the same entry points a real edit or click reaches, guards included.
    func debugType(_ text: String) { addrs.stringValue = text; controlTextDidChange(Notification(name: NSControl.textDidChangeNotification)); controlTextDidEndEditing(Notification(name: NSControl.textDidEndEditingNotification)) }
    func debugToggle(_ on: Bool) { toggle.isOn = on; toggle.onChange?(on) }
    func debugReview() { review.onClick?() }
#endif
}

@MainActor
final class NotesSyncPanel: NSObject, NSTextFieldDelegate {
    let window: NSWindow
    private let service: NotesSyncService
    private weak var parent: NSWindow?
    var onClosed: (() -> Void)?

    private var status: SyncStatus?
    /// What the controls show while the daemon cannot be reached (dimmed), and where a refused click snaps back to.
    private var lastKnown: SyncStatus?
    private var nameDirty = false
    private var closed = false
    private var coalesce: DispatchWorkItem?
    private lazy var queue = SyncWriteQueue(current: { [weak self] in self?.status }, reload: { [weak self] done in
        guard let self else { done(false); return }
        self.reload(done)
    }, result: { [weak self] in self?.written($0) })
    private enum Footer { case none, statusFailure, changeFailure }
    private var footerKind = Footer.none

    private let enabledSwitch = ThemedSwitch()
    private let enabledHelper = ThemedText.helper("")
    private let networkSeg = ThemedSegmented(options: ["Any network", "Local network only"], selected: -1)
    private let networkHelper = ThemedText.helper("")
    private let lanSwitch = ThemedSwitch()
    private let lanHelper = ThemedText.helper("")
    private let modeSelect = ThemedSelect(SyncMode.choices.map(\.title))
    private var modeList = SyncMode.choices
    private let nameField = NSTextField()
    private let addrsLabel = NSTextField(labelWithString: "")
    private let copyButton = ModalButton("Copy", height: 28)
    private let devicesHolder = NSView()
    private var deviceRows: [SyncDeviceRow] = []
    private var rowsByHash: [String: SyncDeviceRow] = [:]
    private var renderedHashes: [String]?
    private let conflictsBox: NSView
    private let conflictsHelper = ThemedText.helper("")
    private let showConflicts = ModalButton("Show", height: 28)
    private let errorLabel = ThemedText.helper("")
    private let syncNowButton = ThemedButton("Sync now", style: .primary)
    private let mainArea = NSView()
    private let listArea = NSView()
    private let listStack = NSStackView()

    init(rpc: SSHRpc, parent: NSWindow) {
        service = NotesSyncService(rpc: rpc)
        self.parent = parent
        let w = SyncPanelWindow(contentRect: NSRect(x: 0, y: 0, width: 620, height: 680), styleMask: [.titled], backing: .buffered, defer: false)
        window = w
        conflictsBox = NSView()
        super.init()
        w.onCancel = { [weak self] in self?.close() }
        w.isReleasedWhenClosed = false
        w.setAccessibilityLabel("Notes vault sync")
        build()
    }

    // MARK: Layout

    private func build() {
        enabledSwitch.setAccessibilityLabel("Sync notes vault")
        enabledSwitch.onChange = { [weak self] on in MainActor.assumeIsolated { self?.enabledTapped(on) } }
        networkSeg.setAccessibilityLabel("Network")
        networkSeg.onChange = { [weak self] i in MainActor.assumeIsolated { self?.networkTapped(i) } }
        lanSwitch.setAccessibilityLabel("Find devices on this network")
        lanSwitch.onChange = { [weak self] on in MainActor.assumeIsolated { self?.lanTapped(on) } }
        modeSelect.setAccessibilityLabel("Mode")
        modeSelect.onChange = { [weak self] i in MainActor.assumeIsolated { self?.modeTapped(i) } }
        nameField.delegate = self; nameField.setSpokenLabel("This Mac's name")
        let nameBox = inputBox(nameField, width: 200)
        nameField.font = ThemeFont.sans(13)   // a name, not an address
        addrsLabel.font = ThemeFont.mono(12); addrsLabel.textColor = Theme.dynamic(.text)
        addrsLabel.lineBreakMode = .byTruncatingMiddle; addrsLabel.maximumNumberOfLines = 3
        addrsLabel.preferredMaxLayoutWidth = 360
        copyButton.setAccessibilityLabel("Copy this Mac's addresses")
        copyButton.onClick = { [weak self] in MainActor.assumeIsolated { self?.copyAddrs() } }

        // A wrapping helper has no width of its own inside the row's text column: without this it wraps at the title's width.
        for h in [enabledHelper, networkHelper, lanHelper, conflictsHelper] { h.maximumNumberOfLines = 0; h.widthAnchor.constraint(equalToConstant: 360).isActive = true }

        let main = ModalLayout.rowsBox([
            ModalLayout.settingRow(title: "Sync notes vault", helper: nil, helperField: enabledHelper, control: enabledSwitch),
            ModalLayout.settingRow(title: "Network", helper: nil, helperField: networkHelper, control: networkSeg, controlBelow: true),
            ModalLayout.settingRow(title: "Find devices on this network", helper: nil, helperField: lanHelper, control: lanSwitch),
            ModalLayout.settingRow(title: "Mode", helper: "A full rescan also runs on connect and every 30 minutes.", control: modeSelect),
            ModalLayout.settingRow(title: "This Mac's name", helper: "Shown on your other Macs.", control: nameBox),
            addressesRow(),
        ])

        devicesHolder.translatesAutoresizingMaskIntoConstraints = false
        showConflicts.onClick = { [weak self] in MainActor.assumeIsolated { self?.openList() } }
        showConflicts.setAccessibilityLabel("Show the files kept as copies")
        let cbox = ModalLayout.rowsBox([ModalLayout.settingRow(title: "Conflicts", helper: nil, helperField: conflictsHelper, control: showConflicts)])
        conflictsBox.translatesAutoresizingMaskIntoConstraints = false; conflictsBox.addSubview(cbox)
        NSLayoutConstraint.activate([cbox.topAnchor.constraint(equalTo: conflictsBox.topAnchor), cbox.bottomAnchor.constraint(equalTo: conflictsBox.bottomAnchor),
                                     cbox.leadingAnchor.constraint(equalTo: conflictsBox.leadingAnchor), cbox.trailingAnchor.constraint(equalTo: conflictsBox.trailingAnchor)])

        let title = ThemedText.title("Notes vault sync"); title.font = ThemeFont.sans(15, .semibold)
        let col = Kit.vstack([title, main, ThemedText.label("Devices"), devicesHolder, conflictsBox], spacing: 10)
        col.setCustomSpacing(14, after: title); col.setCustomSpacing(18, after: main)
        col.translatesAutoresizingMaskIntoConstraints = false
        for v in col.arrangedSubviews where v !== title { v.widthAnchor.constraint(equalTo: col.widthAnchor).isActive = true }
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false
        doc.addSubview(col)
        NSLayoutConstraint.activate([col.topAnchor.constraint(equalTo: doc.topAnchor, constant: 20), col.bottomAnchor.constraint(equalTo: doc.bottomAnchor, constant: -16),
                                     col.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: 22), col.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -22)])
        let scroll = Kit.scroll(doc, label: "Notes vault sync settings")
        scroll.translatesAutoresizingMaskIntoConstraints = false
        mainArea.translatesAutoresizingMaskIntoConstraints = false; mainArea.addSubview(scroll)
        NSLayoutConstraint.activate([scroll.topAnchor.constraint(equalTo: mainArea.topAnchor), scroll.bottomAnchor.constraint(equalTo: mainArea.bottomAnchor),
                                     scroll.leadingAnchor.constraint(equalTo: mainArea.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: mainArea.trailingAnchor),
                                     doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
                                     doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor)])

        buildList()

        errorLabel.textColor = Theme.dynamic(.dangerText); errorLabel.isHidden = true
        errorLabel.maximumNumberOfLines = 3; errorLabel.preferredMaxLayoutWidth = 360
        errorLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        syncNowButton.onClick = { [weak self] in MainActor.assumeIsolated { self?.syncNowTapped() } }
        let done = ThemedButton("Done"); done.onClick = { [weak self] in MainActor.assumeIsolated { self?.doneTapped() } }
        let spacer = NSView(); spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        errorLabel.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let footer = Kit.hstack([errorLabel, spacer, syncNowButton, done], spacing: 8)
        footer.translatesAutoresizingMaskIntoConstraints = false

        let root = SyncPanelRoot(frame: NSRect(x: 0, y: 0, width: 620, height: 680))
        for v in [mainArea, listArea, footer] { root.addSubview(v) }
        NSLayoutConstraint.activate([
            root.widthAnchor.constraint(equalToConstant: 620), root.heightAnchor.constraint(equalToConstant: 680),
            footer.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 22), footer.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -22),
            footer.bottomAnchor.constraint(equalTo: root.bottomAnchor, constant: -16),
            mainArea.topAnchor.constraint(equalTo: root.topAnchor), mainArea.leadingAnchor.constraint(equalTo: root.leadingAnchor), mainArea.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            mainArea.bottomAnchor.constraint(equalTo: footer.topAnchor, constant: -12),
            listArea.topAnchor.constraint(equalTo: mainArea.topAnchor), listArea.bottomAnchor.constraint(equalTo: mainArea.bottomAnchor),
            listArea.leadingAnchor.constraint(equalTo: mainArea.leadingAnchor), listArea.trailingAnchor.constraint(equalTo: mainArea.trailingAnchor),
        ])
        listArea.isHidden = true
        window.contentView = root
    }

    private func addressesRow() -> NSView {
        let t = ThemedText.title("This Mac's addresses")
        let h = ThemedText.helper("Type one of these on the other Mac when discovery is off.")
        h.maximumNumberOfLines = 0; h.preferredMaxLayoutWidth = 360
        let col = Kit.vstack([t, addrsLabel, h], spacing: 4)
        col.setContentHuggingPriority(.defaultLow, for: .horizontal)
        copyButton.setContentHuggingPriority(.required, for: .horizontal)
        let r = Kit.hstack([col, copyButton], spacing: 16, alignment: .top)
        r.distribution = .fill
        return r
    }

    private func buildList() {
        listArea.translatesAutoresizingMaskIntoConstraints = false
        let title = ThemedText.title("Files kept as copies"); title.font = ThemeFont.sans(15, .semibold)
        let back = ThemedButton("Back"); back.onClick = { [weak self] in MainActor.assumeIsolated { self?.closeList() } }
        let spacer = NSView(); spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let header = Kit.hstack([title, spacer, back], spacing: 8)
        let note = ThemedText.helper("Both versions were kept in the vault. Nothing is opened or changed from here.")
        listStack.orientation = .vertical; listStack.alignment = .leading; listStack.spacing = 6
        let doc = ModalDocView(); doc.translatesAutoresizingMaskIntoConstraints = false; listStack.translatesAutoresizingMaskIntoConstraints = false
        doc.addSubview(listStack)
        NSLayoutConstraint.activate([listStack.topAnchor.constraint(equalTo: doc.topAnchor, constant: 8), listStack.bottomAnchor.constraint(equalTo: doc.bottomAnchor, constant: -8),
                                     listStack.leadingAnchor.constraint(equalTo: doc.leadingAnchor, constant: 12), listStack.trailingAnchor.constraint(equalTo: doc.trailingAnchor, constant: -12)])
        let scroll = Kit.scroll(doc, label: "Files kept as copies")
        scroll.translatesAutoresizingMaskIntoConstraints = false
        let frame = InputFrame(); frame.translatesAutoresizingMaskIntoConstraints = false; frame.addSubview(scroll)
        for v in [header, note, frame] as [NSView] { v.translatesAutoresizingMaskIntoConstraints = false; listArea.addSubview(v) }
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: listArea.topAnchor, constant: 20),
            header.leadingAnchor.constraint(equalTo: listArea.leadingAnchor, constant: 22), header.trailingAnchor.constraint(equalTo: listArea.trailingAnchor, constant: -22),
            note.topAnchor.constraint(equalTo: header.bottomAnchor, constant: 6), note.leadingAnchor.constraint(equalTo: header.leadingAnchor), note.trailingAnchor.constraint(equalTo: header.trailingAnchor),
            frame.topAnchor.constraint(equalTo: note.bottomAnchor, constant: 12), frame.bottomAnchor.constraint(equalTo: listArea.bottomAnchor, constant: -4),
            frame.leadingAnchor.constraint(equalTo: header.leadingAnchor), frame.trailingAnchor.constraint(equalTo: header.trailingAnchor),
            scroll.topAnchor.constraint(equalTo: frame.topAnchor, constant: 1), scroll.bottomAnchor.constraint(equalTo: frame.bottomAnchor, constant: -1),
            scroll.leadingAnchor.constraint(equalTo: frame.leadingAnchor, constant: 1), scroll.trailingAnchor.constraint(equalTo: frame.trailingAnchor, constant: -1),
            doc.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor), doc.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            doc.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
        ])
    }

    // MARK: Open / close / reload

    func show() {
        closed = false
        NotificationCenter.default.addObserver(self, selector: #selector(daemonEvent(_:)), name: Store.eventNotification, object: nil)
        reload()
        parent?.beginFittedSheet(window)
        window.makeFirstResponder(nil)   // the sheet would focus the name field, and a focused field is never refreshed
    }

    /// Esc and the window's own close: a half-typed text is dropped. Done goes through `doneTapped`.
    func close() {
        guard !closed, let parent else { return }
        closed = true
        nameDirty = false; deviceRows.forEach { $0.discardEdit() }
        window.makeFirstResponder(nil)
        NotificationCenter.default.removeObserver(self, name: Store.eventNotification, object: nil)
        coalesce?.cancel(); coalesce = nil
        parent.endSheet(window); window.orderOut(nil)
        onClosed?()
    }

    /// Done applies what is typed, waits for the queued writes, then closes.
    private func doneTapped() {
        window.makeFirstResponder(nil)
        queue.whenIdle { [weak self] in self?.close() }
    }

    @objc private func daemonEvent(_ n: Notification) {
        guard (n.userInfo?["name"] as? String) == "notes-sync-changed" else { return }
        coalesce?.cancel()
        let w = DispatchWorkItem { [weak self] in MainActor.assumeIsolated { self?.reload() } }
        coalesce = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2, execute: w)
    }

    func reload(_ done: (@MainActor (Bool) -> Void)? = nil) {
        service.status { [weak self] r in
            guard let self else { done?(false); return }
            switch r {
            case let .success(s):
                self.status = s; self.lastKnown = s
                if self.footerKind == .statusFailure { self.setFooter(nil, .none) }
            case let .failure(e):
                self.status = nil
                self.setFooter(e.message, .statusFailure)
            }
            self.render()
            done?(self.status != nil)
        }
    }

    /// A write's result: the daemon's sentence stays until the next write succeeds.
    private func written(_ failure: RpcFailure?) {
        if let failure { setFooter(failure.message, .changeFailure) } else if footerKind == .changeFailure { setFooter(nil, .none) }
    }

    private func setFooter(_ text: String?, _ kind: Footer) {
        footerKind = kind
        let shown = NotesSyncText.clean(text ?? "", max: 200)
        errorLabel.stringValue = shown; errorLabel.isHidden = shown.isEmpty
    }

    private func nowMs() -> Int { Int(Date().timeIntervalSince1970 * 1000) }

    private func render() {
        let live = status != nil
        let shown = status ?? lastKnown
        enabledSwitch.isOn = shown?.enabled ?? false
        networkSeg.selected = shown?.network == .any ? 0 : shown?.network == .local ? 1 : -1
        lanSwitch.isOn = shown?.lanDiscovery ?? false
        if let s = shown {
            enabledHelper.stringValue = NotesSyncText.enabledHelper(s, nowMs: nowMs())
            networkHelper.stringValue = NotesSyncText.networkHelper(s.network)
            lanHelper.stringValue = NotesSyncText.lanHelper(s)
            modeList = NotesSyncText.modeChoices(s.mode)
            modeSelect.titles = modeList.map(\.title)
            modeSelect.selected = modeList.firstIndex(of: s.mode) ?? 0
            if !isEditing(nameField) { nameField.stringValue = s.deviceLabel }
            addrsLabel.stringValue = s.localAddrs.isEmpty ? "No address yet" : s.localAddrs.joined(separator: ", ")
            addrsLabel.textColor = Theme.dynamic(s.localAddrs.isEmpty ? .textFaint : .text)
        } else {
            modeSelect.selected = 0
        }
        if let s = status {
            renderDevices(s.devices)
            conflictsHelper.stringValue = NotesSyncText.conflictsLine(s.conflicts.count)
            conflictsBox.isHidden = s.conflicts.isEmpty
            fillList(s.conflicts)
        }
        let s = status
        dim(enabledSwitch, live && s.map(NotesSyncText.canToggleEnabled) == true)
        dim(networkSeg, live)
        dim(lanSwitch, live && s.map(NotesSyncText.lanDiscoveryEditable) == true)
        dim(modeSelect, live); dim(nameField, live)
        dim(copyButton, live && !(s?.localAddrs.isEmpty ?? true), fades: false)
        dim(showConflicts, live, fades: false); dim(syncNowButton, live)
        if !live { deviceRows.forEach { $0.update($0.device, live: false) } }
        if !live { closeList() }
    }

    private func renderDevices(_ devices: [SyncDevice]) {
        let live = status != nil
        var next: [String: SyncDeviceRow] = [:]
        deviceRows = devices.map { d in
            let row = rowsByHash[d.spkiHash] ?? makeRow(d)
            row.update(d, live: live)
            next[d.spkiHash] = row
            return row
        }
        rowsByHash = next
        let hashes = devices.map(\.spkiHash)
        guard hashes != renderedHashes else { return }
        renderedHashes = hashes
        devicesHolder.subviews.forEach { $0.removeFromSuperview() }
        let rows: [NSView] = devices.isEmpty
            ? [ThemedText.helper("No paired Macs. Pair one first, then switch it on here and on the other Mac.")]
            : deviceRows.map(\.view)
        let box = ModalLayout.rowsBox(rows)
        devicesHolder.addSubview(box)
        NSLayoutConstraint.activate([box.topAnchor.constraint(equalTo: devicesHolder.topAnchor), box.bottomAnchor.constraint(equalTo: devicesHolder.bottomAnchor),
                                     box.leadingAnchor.constraint(equalTo: devicesHolder.leadingAnchor), box.trailingAnchor.constraint(equalTo: devicesHolder.trailingAnchor)])
    }

    private func makeRow(_ d: SyncDevice) -> SyncDeviceRow {
        let row = SyncDeviceRow(d)
        row.onToggle = { [weak self] hash, on in self?.deviceToggled(hash, on) }
        row.onAddrs = { [weak self] hash, text in self?.deviceAddrs(hash, text) }
        row.onReview = { [weak self] d in self?.review(d) }
        return row
    }

    private func fillList(_ paths: [String]) {
        listStack.arrangedSubviews.forEach { listStack.removeArrangedSubview($0); $0.removeFromSuperview() }
        for p in NotesSyncText.conflictPaths(paths) {
            let l = NSTextField(labelWithString: p)
            l.font = ThemeFont.mono(12); l.textColor = Theme.dynamic(.text)
            listStack.addArrangedSubview(oneLine(l))
        }
        if paths.count > 200 {
            let more = NSTextField(labelWithString: "and \(paths.count - 200) more")
            more.font = ThemeFont.sans(12); more.textColor = Theme.dynamic(.textFaint)
            listStack.addArrangedSubview(more)
        }
    }

    private func openList() { guard status != nil, showConflicts.isEnabled else { return }; mainArea.isHidden = true; listArea.isHidden = false }
    private func closeList() { mainArea.isHidden = false; listArea.isHidden = true }

    // MARK: Changes (one write at a time through the queue; each reloads the truth when it is done)

    /// `allowed` is asked again when the write runs: an earlier queued write may have made the control invalid.
    private func change(_ change: [String: Any], from control: NSControl, allowed: @escaping (SyncStatus) -> Bool = { _ in true }) {
        guard control.isEnabled, status != nil else { render(); return }
        queue.enqueue { [weak self] current, done in
            guard let self else { return false }
            guard allowed(current) else { self.render(); return false }
            self.service.setConfig(change, done); return true
        }
    }

    private func enabledTapped(_ on: Bool) { change(["enabled": on], from: enabledSwitch, allowed: NotesSyncText.canToggleEnabled) }
    private func lanTapped(_ on: Bool) { change(["lan_discovery": on], from: lanSwitch, allowed: NotesSyncText.lanDiscoveryEditable) }
    private func networkTapped(_ i: Int) { change(NotesSyncText.networkChange(i == 0 ? .any : .local), from: networkSeg) }

    private func modeTapped(_ i: Int) {
        guard modeList.indices.contains(i), modeList[i] != status?.mode else { render(); return }
        change(["mode": modeList[i].json], from: modeSelect)
    }

    private func nameEnded() {
        let typed = nameField.stringValue, wasDirty = nameDirty
        nameDirty = false
        guard wasDirty, nameField.isEnabled, status != nil else { nameField.stringValue = (status ?? lastKnown)?.deviceLabel ?? ""; return }
        queue.enqueue { [weak self] current, done in
            guard let self, typed != current.deviceLabel else { return false }
            self.service.setConfig(["device_label": typed], done); return true
        }
    }

    private func deviceToggled(_ hash: String, _ on: Bool) {
        guard status != nil else { render(); return }
        queue.enqueue { [weak self] current, done in
            guard let self, current.devices.contains(where: { $0.spkiHash == hash }) else { return false }
            self.service.setDevice(spkiHash: hash, sync: on, addrs: nil, done); return true
        }
    }

    private func deviceAddrs(_ hash: String, _ field: String) {
        guard status != nil else { render(); return }
        queue.enqueue { [weak self] current, done in
            guard let self, let d = current.devices.first(where: { $0.spkiHash == hash }), let c = NotesSyncText.addrCommit(device: d, field: field) else { return false }
            self.service.setDevice(spkiHash: hash, sync: c.sync, addrs: c.addrs, done); return true
        }
    }

    func review(_ d: SyncDevice) {
        guard status != nil, let c = NotesSyncText.deleteConfirm(d), let n = d.needsDeleteConfirm, let button = NotesSyncText.deleteConfirmButton(d) else { return }
        Dialogs.shared.confirm(over: window, title: c.title, message: c.message, confirmTitle: button, danger: true) { [weak self] in
            MainActor.assumeIsolated {
                self?.queue.enqueue { [weak self] _, done in
                    guard let self else { return false }
                    self.service.confirmDeletes(spkiHash: d.spkiHash, count: n, done); return true
                }
            }
        }
    }

    private func syncNowTapped() {
        guard syncNowButton.isEnabled, status != nil else { return }
        queue.enqueue { [weak self] _, done in
            guard let self else { return false }
            self.service.syncNow(done); return true
        }
    }

    private func copyAddrs() {
        guard copyButton.isEnabled, let a = status?.localAddrs, !a.isEmpty else { return }
        NSPasteboard.general.clearContents(); NSPasteboard.general.setString(a.joined(separator: ", "), forType: .string)
        copyButton.title = "Copied"
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in MainActor.assumeIsolated { self?.copyButton.title = "Copy" } }
    }

    func controlTextDidChange(_ obj: Notification) { nameDirty = true }
    func controlTextDidEndEditing(_ obj: Notification) { nameEnded() }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
        if sel == #selector(NSResponder.insertNewline(_:)) { window.makeFirstResponder(nil); return true }
        if sel == #selector(NSResponder.cancelOperation(_:)) { close(); return true }
        return false
    }

    // MARK: Snapshot (debug command, tests)

    var snapshot: String {
        func yn(_ b: Bool) -> String { b ? "yes" : "no" }
        var out = [
            "enabled: \(enabledSwitch.isOn ? "on" : "off")",
            "enabled_editable: \(yn(enabledSwitch.isEnabled))",
            "status: \(enabledHelper.stringValue)",
            "network: \(networkSeg.selected == 0 ? "Any" : networkSeg.selected == 1 ? "Local" : "none")",
            "network_editable: \(yn(networkSeg.isEnabled))",
            "network_helper: \(networkHelper.stringValue)",
            "lan_discovery: \(lanSwitch.isOn ? "on" : "off")",
            "lan_editable: \(yn(lanSwitch.isEnabled))",
            "lan_helper: \(lanHelper.stringValue)",
            "mode: \(modeSelect.titleOfSelectedItem ?? "")",
            "mode_options: \(modeSelect.titles.joined(separator: " | "))",
            "device_label: \(nameField.stringValue)",
            "addresses: \(addrsLabel.stringValue)",
            "conflicts: \(status?.conflicts.count ?? 0)",
            "conflicts_row: \(yn(!conflictsBox.isHidden))",
            "conflicts_text: \(conflictsHelper.stringValue)",
            "conflict_list: \(listArea.isHidden ? "closed" : "open")",
            "footer: \(errorLabel.isHidden ? "" : errorLabel.stringValue)",
            "sync_now_enabled: \(yn(syncNowButton.isEnabled))",
            "devices: \(deviceRows.count)",
        ]
        out += deviceRows.map(\.snapshot)
        out += listStack.arrangedSubviews.compactMap { ($0 as? NSTextField)?.stringValue }.map { "conflict_path: \($0)" }
        return out.joined(separator: "\n")
    }
}

#if MUYA_TEST_HOOKS
// Debug hooks (DebugNotesSync.swift): each drives the handler a real click or edit reaches, guards included.
extension NotesSyncPanel {
    func debugSet(_ key: String, _ value: String) -> String {
        let on = value == "on"
        switch key {
        case "enabled": enabledSwitch.isOn = on; enabledSwitch.onChange?(on)
        case "lan_discovery": lanSwitch.isOn = on; lanSwitch.onChange?(on)
        case "network":
            guard let i = ["any": 0, "local": 1][value.lowercased()] else { return "error: network is any or local" }
            networkSeg.selected = i; networkSeg.onChange?(i)
        case "mode":
            let m: SyncMode? = value == "realtime" ? .realtime : value == "manual" ? .manual : Int(value).map { .interval($0) }
            guard let m, let i = modeList.firstIndex(of: m) else { return "error: mode is realtime, manual or a minute count from the list" }
            modeSelect.selected = i; modeSelect.onChange?(i)
        case "device_label": nameField.stringValue = value; nameDirty = true; nameEnded()
        default: return "error: key is enabled, network, lan_discovery, mode or device_label"
        }
        return "ok"
    }

    func debugDevice(_ hash: String, _ what: String, _ value: String) -> String {
        guard let row = deviceRows.first(where: { $0.device.spkiHash.hasPrefix(hash) }) else { return "error: no such device" }
        switch what {
        case "sync": row.debugToggle(value == "on")
        case "addrs": row.debugType(value)
        case "review": row.debugReview()
        default: return "error: device command is sync, addrs or review"
        }
        return "ok"
    }

    func debugSyncNow() { syncNowButton.onClick?() }
    func debugConflicts() { showConflicts.onClick?() }
    func debugDone() { doneTapped() }
}
#endif
