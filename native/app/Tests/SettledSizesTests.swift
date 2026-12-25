// Unit tests of when a terminal view's new size reaches its program (Sources/Logic/SettledSizes.swift).

import Foundation

func runSettledSizesTests() {
    let big = (cols: 160, rows: 40)
    test("sizes: a series of changes goes out once, as the last one") {
        var s = SettledSizes()
        for i in 0 ..< 20 { s.want(1, cols: 159 - i, rows: 40, current: big, now: Double(i) * 0.016) }
        check(s.delay(now: 0.31, buttonDown: false)! > 0.08, "waits after the last change")
        check(s.delay(now: 0.5, buttonDown: false) == 0, "settled")
        let out = s.take()
        check(out.count == 1 && out[1]! == (140, 40), "one size: \(out)")
        check(s.delay(now: 9, buttonDown: false) == nil, "nothing left")
    }
    test("sizes: there and back sends nothing") {
        var s = SettledSizes()
        s.want(1, cols: 118, rows: 30, current: big, now: 0)
        s.want(1, cols: 160, rows: 40, current: big, now: 0.05)
        check(s.wanted.isEmpty && s.delay(now: 1, buttonDown: false) == nil, "\(s.wanted)")
    }
    test("sizes: a held mouse button waits for a pause") {
        var s = SettledSizes()
        s.want(1, cols: 118, rows: 30, current: big, now: 0)
        check(s.delay(now: 0.2, buttonDown: true)! > 0.29 && s.delay(now: 0.5, buttonDown: true) == 0 && s.delay(now: 0.2, buttonDown: false) == 0, "pause")
    }
    test("sizes: asking again for the same size does not start the wait again") {
        var s = SettledSizes()
        s.want(1, cols: 118, rows: 30, current: big, now: 0)
        s.want(1, cols: 118, rows: 30, current: big, now: 0.09)
        check(s.delay(now: 0.1, buttonDown: false) == 0, "due")
    }
    test("sizes: covered terminals and moving panels keep what they have") {
        var s = SettledSizes()
        s.cover(true, now: 0)
        s.want(1, cols: 230, rows: 40, current: big, now: 0)
        check(s.delay(now: 60, buttonDown: false) == nil, "covered")
        s.want(1, cols: 160, rows: 40, current: big, now: 60)
        s.cover(false, now: 60)
        check(s.delay(now: 61, buttonDown: false) == nil, "the page went away and nothing changed")
        s.move(true, now: 70)
        s.want(1, cols: 108, rows: 30, current: big, now: 70)
        check(s.delay(now: 75, buttonDown: false) == nil, "the panels are still moving")
        s.move(false, now: 75)
        check(s.delay(now: 75.05, buttonDown: false)! > 0 && s.delay(now: 75.1, buttonDown: false) == 0, "then once")
    }
}
