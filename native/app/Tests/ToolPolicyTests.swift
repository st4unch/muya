// ToolPolicyTests: the pure rules of the per-server Tools UI (docs/prd-mcp-layout.md, "per-server tools"): the tool_policies payload,
// the states of the tab, the local alias check, defaults to policy, the effective-arguments preview with masking, the reset
// diff, the Test Tool form and the pending call rows.

import Foundation

private func toolJSON(_ name: String, alias: String? = nil, ask: Bool = false, enabled: Bool = true, defaults: [String: Any] = [:],
                      description: String? = nil, state: String = "ok", schema: [String: Any]? = nil) -> [String: Any] {
    let aliasValue: Any = alias ?? NSNull()
    let overrideValue: Any = description ?? NSNull()
    return ["name": name, "description": "Original \(name)", "inputSchema": schema ?? ["type": "object", "properties": [
                "action": ["type": "string", "enum": ["inspect", "large"]], "delayMs": ["type": "integer"], "dry": ["type": "boolean"],
                "apiKey": ["type": "string"], "filter": ["type": "object"]], "required": ["action"]],
            "readOnly": false, "destructive": true, "alias": aliasValue, "effectiveName": alias ?? name,
            "effectiveDescription": description ?? "Original \(name)", "descriptionOverride": overrideValue,
            "enabled": enabled, "ask": ask, "defaults": defaults, "state": state, "problems": state == "ok" ? [String]() : ["bad default"]]
}

private func listing(_ tools: [[String: Any]], stale: Bool = false, discovered: Bool = true) -> ToolPolicyListing {
    ToolPolicyListing(json: ["server": "loc", "identity": "abc", "stale": stale, "relay": false, "discovered": discovered, "tools": tools, "orphaned": [String]()])!
}

