// The Configuration area (docs/prd-agent-model-providers.md): it reads the same example answers as the daemon's tests
// (AC-66) and builds the requests the daemon accepts.

import Foundation

private let exampleDir = ProcessInfo.processInfo.environment["MUYA_CONFIG_RPC_DIR"] ?? "../crates/muyad/tests/fixtures/config-rpc"
private func example(_ name: String) -> Any? {
    FileManager.default.contents(atPath: "\(exampleDir)/\(name)").flatMap { try? JSONSerialization.jsonObject(with: $0, options: [.fragmentsAllowed]) }
}
private func object(_ name: String) -> [String: Any] { example(name) as? [String: Any] ?? [:] }
private func parsed(_ json: String) -> Any { try! JSONSerialization.jsonObject(with: Data(json.utf8), options: [.fragmentsAllowed]) }
private func sorted(_ v: Any) -> String { String(decoding: try! JSONSerialization.data(withJSONObject: v, options: [.sortedKeys]), as: UTF8.self) }

private func config(_ over: [String: Any] = [:], providers: [[String: Any]]? = nil) -> AgentConfig {
    var j = object("get.json")
    if let providers { j["providers"] = providers }
    j.merge(over) { $1 }
    return AgentConfig(reply: j)!
}
private func record(_ over: [String: Any] = [:]) -> ModelProviderRecord {
    let base = (object("get.json")["providers"] as? [[String: Any]])?.first ?? [:]
    return ModelProviderRecord(json: base.merging(over) { $1 })!
}

