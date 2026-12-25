// The pure rules of the Add / Edit MCP Server form and of the import (docs/prd-mcp-redesign.md): the fields of a definition, what is wrong
// with them and where, and which servers of other clients can be moved. A definition holds names of Password Store entries, never values.

import Foundation

struct McpServerForm {
    struct Pair: Equatable { var name = "", entry = "" }
    /// An argument may be empty on purpose; a row that was only added and never filled is not one.
    struct Argument: Equatable { var text = "", keepEmpty = false }
    enum Auth: String, CaseIterable {
        case none, bearer, headers, basic, oauth, query
        var title: String { ["None", "Bearer token", "Custom headers", "User name and password", "OAuth", "URL parameter"][Auth.allCases.firstIndex(of: self)!] }
    }

    var name = "", remote = false, command = "", url = ""
    var arguments: [Argument] = [], environment: [Pair] = []
    var sandbox = true, paths: [Argument] = []
    var auth = Auth.none, token = "", username = "", password = "", parameter = "", headers: [Pair] = []
    var issuer = "", clientID = "", clientSecret = "", callbackPort = "", oauthOptions = ""
    /// Parts of `auth` the form has no field for; they go back unchanged.
    private var otherAuth: [String: Any] = [:]

    init() {}

    init(_ d: [String: Any]) {
        name = d["name"] as? String ?? ""
        remote = d["kind"] as? String == "remote"
        command = d["command"] as? String ?? ""; url = d["url"] as? String ?? ""
        arguments = (d["args"] as? [String] ?? []).map { Argument(text: $0, keepEmpty: true) }
        environment = Self.pairs(d["envRefs"])
        let box = d["sandbox"] as? [String: Any]
        sandbox = box?["enabled"] as? Bool ?? true
        paths = (box?["paths"] as? [String] ?? []).map { Argument(text: $0, keepEmpty: true) }
        var spec = d["auth"] as? [String: Any] ?? [:]
        auth = Auth(rawValue: spec.removeValue(forKey: "method") as? String ?? "none") ?? .none
        func take(_ k: String) -> String { spec.removeValue(forKey: k) as? String ?? "" }
        switch auth {
        case .none: spec = [:]
        case .bearer: token = take("vaultRef")
        case .query: token = take("vaultRef"); parameter = take("param")
        case .basic: username = take("usernameRef"); password = take("passwordRef")
        case .headers: headers = Self.pairs(spec.removeValue(forKey: "headers"))
        case .oauth:
            var options = (spec.removeValue(forKey: "options") as? [String: Any] ?? [:]).filter { !($0.value is NSNull) }   // the daemon writes unset options as null
            if let manual = options.removeValue(forKey: "manual") as? [String: Any] {
                issuer = manual["issuer"] as? String ?? ""; clientID = manual["clientId"] as? String ?? ""; clientSecret = manual["clientSecretRef"] as? String ?? ""
            }
            if let port = options.removeValue(forKey: "callbackPort") as? Int { callbackPort = String(port) }
            oauthOptions = options.isEmpty ? "" : Self.text(options)
        }
        otherAuth = spec
    }

