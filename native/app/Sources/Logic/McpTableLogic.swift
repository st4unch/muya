// The pure rules behind the tables of the MCP page (docs/prd-mcp-redesign.md): how columns share the width, how the Servers
// table filters and sorts, what a row's menu offers, and how arguments and addresses are masked before a person sees or copies them.

import Foundation

/// A column: its least width, its share of what is left (0 = fixed), and the table width below which it gives way.
struct McpColumn: Equatable {
    var id: String, title: String, width: CGFloat
    var flex: CGFloat = 0
    var hideBelow: CGFloat = 0
    var sortable = true
}

struct McpSort: Equatable {
    var column: String, ascending = true
    /// A click on a title: the same column turns round, another one starts ascending.
    func clicked(_ id: String) -> McpSort { column == id ? McpSort(column: id, ascending: !ascending) : McpSort(column: id) }
}

enum McpColumns {
    static let inset: CGFloat = 14, gap: CGFloat = 12

    static let servers = [McpColumn(id: "server", title: "Server", width: 170, flex: 3),
                          McpColumn(id: "workspace", title: "Workspace", width: 120, flex: 2, hideBelow: 700),
                          McpColumn(id: "owner", title: "Managed by", width: 104, flex: 0.6),
                          McpColumn(id: "connection", title: "Connection", width: 92, flex: 0.4, hideBelow: 600),
                          McpColumn(id: "status", title: "Status", width: 130, flex: 0.8),
                          McpColumn(id: "enabled", title: "Enabled", width: 62),
                          McpColumn(id: "actions", title: "", width: 28, sortable: false)]
    static let inventory = [McpColumn(id: "server", title: "MCP Server", width: 160, flex: 2),
                            McpColumn(id: "workspace", title: "Workspace", width: 120, flex: 1.4, hideBelow: 640),
                            McpColumn(id: "source", title: "Source", width: 150, flex: 1.4),
                            McpColumn(id: "endpoint", title: "Endpoint / Command", width: 150, flex: 2.4, hideBelow: 760),
                            McpColumn(id: "status", title: "Status", width: 120, flex: 0.8),
                            McpColumn(id: "actions", title: "", width: 28, sortable: false)]
    static let activity = [McpColumn(id: "time", title: "Time", width: 104),
                           McpColumn(id: "tool", title: "Tool", width: 190, flex: 3),
                           McpColumn(id: "session", title: "Session", width: 86, flex: 0.4),
                           McpColumn(id: "via", title: "Via", width: 96, flex: 0.4, hideBelow: 700),
                           McpColumn(id: "result", title: "Result", width: 140, flex: 1),
                           McpColumn(id: "duration", title: "Duration", width: 74, hideBelow: 600),
                           McpColumn(id: "details", title: "", width: 16, sortable: false)]

    /// Where each visible column lies in a table of `width`: the least widths first, then the rest by share.
    static func layout(_ columns: [McpColumn], width: CGFloat) -> [(id: String, x: CGFloat, width: CGFloat)] {
        let shown = columns.filter { width >= $0.hideBelow }
        let fixed = shown.reduce(0) { $0 + $1.width } + gap * CGFloat(max(0, shown.count - 1)) + 2 * inset
        let spare = width - fixed, shares = shown.reduce(0) { $0 + $1.flex }
        var x = inset
        return shown.map { c in
            // Too narrow for the least widths: the columns with a share give up the missing points together.
            let w = max(24, c.width + (shares > 0 ? spare * c.flex / shares : 0))
            defer { x += w + gap }
            return (c.id, x, w)
        }
    }
}

/// Everything that narrows the Servers table. An empty value means "all".
struct McpFilter: Equatable {
    var query = "", workspace = "", owner = "", status = "", connection = "", enabled = ""
    var isOn: Bool { self != McpFilter() }
    /// How many of the filters behind the Filters button are set.
    var extra: Int { (connection.isEmpty ? 0 : 1) + (enabled.isEmpty ? 0 : 1) }
}

struct McpOption: Equatable { var value: String, title: String }

