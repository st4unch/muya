// Tests for Sources/Logic/DocFormat.swift: JSON(C), markup and CSS formatting, idempotence and failure positions.

private func fmt(_ s: String, _ l: SyntaxLanguage, _ indent: String = "  ") -> String {
    if case .success(let out) = DocFormat.format(s, language: l, indent: indent) { return out }
    return "<<FAILED>>"
}

private func failure(_ s: String, _ l: SyntaxLanguage) -> DocFormat.Failure? {
    if case .failure(let f) = DocFormat.format(s, language: l, indent: "  ") { return f }
    return nil
}

func runFormatTests() {
    test("format: only JSON, markup and CSS are supported; everything else refuses") {
        for l in [SyntaxLanguage.json, .html, .css] { check(DocFormat.supports(l), "\(l) supported") }
        for l in [SyntaxLanguage.swift, .rust, .python, .yaml, .javascript, .typescript, .shell, .plain, .toml, .sql, .markdown] {
            check(!DocFormat.supports(l), "\(l) not supported")
        }
        let f = failure("let x = 1", .swift)
        check(f?.message == "No formatter for Swift", "message \(String(describing: f?.message))")
    }

    test("json: pretty print, one element per line, empty containers stay short") {
        let out = fmt(#"{"a":1,"b":[1,2,{"c":null}],"e":{},"f":[]}"#, .json)
        let want = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2,\n    {\n      \"c\": null\n    }\n  ],\n  \"e\": {},\n  \"f\": []\n}\n"
        check(out == want, "got \(out)")
        check(fmt("{\"a\":[1]}", .json, "\t") == "{\n\t\"a\": [\n\t\t1\n\t]\n}\n", "tab indent")
        check(fmt("{\"a\":[1]}", .json, "    ").contains("\n    \"a\": [\n        1\n"), "4-space indent")
    }

    test("json: key order is the source order on a 10-key object") {
        let keys = ["zeta", "alpha", "mid", "k4", "b", "a", "k7", "Z", "A", "k10"]
        let src = "{" + keys.map { "\"\($0)\":\(keys.firstIndex(of: $0)!)" }.joined(separator: ",") + "}"
        let out = fmt(src, .json)
        let got = out.split(separator: "\n").dropFirst().dropLast().map { $0.trimmingCharacters(in: .whitespaces).split(separator: "\"")[0] }
        check(got.map(String.init) == keys, "order \(got)")
    }

    test("json: literals, escapes and numbers are copied byte for byte") {
        let src = #"{"u":"\u00e7 ç \\ \" \/","n":[1e400,-0,1.50,0.1E+2,-0.0e-0]}"#
        let out = fmt(src, .json)
        for piece in [#""\u00e7 ç \\ \" \/""#, "1e400", "-0,", "1.50", "0.1E+2", "-0.0e-0"] {
            check(out.contains(piece), "kept \(piece)")
        }
    }

    test("json: deep nesting indents one step per level") {
        let out = fmt("[[[[1]]]]", .json)
        check(out == "[\n  [\n    [\n      [\n        1\n      ]\n    ]\n  ]\n]\n", "got \(out)")
    }

    test("json: JSONC comments survive on their own line and trailing commas are dropped") {
        let src = "// head\n{\"a\":1, // note\n/* block */ \"b\":[1,2,],}\n"
        let out = fmt(src, .json)
        check(out == "// head\n{\n  \"a\": 1,\n  // note\n  /* block */\n  \"b\": [\n    1,\n    2\n  ]\n}\n", "got \(out)")
    }

    test("json: CRLF, trailing whitespace and one trailing newline") {
        let out = fmt("{ \"a\" : 1 }  \r\n\r\n\r\n", .json)
        check(out == "{\n  \"a\": 1\n}\n", "got \(out.debugDescription)")
        check(!out.contains("\r"), "no CR")
    }

    test("json: broken input fails with a 1-based position and never mangles") {
        let cases: [(String, Int, Int)] = [
            ("{\"a\":\"x", 1, 6),             // unterminated string, at the opening quote
            ("{\"a\":1 /* x", 1, 8),          // unterminated comment
            ("{\"a\":}", 1, 6),               // missing value, at the }
            ("{\"a\":1}\n{\"b\":2}", 2, 1),   // garbage after the top-level value
            ("[1,,2]", 1, 4),                 // double comma
            ("{\"a\":1", 1, 7),               // unterminated object, at end of input
            ("{\n  \"a\": tru\n}", 2, 8),     // bad literal
        ]
        for (src, line, col) in cases {
            let f = failure(src, .json)
            check(f != nil, "fails: \(src.debugDescription)")
            check(f?.line == line && f?.column == col, "position of \(src.debugDescription): \(String(describing: f))")
        }
    }

    test("markup: one element per line with nested indent, short text stays inline") {
        let out = fmt("<ul><li>a</li><li>b</li></ul>", .html)
        check(out == "<ul>\n  <li>a</li>\n  <li>b</li>\n</ul>\n", "got \(out)")
        check(fmt("<a>x</a>", .html) == "<a>x</a>\n", "text-only element stays on one line")
        check(fmt("<a>  x \n y </a>", .html) == "<a>x y</a>\n", "whitespace collapsed inside")
        check(fmt("<a>\n</a>", .html) == "<a></a>\n", "empty element")
    }

    test("markup: attributes keep order, quotes and self-closing form") {
        let tag = #"<img src='a.png' alt="x &amp; y" data-b=1 class="z" />"#
        let out = fmt("<div>\(tag)<br/><input disabled></div>", .html)
        check(out.contains("  \(tag)\n"), "tag verbatim: \(out)")
        check(out.contains("  <br/>\n") && out.contains("  <input disabled>\n"), "void and self-closing kept: \(out)")
    }

    test("markup: comments, CDATA, doctype and processing instructions are verbatim") {
        let src = "<?xml version=\"1.0\"?>\n<!DOCTYPE r [<!ENTITY e \"x>y\">]>\n<r><!-- a\n  b --><c><![CDATA[ <x> & ]]></c><?pi data?></r>"
        let out = fmt(src, .html)
        for piece in ["<?xml version=\"1.0\"?>", "<!DOCTYPE r [<!ENTITY e \"x>y\">]>", "<!-- a\n  b -->", "<c><![CDATA[ <x> & ]]></c>", "<?pi data?>"] {
            check(out.contains(piece), "kept \(piece.debugDescription)")
        }
    }

    test("markup: pre, script, style and textarea content is byte-identical") {
        let pre = "<pre>  line1\n    <b>x</b>  \n\tline3</pre>"
        let script = "<script>\nif (a < b && c) { x = \"</p>\"; }\n</script>"
        let style = "<style>\na>b { color: red }\n</style>"
        let ta = "<textarea>\n  keep  \n</textarea>"
        let out = fmt("<div>\(pre)\(script)\(style)\(ta)</div>", .html)
        for piece in ["  line1\n    <b>x</b>  \n\tline3", "\nif (a < b && c) { x = \"</p>\"; }\n", "\na>b { color: red }\n", "\n  keep  \n"] {
            check(out.contains(piece), "raw kept \(piece.debugDescription)")
        }
    }

    test("markup: mixed text and inline tags never gain whitespace") {
        let out = fmt("<p>Hello <b>big</b>, world<i>!</i></p>", .html)
        check(out == "<p>Hello <b>big</b>, world<i>!</i></p>\n", "got \(out)")
    }

    test("markup: svg and xml documents format; explicitly closed void names stay elements") {
        let svg = fmt("<svg xmlns=\"http://www.w3.org/2000/svg\"><g><path d=\"M0 0\"/><text>hi</text></g></svg>", .html)
        check(svg == "<svg xmlns=\"http://www.w3.org/2000/svg\">\n  <g>\n    <path d=\"M0 0\"/>\n    <text>hi</text>\n  </g>\n</svg>\n", "svg \(svg)")
        let rss = fmt("<?xml version=\"1.0\"?><channel><link>http://x</link></channel>", .html)
        check(rss.contains("  <link>http://x</link>"), "rss link \(rss)")
    }

    test("markup: CRLF, trailing whitespace, single trailing newline") {
        let out = fmt("<a>\r\n  <b>x</b>   \r\n</a>\r\n\r\n", .html)
        check(out == "<a>\n  <b>x</b>\n</a>\n", "got \(out.debugDescription)")
    }

    test("markup: broken input fails with a position") {
        let cases: [(String, Int, Int)] = [
            ("<a></b>", 1, 4),                  // mismatched close, at </b>
            ("<a>\n  <b>x</b>\n", 1, 1),        // unclosed <a>
            ("<a><b>", 1, 4),                   // innermost unclosed
            ("<a href=\"x>", 1, 1),             // unclosed tag / quote
            ("<a><!-- x </a>", 1, 4),           // unterminated comment
            ("x</a>", 1, 2),                    // stray close
            ("<script>var a;", 1, 1),           // unterminated raw element
        ]
        for (src, line, col) in cases {
            let f = failure(src, .html)
            check(f != nil, "fails: \(src.debugDescription)")
            check(f?.line == line && f?.column == col, "position of \(src.debugDescription): \(String(describing: f))")
        }
    }

    test("css: one declaration per line, braces indented, at-rules nest, comments kept") {
        let src = "/* top */\na{color:red;margin:0}\n@media (max-width:100px){b{x:url(data:a;b);y:\"a;b\"}}"
        let out = fmt(src, .css)
        let want = "/* top */\na {\n  color:red;\n  margin:0\n}\n@media (max-width:100px) {\n  b {\n    x:url(data:a;b);\n    y:\"a;b\"\n  }\n}\n"
        check(out == want, "got \(out)")
        check(fmt("a{b:c}", .css, "\t") == "a {\n\tb:c\n}\n", "tab indent")
    }

    test("css: blank line between rules survives, CRLF and trailing whitespace go") {
        let out = fmt("a { x: 1; }  \r\n\r\n\r\n\r\nb { y: 2; }\r\n", .css)
        check(out == "a {\n  x: 1;\n}\n\nb {\n  y: 2;\n}\n", "got \(out.debugDescription)")
    }

    test("css: broken input fails with a position") {
        let cases: [(String, Int, Int)] = [
            ("a { b: \"x }", 1, 8),     // unterminated string
            ("a { /* x", 1, 5),         // unterminated comment
            ("a { b: c;", 1, 3),        // unclosed brace
            ("a {}\n}", 2, 1),          // stray brace
        ]
        for (src, line, col) in cases {
            let f = failure(src, .css)
            check(f != nil, "fails: \(src.debugDescription)")
            check(f?.line == line && f?.column == col, "position of \(src.debugDescription): \(String(describing: f))")
        }
    }

    test("format: idempotent for JSON, markup and CSS") {
        let samples: [(SyntaxLanguage, String)] = [
            (.json, "// c\n{\"a\":[1,2,{\"b\":\"ç\"}],\"c\":{},/* x */\"d\":[],}"),
            (.html, "<!DOCTYPE html><html><head><style>\n a{b:c}\n</style></head><body><p>Hi <b>x</b>.</p><pre>  a\n b </pre><ul><li>1</li><!-- c --><li><br></li></ul><script>\nvar x=1;\n</script></body></html>"),
            (.html, "<?xml version=\"1.0\"?><svg><g><path d=\"M0 0\"/><text> hi </text></g></svg>"),
            (.css, "a{b:c;d:e}\n\n\n@media x{/* c */ p{q:r}}"),
        ]
        for (lang, src) in samples {
            let once = fmt(src, lang)
            check(once != "<<FAILED>>", "\(lang) formats")
            check(fmt(once, lang) == once, "\(lang) idempotent")
            check(fmt(once, lang, "    ") == fmt(fmt(once, lang, "    "), lang, "    "), "\(lang) idempotent at 4 spaces")
        }
    }
}
