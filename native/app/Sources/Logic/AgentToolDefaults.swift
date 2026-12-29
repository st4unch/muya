// The groups a new agent gets without being asked (docs/prd-agent-reach.md §5.1): the words, and what the form ticks.

// The app's default-tool choice. Nil means the question has not been answered.
enum AgentToolDefaults {
    static let ids = ["mcp", "skills"]
    static let title = "Tools for new agents"
    static let question = "Give new agents the connected MCP servers and skills?"
    static let mcpTitle = "Connected MCP servers", skillsTitle = "Skills"
    static let mcpHelp = "An agent can find the tools of the servers connected in Muya and run them."
    static let skillsHelp = "An agent can find your skills and follow their instructions."
    static let gatewayNote = "Agents see the servers in Muya's gateway. Servers of Claude Code, Codex or OpenCode are not read; Import on the MCP page moves them into Muya."
    static let neverNote = "SSH, the Password Store and other tools are never given by default."
    static let handedNote = "Nothing is ticked by default for an agent that is given Password Store entries. This form does not hand them on."

    static func parse(_ value: Any?) -> [String]? {
        (value as? [String]).map { saved in ids.filter(saved.contains) }
    }
    /// The question is asked only of a daemon that knows the setting (it says null) and can save it.
    static func asks(_ reply: [String: Any], readOnly: Bool) -> Bool {
        !readOnly && reply.keys.contains("defaultTools") && parse(reply["defaultTools"]) == nil
    }
    static func initial(_ defaults: [String]?, handed: Bool, again: [String]?) -> [String] {
        again ?? (handed ? [] : defaults ?? [])
    }
    static func tickTitle(_ name: String, id: String, defaults: [String]?) -> String {
        defaults?.contains(id) == true ? "\(name) (default)" : name
    }
    /// The saved list after one of the two switches was turned.
    static func saving(mcp: Bool, skills: Bool) -> [String] { zip(ids, [mcp, skills]).filter(\.1).map(\.0) }
}