/// What a server's menu and its drawer can do.
enum McpAction: String, CaseIterable {
    case details, edit, test, enable, disable, login, moveIn, moveBack, copy, remove
    var title: String {
        switch self {
        case .details: return "View Details"
        case .edit: return "Edit"
        case .test: return "Test Connection"
        case .enable: return "Enable"
        case .disable: return "Disable"
        case .login: return "Log In"
        case .moveIn: return "Move to Muya…"
        case .moveBack: return "Move Back to Client"
        case .copy: return "Copy Configuration"
        case .remove: return "Remove…"
        }
    }
}

enum McpTableLogic {
    // MARK: Workspaces

    /// A short name per project path: the folder, with its parent in front when two projects share a folder name.
    static func projectNames(_ paths: [String]) -> [String: String] {
        let unique = Array(Set(paths.filter { !$0.isEmpty }))
        func last(_ p: String) -> String { (p as NSString).lastPathComponent }
        let counts = Dictionary(grouping: unique, by: last).mapValues(\.count)
        return Dictionary(uniqueKeysWithValues: unique.map { p in
            let name = last(p)
            guard counts[name, default: 0] > 1 else { return (p, name) }
            return (p, last((p as NSString).deletingLastPathComponent) + "/" + name)
        })
    }

    static func workspaceKey(_ r: McpRow) -> String {
        switch r.kind {
        case .builtin: return "builtin"
        case .managed: return "global"
        case .client: return r.scopePath.isEmpty ? "user" : r.scopePath
        }
    }

    static func workspaceTitle(_ r: McpRow, names: [String: String]) -> String {
        switch workspaceKey(r) {
        case "builtin": return "Built-in"
        case "global": return "Global"
        case "user": return "User"
        case let path: return names[path] ?? (path as NSString).lastPathComponent
        }
    }

    static func workspaceHelp(_ r: McpRow) -> String {
        switch r.kind {
        case .builtin: return "Muya's own tools, in every session"
        case .managed: return "Every session that uses Muya"
        case .client: return r.scopePath.isEmpty ? "\(r.owner)'s user configuration, in every folder" : r.scopePath
        }
    }

    // MARK: Filter options, taken from the rows

    private static func options(_ all: String, _ values: [McpOption]) -> [McpOption] {
        var seen = Set<String>()
        return [McpOption(value: "", title: all)] + values.filter { seen.insert($0.value).inserted }
    }

    static func workspaces(_ rows: [McpRow]) -> [McpOption] {
        let names = projectNames(rows.map(\.scopePath)), order = ["builtin": 0, "global": 1, "user": 2]
        let values = rows.map { McpOption(value: workspaceKey($0), title: workspaceTitle($0, names: names)) }
        return options("All workspaces", values.sorted { a, b in
            let (x, y) = (order[a.value] ?? 3, order[b.value] ?? 3)
            return x != y ? x < y : a.title.localizedStandardCompare(b.title) == .orderedAscending
        })
    }

    static func statuses(_ rows: [McpRow]) -> [McpOption] {
        options("Any status", rows.map { McpOption(value: $0.status.text, title: $0.status.text) }.sorted { $0.title < $1.title })
    }

    static let connections = [McpOption(value: "", title: "Any connection"), McpOption(value: "Local", title: "Local"),
                              McpOption(value: "Remote", title: "Remote"), McpOption(value: "Built-in", title: "Built-in")]
    static let switches = [McpOption(value: "", title: "Enabled or not"), McpOption(value: "on", title: "Enabled"),
                           McpOption(value: "off", title: "Disabled"), McpOption(value: "none", title: "Read-only")]

    static func filter(_ rows: [McpRow], _ f: McpFilter) -> [McpRow] {
        McpPageLogic.filter(rows, query: f.query, owner: f.owner.isEmpty ? McpPageLogic.allOwners : f.owner).filter { r in
            (f.workspace.isEmpty || workspaceKey(r) == f.workspace) && (f.status.isEmpty || r.status.text == f.status)
                && (f.connection.isEmpty || r.connection == f.connection) && (f.enabled.isEmpty || "\(r.switchState)" == f.enabled)
        }
    }

    // MARK: Sorting

