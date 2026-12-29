// "Tools behind this gateway" in the Tools tab (docs/prd-agent-reach.md §5.2): the operator's rules for single inner tools of a server
// whose search inside is on. Each change is saved at once; the list is what the daemon stored.

import AppKit

@MainActor
final class InnerRulesView: NSView, NSTextFieldDelegate {
    private let server: String
    private let list = Kit.vstack([], spacing: 0)
    private let field = Kit.field("Inner tool id, for example docs/read", label: "Inner tool id")
    private let newMode = ThemedSelect(InnerToolRule.Mode.allCases.map(\.title), selected: 1)
    private var add: ModalButton!
    private let error = McpUI.text("", tone: .danger)
    private(set) var rules: [InnerToolRule] = []
    private var drawn = false
    private var rows: [String: (mode: ThemedSelect, remove: ModalButton)] = [:]
    var onSave: ((String, InnerToolRule.Mode?) -> Void)?

    init(server: String) {
        self.server = server
        super.init(frame: .zero)
        add = McpUI.button("Add", .plus, label: "Add a rule for an inner tool of \(server)") { [weak self] in self?.addRule() }
        field.font = ThemeFont.mono(12); field.delegate = self; field.target = self; field.action = #selector(addRule)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        newMode.keyboard = true; newMode.setAccessibilityLabel("Rule for the new inner tool")
        newMode.setContentHuggingPriority(.required, for: .horizontal); newMode.setContentCompressionResistancePriority(.required, for: .horizontal)
        let box = FieldBox(field); box.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let entry = Kit.hstack([box, newMode, add], spacing: 8); entry.distribution = .fill
        error.isHidden = true
        Kit.pin(McpUI.column([ThemedText.title(InnerToolRule.heading), McpUI.text(InnerToolRule.help), list, entry, error], spacing: 8), in: self)
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Rows are built again only when the stored rules changed, so the keyboard focus stays where it is.
    func show(_ next: [InnerToolRule]) {
        guard !drawn || next != rules else { return }
        drawn = true; rules = next; rows = [:]
        list.arrangedSubviews.forEach { list.removeArrangedSubview($0); $0.removeFromSuperview() }
        if rules.isEmpty { McpUI.fill(list, McpUI.text("No rules yet.")) }
        for r in rules { McpUI.fill(list, row(r)) }
    }

    private func row(_ r: InnerToolRule) -> NSView {
        let name = NSTextField(labelWithString: r.id)
        name.font = ThemeFont.mono(12, .semibold); name.textColor = Theme.dynamic(.text); name.lineBreakMode = .byTruncatingMiddle; name.toolTip = r.id
        name.setContentCompressionResistancePriority(.defaultLow, for: .horizontal); name.setContentHuggingPriority(.defaultLow, for: .horizontal)
        let modes = InnerToolRule.Mode.allCases
        let mode = ThemedSelect(modes.map(\.title), selected: modes.firstIndex(of: r.mode) ?? 0)
        mode.keyboard = true; mode.setAccessibilityLabel("Rule for \(r.id)")
        mode.setContentHuggingPriority(.required, for: .horizontal); mode.setContentCompressionResistancePriority(.required, for: .horizontal)
        mode.onChange = { [weak self] i in self?.report(nil); self?.onSave?(r.id, modes[i]) }
        let remove = McpUI.button("Remove", label: "Remove the rule for \(r.id)") { [weak self] in self?.report(nil); self?.onSave?(r.id, nil) }
        rows[r.id] = (mode, remove)
        let line = Kit.hstack([name, mode, remove], spacing: 8); line.distribution = .fill
        let rule = ModalRule(.borderSubtle)
        return McpUI.column([line, rule], spacing: 6)
    }

    @objc private func addRule() {
        let id = field.stringValue.trimmingCharacters(in: .whitespaces)
        guard InnerToolRule.valid(id) else { return report(InnerToolRule.invalidID) }
        report(nil)
        onSave?(id, InnerToolRule.Mode.allCases[newMode.selected])
    }
    /// The daemon took it: the field is free for the next one (it stores the id in lower case).
    func saved(_ id: String) { if field.stringValue.trimmingCharacters(in: .whitespaces) == id { field.stringValue = "" } }
    func report(_ why: String?) { error.stringValue = why ?? ""; error.isHidden = why == nil }

    #if MUYA_TEST_HOOKS
    var debugState: [String: Any] {
        ["visible": !isHiddenOrHasHiddenAncestor, "rules": rules.map { ["id": $0.id, "mode": $0.mode.title] }, "error": error.isHidden ? "" : error.stringValue, "field": field.stringValue]
    }
    func debugAdd(_ id: String, _ mode: String) -> Bool {
        guard let i = newMode.titles.firstIndex(of: mode), !isHiddenOrHasHiddenAncestor, let go = add.onClick else { return false }
        field.stringValue = id; newMode.selected = i; go()
        return true
    }
    func debugChange(_ id: String, _ mode: String) -> Bool {
        guard let row = rows[id], let i = row.mode.titles.firstIndex(of: mode) else { return false }
        row.mode.selected = i; row.mode.onChange?(i)
        return true
    }
    func debugRemove(_ id: String) -> Bool {
        guard let go = rows[id]?.remove.onClick else { return false }
        go()
        return true
    }
    #endif
}
