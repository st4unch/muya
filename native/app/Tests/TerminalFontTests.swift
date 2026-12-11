// Unit tests of the terminal font choice (Sources/Logic/TerminalFontLogic.swift).

import Foundation

func runTerminalFontTests() {
    test("terminal font list: Default first, bundled family dropped, sorted case-insensitively, no duplicates") {
        let r = TerminalFontLogic.rows(families: ["Menlo", "jetbrains", "JetBrains Mono", "Courier New", "Menlo", "andale Mono", ""])
        check(r == ["Default (JetBrains Mono)", "andale Mono", "Courier New", "jetbrains", "Menlo"], "\(r)")
        check(TerminalFontLogic.rows(families: []) == ["Default (JetBrains Mono)"], "empty")
    }
    test("terminal font accepts: same family, monospace, glyph, advance") {
        check(TerminalFontLogic.accepts(requested: "Menlo", resolvedFamily: "Menlo", monospace: true, hasGlyphM: true, advance: 7.8), "good")
        check(!TerminalFontLogic.accepts(requested: "No Such", resolvedFamily: "Helvetica", monospace: true, hasGlyphM: true, advance: 7.8), "substituted")
        check(!TerminalFontLogic.accepts(requested: "Helvetica", resolvedFamily: "Helvetica", monospace: false, hasGlyphM: true, advance: 7.8), "proportional")
        check(!TerminalFontLogic.accepts(requested: "Menlo", resolvedFamily: "Menlo", monospace: true, hasGlyphM: false, advance: 7.8), "no M glyph")
        check(!TerminalFontLogic.accepts(requested: "Menlo", resolvedFamily: "Menlo", monospace: true, hasGlyphM: true, advance: 0), "advance 0")
        check(!TerminalFontLogic.accepts(requested: "Menlo", resolvedFamily: "Menlo", monospace: true, hasGlyphM: true, advance: 0.9), "advance floors to 0")
        check(!TerminalFontLogic.accepts(requested: "", resolvedFamily: "", monospace: true, hasGlyphM: true, advance: 8), "empty")
    }
    test("terminal font: a real family resolves, an unknown one does not") {
        check(TerminalFontLogic.accepts(family: "Menlo"), "Menlo")
        check(!TerminalFontLogic.accepts(family: "No Such Font 5016"), "unknown")
        check(!TerminalFontLogic.accepts(family: "Helvetica"), "proportional")
    }
}
