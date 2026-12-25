// Crews on the Agents page (docs/prd-agent-crews.md): one row per crew, one card per run with its todo, and the windows that start a run or have
// a crew written from a description.

import AppKit

final class CrewRow: NSView {
    let crew: Crew
    let start = ModalButton("Start"), change = ModalButton("Change"), delete = ModalButton("Delete")

    init(_ c: Crew, onStart: @escaping () -> Void, onChange: @escaping () -> Void, onDelete: @escaping () -> Void) {
        crew = c
        super.init(frame: .zero)
        start.onClick = onStart; change.onClick = onChange; delete.onClick = onDelete; delete.isHidden = c.builtIn
        for (b, word) in [(start, "Start"), (change, "Change"), (delete, "Delete")] {
            b.setAccessibilityLabel("\(word) \(c.name)")
            b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal)
        }
        if c.builtIn { change.toolTip = "Makes a new crew from this one." }
        let line = BackgroundAskParts.text(c.line, ThemeFont.sans(12), .textFaint)
        let texts = BackgroundAskParts.fill([ThemedText.title(c.name), BackgroundAskParts.text(c.description), line], spacing: 3)
        texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let row = Kit.hstack([texts, delete, change, start], spacing: 8); row.distribution = .fill
        Kit.pin(row, in: self)
    }
    required init?(coder: NSCoder) { fatalError() }
}

final class CrewRunCard: NSView, NSTextFieldDelegate {
    private(set) var run: CrewRun
    private let center: BackgroundCenter
    private let name = ThemedText.title(""), progress = BackgroundAskParts.text(""), place = NSTextField(labelWithString: "")
    private let pill = ThemedPill("", fg: .clear), goal = ThemedText.plainHelper(""), note = BackgroundAskParts.text("", ThemeFont.sans(12), .warningText)
    private let error = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    private let todo = NSStackView(), composer = NSStackView()
    let field = Kit.field("", label: "Answer")
    let send = ModalButton("Answer", style: .primary, height: 32), stop = ModalButton("Stop"), remove = ModalButton("Remove"), fold = ModalButton("Details")
    private var unfolded = false
    /// The item the text in the field is for; empty = nothing is written yet.
    private var answering = ""
    private var ask: (item: String, hint: String, button: String)? { run.ask(keeping: answering) }
    var lines: [String] { run.items.map { "\($0.mark) \($0.title)|\($0.who)|\($0.detail)" } }
    var placeText: String { place.stringValue }
    var noteText: String { note.isHidden ? "" : note.stringValue }
    var errorText: String { error.isHidden ? "" : error.stringValue }