    private static func pairs(_ v: Any?) -> [Pair] { (v as? [[String: String]] ?? []).map { Pair(name: $0["name"] ?? "", entry: $0["vaultRef"] ?? "") } }
    static func text(_ v: Any) -> String {
        guard JSONSerialization.isValidJSONObject(v), let d = try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys, .withoutEscapingSlashes]) else { return "" }
        return String(decoding: d, as: UTF8.self)
    }

    /// Something rarely used is set, so Advanced starts open.
    var usesAdvanced: Bool { remote ? auth == .oauth && !(callbackPort.isEmpty && oauthOptions.isEmpty) : !sandbox || !paths.isEmpty }

    var argumentsJSON: String { Self.text(arguments.filter { !$0.text.isEmpty || $0.keepEmpty }.map(\.text)) }
    /// The list typed as JSON; nil when it is not a list of texts.
    static func arguments(json: String) -> [Argument]? {
        guard let d = json.data(using: .utf8), let list = (try? JSONSerialization.jsonObject(with: d)) as? [String] else { return nil }
        return list.map { Argument(text: $0, keepEmpty: true) }
    }

    /// What is wrong, by field: "name", "address", "env.2", "header.0", …
    var problems: [String: String] {
        var out: [String: String] = [:]
        func need(_ key: String, _ value: String, _ message: String) { if value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { out[key] = message } }
        need("name", name, "Give the server a name.")
        if remote {
            let u = URL(string: url.trimmingCharacters(in: .whitespacesAndNewlines))
            if url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { out["address"] = "Enter the server's address." }
            else if !["http", "https"].contains(u?.scheme?.lowercased() ?? "") || (u?.host ?? "").isEmpty { out["address"] = "Enter an address that starts with https:// or http://." }
            switch auth {
            case .none: break
            case .bearer: need("token", token, "Choose the Password Store entry that holds the token.")
            case .query:
                need("parameter", parameter, "Name the URL parameter.")
                need("token", token, "Choose the Password Store entry that holds the value.")
            case .basic:
                need("username", username, "Choose the entry that holds the user name.")
                need("password", password, "Choose the entry that holds the password.")
            case .headers:
                if !headers.contains(where: { $0 != Pair() }) { out["header.0"] = "Add at least one header." }
                out.merge(Self.check(headers, key: "header", what: "header", ignoreCase: true)) { a, _ in a }
            case .oauth:
                if !(issuer.isEmpty && clientID.isEmpty && clientSecret.isEmpty) {
                    need("issuer", issuer, "A client of your own needs its issuer.")
                    need("clientID", clientID, "A client of your own needs its ID.")
                }
                if !callbackPort.isEmpty, !(1024...65535).contains(Int(callbackPort) ?? 0) { out["callbackPort"] = "Use a port from 1024 to 65535." }
                if !oauthOptions.isEmpty, Self.object(oauthOptions) == nil { out["oauthOptions"] = "This is not a JSON object." }
            }
        } else {
            need("address", command, "Enter the program to run.")
            out.merge(Self.check(environment, key: "env", what: "variable", ignoreCase: false)) { a, _ in a }
            for (i, p) in paths.enumerated() where !p.text.isEmpty && !p.text.hasPrefix("/") { out["path.\(i)"] = "Use a full path that starts with /." }
        }
        return out
    }

    private static func check(_ pairs: [Pair], key: String, what: String, ignoreCase: Bool) -> [String: String] {
        var out: [String: String] = [:], seen = Set<String>()
        for (i, p) in pairs.enumerated() where p != Pair() {
            let id = ignoreCase ? p.name.lowercased() : p.name
            if p.name.isEmpty { out["\(key).\(i)"] = "Name the \(what)." }
            else if !seen.insert(id).inserted { out["\(key).\(i)"] = "\(p.name) is already in the list." }
            else if p.entry.isEmpty { out["\(key).\(i)"] = "Choose a Password Store entry for \(p.name)." }
        }
        return out
    }

    private static func object(_ s: String) -> [String: Any]? { s.data(using: .utf8).flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] } }

    /// The definition as `gateway.server_preview` takes it; nil while something is wrong.
    func definition(importedFrom: [String: Any]? = nil) -> [String: Any]? {
        guard problems.isEmpty else { return nil }
        var out: [String: Any] = ["name": name.trimmingCharacters(in: .whitespacesAndNewlines)]
        if remote {
            var spec = otherAuth
            spec["method"] = auth.rawValue
            func refs(_ p: [Pair]) -> [[String: String]] { p.filter { $0 != Pair() }.map { ["name": $0.name, "vaultRef": $0.entry] } }
            switch auth {
            case .none: spec = ["method": "none"]
            case .bearer: spec["vaultRef"] = token
            case .query: spec["param"] = parameter; spec["vaultRef"] = token
            case .basic: spec["usernameRef"] = username; spec["passwordRef"] = password
            case .headers: spec["headers"] = refs(headers)
            case .oauth:
                var options = oauthOptions.isEmpty ? [:] : Self.object(oauthOptions) ?? [:]
                if !issuer.isEmpty {
                    var manual = ["issuer": issuer, "clientId": clientID]
                    if !clientSecret.isEmpty { manual["clientSecretRef"] = clientSecret }
                    options["manual"] = manual
                }
                if let port = Int(callbackPort) { options["callbackPort"] = port }
                spec["options"] = options
            }
            out.merge(["kind": "remote", "url": url.trimmingCharacters(in: .whitespacesAndNewlines), "auth": spec]) { $1 }
        } else {
            let kept = { (a: [Argument]) in a.filter { !$0.text.isEmpty || $0.keepEmpty }.map(\.text) }
            out.merge(["kind": "stdio", "command": command, "args": kept(arguments),
                       "envRefs": environment.filter { $0 != Pair() }.sorted { $0.name < $1.name }.map { ["name": $0.name, "vaultRef": $0.entry] },
                       "sandbox": ["enabled": sandbox, "paths": kept(paths)] as [String: Any]]) { $1 }
        }
        if let importedFrom { out["importedFrom"] = importedFrom }
        return out
    }
}

/// The lines a person agrees to before a server is saved or moved. One list for every place that asks.
struct McpConsentLine: Equatable {
    var label: String, text: String, mono = false, danger = false
}

enum McpConsent {
    static let network = "This server can use the network."
    static let unsandboxed = "Sandbox disabled. This process can read and write files accessible to your account."
    static let connects = "Muya connects to the server when you add it and reads its tool list. Nothing has been started so far."