func runAgentConfigTests() {
    test("new agent tools: unanswered is not the same as keeping defaults off") {
        check(config().defaultTools == nil && config(["defaultTools": NSNull()]).defaultTools == nil, "unanswered")
        check(config(["defaultTools": [String]()]).defaultTools == [], "answered, both off")
        check(config(["defaultTools": ["ssh", "mcp", "all", "mcp", "skills"]]).defaultTools == ["mcp", "skills"], "only the two supported defaults")
    }
    test("new agent tools: the question is asked until answered, never of a daemon without the setting") {
        check(config(["defaultTools": NSNull()]).asksDefaultTools, "unanswered")
        check(!config(["defaultTools": [String]()]).asksDefaultTools && !config(["defaultTools": ["mcp"]]).asksDefaultTools, "answered")
        check(!AgentToolDefaults.asks([:], readOnly: false), "older daemon")
        check(!config(["defaultTools": NSNull(), "readOnly": "The file cannot be read."]).asksDefaultTools, "cannot save")
    }
    test("new agent tools: tick words and what the switches save") {
        check(AgentToolDefaults.tickTitle("Skills", id: "skills", defaults: ["skills"]) == "Skills (default)", "marked")
        check(AgentToolDefaults.tickTitle("SSH servers", id: "ssh", defaults: ["mcp"]) == "SSH servers" && AgentToolDefaults.tickTitle("Skills", id: "skills", defaults: nil) == "Skills", "unmarked")
        check(AgentToolDefaults.saving(mcp: true, skills: true) == ["mcp", "skills"] && AgentToolDefaults.saving(mcp: false, skills: true) == ["skills"] && AgentToolDefaults.saving(mcp: false, skills: false) == [], "saved lists")
    }
    test("new agent tools: defaults, handed entries and Run again are distinct") {
        let defaults = ["mcp", "skills"]
        check(AgentToolDefaults.initial(defaults, handed: false, again: nil) == defaults, "new run")
        check(AgentToolDefaults.initial(defaults, handed: true, again: nil).isEmpty, "handed entries")
        check(AgentToolDefaults.initial(defaults, handed: false, again: []) == [], "prior explicit empty wins")
        check(AgentToolDefaults.initial(defaults, handed: false, again: ["ssh"]) == ["ssh"], "prior groups win")
    }
    test("configuration: the example answers of get are read whole") {
        let c = config()
        check(c.vault == "unlocked" && c.readOnly == nil && c.defaultState == "ok" && c.piDefaultModel == "muya-example-7f3a91c04b2d/example-model", "\(c.vault) \(c.piDefaultModel)")
        check(c.claude.source == "account" && !c.claude.useUserSignIn && c.rolesWithBuiltinModel.map(\.name) == ["Recheck"], "\(c.claude)")
        let p = c.providers[0]
        check(p.name == "Example proxy" && p.headerNames == ["x-team"] && p.envNames == ["EXAMPLE_KEY"] && p.usedBy == ["Sums"] && p.keepWhileLocked == false && !p.keyLost, "\(p)")
        check(p.models.first?.contextWindow == 128000 && p.compat["maxTokensField"] == .word("max_tokens") && p.proposedBy == "docs tab" && p.lastTest?.count == 2, "\(p.models)")
        let empty = AgentConfig(reply: object("get-empty.json"))!
        check(empty.providers.isEmpty && empty.vault == "missing" && !empty.customDefault, "\(empty)")
        check(AgentConfig(reply: ["nothing": true]) == nil && AgentConfig(reply: NSNull()) == nil, "not an answer")
        check(AgentConfig(reply: ["providers": [["id": "x", "name": "y"]]])?.providers.first?.state == "", "missing fields never break the page")
    }
    test("configuration: no field of an answer is a key") {
        let text = sorted(object("get.json"))
        check(!text.contains("\"key\"") && !text.contains("\"headers\""), "names only")
        check(ProviderDraft(record()).key.isEmpty && ProviderDraft(record()).headers.allSatisfy { $0.value.isEmpty }, "an edit starts with empty secure fields")
    }
    test("configuration: a lost key and a sign-in from the user's settings are told apart") {
        let lost = AgentConfig(reply: object("get-key-lost.json"))!
        check(lost.providers[0].keyLost && AgentConfigLogic.waitingText(lost.providers[0]) == AgentConfigLogic.keyLostText, "the entry is gone")
        check(AgentConfigLogic.waitingText(record(["state": "needs_key"])) == "Needs a key.", "never had one")
        let user = AgentConfig(reply: object("get-user-settings.json"))!
        let off = AgentConfigLogic.claudeFromSettings(user)!
        check(off.tone == .bad && off.helper.hasPrefix("Signed in through your Claude Code settings (models.example.test)"), off.helper)
        check(AgentConfigLogic.claudeFromSettings(config(["claude": ["source": "userSettings", "useUserSignIn": true, "signedIn": true]]))!.status == "Signed in", "with the switch on")
        check(AgentConfigLogic.claudeFromSettings(config()) == nil, "an account sign-in keeps the connection's words")
    }
    test("configuration: a new provider is sent as the daemon's example of a save") {
        var d = ProviderDraft()
        d.name = "Example proxy"; d.baseUrl = "https://models.example.test/v1"; d.headers = [HeaderDraft(name: "x-team", value: "dummy-team")]
        d.models = [ModelDraft(id: "example-model")]; d.key = "dummy-key"
        let sent = d.saveParams(nil)
        let want = object("save-new.request.json")
        let provider = sent["provider"] as! [String: Any], wanted = want["provider"] as! [String: Any]
        for k in ["name", "api", "baseUrl", "auth", "network", "source"] { check("\(provider[k]!)" == "\(wanted[k]!)", "\(k): \(provider[k] ?? "-")") }
        check((provider["headerNames"] as? [String]) == ["x-team"] && (provider["enabled"] as? Bool) == true && (sent["key"] as? String) == "dummy-key", sorted(sent))
        check((sent["headers"] as? [String: String]) == ["x-team": "dummy-team"] && sent["keepWhileLocked"] == nil && sent["id"] == nil, sorted(sent))
        let allowed: Set = ["name", "api", "baseUrl", "auth", "headerNames", "network", "plainHttp", "enabled", "models", "compat", "envNames", "source"]
        check(Set(provider.keys).isSubset(of: allowed), "the daemon refuses any other field: \(provider.keys)")
    }
    test("configuration: an edit names only what changed, and the lock option only when it changes") {
        let p = record()
        var d = ProviderDraft(p); d.name = "New name"
        check(sorted(d.saveParams(p)) == sorted(object("save-edit.request.json").merging(["closeAgents": false]) { $1 }.filter { $0.key != "closeAgents" }), sorted(d.saveParams(p)))
        check(ProviderDraft(p).patch(p).isEmpty, "nothing changed: \(ProviderDraft(p).patch(p))")
        d = ProviderDraft(p); d.baseUrl = "https://models.example.test/v2"
        check(sorted(d.saveParams(p)["provider"]!) == sorted(["baseUrl": "https://models.example.test/v2"]) && d.saveParams(p)["key"] == nil, "a new path keeps the stored key")
        d = ProviderDraft(p); d.keepWhileLocked = true
        check(d.saveParams(p)["keepWhileLocked"] as? Bool == true, "toggled")
        d = ProviderDraft(p); d.keyFrom = "entry-1"; d.key = "typed"
        check(d.saveParams(p)["keyFrom"] as? String == "entry-1" && d.saveParams(p)["key"] == nil, "one of the two")
        d = ProviderDraft(p); d.auth = "none"; d.key = "typed"
        check(d.saveParams(p)["key"] == nil, "no key for no sign-in")
        check(ProviderDraft(p).saveParams(p, closeAgents: true)["closeAgents"] as? Bool == true, "close them")
        check(sorted(ProviderDraft(p).testParams(p)) == sorted(["id": p.id]), "an unchanged record is tested as saved")
        d = ProviderDraft(p); d.key = "k"
        check(d.testParams(p)["id"] as? String == p.id && d.testParams(p)["provider"] != nil && d.testParams(p)["key"] as? String == "k", sorted(d.testParams(p)))
        check(ProviderDraft(p).patch(nil)["compat"] != nil, "a compat setting is sent")
    }
    test("configuration: what the form refuses before asking") {
        var d = ProviderDraft()
        check(Set(d.problems(nil).keys) == ["name", "baseUrl", "models"], "\(d.problems(nil))")
        d.name = String(repeating: "n", count: 65); d.baseUrl = "ftp://x"; d.models = [ModelDraft(id: "a b")]; d.headers = [HeaderDraft(name: "x", value: "")]
        check(Set(d.problems(nil).keys) == ["name", "baseUrl", "models", "headers"], "\(d.problems(nil))")
        d.name = "ok"; d.baseUrl = "https://x.example.test"; d.headers = []; d.models = [ModelDraft(id: "a"), ModelDraft(id: "a")]
        check(d.problems(nil) == ["models": "A model is named twice."], "\(d.problems(nil))")
        var m = ModelDraft(id: "a"); m.context = "0"; d.models = [m]
        check(d.problems(nil)["models"] != nil, "limits are positive")
        d.models = []; check(d.problems(nil, needModels: false).isEmpty, "the model list needs no models")
    }
    test("configuration: errors carry their code and their field") {
        check(ConfigFailure("BAD_FIELD: \"baseUrl\" must use https://.").field == "baseUrl", "quoted field")
        check(ConfigFailure("BAD_FIELD: \"headerNames\" must not contain \"host\".").field == "headers", "names of the form")
        check(ConfigFailure("KEY_REQUIRED: x").field == "key" && ConfigFailure("SUBSCRIPTION_TOKEN: x").field == "key" && ConfigFailure("IN_USE: Still used by A, B. Close them first.").users == "A, B", "codes")
        check(ConfigFailure("unknown method background.config.claudeSignIn").code == "" && ConfigFailure("The key could not be saved (x).").field == "", "no code")
        for code in ["VAULT_LOCKED", "VAULT_MISSING", "CHANGED", "NEWER_FILE", "NOT_FOUND", "LIMIT"] { let e = ConfigFailure("\(code): s"); check(e.code == code && e.sentence == "s" && e.field == "", code) }
    }
    test("configuration: a test is followed check by check") {
        var run = ProviderTestRun(testId: "t-1")
        check(!run.apply(["testId": "t-9", "check": 1, "outcome": "passed"]), "another test")
        let events = example("test-events-failed.json") as? [[String: Any]] ?? []
        events.forEach { run.apply($0) }
        check(run.done && run.failed && run.lines[1]?.outcome == "passed" && run.suggestion == .init(field: "maxTokensField", value: .word("max_completion_tokens")), "\(run)")
        var ok = ProviderTestRun(testId: "t-1")
        (example("test-events-passed.json") as? [[String: Any]] ?? []).forEach { ok.apply($0) }
        check(ok.done && !ok.failed && ok.lines[3]?.cached == 1024 && ok.suggestion == nil, "\(ok)")
        check(AgentConfigLogic.lastTestLine(record())!.hasPrefix("Test failed at \"Streamed answer\": The key was rejected."), AgentConfigLogic.lastTestLine(record())!)
        check(AgentConfigLogic.state(record()).0 == "Test failed" && AgentConfigLogic.state(record(["lastTest": ["checks": [["check": 4, "outcome": "passed"]]]])).0 == "Ready", "a failed test shows on the row")
        check(AgentConfigLogic.state(record(["state": "locked"])).0 == "Password Store locked", "states are written out")
    }
    test("configuration: AC-66, a test without Pi and the list of models") {
        var run = ProviderTestRun(testId: "t-1")
        let events = example("test-events-no-pi.json") as? [[String: Any]] ?? []
        check(!events.isEmpty, "the daemon's example is read")
        events.forEach { run.apply($0) }
        check(run.done && !run.failed && run.lines[4]?.outcome == "skipped" && run.lines[4]?.text == "Install Pi to finish the test.", "\(run)")
        check((object("models.json")["models"] as? [[String: Any]])?.first?["id"] as? String == "example-model", "models")
        check((object("test.answer.json")["testId"] as? String) == "t-1" && (object("place.json")["place"] as? String).map(AgentConfigLogic.place) == "internal network", "test and place")
    }
    test("configuration: the models a start can pick say why they cannot") {
        let c = config(providers: ["ready", "disabled", "needs_key", "locked"].map { ["id": "muya-\($0)", "name": "P \($0)", "state": $0, "models": [["id": "m"]]] })
        let all = AgentConfigLogic.choices(c, piInstalled: true)
        check(all.map(\.unavailable) == [nil, "switched off", "needs a key", "Password Store locked"], "\(all)")
        check(all[1].label == "P disabled · m (switched off)", all[1].label)
        check(AgentConfigLogic.choices(c, piInstalled: false)[0].unavailable == "Pi is not installed", "without Pi")
        check(AgentConfigLogic.modelLabel("muya-ready/m", c) == "P ready · m" && AgentConfigLogic.modelLabel("openai/x", c) == nil && AgentConfigLogic.modelLabel("muya-gone/m", c) == "removed provider · m", "names")
        check(AgentConfigLogic.roleModel("muya-ready/x", c) == "model missing" && AgentConfigLogic.roleModel("openai/x", c) == "openai/x", "a role whose model is gone")
    }
    test("configuration: a card shows Pi, the provider and the model") {
        let a = BackgroundAgent(json: ["id": "1", "name": "n", "state": "idle", "engine": "pi", "model": "muya-example-7f3a91c04b2d/example-model", "role": "recheck"])!
        check(AgentConfigLogic.engineLabel(a, config()) == "Recheck · Pi · Example proxy · example-model", AgentConfigLogic.engineLabel(a, config()))
        let b = BackgroundAgent(json: ["id": "1", "name": "n", "state": "idle", "engine": "pi", "model": "openai/gpt"])!
        check(AgentConfigLogic.engineLabel(b, config()) == b.engineLabel, "built-in models as before")
    }
    test("configuration: AC-67, the question before a custom default") {
        let first = "Agents on automatic then use Pi with this model, never Claude, except roles with their own custom model."
        check(AgentConfigLogic.defaultQuestion(config()) == first + "\nThis also replaces the model saved in: Recheck.", AgentConfigLogic.defaultQuestion(config()))
        check(AgentConfigLogic.defaultQuestion(config(["rolesWithBuiltinModel": [] as [Any]])) == first, "no such role")
    }
    test("configuration: the default list, its missing and lost states, and removal of the default") {
        let ready = config(["piDefaultModel": "", "defaultState": "ok"])
        check(AgentConfigLogic.defaultChoices(ready).choices.map(\.title) == ["ChatGPT default", "Example proxy · Example model"] && AgentConfigLogic.defaultChoices(ready).selected == 0, "\(AgentConfigLogic.defaultChoices(ready))")
        check(AgentConfigLogic.defaultChoices(config()).selected == 1, "the saved one")
        let gone = AgentConfigLogic.defaultChoices(config(["defaultState": "missing", "piDefaultModel": "muya-old/m"]))
        check(gone.selected == 0 && gone.choices[0].title == "removed provider · m (model missing)", "\(gone.choices[0])")
        check(AgentConfigLogic.defaultChoices(config(["defaultState": "lost", "piDefaultModel": ""])).choices[0].title == "Choose a model…", "lost")
        check(AgentConfigLogic.removeQuestion(record(), config()).contains("default for Pi") && !AgentConfigLogic.removeQuestion(record(), ready).contains("default"), "the dialog says so")
    }
    test("configuration: the hint on the Agents view appears only for an engine that is needed") {
        let pi = BackgroundAgentsLogic.pi(["installed": false, "node": true, "version": "1"])
        let none = config(["piDefaultModel": ""])
        check(AgentConfigLogic.engineHint(claudeBad: false, pi: pi, config: none, roles: [], agents: []) == nil, "Pi unused: no hint")
        check(AgentConfigLogic.engineHint(claudeBad: true, pi: pi, config: none, roles: [], agents: []) == "Claude is not ready.", "Claude is the default engine")
        check(AgentConfigLogic.engineHint(claudeBad: true, pi: pi, config: config(), roles: [], agents: []) == "Pi is not installed.", "with a custom default Pi is needed, not Claude")
        let noNode = BackgroundAgentsLogic.pi(["installed": true, "node": false, "signedIn": true, "version": "1"])
        check(AgentConfigLogic.engineHint(claudeBad: false, pi: noNode, config: config(), roles: [], agents: []) == "Pi needs Node.js.", "a custom model needs Node.js too")
        let signedOut = BackgroundAgentsLogic.pi(["installed": true, "signedIn": false, "version": "1"])
        check(AgentConfigLogic.engineHint(claudeBad: false, pi: signedOut, config: config(), roles: [], agents: []) == nil, "a custom model needs no ChatGPT sign-in")
    }
    test("configuration: kinds, hosts and compat settings") {
        check(ProviderKind.of(api: "anthropic-messages", baseUrl: "https://api.anthropic.com") == .anthropic && ProviderKind.of(api: "anthropic-messages", baseUrl: "https://g.example.test") == .gateway, "kinds")
        check(ProviderKind.anthropic.auth == "x-api-key" && ProviderKind.gateway.auth == "bearer", "sign-in per type")
        check(AgentConfigLogic.host(record(["baseUrl": "http://127.0.0.1:4000/v1"])) == "127.0.0.1:4000", "host and port")
        check(AgentConfigLogic.compats.count == 23 && AgentConfigLogic.compatFits("maxTokensField", api: "openai-completions") && !AgentConfigLogic.compatFits("maxTokensField", api: "openai-responses"), "\(AgentConfigLogic.compats.count)")
        var d = ProviderDraft(record()); d.kind = .responses
        check((d.patch(record())["compat"] as? [String: Any])?.isEmpty == true, "settings of another format are dropped")
    }
    test("configuration: the daemon's import answer is read and a draft is sent as it is") {
        let found = ImportResult(reply: object("import.json"))!
        check(found.clients.map(\.client) == ["codex", "opencode", "claude"] && found.drafts.count == 3 && found.skipped.first?.reason == "It signs in with a helper program.", "\(found)")
        let example = object("import.json")["drafts"] as! [[String: Any]]
        var d = ProviderDraft(found.drafts[1]); d.key = "dummy-key"; d.headers = d.headers.map { HeaderDraft(name: $0.name, value: "dummy") }
        let sent = d.saveParams(nil)["provider"] as! [String: Any], wanted = example[1]["provider"] as! [String: Any]
        for k in ["name", "api", "baseUrl", "auth", "source"] { check("\(sent[k]!)" == "\(wanted[k]!)", "\(k): \(sent[k] ?? "-")") }
        for k in ["headerNames", "envNames"] { check(sent[k] as? [String] == wanted[k] as? [String], "\(k): \(sent[k] ?? "-")") }
        check(ImportResult.words("nothing found") == "Nothing found" && ImportResult.title("claude") == "Claude Code", "words")
        check(ImportResult(reply: ["drafts": []]) == nil, "not an answer")
    }
    test("configuration: an imported draft waits without a key, and only that lets its header values wait") {
        let found = ImportResult(reply: object("import.json"))!
        var d = ProviderDraft(found.drafts[1])
        check(d.problems(nil)["headers"] == nil && d.key.isEmpty, "no key: the review asks for both")
        d.key = "dummy-key"
        check(d.problems(nil)["headers"] != nil, "with a key every header needs its value")
        var manual = d; manual.key = ""; manual.source = "manual"
        check(manual.problems(nil)["headers"] != nil, "by hand nothing changed")
        check(ProviderDraft(found.drafts[2]).kind == .gateway, "a gateway")
    }
    test("configuration: a proposal is told in the page's words, and its http address needs a tick") {
        let p = AgentConfig(reply: object("get-pending.json"))!.providers[0]
        check(p.approval == "pending" && p.note == "The proxy this tab uses" && AgentConfigLogic.needsReview(p), "\(p)")
        check(AgentConfigLogic.waitingText(p) == "Proposed by docs tab. Review it before it is used.", AgentConfigLogic.waitingText(p))
        check(AgentConfigLogic.proposalNotice("Example proxy") == "An agent proposed the model provider Example proxy. Review it under Agents › Configuration; it does nothing until you approve.", "the PRD's sentence")
        let odd = AgentConfigLogic.proposalNotice("a\nb\u{202E}" + String(repeating: "x", count: 200))
        check(!odd.contains("\n") && !odd.contains("\u{202E}") && odd.count < 260, odd)
        let plain = record(["baseUrl": "http://models.example.test/v1"])
        check(AgentConfigLogic.needsPlainTick(plain, place: "internal network") && !AgentConfigLogic.needsPlainTick(plain, place: "this Mac") && !AgentConfigLogic.needsPlainTick(p, place: "internet"), "the tick")
    }
}

