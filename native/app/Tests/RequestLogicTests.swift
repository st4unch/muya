import Foundation

func runRequestLogicTests() {
    test("request: tool group scope, quoted reason, and exact answer proof") {
        let base = ["agentId": "a", "agentName": "Test agent", "id": "req", "hash": "shown", "group": "schedules",
                    "reason": "Read \"tonight\"\u{202e}", "scope": "See scheduled tasks."]
        guard let ask = BackgroundToolRequest(json: base, agentID: "a") else { return check(false, "fixture") }
        let card = RequestLogic.tools(ask)
        check(card.kind == .tools && card.owner == "a" && card.title == "Test agent asks for Schedules", "who and group label")
        check(card.facts.first?.label == "Reason" && card.facts.first?.value == "\"Read \\\"tonight\\\"\\u{202e}\"", "untrusted reason is quoted and escaped")
        check(card.facts.contains(.init("Allows", "See scheduled tasks.")) && card.facts.contains { $0.value == "Muya restarts the agent with these tools." }, "scope and restart")
        check(card.approveTitle == "Attach" && card.rejectTitle == "Refuse" && card.facts.contains { $0.value.contains("final for this agent") }, "answer labels and effect")
        check(!card.fits && !card.hidesInCompact("review", full: false) && card.hidesInCompact("approve", full: false)
              && card.hidesInCompact("reject", full: false) && !card.hidesInCompact("reject", full: true), "only Review when compact facts do not fit")
        check(ask.answerParams == ["id": "a", "group": "schedules", "requestId": "req", "hash": "shown"], "answer binds to the exact request")
        for field in ["id", "hash"] {
            let changed = BackgroundToolRequest(json: base.merging([field: "new"]) { $1 }, agentID: "a").map { RequestLogic.tools($0) }
            check(changed != nil && changed?.id != card.id, "changed \(field) is a new card")
        }
        check(BackgroundToolRequest(json: base, agentID: "other") == nil && BackgroundToolRequest(json: base.merging(["hash": ""]) { $1 }, agentID: "a") == nil, "no mismatched owner or missing proof")
    }
    test("agents: tool waits respect the oldest wait and restarting stays in Running") {
        let tool: [String: Any] = ["agentId": "a", "agentName": "Fixture", "id": "req", "hash": "shown", "group": "skills", "scope": "Read skills.", "reason": "Help"]
        func agent(_ state: String, _ kind: String) -> BackgroundAgent? {
            BackgroundAgent(json: ["id": "a", "name": "Fixture", "state": state, "waitsFor": ["kind": kind, "sinceMs": 1000], "toolRequest": tool])
        }
        let waiting = agent("waiting", "tools")
        check(waiting?.stateLabel == "Asks for tools" && waiting?.toolRequest != nil, "tool request shown")
        check(agent("waiting", "engine")?.stateLabel == "Needs permission" && agent("waiting", "store")?.storeWaitSinceMs == 1000, "older waits keep their label")
        guard let restarting = agent("restarting", "tools") else { return check(false, "restarting parses") }
        check(restarting.stateLabel == "Restarting with new tools" && restarting.canStop && restarting.isOpen && restarting.toolRequest == nil, "running, stoppable, no stale card")
        check(AgentRunsLogic.Item.agent(restarting).tab == .running && !AgentRunsLogic.canRunAgain(restarting), "not history or Run again")
        check(BackgroundAgentsLogic.summary([restarting]) == "1 working", "restart counts as working in the summary")
        check(waiting.map { AgentRunsLogic.Item.agent($0).asks } == true, "tool requests call for attention in Running")
    }
    test("request: agents waiting for the store share one Unlock card") {
        func agent(_ id: String, _ name: String, _ state: String, _ kind: String, _ more: Int = 0) -> BackgroundAgent? {
            BackgroundAgent(json: ["id": id, "name": name, "state": state, "waitsFor": ["kind": kind, "sinceMs": 1000, "more": more]])
        }
        let a = agent("a", "Alpha", "waiting", "store", 2)
        let b = agent("b", "Bravo", "waiting", "store")
        let other = [agent("c", "Charlie", "waiting", "tools"), agent("d", "Delta", "working", "store")].compactMap { $0 }
        check(a?.stateLabel == "Waits for the Password Store (+2 more calls)", "row and details show the other calls")
        check(b?.stateLabel == "Waits for the Password Store", "no suffix for one call")
        check(RequestLogic.storeWait(other) == nil, "no store waits, no card")
        let card = RequestLogic.storeWait([b, a].compactMap { $0 } + other)
        check(card?.kind == .store && card?.title == "2 agents wait for the Password Store", "one grouped card")
        check(card?.facts.map(\.value) == ["Alpha", "Bravo"] && card?.extra.map(\.title) == ["Unlock"], "all names and only Unlock")
        check(card?.approveTitle == nil && card?.rejectTitle == nil, "no consent action")
        check(RequestLogic.storeWait([a].compactMap { $0 })?.title == "1 agent waits for the Password Store", "singular notice and title")
    }
    test("request: standing approval requires eligibility, full review, and the shown scope") {
        let base: [String: Any] = ["pending": true, "canAllow": true,
            "definition": ["name": "fixture", "url": "https://SERVICE.example:8443/mcp"],
            "consent": ["definitionHash": "shown"],
            "wants": ["host": "service.example:8443", "network": "internet", "secrets": [["name": "Test entry", "sendAs": "bearer"]]]]
        func make(_ changes: [String: Any] = [:]) -> OperatorRequest? {
            RequestLogic.server(base.merging(changes) { $1 }, who: { _ in nil })
        }
        guard let r = make() else { return check(false, "fixture") }
        check(r.extra.map(\.title) == ["Approve and always allow"] && r.hash == "shown", "daemon eligibility and proof")
        check(r.standingScope?.endpoint == "https://service.example:8443" && r.standingScope?.credentials == "Test entry", "exact port and entry")
        check(r.actions(compact: true).isEmpty && r.actions(compact: false) == r.extra, "full cards only")
        check(!r.actionEnabled("alwaysAllow", reviewed: false, busy: false) && !r.actionEnabled("alwaysAllow", reviewed: true, busy: true)
              && r.actionEnabled("alwaysAllow", reviewed: true, busy: false), "same review and busy gates as Approve")
        let moved = make(["wants": ["host": "service.example:8443", "network": "internet", "secrets": [["name": "Test entry", "was": "Other entry", "sendAs": "bearer"]]]])
        check(moved?.facts.contains { $0.danger && $0.text.contains("Before, it was \"Other entry\".") } == true
              && moved?.standingScope?.credentials == "Test entry (before: Other entry)", "an entry that an agent renamed is shown with its name before")
        check(make(["canAllow": false])?.extra.isEmpty == true && make(["consent": [:]])?.extra.isEmpty == true, "fail closed")
        let none = make(["definition": ["name": "fixture", "url": "https://service.example/mcp"],
                         "wants": ["host": "service.example", "network": "internet", "secrets": []]])
        check(none?.standingScope?.endpoint == "https://service.example:443" && none?.standingScope?.credentials == "no credential", "explicit default port and no credential")
    }
    test("MCP rules: labels, missing entries, and removal scope") {
        let reply = ["rules": [["id": "r1", "host": "service.example", "port": 443,
            "entries": [["id": "e1", "label": "Test entry"], ["id": "gone", "label": NSNull()]],
            "servers": ["first", "second"], "createdAt": "2026-01-01T00:00:00Z"]]]
        guard let rule = McpStandingRule.parse(reply)?.first else { return check(false, "fixture") }
        check(rule.scope.endpoint == "https://service.example:443" && rule.scope.credentials == "Test entry, Missing entry", "no raw entry ID shown")
        check(rule.since != nil && rule.removalMessage.contains("first, second"), "date and affected servers")
        check(McpStandingRule.approvalText(host: "service.example") == "Approved by your rule for service.example", "details copy")
        check(RequestLogic.serverChangeNotice(name: "fixture", added: true, approvalNeeded: false) == "An agent added fixture. Open the server on the MCP page to review it.", "no false approval prompt")
        check(RequestLogic.serverChangeNotice(name: "fixture", added: true, approvalNeeded: true).contains("Approve or reject"), "pending add still prompts")
    }
    test("request: server facts bind the shown consent and describe credential delivery") {
        let row: [String: Any] = ["pending": true, "definition": ["name": "fixture"],
            "addedBy": ["session": "123", "at": "2026-01-01T00:00:00Z"],
            "consent": ["definitionHash": "shown", "at": "2026-01-02T00:00:00Z"],
            "wants": ["host": "service.example", "network": "this Mac", "secrets": [["name": "Test entry", "sendAs": "header Authorization"]]]]
        let r = RequestLogic.server(row, who: { $0 == "123" ? "Named tab" : nil })
        check(r?.id == "server:fixture" && r?.hash == "shown" && r?.who == "Named tab", "stable identity and displayed fingerprint")
        check(r?.title.contains("wants to change") == true, "updated definition")
        check(r?.facts.contains(.init("Network", "this Mac. An agent could be listening here.", danger: true)) == true, "local warning")
        check(r?.facts.contains(.init("Password Store", "Test entry — sent in header Authorization.")) == true, "entry and delivery")
    }
    test("request: long and invisible values must be reviewed; unknown sessions are not shown") {
        let row: [String: Any] = ["pending": true, "definition": ["name": "fixture"], "consent": ["definitionHash": "one"],
            "wants": ["program": "fixture", "args": ["one\u{202e}two", "three\u{034f}four", String(repeating: "x", count: 250)], "secrets": []]]
        let r = RequestLogic.server(row, who: { _ in nil })
        check(r?.fits == false && r?.requiresReveal == true, "not eligible for compact approval")
        check(r?.facts.contains { $0.value.contains("\\u{202e}") } == true, "direction change is readable")
        check(r?.facts.contains { $0.value.contains("\\u{34f}") } == true, "ignorable characters outside the format category are readable")
        check(r?.who == RequestLogic.unknown, "no session identifier")
        check(RequestLogic.server(["pending": false], who: { _ in nil }) == nil, "no unrequested approval")
    }
    test("request: proposed read folders must be shown before approval") {
        let paths = ["/work/server", "/work/shared files"]
        var row: [String: Any] = ["pending": true, "definition": ["name": "fixture", "sandbox": ["paths": paths]],
            "consent": ["definitionHash": "one"], "wants": ["program": "fixture", "args": [String](), "secrets": [[String: Any]]()]]
        check(RequestLogic.server(row, who: { _ in nil })?.approveTitle == nil, "missing read folders block approval")
        row["wants"] = ["program": "fixture", "args": [String](), "secrets": [[String: Any]](), "sandboxPaths": paths]
        let r = RequestLogic.server(row, who: { _ in nil })
        check(r?.facts.filter { $0.label == "May read" }.map(\.value) == paths && r?.approveTitle == "Approve", "each read folder is shown")
    }
    test("request: missing facts or proof never grants a server approval") {
        let base: [String: Any] = ["pending": true, "definition": ["name": "fixture"],
            "wants": ["host": "service.example", "network": "internet", "secrets": []]]
        check(RequestLogic.server(base, who: { _ in nil })?.approveTitle == nil, "a missing hash blocks approval")
        var row = base
        row["consent"] = ["definitionHash": "shown"]
        row["wants"] = ["host": "service.example", "secrets": []]
        check(RequestLogic.server(row, who: { _ in nil })?.approveTitle == nil, "an unknown network blocks approval")
        row["wants"] = ["host": "service.example", "network": "internet", "secrets": [["name": "Test entry"]]]
        check(RequestLogic.server(row, who: { _ in nil })?.approveTitle == nil, "unknown credential delivery blocks approval")
    }
    test("request: new or updated requests cannot reorder those already showing") {
        var order = RequestLogic.Order()
        check(order.update([("server:b", Date(timeIntervalSince1970: 2)), ("ask:a", Date(timeIntervalSince1970: 1))]) == ["ask:a", "server:b"], "oldest first at first sight")
        check(order.update([("server:c", nil), ("server:b", nil), ("ask:a", nil)]) == ["ask:a", "server:b", "server:c"], "existing order stays")
        check(order.update([("server:c", nil), ("server:b", nil)]) == ["server:b", "server:c"], "resolved items drop out")
    }
    test("request: provider review preserves the proposal revision and does not bypass its checks") {
        let base: [String: Any] = ["id": "id", "name": "Fixture", "rev": "shown", "approval": "pending", "auth": "bearer", "models": [["id": "m1"]],
            "baseUrl": "https://service.example/api", "suggestedSecret": "e1", "suggestedSecretName": "Test entry",
            "proposedBy": ["session": "Named tab", "at": 1000]]
        func made(_ change: [String: Any] = [:], place: String? = "internet") -> OperatorRequest? {
            ModelProviderRecord(json: base.merging(change) { $1 }).map { RequestLogic.provider($0, place: place, who: { _ in nil }) }
        }
        guard let r = made() else { return check(false, "fixture") }
        check(r.who == "Named tab" && r.created == Date(timeIntervalSince1970: 1), "display name and timestamp from the proposal")
        check(r.hash == "shown" && r.approveTitle == "Approve" && r.rejectTitle == "Reject", "complete: can be approved")
        check(r.facts.contains(.init("Address", "https://service.example/api")) && r.facts.contains { $0.label == "Password Store" && $0.value.hasPrefix("Test entry") }, "the address and the entry")
        let unasked = made(place: nil)
        check(unasked?.approveTitle == "Approve" && unasked?.facts.contains { $0.label == "Network" && $0.value.hasPrefix("Not looked up yet.") } == true, "nothing is looked up for the card, and it says so")
        check(made(["name": "AI \u{00B7} Address: https://other.example"])?.name.hasPrefix("\u{201C}") == true, "a name that reads like a fact is quoted")
        check(made(["auth": "none", "suggestedSecret": "", "suggestedSecretName": ""])?.approveTitle != nil, "no key needed")
        for (why, one) in [("this Mac", made(place: "this Mac")), ("locked store", made(["suggestedSecretName": ""])),
                           ("a header value", made(["headerNames": ["X-Team"]])), ("plain http", made(["baseUrl": "http://service.example"])), ("no models", made(["models": [[String: Any]]()]))] {
            check(one != nil && one?.approveTitle == nil && one?.rejectTitle == "Reject", "review only: \(why)")
        }
    }
    test("request: the whole address, tabs of other agents, clicks after a change") {
        let row: [String: Any] = ["pending": true, "definition": ["name": "fixture"], "consent": ["definitionHash": "one"],
            "wants": ["host": "shared.example", "address": "https://shared.example/one/mcp", "network": "internet", "secrets": []]]
        check(RequestLogic.server(row, who: { _ in nil })?.facts.first == .init("Address", "https://shared.example/one/mcp"), "with its path")
        check(RequestLogic.tab("codex-tab-3") == "3" && RequestLogic.tab("opencode-tab-12") == "12", "tab number")
        check(RequestLogic.tab("codex-tab-") == nil && RequestLogic.tab("my-tab-x") == nil && RequestLogic.tab("abc") == nil && RequestLogic.tab("-tab-3") == nil, "nothing else")
        let now = Date()
        check(RequestLogic.settled(changed: nil, now: now) && !RequestLogic.settled(changed: now.addingTimeInterval(-0.3), now: now)
            && RequestLogic.settled(changed: now.addingTimeInterval(-0.7), now: now), "a moment without clicks")
    }
}