    static func lines(_ proof: [String: Any]) -> [McpConsentLine] {
        guard let d = proof["definition"] as? [String: Any] else { return [] }
        let safe = McpTableLogic.safeDefinition(d), remote = d["kind"] as? String == "remote"
        var out = [McpConsentLine(label: "Name", text: d["name"] as? String ?? ""), McpConsentLine(label: "Transport", text: remote ? "Remote URL" : "Local command"),
                   McpConsentLine(label: remote ? "Endpoint" : "Command", text: safe[remote ? "url" : "command"] as? String ?? "", mono: true)]
        if let args = safe["args"] as? [String], !args.isEmpty { out.append(McpConsentLine(label: "Arguments", text: args.joined(separator: "\n"), mono: true)) }
        if remote { out.append(McpConsentLine(label: "Authentication", text: McpTableLogic.authTitle(d))) }
        let refs = McpTableLogic.references(d)
        if !refs.isEmpty { out.append(McpConsentLine(label: remote ? "Password Store" : "Environment", text: refs.map { "\($0.use) from \($0.entry)" }.joined(separator: "\n"), mono: true)) }
        if let box = d["sandbox"] as? [String: Any], let paths = box["paths"] as? [String], !paths.isEmpty {
            out.append(McpConsentLine(label: "Additional read paths", text: paths.joined(separator: "\n"), mono: true))
        }
        out.append(McpConsentLine(label: "Network", text: network))
        if proof["unsandboxed"] as? Bool == true { out.append(McpConsentLine(label: "Sandbox", text: unsandboxed, danger: true)) }
        return out
    }
}

// MARK: Import

struct McpImportCandidate: Equatable {
    var key: String, name: String, client: String, owner: String, workspace: String, workspacePath: String, connection: String
    var enabled: Bool?
    /// Why it cannot be chosen: Muya already runs a server of this name.
    var blocked: String?
    var caption: String { "\(owner) · \(workspace) · \(connection)" }
}

enum McpImportLogic {
    static let moves = "Moving takes a server out of its client's configuration and adds it to Muya. Credentials in it go into the Password Store. Move Back to Client returns it."

    static func key(_ source: [String: Any]) -> String { "\(source["client"] as? String ?? ""):\(source["project"] as? String ?? "user"):\(source["name"] as? String ?? "")" }

    static func candidates(entries: [[String: Any]], servers: [[String: Any]]) -> [McpImportCandidate] {
        var taken: [String: [String: Any]] = [:]
        for s in servers { if let d = s["definition"] as? [String: Any], let n = d["name"] as? String { taken[n] = d["importedFrom"] as? [String: Any] ?? [:] } }
        let names = McpTableLogic.projectNames(entries.compactMap { ($0["source"] as? [String: Any])?["project"] as? String })
        return entries.compactMap { e in
            guard let source = e["source"] as? [String: Any], let name = source["name"] as? String, let client = source["client"] as? String else { return nil }
            let project = source["project"] as? String
            var c = McpImportCandidate(key: key(source), name: name, client: client, owner: McpPageLogic.ownerName(client: client),
                                       workspace: project.map { names[$0] ?? ($0 as NSString).lastPathComponent } ?? "User", workspacePath: project ?? "",
                                       connection: e["kind"] as? String == "stdio" ? "Local" : "Remote", enabled: e["enabled"] as? Bool)
            if let from = taken[name], from.isEmpty || key(from) != c.key { c.blocked = "Muya already has a server named \(name)." }
            return c
        }
    }

    static func filter(_ all: [McpImportCandidate], query: String, client: String, connection: String) -> [McpImportCandidate] {
        let words = query.lowercased().split(separator: " ").map(String.init)
        return all.filter { c in
            (client.isEmpty || c.client == client) && (connection.isEmpty || c.connection == connection)
                && words.allSatisfy { [c.name, c.owner, c.workspace, c.workspacePath].joined(separator: " ").lowercased().contains($0) }
        }
    }

    /// Of several chosen servers with one name only the first can be moved; the others say so.
    static func clashes(_ chosen: [McpImportCandidate]) -> [String: String] {
        var first: [String: McpImportCandidate] = [:], out: [String: String] = [:]
        for c in chosen {
            if let f = first[c.name] { out[c.key] = "\(f.owner)'s server of the same name is moved first. Muya keeps one server per name." } else { first[c.name] = c }
        }
        return out
    }

    enum Step: Equatable { case waiting, previewing, ready, blocked(String), moving, moved(String), failed(String) }
    static func summary(_ steps: [Step]) -> String {
        var moved = 0, failed = 0, left = 0
        for s in steps { switch s { case .moved: moved += 1; case .failed: failed += 1; case .blocked: left += 1; default: break } }
        var parts = ["\(moved) moved"]
        if failed > 0 { parts.append("\(failed) failed") }
        if left > 0 { parts.append("\(left) left with their client") }
        return parts.joined(separator: ", ")
    }
}