    /// Rows by one text per row; equal texts keep the order they had.
    static func sorted<T>(_ rows: [T], ascending: Bool, by text: (T) -> String) -> [T] {
        rows.enumerated().map { ($0.offset, $0.element, text($0.element)) }.sorted { a, b in
            let c = a.2.localizedStandardCompare(b.2)
            return c == .orderedSame ? a.0 < b.0 : (c == .orderedAscending) == ascending
        }.map { $0.1 }
    }

    /// What needs attention first: failures, then what waits, then what runs.
    static func rank(_ t: McpTone) -> Int { [.danger: 0, .warn: 1, .ok: 2, .neutral: 3, .muted: 4][t] ?? 5 }

    static func sort(_ rows: [McpRow], _ s: McpSort?) -> [McpRow] {
        guard let s else { return rows }
        let names = projectNames(rows.map(\.scopePath))
        return sorted(rows, ascending: s.ascending) { r in
            switch s.column {
            case "workspace": return workspaceTitle(r, names: names)
            case "owner": return r.owner
            case "connection": return r.connection
            case "status": return "\(rank(r.status.tone)) \(r.status.text)"
            case "enabled": return r.switchState == .on ? "0" : r.switchState == .off ? "1" : "2"
            default: return r.name
            }
        }
    }

    // MARK: What a server offers

    static func actions(_ r: McpRow) -> [McpAction] {
        switch r.kind {
        case .builtin: return [.details]
        case .managed:
            if r.pending { return [.details, .copy] }
            var out: [McpAction] = [.details, .edit]
            if r.switchState.isOn { out.append(.test) }
            out.append(r.switchState.isOn ? .disable : .enable)
            if r.oauthEligible { out.append(.login) }
            if r.importedFrom, ((r.definition?["auth"] as? [String: Any])?["method"] as? String) != "oauth" { out.append(.moveBack) }   // the daemon refuses OAuth servers
            return out + [.copy, .remove]
        case .client:
            var out: [McpAction] = [.details]
            if r.client == "claude" { out.append(.test) }
            if r.switchState.offered { out.append(r.switchState.isOn ? .disable : .enable) }
            return out + [.moveIn]
        }
    }

    /// Why a row has a lock where others have a switch.
    static func lockReason(_ r: McpRow) -> String {
        if r.kind == .builtin { return "Muya's own tools are always available." }
        if r.pending { return "Waits for your approval at the top of this page." }
        if r.client == "claude" { return "Claude manages this server. Muya shows it read-only; move it to Muya to switch it here." }
        return "\(r.owner) does not report a switch for this server, so Muya shows it read-only."
    }

    /// What a status means where its word alone does not say it.
    static func statusHelp(_ r: McpRow) -> String {
        switch r.status.text {
        case "Unknown": return "\(r.owner) does not report a status for this server. It may be enabled and working."
        case "Idle": return "Not running now. Muya starts it at the first call."
        case "Running": return "Muya has it running."
        case "Built-in": return "Muya's own tools, always available."
        case "Pending approval": return "Nothing is started until you approve it at the top of this page."
        default: return r.status.text
        }
    }

    static func testHelp(_ r: McpRow) -> String {
        r.kind == .client ? "Asks Claude to check its servers, which may start them. No tool is called."
            : "Starts or contacts the server and reads its tool list. It calls no tool."
    }

    // MARK: Masking

    static let mask = ToolPolicyLogic.mask

    // A list of names can never be complete, so in doubt these rules hide too much: after a name that looks like a credential the rest
    // of the text goes. Review has Reveal for the person who must see all of it.

    private static let secretWords: Set<String> = ["pass", "passwd", "pwd", "pat", "sig", "signature", "jwt", "session", "cred", "creds", "bearer", "basic", "pin", "otp"]
    private static let keyPrefixes = ["glpat-", "sk_", "rk_", "pk_", "npm_", "hf_", "AIza", "ya29.", "ghs_", "ghu_", "ghr_", "dop_v1_", "SG."]

    static func secretName(_ name: String) -> Bool {
        if ToolPolicyLogic.sensitiveName(name) { return true }
        var word = "", words: [String] = [], lower = false
        for c in name {
            if !c.isLetter && !c.isNumber || c.isUppercase && lower { words.append(word); word = "" }
            if c.isLetter || c.isNumber { word.append(c) }
            lower = c.isLowercase
        }
        return (words + [word]).contains { secretWords.contains($0.lowercased()) }
    }