/// docs/prd-autonomous-model-providers.md §4 and §8.
func runAgentsAddTests() {
    test("agents that add: the example answer is read, and who may use what is said") {
        let off = config()
        check(!off.agentsAdd && off.newlyAdded.isEmpty && AgentConfigLogic.newlyAddedLine(off) == nil, "off, nothing new")
        let mine = record(), added = record(["addedBy": ["session": "docs\ntab", "at": 200]])
        check(mine.addedBy.isEmpty && !mine.onlyForItsSession && AgentConfigLogic.addedLine(mine) == nil, "the operator's own")
        check(added.onlyForItsSession && AgentConfigLogic.addedLine(added) == "Added by docs tab, only for that session", AgentConfigLogic.addedLine(added) ?? "-")
        let shared = record(["addedBy": ["session": "docs tab", "at": 200], "shared": true])
        check(!shared.onlyForItsSession && AgentConfigLogic.addedLine(shared) == "Added by docs tab", "released")
        var raw = object("get.json"), p = (raw["providers"] as! [[String: Any]])[0]
        p["addedBy"] = ["session": "docs tab", "at": 200]; raw["providers"] = [p]; raw["agentsAdd"] = true; raw["agentsAddSeenAt"] = 100
        let on = AgentConfig(reply: raw)!
        check(on.agentsAdd && AgentConfigLogic.newlyAddedLine(on) == "Added by agents since you last looked: Example proxy.", "new")
        raw["agentsAddSeenAt"] = 200
        check(AgentConfigLogic.newlyAddedLine(AgentConfig(reply: raw)!) == nil, "seen")
        check(AgentConfigLogic.offQuestion(on)?.ids == [p["id"] as! String] && AgentConfigLogic.offQuestion(off) == nil, "only what agents added is offered to be switched off")
    }
    test("agents that add: the review names the entry the agent chose") {
        check(AgentConfigLogic.suggestedKeyLine(record()) == nil, "none")
        check(AgentConfigLogic.suggestedKeyLine(record(["suggestedSecret": "e1", "suggestedSecretName": "gateway-key"])) == "Key: entry “gateway-key”, chosen by the agent", "named")
        check(AgentConfigLogic.suggestedKeyLine(record(["suggestedSecret": "e1", "suggestedSecretName": NSNull()]))!.contains("Unlock"), "unknown while locked")
        check(AgentConfigLogic.suggestedKeyLine(record(["suggestedSecret": "e1", "suggestedSecretName": "harmless", "suggestedSecretWas": "gateway-key"]))
              == "Key: entry “harmless”, chosen by the agent. An agent renamed it, before it was “gateway-key”", "renamed by an agent")
    }
    test("a save asks the server first only when that can say something") {
        var d = ProviderDraft(record())
        check(!d.needsCheck(record()), "nothing changed")
        d.name = "Other name"; d.keepWhileLocked.toggle()
        check(!d.needsCheck(record()), "AC-22: a name and the lock option ask nothing")
        for change in [{ $0.baseUrl += "/x" }, { $0.key = "k" }, { $0.keyFrom = "e" }, { $0.models[0].context = "9" }, { $0.compat = [:] }, { $0.network = "direct" }, { $0.headers[0].value = "v" }] as [(inout ProviderDraft) -> Void] {
            var one = ProviderDraft(record()); change(&one)
            check(one.needsCheck(record()), "what a request depends on: \(one.patch(record()).keys)")
            check(!one.needsCheck(record(["enabled": false, "state": "disabled"])), "not while it is switched off")
        }
        var new = ProviderDraft(); new.baseUrl = "https://models.example.test/v1"
        check(!new.needsCheck(nil), "without a key it only waits for the review")
        new.key = "k"; check(new.needsCheck(nil), "a new one"); new.key = ""; new.auth = "none"; check(new.needsCheck(nil), "or one that needs none")
    }
    test("the answer of a check shows the failed line, its reason and the setting to try") {
        let c = ProviderCheck(reply: parsed(#"{"checkId":"c1","passed":false,"checks":[{"check":1,"outcome":"passed"},{"check":2,"outcome":"failed","text":"No."}],"suggestedCompat":{"field":"maxTokensField","value":"max_completion_tokens"}}"#))!
        check(!c.passed && c.why == "The server did not pass the check, so nothing was saved. No." && c.run.done && c.run.lines[2]?.outcome == "failed", c.why)
        check(c.run.suggestion?.field == "maxTokensField", "the setting")
        check(ProviderCheck(reply: ["passed": true]) == nil, "not an answer")
    }
}
