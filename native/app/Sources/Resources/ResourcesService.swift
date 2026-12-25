// The calls the Resources page and the slash popover make to muyad (`resources.*`, `slash.*`, `term_history.*`,
// `statusline.*`), over the same abstract `SSHRpc` the SSH page uses.

import Foundation

@MainActor
final class ResourcesService {
    private let rpc: SSHRpc
    init(rpc: SSHRpc) { self.rpc = rpc }

    func list(_ done: @escaping @MainActor (Result<ClaudeResources, RpcFailure>) -> Void) {
        rpc.call("resources.list", [:]) { r in
            switch r {
            case let .success(v): done(ClaudeResources(json: v).map { .success($0) } ?? .failure(RpcFailure(message: "unexpected answer")))
            case let .failure(e): done(.failure(e))
            }
        }
    }

    /// `resources.inventory`: the cached snapshot. The reply is parsed off the main thread (up to 20 000 items).
    func inventory(_ done: @escaping @MainActor (Result<InventorySnapshot, RpcFailure>) -> Void) {
        rpc.call("resources.inventory", [:]) { r in
            switch r {
            case let .success(v):
                nonisolated(unsafe) let value = v
                DispatchQueue.global(qos: .userInitiated).async {
                    let snap = InventorySnapshot(json: value)
                    DispatchQueue.main.async { MainActor.assumeIsolated { done(snap.map { .success($0) } ?? .failure(RpcFailure(message: "unexpected answer"))) } }
                }
            case let .failure(e): done(.failure(e))
            }
        }
    }

    /// `resources.inventory_refresh`: a manual scan; the answer is the generation held at the call.
    func inventoryRefresh(_ done: @escaping @MainActor (Result<UInt64, RpcFailure>) -> Void) {
        rpc.call("resources.inventory_refresh", [:]) { r in
            switch r {
            case let .success(v): done(.success(((v as? [String: Any])?["generation"] as? NSNumber)?.uint64Value ?? 0))
            case let .failure(e): done(.failure(e))
            }
        }
    }

    /// The raw JSON text of any answer (live checks only).
    func raw(_ method: String, _ done: @escaping @MainActor (Result<String, RpcFailure>) -> Void) {
        rpc.call(method, [:]) { r in
            switch r {
            case let .success(v): done(.success(String(decoding: (try? JSONSerialization.data(withJSONObject: v, options: [.sortedKeys, .withoutEscapingSlashes, .fragmentsAllowed])) ?? Data(), as: UTF8.self)))
            case let .failure(e): done(.failure(e))
            }
        }
    }

    func marketSkills(_ query: String, _ done: @escaping @MainActor (Result<[MarketSkill], RpcFailure>) -> Void) {
        rpc.call("resources.skills_market", ["query": query]) { done($0.map { (($0 as? [[String: Any]]) ?? []).compactMap(MarketSkill.init(json:)) }) }
    }

    func marketMcps(_ query: String, _ done: @escaping @MainActor (Result<MarketMcpResult, RpcFailure>) -> Void) {
        rpc.call("resources.mcp_market", ["query": query]) { r in
            switch r {
            case let .success(v): done(MarketMcpResult(json: v).map { .success($0) } ?? .failure(RpcFailure(message: "unexpected answer")))
            case let .failure(e): done(.failure(e))
            }
        }
    }

    func installSkill(_ s: MarketSkill, agent: String = "claude", _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        var params: [String: Any] = ["name": s.name, "githubUrl": s.githubUrl]
        if agent != "claude" { params["agent"] = agent }
        rpc.call("resources.install_skill", params) { done($0.map { _ in () }) }
    }

    func installMcp(_ m: MarketMcp, agent: String = "claude", _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        var params: [String: Any] = ["name": m.name, "command": m.command, "args": m.args]
        if agent != "claude" { params["agent"] = agent }
        rpc.call("resources.install_mcp", params) { done($0.map { _ in () }) }
    }

    func installMuyaPlugin(agent: String = "claude", _ done: @escaping @MainActor (Result<String, RpcFailure>) -> Void) {
        rpc.call(agent == "codex" ? "resources.install_muya_codex_mcp" : agent == "opencode" ? "resources.install_muya_opencode_mcp" : "resources.install_muya_plugin", [:]) { done($0.map { ($0 as? String) ?? "" }) }
    }

