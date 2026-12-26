// The sizes the terminal views want for their sessions, held until the layout has come to rest. A program that repaints itself
// in the normal screen (Claude without its full-screen mode) leaves one more copy of its screen in the scrollback with every
// size it is told, so a drag, a panel that comes and goes or a page over the terminal must not reach it as a series of sizes.

import Foundation

struct SettledSizes {
    /// The layout counts as settled this long after its last change; while the mouse button is still down, a pause counts.
    static let quiet = 0.1, pause = 0.5

    private(set) var wanted: [UInt64: (cols: Int, rows: Int)] = [:]
    private var changed = 0.0
    /// A page, the Files screen or an open file covers the terminals: what they would get now is not what they are shown with.
    private(set) var covered = false
    /// The window is being resized and the panels have not taken their places for the new width yet.
    private(set) var moving = false

    /// `current`: the size the session has, or was last told.
    mutating func want(_ id: UInt64, cols: Int, rows: Int, current: (cols: Int, rows: Int), now: Double) {
        if current == (cols, rows) { wanted[id] = nil; return }
        if let w = wanted[id], w == (cols, rows) { return }
        wanted[id] = (cols, rows)
        changed = now
    }

    mutating func cover(_ on: Bool, now: Double) { if covered != on { covered = on; changed = now } }
    mutating func move(_ on: Bool, now: Double) { if moving != on { moving = on; changed = now } }
    mutating func forget() { wanted = [:] }

    /// Seconds until the sizes may go out; nil = not before `cover` or `move` ends, or nothing to send.
    func delay(now: Double, buttonDown: Bool) -> Double? {
        guard !wanted.isEmpty, !covered, !moving else { return nil }
        return max(0, changed + (buttonDown ? Self.pause : Self.quiet) - now)
    }

    mutating func take() -> [UInt64: (cols: Int, rows: Int)] {
        defer { wanted = [:] }
        return wanted
    }
}
