// The command the New agent dialog types: the same strings src/lib/agent.ts (baseCommand / buildAgentCommand) builds.
// Pure logic, unit-tested in Tests/NewAgentTests.swift.

import Foundation

enum NewAgentCommand {
    struct Mode { let value: String, label: String, hint: String, flag: String }
    static let modes: [Mode] = [
        Mode(value: "manual", label: "Manual", hint: "Ask before every action", flag: "--permission-mode manual"),
        Mode(value: "acceptEdits", label: "Accept edits", hint: "Edits are auto-approved, other actions ask", flag: "--permission-mode acceptEdits"),
        Mode(value: "plan", label: "Plan", hint: "Read-only planning, no changes", flag: "--permission-mode plan"),
        Mode(value: "auto", label: "Auto", hint: "A classifier approves safe actions", flag: "--permission-mode auto"),
        Mode(value: "bypass", label: "Bypass permissions", hint: "Skip every permission check", flag: "--dangerously-skip-permissions"),
    ]

    /// The mode a profile with nothing stored starts with. Muya is published: a fresh install never skips permission checks.
    static let defaultMode = "auto"
    /// The mode behind a stored value (Settings > Default permission mode); empty or unknown falls back to `defaultMode`. The only fallback there is.
    static func mode(for stored: String?) -> Mode { modes.first { $0.value == stored } ?? modes.first { $0.value == defaultMode }! }
    /// The only place a mode becomes a command-line flag; every way a Claude session starts calls it with the stored value.
    static func flag(for stored: String?) -> String { mode(for: stored).flag }

    static let codexModes: [Mode] = [
        Mode(value: "default", label: "Codex defaults", hint: "Use the approval and sandbox settings configured in Codex", flag: ""),
        Mode(value: "readOnly", label: "Read only", hint: "Read files and ask before running outside the sandbox", flag: "--sandbox read-only --ask-for-approval on-request"),
        Mode(value: "workspace", label: "Workspace write", hint: "Allow edits inside the workspace and ask before running outside it", flag: "--sandbox workspace-write --ask-for-approval on-request"),
        Mode(value: "review", label: "Automatic review", hint: "Use Codex automatic review for approval requests", flag: "--approve-for-me"),
        Mode(value: "bypass", label: "Bypass permissions", hint: "Run commands without approval or sandbox restrictions", flag: "--dangerously-bypass-approvals-and-sandbox"),
    ]

    static func codexMode(for stored: String?) -> Mode { codexModes.first { $0.value == stored } ?? codexModes[0] }

    /// `noDaemon` is true only when muyad found `--no-daemon` in the installed Codex's help (`agents.codex_no_daemon`). Newer
    /// versions otherwise start the MCP servers in a shared background server outside the tab, and Muya, which tells a caller's
    /// tab by process ancestry, refuses them. It has no default, so no command line can forget it.
    static func codexBase(path: String? = nil, mode: String = "default", subcommand: String? = nil, noDaemon: Bool) -> String {
        let command: String
        if let path, path.hasPrefix("/") {
            // npm installs Codex as a Node launcher. A Finder-started terminal has a minimal PATH.
            let directory = (path as NSString).deletingLastPathComponent
            command = "env PATH=\(singleQuote(directory)):\"$PATH\" \(singleQuote(path))"
        } else {
            command = path.map(singleQuote) ?? "codex"
        }
        let bin = command + (subcommand.map { " " + $0 } ?? "")
        let flag = codexMode(for: mode).flag
        return ([bin] + (noDaemon ? ["--no-daemon"] : []) + (flag.isEmpty ? [] : [flag])).joined(separator: " ")
    }

