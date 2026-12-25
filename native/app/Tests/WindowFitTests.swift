// Unit tests of bringing a window onto a smaller display (Sources/Logic/WindowFit.swift).

import CoreGraphics
import Foundation

func runWindowFitTests() {
    let laptop = NSRect(x: 0, y: 70, width: 1512, height: 875), least = NSSize(width: 760, height: 420)
    test("fit: a window from a large display fills the smaller one") {
        let f = WindowFit.frame(NSRect(x: 300, y: -200, width: 2200, height: 1300), in: laptop, least: least)
        check(f == laptop, "\(String(describing: f))")
    }
    test("fit: a window that fits is moved, not resized") {
        let f = WindowFit.frame(NSRect(x: 1300, y: 600, width: 1120, height: 732), in: laptop, least: least)
        check(f == NSRect(x: 392, y: 213, width: 1120, height: 732), "\(String(describing: f))")
        check(WindowFit.frame(NSRect(x: 100, y: 100, width: 1120, height: 732), in: laptop, least: least) == nil, "inside: nothing to do")
    }
    test("fit: the top edge stays when only the height shrinks") {
        let f = WindowFit.frame(NSRect(x: 0, y: -55, width: 1000, height: 900), in: laptop, least: least)
        check(f == NSRect(x: 0, y: 70, width: 1000, height: 875), "\(String(describing: f))")
    }
    test("fit: after a drag only a window that is too large changes") {
        check(WindowFit.frame(NSRect(x: 1300, y: 200, width: 900, height: 600), in: laptop, onlyTooLarge: true) == nil, "hangs over the edge on purpose")
        check(WindowFit.frame(NSRect(x: 900, y: 200, width: 1900, height: 600), in: laptop, onlyTooLarge: true)?.width == 1512, "too wide")
    }
    test("fit: a screen below the smallest size keeps the title bar") {
        let f = WindowFit.frame(NSRect(x: 0, y: 0, width: 900, height: 700), in: NSRect(x: 0, y: 0, width: 700, height: 400), least: least)
        check(f == NSRect(x: 0, y: -20, width: 760, height: 420), "\(String(describing: f))")
    }
    test("fit: a sheet is no higher than its window") {
        check(WindowFit.sheetHeight(720, window: 700) == 700 && WindowFit.sheetHeight(490, window: 700) == 490 && WindowFit.sheetHeight(720, window: 380) == 420, "heights")
    }
}