    /// Custom commands and skills found on disk; a failure just means none (the built-ins still show).
    func slashDisk(agent: String, cwd: String?, _ done: @escaping @MainActor ([SlashItem]) -> Void) {
        var p: [String: Any] = ["agent": agent]
        if let cwd, !cwd.isEmpty { p["cwd"] = cwd }
        rpc.call("slash.list", p) { r in
            guard case let .success(v) = r, let rows = v as? [[String: Any]] else { return done([]) }
            done(rows.compactMap { d in
                guard let n = d["name"] as? String, let s = (d["source"] as? String).flatMap(SlashSource.init(rawValue:)) else { return nil }
                return SlashItem(name: n, description: d["description"] as? String ?? "", source: s)
            })
        }
    }

    // MARK: Terminal history (Sessions page)

    func termHistory(_ done: @escaping @MainActor (Result<[TermHistoryEntries], RpcFailure>) -> Void) {
        rpc.call("term_history.entries", [:]) { done($0.map { (($0 as? [[String: Any]]) ?? []).compactMap(TermHistoryEntries.init(json:)) }) }
    }

    func termHistoryFull(key: String, _ done: @escaping @MainActor (Result<TermHistoryEntries?, RpcFailure>) -> Void) {
        rpc.call("term_history.full", ["key": key]) { done($0.map { ($0 as? [String: Any]).flatMap(TermHistoryEntries.init(json:)) }) }
    }

    func termHistoryExport(dest: String, text: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call("term_history.export", ["dest": dest, "text": text]) { done($0.map { _ in () }) }
    }

    func termHistoryDelete(key: String, _ done: @escaping @MainActor (Result<Void, RpcFailure>) -> Void) {
        rpc.call("term_history.delete", ["key": key]) { done($0.map { _ in () }) }
    }

    /// The MCP page: the stored gateway settings (`prefs.get`), a save (`prefs.set`, the daemon is the only writer of the
    /// file) and the newest audit records (`gateway.audit_tail`). Replies go to `GatewayCardLogic`.
    func gatewayMode(_ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) { rpc.call("prefs.get", [:], done: done) }
    /// One write for every changed key; the reply is the whole stored object.
    func savePreferences(_ changed: [String: Any], _ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) { rpc.call("prefs.set", changed, done: done) }
    func gatewayAudit(limit: Int, _ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) { rpc.call("gateway.audit_tail", ["limit": limit], done: done) }

    func gateway(_ method: String, _ arguments: [String: Any], _ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        rpc.call("gateway." + method, arguments, done: done)
    }

    /// The names of the Password Store's entries; nil while it is locked. The daemon's list holds no values.
    func vaultEntries(_ done: @escaping @MainActor ([String]?) -> Void) {
        rpc.call(SSHMethod.vaultList, [:]) { r in
            guard case let .success(v) = r, let rows = v as? [[String: Any]] else { return done(nil) }
            done(rows.compactMap { SecretMeta(json: $0)?.label }.sorted { $0.localizedStandardCompare($1) == .orderedAscending })
        }
    }

    func searchModels(refresh: Bool, _ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        rpc.call("gateway.search_models", ["refresh": refresh], done: done)
    }
    func searchStatus(_ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        rpc.call("gateway.search_status", [:], done: done)
    }
    func testSearchModel(_ done: @escaping @MainActor (Result<Any, RpcFailure>) -> Void) {
        rpc.call("gateway.search_test", [:], done: done)
    }

    func statusline(ptyId: String, _ done: @escaping @MainActor ([String: Any]?) -> Void) {
        rpc.call("statusline.get", ["ptyId": ptyId]) { r in if case let .success(v) = r { done(v as? [String: Any]) } else { done(nil) } }
    }
}

struct TermHistoryEntry: Equatable { var ts: UInt64?; var cmd: String }

struct TermHistoryEntries: Equatable {
    var key: String, name: String, cwd: String, updatedMs: UInt64, total: Int, entries: [TermHistoryEntry]
    init?(json d: [String: Any]) {
        guard let k = d["key"] as? String else { return nil }
        key = k; name = d["name"] as? String ?? ""; cwd = d["cwd"] as? String ?? ""
        updatedMs = (d["updatedMs"] as? NSNumber)?.uint64Value ?? 0; total = (d["total"] as? NSNumber)?.intValue ?? 0
        entries = ((d["entries"] as? [[String: Any]]) ?? []).compactMap { e in
            guard let c = e["cmd"] as? String else { return nil }
            return TermHistoryEntry(ts: (e["ts"] as? NSNumber)?.uint64Value, cmd: c)
        }
    }
}
