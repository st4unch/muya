// GatewayCardTests: the pure rules of the MCP Gateway card (docs/prd-mcp-gateway-card.md AC-8).

import Foundation

func runGatewayCardTests() {
    test("GatewayCardTests: apply, row format, newest eight and the failed list") {
        let L = GatewayCardLogic.self
        check(L.apply(requested: "compact", reply: .success(["mcpToolMode": "compact", "keepRunningInBackground": true])) == .saved, "matching reply saves")
        check(L.apply(requested: "compact", reply: .success(["keepRunningInBackground": true])) == .notSaved, "reply without the key")
        check(L.apply(requested: "compact", reply: .success(["mcpToolMode": "full"])) == .notSaved, "another value")
        check(L.apply(requested: "compact", reply: .failure(RpcFailure(message: "x"))) == .notSaved, "failure")

        let rec: [String: Any] = ["ts": "2026-12-10T08:05:09.123Z", "session": String(repeating: "a", count: 36), "sessionVerified": false, "via": "run_tool", "tool": "", "outcome": "tool_error"]
        let utc = TimeZone(identifier: "UTC")!
        let now = ISO8601DateFormatter().date(from: "2026-12-10T12:00:00Z")!
        let r = GatewayRecord(json: rec)!
        check(L.format(r, timeZone: utc, now: now) == GatewayRowText(time: "08:05:09", session: "unverified", via: "run_tool", tool: "-", outcome: "tool error"), "row text")
        var verified = rec; verified["sessionVerified"] = true; verified["tool"] = "ssh_run"
        check(L.format(GatewayRecord(json: verified)!, timeZone: utc, now: now).session == "aaaaaaaa", "first 8 characters")

        let twelve: [[String: Any]] = (0..<12).map { i in var d = rec; d["tool"] = "t\(i)"; return d }
        guard case let .records(kept) = L.list(.success(["records": twelve])) else { check(false, "list decodes"); return }
        check(kept.count == 8 && kept.first?.tool == "t0" && kept.last?.tool == "t7", "newest 8 kept")

        let before = GatewayCardState(mode: "compact", modeUnavailable: false, list: nil)
        let after = before.applying(list: .failure(RpcFailure(message: "unknown method")))
        check(after.list == .unavailable && L.unavailableText == "Call list unavailable.", "failed list")
        check(after.mode == "compact" && !after.modeUnavailable, "switch state left as it was")
        check(before.applying(list: .success(["nope": 1])).list == .unavailable, "undecodable reply")
    }
}