    init(_ r: CrewRun, center: BackgroundCenter) {
        run = r; self.center = center
        super.init(frame: .zero)
        place.font = ThemeFont.mono(11); place.textColor = Theme.dynamic(.textFaint); place.lineBreakMode = .byTruncatingMiddle
        progress.maximumNumberOfLines = 1; name.lineBreakMode = .byTruncatingTail
        for l in [place, name] { l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal) }
        goal.isSelectable = true; goal.textColor = Theme.dynamic(.text)
        todo.orientation = .vertical; todo.spacing = 6; todo.alignment = .leading
        field.delegate = self; field.target = self; field.action = #selector(submit)
        send.onClick = { [weak self] in self?.submit() }
        stop.onClick = { [weak self] in self?.act("crew.stop") }; remove.onClick = { [weak self] in self?.act("crew.remove") }
        fold.onClick = { [weak self] in self?.unfolded.toggle(); self?.show() }
        stop.toolTip = "Ends the run and closes its agents. What they changed stays."; remove.toolTip = "Takes the run off this list."
        let head = Kit.hstack([name, pill, progress, BackgroundAskParts.spacer(), fold, stop, remove], spacing: 8)
        for v in [pill, progress, fold, stop, remove] as [NSView] { v.setContentCompressionResistancePriority(.required, for: .horizontal); v.setContentHuggingPriority(.required, for: .horizontal) }
        composer.orientation = .horizontal; composer.spacing = 8; composer.distribution = .fill
        composer.addArrangedSubview(FieldBox(field)); composer.addArrangedSubview(send)
        send.setContentHuggingPriority(.required, for: .horizontal)
        let col = BackgroundAskParts.fill([head, place, goal, todo, note, error, composer], spacing: 8)
        col.setCustomSpacing(3, after: head)
        let box = ThemedBox(.card)
        Kit.pin(col, in: box, insets: NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14))
        Kit.pin(box, in: self)
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel("Run of the crew \(r.crew)")
        report(nil); show()
    }
    required init?(coder: NSCoder) { fatalError() }

    func update(_ r: CrewRun) {
        guard r != run else { return showPlace() }
        run = r
        // The question was answered elsewhere: this text is not for the next one.
        if !answering.isEmpty, ask?.item != answering { field.stringValue = ""; answering = "" }
        show()
    }
    private func showPlace() {
        place.stringValue = "\(run.startedBy)  ·  \(run.cwd)  ·  \(ScheduleFormat.relTime(ms: run.endedMs > 0 ? run.endedMs : run.createdMs, now: Date()))" + run.keysText + (run.spent.map { "  ·  \($0)" } ?? "")
        place.toolTip = place.stringValue
    }

    private func show() {
        name.stringValue = run.crew; progress.stringValue = run.progress
        BackgroundAgentCard.paint(pill, run.stateLabel, run.state == .done ? .good : run.state == .needsYou ? .bad : run.state == .stopped ? .quiet : .busy)
        showPlace()
        Self.clip(goal, run.goal, lines: unfolded ? 0 : 2)
        todo.arrangedSubviews.forEach { todo.removeArrangedSubview($0); $0.removeFromSuperview() }
        for i in run.items {
            let v = line(i); v.translatesAutoresizingMaskIntoConstraints = false
            todo.addArrangedSubview(v); v.widthAnchor.constraint(equalTo: todo.widthAnchor).isActive = true
        }
        note.stringValue = run.note; note.isHidden = run.note.isEmpty
        stop.isHidden = !run.canStop; remove.isHidden = run.isActive
        fold.title = unfolded ? "Fold" : "Details"; fold.setAccessibilityLabel(unfolded ? "Fold the run of \(run.crew)" : "Show all of the run of \(run.crew)")
        composer.isHidden = ask == nil
        if let a = ask {
            field.placeholderAttributedString = NSAttributedString(string: a.hint, attributes: [.font: ThemeFont.sans(13), .foregroundColor: Theme.dynamic(.textFaint)])
            send.title = a.button
        }
        send.isEnabled = !sending && run.canSend(field.stringValue, keeping: answering)
    }

    private static func clip(_ t: NSTextField, _ s: String, lines: Int) {
        t.stringValue = lines == 0 ? s : s.split(separator: "\n", omittingEmptySubsequences: true).joined(separator: " ")
        t.maximumNumberOfLines = lines; t.lineBreakMode = lines == 1 ? .byTruncatingTail : .byWordWrapping; t.cell?.truncatesLastVisibleLine = lines != 0
        t.toolTip = lines == 0 ? nil : s
        t.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); t.invalidateIntrinsicContentSize()
    }

    private func line(_ i: CrewItem) -> NSView {
        let token: Theme.Token = switch i.state { case .open: .textFaint; case .working: .warningText; case .done: .successText; case .failed, .blocked: .dangerText }
        let mark = NSTextField(labelWithString: i.mark); mark.font = ThemeFont.sans(13, .semibold); mark.textColor = Theme.dynamic(token); mark.alignment = .center
        mark.widthAnchor.constraint(equalToConstant: 16).isActive = true; mark.setAccessibilityLabel(i.stateWord); mark.toolTip = i.stateWord
        let title = NSTextField(labelWithString: i.title); title.font = ThemeFont.sans(13); title.textColor = Theme.dynamic(i.state == .open ? .textMuted : .text); title.lineBreakMode = .byTruncatingTail
        title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let who = NSTextField(labelWithString: i.who); who.font = ThemeFont.sans(12); who.textColor = Theme.dynamic(.textFaint)
        who.setContentCompressionResistancePriority(.required, for: .horizontal)
        var rows: [NSView] = [Kit.hstack([title, who, BackgroundAskParts.spacer()], spacing: 8)]
        if !i.detail.isEmpty {
            let d = ThemedText.plainHelper(""), stuck = i.state == .blocked || i.state == .failed
            d.isSelectable = true; if stuck { d.textColor = Theme.dynamic(.dangerText) }
            let proof = unfolded && i.state == .done && !i.proof.isEmpty ? "\n" + i.proof.map { "– \($0)" }.joined(separator: "\n") : ""
            Self.clip(d, i.detail + proof, lines: unfolded ? 0 : stuck ? 4 : 1)
            rows.append(d)
        }
        let r = Kit.hstack([mark, BackgroundAskParts.fill(rows, spacing: 2)], spacing: 8); r.alignment = .top; r.distribution = .fill
        return r
    }

    private func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil }
    private func act(_ method: String) {
        [stop, remove].forEach { $0.isEnabled = false }
        center.act(method, ["id": run.id]) { [weak self] why in
            guard let self else { return }
            [self.stop, self.remove].forEach { $0.isEnabled = true }; self.report(why)
        }
    }

    private var sending = false
    func controlTextDidChange(_ obj: Notification) {
        let before = ask?.item
        answering = field.stringValue.isEmpty ? "" : ask?.item ?? ""
        if ask?.item != before { show() }
        send.isEnabled = !sending && run.canSend(field.stringValue, keeping: answering)
    }
    @objc func submit() {
        let text = field.stringValue
        guard !sending, let a = ask, run.canSend(text, keeping: answering) else { return }
        sending = true; send.isEnabled = false; report(nil)
        center.act("crew.continue", ["id": run.id, "item": a.item, "text": text]) { [weak self] why in
            guard let self else { return }
            self.sending = false; self.report(why)
            if why == nil, self.field.stringValue == text { self.field.stringValue = ""; self.answering = "" }
            self.show()
        }
    }
}

