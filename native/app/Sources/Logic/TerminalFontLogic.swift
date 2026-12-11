// The terminal font family choice (ui5016 D8, D10): the list of offered families and the one check that decides whether a
// family may be used as the terminal font. The pure parts are unit tested (Tests/TerminalFontTests.swift); the CoreText
// part answers the same check for a real family name.

import CoreText
import Foundation

public enum TerminalFontLogic {
    public static let defaultLabel = "Default (JetBrains Mono)"
    public static let bundledFamily = "JetBrains Mono"

    /// The rows of the FONTS list: the default first, then every other family once, sorted case-insensitively. The bundled
    /// JetBrains Mono family is the default row, so it is not listed a second time.
    public static func rows(families: [String]) -> [String] {
        var seen = Set<String>()
        let rest = families.filter { $0 != bundledFamily && !$0.isEmpty && seen.insert($0).inserted }
            .sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
        return [defaultLabel] + rest
    }

    /// The decision of D10. CoreText substitutes silently for an unknown family, so the resolved family must be the requested
    /// one, fixed-pitch, with a glyph for "M" and a floored advance of at least 1 (a zero cell width would crash the renderer).
    public static func accepts(requested: String, resolvedFamily: String?, monospace: Bool, hasGlyphM: Bool, advance: Double) -> Bool {
        guard !requested.isEmpty, resolvedFamily == requested, monospace, hasGlyphM else { return false }
        return advance.isFinite && advance.rounded(.down) >= 1
    }

    /// The regular face of `family`, or nil when CoreText would have to substitute or the face is unusable.
    public static func font(family: String, size: CGFloat) -> CTFont? {
        guard !family.isEmpty else { return nil }
        let d = CTFontDescriptorCreateWithAttributes([kCTFontFamilyNameAttribute: family] as CFDictionary)
        let f = CTFontCreateWithFontDescriptor(d, size, nil)
        var glyph = CGGlyph(0)
        var ch = UniChar(77)   // "M"
        let has = CTFontGetGlyphsForCharacters(f, &ch, &glyph, 1) && glyph != 0
        var adv = CGSize.zero
        if has { CTFontGetAdvancesForGlyphs(f, .horizontal, &glyph, &adv, 1) }
        let ok = accepts(requested: family, resolvedFamily: CTFontCopyFamilyName(f) as String,
                         monospace: CTFontGetSymbolicTraits(f).contains(.traitMonoSpace), hasGlyphM: has, advance: Double(adv.width))
        return ok ? f : nil
    }

    public static func accepts(family: String) -> Bool { font(family: family, size: 13) != nil }
}