    /// A flag (or an auth scheme) whose value is the next word. `-p` and `-u` are a password and a user with a password often enough.
    private static func announces(_ word: String) -> Bool {
        let w = word.trimmingCharacters(in: CharacterSet(charactersIn: "\"'`,;"))
        if ["bearer", "basic", "-p", "-u"].contains(w.lowercased()) { return true }
        return w.hasPrefix("-") && !w.contains("=") && !w.contains(":") && secretName(w)
    }

    static func looksKey(_ s: String) -> Bool {
        if ToolPolicyLogic.looksSecret(s) || keyPrefixes.contains(where: { s.hasPrefix($0) && s.count > $0.count + 6 }) { return true }
        // Small letters and digits: one long mixed piece, with or without a prefix ("tvly-abc123…"). Names and dates have short pieces.
        if s.count >= 20, s.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }),
           s.split(whereSeparator: { $0 == "-" || $0 == "_" }).contains(where: { $0.count >= 12 && $0.contains(where: \.isLetter) && $0.filter(\.isNumber).count >= 3 }) { return true }
        guard s.count >= 20, !"/~.@-".contains(s.first!), s.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "+/=_-".contains($0)) }) else { return false }
        return s.contains(where: \.isUppercase) && s.contains(where: \.isLowercase) && s.contains(where: \.isNumber)
    }

    /// Arguments one by one, never fewer: a flag that announces a credential hides the whole next argument.
    static func safeArguments(_ args: [String]) -> [String] {
        var hide = false
        return args.map { a in
            defer { hide = announces(a) }
            return hide ? mask : safeText(a)
        }
    }

    static func safeText(_ text: String) -> String {
        if text.hasPrefix("{") || text.hasPrefix("["), let d = text.data(using: .utf8), let v = try? JSONSerialization.jsonObject(with: d),
           let out = try? JSONSerialization.data(withJSONObject: safeJSON(v), options: [.sortedKeys, .withoutEscapingSlashes]) { return String(decoding: out, as: UTF8.self) }
        let end = credentialStart(text)
        let head = text[..<(end ?? text.endIndex)]
        var out = "", word = ""
        func flush() { out += safeWord(word); word = "" }
        for c in head { if c.isWhitespace || c == "," { flush(); out.append(c) } else { word.append(c) } }
        flush()
        return end == nil || end == text.endIndex ? out : out + mask
    }

    private static func safeJSON(_ v: Any) -> Any {
        if let d = v as? [String: Any] { return d.reduce(into: [String: Any]()) { $0[$1.key] = secretName($1.key) ? mask : safeJSON($1.value) } }
        if let a = v as? [Any] { return a.map(safeJSON) }
        return (v as? String).map(safeText) ?? v
    }

    /// Where the first value begins that belongs to a name like a credential's: `NAME=`, `name:`, `--name `.
    private static func credentialStart(_ text: String) -> String.Index? {
        var name = "", word = "", i = text.startIndex
        while i < text.endIndex {
            let c = text[i], next = text.index(after: i)
            if c == "=" || c == ":" && !text[next...].hasPrefix("//") {
                if secretName(name) { return text[next...].firstIndex { !$0.isWhitespace } ?? text.endIndex }
                name = ""
            } else if c.isLetter || c.isNumber || "-_.\"'".contains(c) { name.append(c) } else { name = "" }
            if c.isWhitespace {
                if announces(word) { return next }
                word = ""
            } else { word.append(c) }
            i = next
        }
        if text.hasPrefix("-p"), text.count > 2, !text.contains("="), text.contains(where: { $0.isNumber || $0.isUppercase }) { return text.index(text.startIndex, offsetBy: 2) }
        return nil
    }

    private static func safeWord(_ w: String) -> String {
        if w.isEmpty { return w }
        if w.contains("://") { return safeURL(w) }
        // user:password@host without a scheme
        if let at = w.lastIndex(of: "@"), let colon = w.firstIndex(of: ":"), colon < at { return mask + w[at...] }
        if let at = w.firstIndex(where: { $0 == "=" || $0 == ":" }) {
            let value = String(w[w.index(after: at)...])
            return w[...at] + safeWord(value)
        }
        return looksKey(w) ? mask : w
    }

    /// An address without its user part, its query, and any path part that looks like a key.
    static func safeURL(_ text: String) -> String {
        guard let scheme = text.range(of: "://") else { return safeWord(text) }
        var head = String(text[..<scheme.upperBound]), rest = String(text[scheme.upperBound...])
        // In http a "/" ends the host; other schemes are often written with an unescaped password.
        let web = head.lowercased().hasSuffix("http://") || head.lowercased().hasSuffix("https://")
        let host = rest.prefix { !"/?#".contains($0) }
        let port = host.hasPrefix("[") || host.lastIndex(of: ":").map { c in host[host.index(after: c)...].allSatisfy(\.isNumber) } ?? true
        if let at = host.lastIndex(of: "@") { rest = mask + rest[at...] } else if !web || !port, let at = rest.lastIndex(of: "@") { rest = mask + rest[at...] }
        var tail = ""
        if let q = rest.firstIndex(where: { $0 == "?" || $0 == "#" }) { tail = String(rest[q...]); rest = String(rest[..<q]) }
        head += rest.components(separatedBy: "/").enumerated().map { i, part in i > 0 && looksPathKey(part) ? mask : part }.joined(separator: "/")
        guard !tail.isEmpty else { return head }
        return head + tail.prefix(1) + tail.dropFirst().split(separator: "&", omittingEmptySubsequences: false).map { p in
            p.firstIndex(of: "=").map { p[...$0] + mask } ?? (p.isEmpty ? "" : mask)
        }.joined(separator: "&")
    }

    private static func looksPathKey(_ s: String) -> Bool {
        looksKey(s) || s.count >= 6 && !s.contains("@") && !s.contains(".") && s.filter(\.isNumber).count >= 2 && s.contains(where: \.isLetter)
    }

    /// A definition as it may be shown and copied: names of Password Store entries stay, values that look like credentials go.
    static func safeDefinition(_ d: [String: Any]) -> [String: Any] {
        var out = d
        if let args = d["args"] as? [String] { out["args"] = safeArguments(args) }
        if let command = d["command"] as? String { out["command"] = safeText(command) }
        if let url = d["url"] as? String { out["url"] = safeText(url) }
        return out
    }

    static func json(_ value: Any) -> String {
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    /// The entries a definition takes from the Password Store: what receives the value, and the name of the entry.
    static func references(_ d: [String: Any]) -> [(use: String, entry: String)] {
        var out = (d["envRefs"] as? [[String: String]] ?? []).compactMap { e in e["name"].flatMap { n in e["vaultRef"].map { (n, $0) } } }
        guard let auth = d["auth"] as? [String: Any] else { return out }
        let options = auth["options"] as? [String: Any] ?? [:]
        if let v = auth["vaultRef"] as? String { out.append((auth["method"] as? String == "query" ? "URL parameter \(auth["param"] as? String ?? "")" : "Token", v)) }
        if let v = auth["usernameRef"] as? String { out.append(("User name", v)) }
        if let v = auth["passwordRef"] as? String { out.append(("Password", v)) }
        for h in auth["headers"] as? [[String: String]] ?? [] { if let n = h["name"], let v = h["vaultRef"] { out.append(("Header \(n)", v)) } }
        for key in ["preRegisteredRef", "manualClientRef"] { if let v = options[key] as? String { out.append(("OAuth client", v)) } }
        if let v = (options["manual"] as? [String: Any])?["clientSecretRef"] as? String { out.append(("OAuth client secret", v)) }
        return out
    }

    static func authTitle(_ d: [String: Any]) -> String {
        switch (d["auth"] as? [String: Any])?["method"] as? String ?? "none" {
        case "none": return "None"
        case "bearer": return "Bearer token"
        case "headers": return "Custom headers"
        case "basic": return "User name and password"
        case "oauth": return "OAuth"
        case "query": return "URL parameter"
        case let other: return other
        }
    }
}
