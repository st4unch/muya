import Foundation

/// The order in which Tab goes over the parts of one container: rows from top to bottom, inside a row from left to right.
/// Parts that stand beside each other (at least half of the lower one's height shared) are one row, so of two columns the
/// left one is walked to its end first. `rects` have their origin at the top left.
enum KeyOrder {
    static func sorted(_ rects: [CGRect]) -> [Int] {
        var left = rects.indices.sorted { (rects[$0].minY, rects[$0].minX, $0) < (rects[$1].minY, rects[$1].minX, $1) }
        var out: [Int] = []
        while let first = left.first {
            let r = rects[first]
            let row = left.filter { i in
                let o = rects[i], shared = min(r.maxY, o.maxY) - max(r.minY, o.minY)
                return i == first || (shared > 0 && shared >= min(r.height, o.height) / 2)
            }
            out += row.sorted { (rects[$0].minX, $0) < (rects[$1].minX, $1) }
            left.removeAll(where: row.contains)
        }
        return out
    }

    /// The stop after (or before) `current` of `count`; without a current one the first (or the last). Goes round at the ends.
    static func next(_ current: Int?, count: Int, back: Bool) -> Int? {
        guard count > 0 else { return nil }
        guard let current else { return back ? count - 1 : 0 }
        return (current + (back ? count - 1 : 1)) % count
    }
}