/// "Start Developer" (goal, folder, steps), "New crew" and "Change ..." (a description in plain words).
@MainActor
final class CrewForm: NSObject {
    enum Kind { case start(Crew), write(changing: Crew?) }
    private let kind: Kind, center: BackgroundCenter
    let panel: EditorPanel
    let text = DialogTextView(), folder = Kit.field("/path/to/project", label: "Folder the crew works in"), rules = ThemedSwitch()
    private(set) var steps: [DayToggle] = []
    let go: ModalButton
    let error = ThemedText.plainHelper("")
    private let hint: NSTextField
    var onDone: (() -> Void)?
    private weak var parent: NSWindow?
    private var scrim: ModalScrim?
    private var busy = false

    init(_ kind: Kind, center: BackgroundCenter, folder path: String, room: CGFloat) {
        self.kind = kind; self.center = center
        let title: String, word: String
        switch kind {
        case let .start(c): title = "Start \(c.name)"; word = "Start"
        case let .write(c): title = c.map { $0.builtIn ? "New crew from \($0.name)" : "Change \($0.name)" } ?? "New crew"; word = "Write it"
        }
        go = ModalButton(word, style: .primary, height: 32); hint = ThemedText.plainHelper("⌘ Enter to \(word.lowercased())")
        panel = EditorPanel(contentRect: NSRect(x: 0, y: 0, width: 540, height: 480), styleMask: [.titled], backing: .buffered, defer: false)
        super.init()
        panel.title = title
        panel.onSubmit = { [weak self] in self?.submit() }; panel.onCancel = { [weak self] in self?.close() }
        go.onClick = { [weak self] in self?.submit() }
        let cancel = ModalButton("Cancel", height: 32); cancel.onClick = { [weak self] in self?.close() }
        error.textColor = Theme.dynamic(.dangerText); error.isHidden = true
        error.widthAnchor.constraint(equalToConstant: 310).isActive = true
        let isStart = if case .start = kind { true } else { false }
        let frame = ModalFrame.make(title: title, footerLeft: BackgroundAskParts.fill([hint, error], spacing: 0), footerRight: [cancel, go], width: 540, height: min(isStart ? 600 : 420, max(400, room)))
        switch kind {
        case let .start(c):
            frame.add(frame.group("Goal", BackgroundAskParts.textArea(text, label: "Goal", height: 120), helper: ThemedText.plainHelper("What should be true at the end. The crew sees only this text and the folder. It is kept with the run, so put no passwords in it.")))
            folder.stringValue = path; folder.font = ThemeFont.mono(12)
            let choose = ModalButton("Choose…", icon: .folderOpen, height: 32, label: "Choose the folder"); choose.onClick = { [weak self] in self?.chooseFolder() }
            let row = Kit.hstack([FieldBox(folder), choose]); row.distribution = .fill
            frame.add(frame.group("Folder", row, helper: ThemedText.plainHelper("The crew changes files here without asking. Do not work in this folder while it runs.")))
            steps = c.steps.enumerated().map { i, s in
                let b = DayToggle(s.title.count > 34 ? s.title.prefix(33) + "…" : s.title, tag: i, width: 244); b.state = .on; b.toolTip = s.title; return b
            }
            let grid = NSStackView(views: stride(from: 0, to: steps.count, by: 2).map { Kit.hstack(Array(steps[$0..<min($0 + 2, steps.count)]), spacing: 10) })
            grid.orientation = .vertical; grid.alignment = .leading; grid.spacing = 8
            frame.add(frame.group("Steps", grid, helper: ThemedText.plainHelper("Switch steps off to use only a part of the crew.")))
            rules.setSpokenLabel("Use this project's rules")
            frame.add(ModalLayout.rowsBox([ModalLayout.settingRow(title: "Use this project's rules", helper: "Loads the folder's CLAUDE.md. For Claude also its project settings, including tools it already allows and its hooks.", control: rules)]))
        case let .write(c):
            frame.add(frame.group(c == nil ? "What should it do?" : "What should be different?", BackgroundAskParts.textArea(text, label: title, height: 150),
                                  helper: ThemedText.plainHelper("In your own words: which work, who is in the crew, in which order, and what is checked at the end. Claude writes the crew, Muya checks it, and it appears in the list.")))
        }
        panel.contentView = frame.root
    }

