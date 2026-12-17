// The pure rules of the MCP Gateway card on Resources → MCPs (docs/prd-mcp-gateway-card.md §7, §8): what a
// `prefs.set` reply means, how an audit record reads in a row, and what the list area shows. No AppKit.

import Foundation

struct GatewayRecord: Equatable {
    var ts: String, session: String, sessionVerified: Bool, via: String, tool: String, outcome: String

    init?(json d: [String: Any]) {
        guard let ts = d["ts"] as? String else { return nil }
        self.ts = ts
        session = d["session"] as? String ?? ""
        sessionVerified = d["sessionVerified"] as? Bool ?? false
        via = d["via"] as? String ?? ""
        tool = d["tool"] as? String ?? ""
        outcome = d["outcome"] as? String ?? ""
    }
}

/// One record as the five labels of a card row.
struct GatewayRowText: Equatable { var time: String, session: String, via: String, tool: String, outcome: String }

enum GatewayModeApply: Equatable { case saved, notSaved }

enum GatewayList: Equatable {
    case records([GatewayRecord])
    case unavailable
}

enum GatewayCardLogic {
    static let modes = ["full", "compact"]
    static let shownRecords = 8
    static let unavailableText = "Call list unavailable."
    static let saveErrorText = "Could not save the tool mode."
    static let modeUnavailableText = "Tool mode unavailable"
    static let appliesText = "Applies to sessions started after the change."
    static let emptyText = "No calls recorded yet. In Full mode agents call tools directly, and those calls are not recorded."
    static let helperText = "Compact lists 8 tools; the rest run through run_tool. Permission rules and hooks that name a single muya-mcp tool will not match those calls, and an allow rule for run_tool allows every tool."

    /// Any stored value other than exactly `compact` is Full, which is what the sidecar does with it.
    static func mode(fromPrefs v: Any) -> String? {
        guard let d = v as? [String: Any] else { return nil }
        return d["mcpToolMode"] as? String == "compact" ? "compact" : "full"
    }

    /// A save counts only when the reply carries the requested mode: an older daemon answers success for a key it ignores.
    static func apply(requested: String, reply: Result<Any, RpcFailure>) -> GatewayModeApply {
        guard case let .success(v) = reply, let d = v as? [String: Any], d["mcpToolMode"] as? String == requested else { return .notSaved }
        return .saved
    }

    /// The newest `shownRecords` of a `gateway.audit_tail` reply (newest first); any failure or undecodable reply is `.unavailable`.
    static func list(_ reply: Result<Any, RpcFailure>, limit: Int = shownRecords) -> GatewayList {
        guard case let .success(v) = reply, let d = v as? [String: Any], let raw = d["records"] as? [[String: Any]] else { return .unavailable }
        return .records(Array(raw.compactMap(GatewayRecord.init(json:)).prefix(limit)))
    }

    /// `HH:mm:ss` of `ts` in `timeZone`, with the date in front when it is not `now`'s day there.
    static func format(_ r: GatewayRecord, timeZone: TimeZone, now: Date = Date()) -> GatewayRowText {
        GatewayRowText(time: time(r.ts, timeZone: timeZone, now: now),
                       session: r.sessionVerified ? String(r.session.prefix(8)) : "unverified",
                       via: r.via, tool: r.tool.isEmpty ? "-" : r.tool,
                       outcome: r.outcome.replacingOccurrences(of: "_", with: " "))
    }

    private static func time(_ ts: String, timeZone: TimeZone, now: Date) -> String {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        guard let date = f.date(from: ts) ?? { f.formatOptions = [.withInternetDateTime]; return f.date(from: ts) }() else { return ts }
        var cal = Calendar(identifier: .gregorian); cal.timeZone = timeZone
        let out = DateFormatter()
        out.locale = Locale(identifier: "en_US_POSIX"); out.timeZone = timeZone
        out.dateFormat = cal.isDate(date, inSameDayAs: now) ? "HH:mm:ss" : "MM-dd HH:mm:ss"
        return out.string(from: date)
    }
}

/// What the card holds between calls; a list reply never touches the switch.
struct GatewayCardState: Equatable {
    var mode: String?          // nil: not read yet, or unreadable
    var modeUnavailable = false
    var list: GatewayList?     // nil: loading

    func applying(list reply: Result<Any, RpcFailure>, limit: Int = GatewayCardLogic.shownRecords) -> GatewayCardState {
        var s = self; s.list = GatewayCardLogic.list(reply, limit: limit); return s
    }
}