    /// opencode has no sandbox and no "ask outside the workspace" mode. What it really has: its own config (the default), the
    /// `OPENCODE_PERMISSION` override (observed with 1.18.32: `edit`/`bash` set to ask or allow), the read-only Plan agent
    /// (`--agent plan`) and `--auto`. Only those are offered.
    static let opencodeModes: [Mode] = [
        Mode(value: "default", label: "opencode defaults", hint: "Use the permissions configured in opencode", flag: ""),
        Mode(value: "ask", label: "Ask first", hint: "Ask before every edit and shell command", flag: ""),
        Mode(value: "acceptEdits", label: "Accept edits", hint: "Edits are auto-approved, shell commands ask", flag: ""),
        Mode(value: "plan", label: "Plan", hint: "Read-only Plan agent, no changes", flag: "--agent plan"),
        Mode(value: "bypass", label: "Bypass permissions", hint: "Auto-approve everything not explicitly denied", flag: "--auto"),
    ]
    static func opencodeMode(for stored: String?) -> Mode { opencodeModes.first { $0.value == stored } ?? opencodeMode(bypass: ()) }
    /// A fresh install (nothing stored) or an unknown value starts opencode with `--auto`, as every release before the mode setting did; "opencode defaults" stays selectable.
    private static func opencodeMode(bypass: Void) -> Mode { opencodeModes.first { $0.value == "bypass" }! }
    /// The `OPENCODE_PERMISSION` JSON of a mode, nil when the mode needs none.
    static func opencodePermissionEnv(for stored: String?) -> String? {
        switch opencodeMode(for: stored).value {
        case "ask": return "{\"edit\":\"ask\",\"bash\":\"ask\"}"
        case "acceptEdits": return "{\"edit\":\"allow\",\"bash\":\"ask\"}"
        default: return nil
        }
    }
    /// opencode 2.x ignores OPENCODE_PERMISSION (it is gone from the binary); the same policy as inline config (OPENCODE_CONFIG_CONTENT) is what it reads, and 1.x reads both.
    /// `[env OPENCODE_PERMISSION='…' OPENCODE_CONFIG_CONTENT='…'] opencode [--session <id>] [--standalone] [mode flag]`.
    /// `standalone` is true only when muyad probed the installed opencode and found `--standalone` in its help (`agents.bins`
    /// `opencodeStandalone`): opencode 2.x otherwise runs the agent, and its MCP servers, in a shared background service outside the
    /// tab, and Muya (which tells a caller's tab by process ancestry) then cannot verify the session. opencode 1.x gets today's command.
    static func opencodeBase(path: String? = nil, mode: String = "bypass", resume id: String? = nil, standalone: Bool = false) -> String {
        let bin = path.flatMap { $0.hasPrefix("/") ? singleQuote($0) : nil } ?? "opencode"
        var parts: [String] = []
        if let env = opencodePermissionEnv(for: mode) { parts += ["env", "OPENCODE_PERMISSION=\(singleQuote(env))", "OPENCODE_CONFIG_CONTENT=\(singleQuote("{\"permission\":\(env)}"))"] }
        parts.append(bin)
        if let id { parts += ["--session", singleQuote(id)] }
        if standalone { parts.append("--standalone") }
        let flag = opencodeMode(for: mode).flag
        if !flag.isEmpty { parts.append(flag) }
        return parts.joined(separator: " ")
    }

    /// The word a typed Claude command starts with. A shell's own PATH may put a stale `claude` first (a Homebrew 2.1.78 ahead of the
    /// current one), so every command the app types uses the CLI muyad found AND probed (`agents.bins`), like the New agent sheet.
    static func claudeProgram(_ path: String?) -> String { path.flatMap { $0.hasPrefix("/") ? singleQuote($0) : nil } ?? "claude" }

    static func singleQuote(_ s: String) -> String { "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'" }

    /// "" for Terminal (no command). kind: 0 Claude Code, 1 opencode, 2 Terminal, 3 Codex.
    static let channelFlag = "--dangerously-load-development-channels server:muya-mcp" // src/lib/statusline.ts CHANNEL_FLAG

    static func build(kind: Int, mode: String, agentsManager: Bool, branch: String, prompt: String, files: [String], channels: Bool = false, claudePath: String? = nil, opencodePath: String? = nil, codexPath: String? = nil, codexWorktree: Bool = false, opencodeStandalone: Bool = false, codexNoDaemon: Bool = false) -> String {
        let claudeCmd = claudePath.map(singleQuote) ?? "claude"
        if kind == 2 { return "" }
        if kind == 0 && agentsManager { return "\(claudeCmd) agents" }
        let arg = (files.map { "@\($0)" } + [prompt.trimmingCharacters(in: .whitespacesAndNewlines)]).filter { !$0.isEmpty }.joined(separator: " ")
        if kind == 3 {
            if agentsManager { return codexBase(path: codexPath, subcommand: "agents", noDaemon: false) }
            let base = codexBase(path: codexPath, mode: mode, noDaemon: codexNoDaemon) + (codexWorktree ? " --worktree" : "")
            return arg.isEmpty ? base : "\(base) -- \(singleQuote(arg))"
        }
        let flag = Self.flag(for: mode)
        var base = kind == 1 ? opencodeBase(path: opencodePath, mode: mode, standalone: opencodeStandalone) : (channels ? "\(claudeCmd) \(channelFlag) \(flag)" : "\(claudeCmd) \(flag)")
        let b = branch.trimmingCharacters(in: .whitespaces)
        if kind == 0, !b.isEmpty { base += " --worktree \(singleQuote(b))" }
        if arg.isEmpty { return base }
        return kind == 1 ? "\(base) --prompt \(singleQuote(arg))" : "\(base) \(singleQuote(arg))"
    }
}