func runToolPolicyTests() {
    test("inner rules: listing, mode words, validation and explicit removal") {
        let l = ToolPolicyListing(json: ["server": "nested", "inner": [["id": "docs/read", "mode": "ask"], ["id": "x", "mode": "unknown"]]])!
        check(l.inner == [InnerToolRule(id: "docs/read", mode: .ask)] && listing([]).inner.isEmpty, "listing and older daemon")
        check(InnerToolRule.Mode.allCases.map(\.title) == ["On", "Ask every time", "Off"], "words")
        check(InnerToolRule.valid("docs/Read_1.v2:-") && !InnerToolRule.valid("é") && !InnerToolRule.valid("") && !InnerToolRule.valid(String(repeating: "a", count: 129)), "valid ids")
        let params = InnerToolRule.request(server: "nested", id: "docs/read", mode: nil)
        check(params["mode"] is NSNull && params["name"] as? String == "nested" && params["id"] as? String == "docs/read", "null removes")
    }

    let two = listing([toolJSON("inspect_fixture", alias: "look"), toolJSON("other_tool")])

    test("ToolPolicyTests: the tool_policies payload is read, including overrides and problems") {
        check(two.server == "loc" && two.tools.count == 2 && two.discovered && !two.stale && !two.relay, "listing fields")
        let t = two.tools[0]
        check(t.name == "inspect_fixture" && t.alias == "look" && t.effectiveName == "look" && t.hasOverrides, "alias read")
        check(!two.tools[1].hasOverrides && two.tools[1].alias == nil, "an untouched tool has no overrides")
        let bad = ToolPolicyEntry(json: toolJSON("x", state: "invalid"))!
        check(bad.invalid && bad.problems == ["bad default"], "an invalid policy keeps its problems")
        check(ToolPolicyListing(json: "nope") == nil && ToolPolicyEntry(json: ["description": "no name"]) == nil, "garbage is refused")
    }

    test("ToolPolicyTests: state classification: undiscovered, empty, stale, loading, error, ready") {
        let none = listing([], discovered: false)
        check(ToolPolicyLogic.classify(listing: none, loading: false, error: nil, discoveryRan: false) == .undiscovered, "never discovered")
        check(ToolPolicyLogic.classify(listing: none, loading: false, error: nil, discoveryRan: true) == .empty, "discovered and empty")
        check(ToolPolicyLogic.classify(listing: listing([toolJSON("a")], stale: true), loading: false, error: nil, discoveryRan: false) == .stale, "stale")
        check(ToolPolicyLogic.classify(listing: nil, loading: true, error: nil, discoveryRan: false) == .loading, "loading")
        check(ToolPolicyLogic.classify(listing: two, loading: true, error: nil, discoveryRan: false) == .ready, "cached metadata shows while a reload runs")
        check(ToolPolicyLogic.classify(listing: two, loading: false, error: "Server not found.", discoveryRan: false) == .error("Server not found."), "error wins")
        check(ToolPolicyLogic.classify(listing: two, loading: false, error: nil, discoveryRan: false) == .ready, "ready")
        check(ToolPolicyLogic.refreshBlocked(enabled: false, pending: false)?.contains("turned off") == true, "disabled server explains")
        check(ToolPolicyLogic.refreshBlocked(enabled: true, pending: true)?.contains("approval") == true, "pending server explains")
        check(ToolPolicyLogic.refreshBlocked(enabled: true, pending: false) == nil, "an enabled server can refresh")
    }

    test("ToolPolicyTests: search covers original names and aliases") {
        check(ToolPolicyLogic.filter(two.tools, query: "look").map(\.name) == ["inspect_fixture"], "by alias")
        check(ToolPolicyLogic.filter(two.tools, query: "OTHER").map(\.name) == ["other_tool"], "by original name, any case")
        check(ToolPolicyLogic.filter(two.tools, query: "inspect nomatch").isEmpty, "every word must match")
        check(ToolPolicyLogic.filter(two.tools, query: "  ").count == 2, "blank query lists all")
    }

    test("ToolPolicyTests: local alias validation: regex, own name, collisions") {
        let tools = two.tools
        func p(_ a: String) -> String? { ToolPolicyLogic.aliasProblem(a, tool: "inspect_fixture", among: tools) }
        check(p("") == nil && p("   ") == nil, "empty is no alias")
        check(p("inspect_fixture") == nil, "an alias equal to the tool's own name is no alias")
        check(p("good-Name_1") == nil, "letters, digits, underscore and hyphen")
        check(p("has space") != nil && p("dot.name") != nil && p("ünï") != nil, "bad characters")
        check(p(String(repeating: "a", count: 64)) == nil && p(String(repeating: "a", count: 65)) != nil, "64 characters at most")
        check(p("other_tool")?.contains("already the name") == true, "collision with another tool's original name")
        let withOther = listing([toolJSON("inspect_fixture"), toolJSON("other_tool", alias: "shared")]).tools
        check(ToolPolicyLogic.aliasProblem("shared", tool: "inspect_fixture", among: withOther)?.contains("another tool") == true, "collision with another tool's alias")
        check(ToolPolicyLogic.aliasProblem("shared", tool: "other_tool", among: withOther) == nil, "a tool may keep its own alias")
    }

    test("ToolPolicyTests: parameters of a schema: simple types, enum, sensitive, complex") {
        let (fields, complex) = ToolPolicyLogic.parameters(of: two.tools[0].inputSchema)
        check(fields.map(\.name) == ["action", "apiKey", "delayMs", "dry"], "required first, then by name: \(fields.map(\.name))")
        check(complex == ["filter"], "an object parameter is complex")
        check(fields[0].kind == .enumeration(["inspect", "large"]) && fields[0].required, "enum")
        check(fields[1].sensitive && !fields[2].sensitive, "a credential-looking name is sensitive")
        check(ToolPolicyLogic.testForm(schema: two.tools[0].inputSchema) == nil, "a schema with a complex parameter uses the raw JSON box")
        check(ToolPolicyLogic.testForm(schema: ["type": "object", "properties": ["n": ["type": "integer"]]])?.count == 1, "simple schema uses the form")
        check(ToolPolicyLogic.testForm(schema: ["type": "object"]) == nil, "no parameters: the raw box")
    }

    test("ToolPolicyTests: defaults become a policy: empty omitted, false and 0 kept, typed") {
        let fields = ToolPolicyLogic.parameters(of: two.tools[0].inputSchema).fields
        let r = ToolPolicyLogic.defaults(fields: fields, texts: ["action": "inspect", "delayMs": "0", "dry": "false", "apiKey": "hunter2"])
        check(r.error == nil && r.defaults.count == 3, "sensitive parameter never gets a default: \(r.defaults)")
        check(r.defaults["delayMs"] as? Int == 0, "0 stays 0")
        check((r.defaults["dry"] as? NSNumber).map { CFGetTypeID($0) == CFBooleanGetTypeID() && !$0.boolValue } == true, "false stays a boolean false")
        check(r.defaults["action"] as? String == "inspect" && r.defaults["apiKey"] == nil, "string and sensitive")
        check(ToolPolicyLogic.defaults(fields: fields, texts: ["action": "", "delayMs": "  "]).defaults.isEmpty, "empty text is no default")
        check(ToolPolicyLogic.defaults(fields: fields, texts: ["delayMs": "abc"]).error?.contains("whole number") == true, "an integer must be one")
        check(ToolPolicyLogic.defaults(fields: fields, texts: ["action": "nope"]).error?.contains("one of") == true, "an enum value must be an option")
        check(ToolPolicyLogic.defaults(fields: fields, texts: ["dry": "maybe"]).error != nil, "a boolean is true or false")
        let num = ToolPolicyLogic.ParamField(name: "ratio", kind: .number, required: false, sensitive: false, summary: "")
        check(ToolPolicyLogic.value("2.5", for: num).value as? Double == 2.5 && ToolPolicyLogic.value("3", for: num).value as? Int == 3, "numbers")
        check(ToolPolicyLogic.text(for: true) == "true" && ToolPolicyLogic.text(for: false) == "false" && ToolPolicyLogic.text(for: 7) == "7", "stored values as editor text")
    }

    test("ToolPolicyTests: the save body: null for no alias and an unchanged description") {
        let b = ToolPolicyLogic.policyBody(alias: "  ", description: "Original x", original: "Original x", enabled: true, ask: false, defaults: [:])
        check(b["alias"] is NSNull && b["description"] is NSNull && b["enabled"] as? Bool == true && b["ask"] as? Bool == false, "no overrides")
        let c = ToolPolicyLogic.policyBody(alias: " look ", description: "Look at it", original: "Original x", enabled: false, ask: true, defaults: ["n": 0])
        check(c["alias"] as? String == "look" && c["description"] as? String == "Look at it" && c["ask"] as? Bool == true && c["enabled"] as? Bool == false, "overrides")
        check((c["defaults"] as? [String: Any])?["n"] as? Int == 0, "defaults carried, 0 included")
        check(ToolPolicyLogic.policyBody(alias: "", description: "   ", original: "x", enabled: true, ask: false, defaults: [:])["description"] is NSNull, "blank description is no override")
    }

    test("ToolPolicyTests: effective arguments: explicit wins, including false and 0; masking") {
        let merged = ToolPolicyLogic.effectiveArguments(explicit: ["delayMs": 0, "dry": false], defaults: ["delayMs": 7, "dry": true, "action": "inspect"])
        check(merged["delayMs"] as? Int == 0 && merged["action"] as? String == "inspect", "explicit 0 wins, absent default fills")
        check((merged["dry"] as? Bool) == false, "explicit false wins")
        let m = ToolPolicyLogic.masked(["apiKey": "plain", "name": "ok", "nested": ["password": "p"], "token": "sk-abcdef", "long": String(repeating: "x", count: 300),
                                        "id": "abcdef0123456789abcdef0123456789abcd"]) as? [String: Any]
        check(m?["apiKey"] as? String == ToolPolicyLogic.mask && m?["name"] as? String == "ok", "credential-named values are hidden")
        check((m?["nested"] as? [String: Any])?["password"] as? String == ToolPolicyLogic.mask, "nested too")
        check((m?["long"] as? String)?.count == 201, "long text is cut")
        check(m?["id"] as? String == ToolPolicyLogic.mask, "a secret-looking token is hidden")
        let text = ToolPolicyLogic.preview(explicit: ["apiKey": "hunter2"], defaults: ["action": "inspect"])
        check(!text.contains("hunter2") && text.contains("inspect"), "the preview never shows a sensitive value")
    }

    test("ToolPolicyTests: reset lists exactly what changes") {
        let full = ToolPolicyEntry(json: toolJSON("t", alias: "look", ask: true, enabled: false, defaults: ["delayMs": 7, "dry": false], description: "Mine"))!
        let lines = ToolPolicyLogic.resetChanges(full)
        check(lines.count == 6, "alias, description, enabled, ask, two defaults: \(lines)")
        check(lines.contains { $0.contains("\"look\"") } && lines.contains { $0.contains("delayMs") && $0.contains("7") } && lines.contains { $0.contains("dry") && $0.contains("false") }, "names the values")
        check(ToolPolicyLogic.resetChanges(ToolPolicyEntry(json: toolJSON("t"))!).isEmpty, "nothing to reset")
    }

    test("ToolPolicyTests: Test Tool: arguments, raw JSON, warnings, results, errors") {
        let fields = ToolPolicyLogic.parameters(of: ["type": "object", "properties": ["n": ["type": "integer"], "s": ["type": "string"], "b": ["type": "boolean"]]]).fields
        let a = ToolPolicyLogic.testArguments(fields: fields, texts: ["n": "0", "s": "", "b": "false"])
        check(a.error == nil && a.arguments["n"] as? Int == 0 && a.arguments["s"] == nil && (a.arguments["b"] as? Bool) == false, "form arguments keep 0 and false, drop empty")
        check(ToolPolicyLogic.rawArguments("[1]").error != nil && ToolPolicyLogic.rawArguments("{").error != nil, "raw JSON must be an object")
        check(ToolPolicyLogic.rawArguments("").arguments.isEmpty && ToolPolicyLogic.rawArguments("{\"a\": 1}").arguments["a"] as? Int == 1, "raw JSON read")
        check(ToolPolicyLogic.sideEffectWarning(two.tools[0]).contains("destructive"), "destructive wording")
        var safe = ToolPolicyEntry(json: toolJSON("r"))!; safe.destructive = false; safe.readOnly = true
        check(ToolPolicyLogic.sideEffectWarning(safe).contains("read-only"), "read-only wording")
        safe.readOnly = false
        check(ToolPolicyLogic.sideEffectWarning(safe).contains("not marked read-only"), "unknown side effects")
        let result: [String: Any] = ["content": [["type": "text", "text": "hello"], ["type": "image"]], "isError": false]
        check(ToolPolicyLogic.resultText(result) == "hello\n[image]" && !ToolPolicyLogic.resultFailed(result), "text parts")
        check(ToolPolicyLogic.resultText(["content": [Any](), "structuredContent": ["calls": 1]]).contains("\"calls\" : 1"), "structured content when no text")
        check(ToolPolicyLogic.resultText(["content": [["type": "text", "text": String(repeating: "x", count: 5000)]]]).contains("1000 more characters"), "long results are cut")
        check(ToolPolicyLogic.durationText(NSNumber(value: 12)) == "12 ms" && ToolPolicyLogic.durationText(NSNumber(value: 2500)) == "2.5 s", "duration")
        check(ToolPolicyLogic.testErrorText("tool_disabled: off").contains("Turn Enabled on"), "disabled error is actionable")
        check(ToolPolicyLogic.testErrorText("approval_timeout: x").contains("answer the request"), "timeout error is actionable")
        check(ToolPolicyLogic.testErrorText("bad: defaults must be an object.") == "defaults must be an object.", "bad shows the server's words")
    }

    test("ToolPolicyTests: pending calls: parse, expiry, activity detail") {
        let payload: [String: Any] = ["calls": [["id": "c1", "server": "loc", "tool": "inspect_fixture", "alias": "look", "session": "abcdefghijklmnop",
                                                "arguments": ["apiKey": ToolPolicyLogic.mask, "n": 1], "hash": "h1", "expiresAt": "2026-12-17T10:00:30.123456+00:00"]]]
        let calls = ToolPolicyLogic.parseCalls(payload)
        check(calls.count == 1 && calls[0].hash == "h1" && calls[0].title == "loc.look (inspect_fixture)", "parsed: \(calls)")
        check(RequestLogic.call(calls[0], who: { _ in nil }).who == RequestLogic.unknown, "the caller’s session id is not displayed")
        let base = ToolPolicyLogic.date("2026-12-17T10:00:00+00:00")!
        check(calls[0].expiresAt == base.addingTimeInterval(30), "fractional seconds and an offset parse")
        check(ToolPolicyLogic.live(calls, now: base).count == 1 && ToolPolicyLogic.live(calls, now: base.addingTimeInterval(31)).isEmpty, "expired rows are hidden")
        check(ToolPolicyLogic.expiryText(calls[0], now: base) == "Expires in 30 s" && ToolPolicyLogic.expiryText(calls[0], now: base.addingTimeInterval(-60)) == "Expires in 1 min 30 s", "countdown text")
        check(ToolPolicyLogic.parseCalls(["calls": [["id": "x"]]]).isEmpty, "a row without a hash is not shown (it could not be answered)")
        check(ToolPolicyLogic.activityDetail(["tool": "inspect_fixture", "canonicalTool": "loc.inspect_fixture", "decision": "deny"]).contains("decision: deny"), "decision shown")
        check(ToolPolicyLogic.activityDetail(["tool": "look", "server": "loc", "canonicalTool": "inspect_fixture", "decision": "allow"]) == "alias for inspect_fixture", "an aliased call names the tool it stood for (bare canonical)")
        check(ToolPolicyLogic.activityDetail(["tool": "look", "server": "loc", "canonicalTool": "loc.inspect_fixture"]) == "alias for inspect_fixture", "and with the server in front")
        let aliased: [String: Any] = ["tool": "look", "server": "loc", "canonicalTool": "inspect_fixture", "outcome": "ok"]
        let plain: [String: Any] = ["tool": "other", "server": "loc", "outcome": "ok"]
        check(McpPageLogic.activity([aliased, plain], tool: "inspect_fixture", failuresOnly: false).count == 1, "filtering by the original name keeps calls made by alias")
        check(McpPageLogic.activity([aliased, plain], tool: "look", failuresOnly: false).count == 1 && McpPageLogic.activity([aliased, plain], tool: "other", failuresOnly: false).count == 1, "and by the alias or another tool")
        check(ToolPolicyLogic.activityDetail(["tool": "inspect_fixture", "server": "loc", "canonicalTool": "inspect_fixture", "decision": "allow"]).isEmpty, "plain allow of an unaliased call shows nothing")
        let width = McpPageLogic.drawerWidth
        check(width(1200, false, true) == 560 && width(1100, false, false) == 380 && width(2400, false, false) == 480 && width(1500, false, false) == 450, "beside the table 380 to 480, 560 for Tools")
        check(width(650, true, false) == 650 && width(900, true, true) == 405 && width(1040, true, false) == 468, "over the table, the whole width when that is narrow")
    }
}
