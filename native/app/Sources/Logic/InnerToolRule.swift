import Foundation

struct InnerToolRule: Equatable {
    enum Mode: String, CaseIterable {
        case on, ask, off
        var title: String {
            switch self { case .on: "On"; case .ask: "Ask every time"; case .off: "Off" }
        }
    }
    static let heading = "Tools behind this gateway"
    static let help = "A rule for one tool behind this server, by its id. Without a rule the setting of the server's run tool applies."
    static let invalidID = "Use 1 to 128 letters, digits or _ . : / -"

    let id: String
    let mode: Mode

    init(id: String, mode: Mode) { self.id = id; self.mode = mode }
    init?(json: [String: Any]) {
        guard let id = json["id"] as? String, Self.valid(id), let raw = json["mode"] as? String, let mode = Mode(rawValue: raw) else { return nil }
        self.init(id: id, mode: mode)
    }

    /// Mirrors the daemon's advisory id check; the daemon still validates and binds the rule.
    static func valid(_ id: String) -> Bool {
        (1...128).contains(id.utf8.count) && id.utf8.allSatisfy {
            (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || "_.:/-".utf8.contains($0)
        }
    }

    static func request(server: String, id: String, mode: Mode?) -> [String: Any] {
        // The current RPC binds to the server definition in the daemon; it takes no fingerprint.
        ["name": server, "id": id, "mode": mode.map { $0.rawValue as Any } ?? NSNull()]
    }
}