    private func chooseFolder() {
        let p = NSOpenPanel()
        p.title = "Folder the crew works in"; p.canChooseDirectories = true; p.canChooseFiles = false; p.allowsMultipleSelection = false
        p.beginSheetModal(for: panel) { [weak self] r in if r == .OK, let u = p.url { self?.folder.stringValue = u.path } }
    }
    func present(on window: NSWindow) {
        parent = window; scrim = ModalScrim(over: window) {}
        window.beginSheet(panel) { _ in }
        panel.makeFirstResponder(text)
    }
    func close() {
        scrim?.remove(); scrim = nil
        if let p = parent { p.endSheet(panel) } else { panel.close() }
        onDone?()
    }

    func submit() {
        guard !busy else { return }
        let method: String, params: [String: Any]
        switch kind {
        case let .start(c):
            let on = steps.filter { $0.state == .on }.map { c.steps[$0.tag].id }
            if let why = CrewsLogic.startProblem(goal: text.string, folder: folder.stringValue, steps: on.count) { report(why); return }
            let cwd = (folder.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).expandingTildeInPath
            (method, params) = ("crew.run", ["name": c.name, "goal": text.string, "cwd": cwd, "only": on.count == steps.count ? [] : on, "projectRules": rules.isOn])
        case let .write(c): (method, params) = ("crew.build", ["wish": text.string, "change": c?.name ?? ""])
        }
        busy = true; go.isEnabled = false; report(nil)
        center.act(method, params) { [weak self] why in
            guard let self else { return }
            self.busy = false; self.go.isEnabled = true
            if let why { self.report(why) } else { self.close() }
        }
    }
    private func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil; hint.isHidden = why != nil }
}
