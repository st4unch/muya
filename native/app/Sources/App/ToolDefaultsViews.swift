// Tools for new agents (docs/prd-agent-reach.md §5.1): the two switches under Agents > Configuration, and the one question on the
// Agents page until it is answered. Neither takes the focus.

import AppKit

final class ToolDefaultsSection: NSView {
    let mcp = ThemedSwitch(), skills = ThemedSwitch()
    private let error = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    var onSave: (([String]) -> Void)?
    var errorText: String { error.isHidden ? "" : error.stringValue }

    init() {
        super.init(frame: .zero)
        for (s, label, help) in [(mcp, AgentToolDefaults.mcpTitle, AgentToolDefaults.mcpHelp), (skills, AgentToolDefaults.skillsTitle, AgentToolDefaults.skillsHelp)] {
            s.keyboard = true; s.isEnabled = false
            s.setSpokenLabel("\(label) for new agents"); s.setAccessibilityHelp(help)
            s.onChange = { [weak self] _ in self?.save() }
        }
        let inset = NSEdgeInsets(top: 12, left: 14, bottom: 12, right: 14)
        let box = ModalLayout.rowsBox([ModalLayout.settingRow(title: AgentToolDefaults.mcpTitle, helper: AgentToolDefaults.mcpHelp, control: mcp),
                                       ModalLayout.settingRow(title: AgentToolDefaults.skillsTitle, helper: AgentToolDefaults.skillsHelp, control: skills)], inset: inset)
        error.isHidden = true
        Kit.pin(BackgroundAskParts.fill([box, BackgroundAskParts.text(AgentToolDefaults.gatewayNote, ThemeFont.sans(12), .textFaint),
                                         BackgroundAskParts.text(AgentToolDefaults.neverNote, ThemeFont.sans(12), .textFaint), error], spacing: 6), in: self)
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel(AgentToolDefaults.title)
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ c: AgentConfig) {
        mcp.isOn = c.defaultTools?.contains("mcp") == true
        skills.isOn = c.defaultTools?.contains("skills") == true
        mcp.isEnabled = c.readOnly == nil; skills.isEnabled = c.readOnly == nil
    }
    func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil }
    private func save() { report(nil); onSave?(AgentToolDefaults.saving(mcp: mcp.isOn, skills: skills.isOn)) }
}

/// A quiet row, not an error: shown while `defaultTools` is absent, gone for good once it is saved.
final class ToolDefaultsQuestion: NSView {
    let turnOn = ModalButton("Turn on"), choose = ModalButton("Choose…"), keepOff = ModalButton("Keep off")
    private let error = BackgroundAskParts.text("", ThemeFont.sans(12), .dangerText)
    var onSave: (([String]) -> Void)?, onChoose: (() -> Void)?
    var text: String { isHidden ? "" : AgentToolDefaults.question }

    init() {
        super.init(frame: .zero)
        let words = BackgroundAskParts.text(AgentToolDefaults.question, ThemeFont.sans(13), .text)
        words.setContentHuggingPriority(.defaultLow, for: .horizontal)
        for b in [turnOn, choose, keepOff] {
            b.keyboard = true
            b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal)
        }
        turnOn.setAccessibilityLabel("Turn on: give new agents the connected MCP servers and skills")
        choose.setAccessibilityLabel("Choose what new agents get")
        keepOff.setAccessibilityLabel("Keep off: new agents get no tools by default")
        turnOn.onClick = { [weak self] in self?.onSave?(AgentToolDefaults.ids) }
        keepOff.onClick = { [weak self] in self?.onSave?([]) }
        choose.onClick = { [weak self] in self?.onChoose?() }
        let row = Kit.hstack([words, turnOn, choose, keepOff], spacing: 8); row.distribution = .fill
        error.isHidden = true
        Kit.pin(ModalLayout.rowsBox([BackgroundAskParts.fill([row, error], spacing: 4)], inset: NSEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)), in: self)
        isHidden = true
        setAccessibilityElement(true); setAccessibilityRole(.group); setAccessibilityLabel(AgentToolDefaults.title)
    }
    required init?(coder: NSCoder) { fatalError() }

    func show(_ c: AgentConfig?) { isHidden = c?.asksDefaultTools != true }
    func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil }
}
