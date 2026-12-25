import Foundation

private func agent(_ over: [String: Any] = [:]) -> BackgroundAgent {
    BackgroundAgent(json: ["id": "a1", "name": "Totals", "engine": "claude", "model": "", "cwd": "/w", "owner": "", "state": "idle", "lastReply": "", "changedMs": 5, "hasHistory": true].merging(over) { $1 })!
}

func runBackgroundAgentsTests() {
    test("background agents: a question shows the whole command or change, and names its agent") {
        let long = String(repeating: "x", count: 5000)
        let a = agent(["state": "waiting", "asks": [
            ["id": "p1", "tool": "Bash", "description": "Remove", "input": ["command": "rm a && \(long)", "timeout": 5, "description": "Remove"]],
            ["id": "p2", "tool": "Edit", "input": ["file_path": "/w/f", "old_string": "a", "new_string": "b"]], ["tool": "no id"]]])
        check(a.asks.count == 2 && a.asks[0].agentName == "Totals" && a.asks[0].agentID == "a1", "\(a.asks)")
        check(a.asks[0].detail == "rm a && \(long)\ntimeout: 5", "nothing cut or hidden: \(a.asks[0].detail.suffix(30))")
        check(a.asks[1].detail == "/w/f\nReplace:\na\nWith:\nb", a.asks[1].detail)
        check(!a.asks[0].fitsOneLine && !a.asks[1].fitsOneLine, "long or multi-line questions are not answered from the bar")
        check(BackgroundAsk.visible("rm \u{202E}txt\u{200B}\r\n\tx") == "rm \\u{202e}txt\\u{200b}\\u{d}\n\tx", BackgroundAsk.visible("rm \u{202E}txt\u{200B}\r\n\tx"))
        check(a.canStop && a.isOpen && a.stateLabel == "Needs permission", a.stateLabel)
    }
    test("background agents: signed out is a sign-in problem, not a plain failure") {
        for a in [agent(["error": "Not logged in · Please run /login", "lastReply": "Not logged in · Please run /login"]), agent(["state": "failed", "error": "Not logged in"])] {
            check(a.stateLabel == "Not signed in" && a.problem!.contains("not signed in") && a.body.isEmpty, "\(a.stateLabel) \(a.problem ?? "-") \(a.body)")
        }
        let ok = agent(["lastReply": "I fixed the /login page"])
        check(!ok.signedOut && ok.stateLabel == "Ready" && ok.problem == nil, "a reply about a login page is no problem")
        check(agent(["state": "failed", "error": "boom"]).problem == "boom", "other failures keep their reason")
    }
    test("background agents: the tools that can be attached, and what a card knows of them") {
        let t = BackgroundToolGroup.parse(["tools": [["id": "ssh", "name": "SSH servers"], ["id": "x"]]])
        check(t == [BackgroundToolGroup(id: "ssh", name: "SSH servers")] && BackgroundToolGroup.parse([:]).isEmpty, "\(t)")
        check(agent(["tools": ["ssh"]]).tools == ["ssh"] && agent().tools.isEmpty, "of an agent")
    }
    test("background agents: summary and send hint") {
        check(BackgroundAgentsLogic.summary([agent(), agent(["state": "working"]), agent(["state": "waiting"]), agent(["state": "closed"])]) == "1 working · 1 needs permission · 1 ready · 1 closed", "summary")
        // The header counts by the word each card shows: an idle agent that needs a sign-in, or that failed, is not ready.
        let mixed = [agent(), agent(["error": "Not logged in · Please run /login"]), agent(["error": "boom"]), agent(["state": "failed", "error": "boom"]), agent(["state": "starting"])]
        check(BackgroundAgentsLogic.summary(mixed) == "1 working · 1 ready · 1 not signed in · 2 failed", BackgroundAgentsLogic.summary(mixed))
        check(agent(["state": "closed"]).sendHint.contains("remembers") && !agent(["state": "failed", "hasHistory": false]).sendHint.contains("remembers"), "hint")
        check(!agent().canStop && !agent(["state": "closed"]).isOpen, "buttons")
    }
    test("background agents: Claude connection row") {
        func c(_ d: [String: Any]) -> BackgroundAgentsLogic.Connection { BackgroundAgentsLogic.claude(["claude": d]) }
        let on = c(["found": true, "signedIn": true, "method": "claude.ai", "plan": "max"])
        check(on.status == "Signed in" && on.tone == .good && on.helper.contains("Claude Max plan"), on.helper)
        check(c(["found": true, "signedIn": true, "method": "api_key", "plan": NSNull()]).helper.contains("billed"), "API key says so")
        check(c(["found": true, "signedIn": false]).tone == .bad && c(["found": false]).tone == .bad, "bad states")
        check(c(["found": false, "bin": NSNull()]).step?.command == "curl -fsSL https://claude.ai/install.sh | bash" && c(["found": false]).status == "Not installed", "missing: install")
        check(c(["found": false, "bin": "/a b/it's/claude"]).step == .init(title: "Update Claude Code", command: "'/a b/it'\\''s/claude' update"), "too old: update that one")
        check(c(["found": true, "bin": "/x/claude", "signedIn": false]).step?.command == "'/x/claude' auth login" && on.step == nil, "signed out: sign in; fine: nothing")
        check(c(["found": true, "signedIn": NSNull(), "error": "slow"]).status == "Unknown" && BackgroundAgentsLogic.claude(NSNull()).tone == .unknown, "unknown is not signed out")
    }
    test("background agents: Pi's row offers only the next step") {
        func p(_ d: [String: Any]) -> BackgroundAgentsLogic.Pi { BackgroundAgentsLogic.pi(["version": "1.2.3", "installed": true, "node": true, "signedIn": false].merging(d) { $1 }) }
        check(p(["installed": false]).actions == [.install] && p(["installed": false]).row.helper.contains("1.2.3"), "install")
        let node: [String: Any] = ["version": "26.1.0", "mb": 165]
        let bare = p(["installed": false, "node": false, "nodeDownload": node])
        check(bare.actions == [.install] && bare.problem == nil && bare.row.helper.contains("Node.js 26.1.0 (about 165 MB) from nodejs.org"), "without Node.js Install brings it: \(bare.row.helper)")
        check(!p(["installed": false]).row.helper.contains("nodejs.org"), "with one it says nothing about it")
        let gone = p(["node": false, "nodeDownload": node, "signedIn": true])
        check(gone.actions == [.installNode] && gone.row.tone == .bad && gone.row.status == "Node.js is missing", "installed, but its Node.js is gone")
        let old = p(["nodeDownload": node, "signedIn": true])
        check(old.actions == [.updateNode, .signOut] && old.row.status == "Signed in" && old.row.helper.contains("26.1.0"), "an old copy still works and can be updated")
        check([BackgroundAgentsLogic.Pi.Action.install, .installNode, .updateNode, .signIn].map(\.method) == ["install", "install", "install", "signIn"], "one method installs what is missing")
        check(p(["busy": "installing", "fetchingNode": true, "installed": false]).row.helper.contains("Downloading Node.js"), "says which part is downloaded")
        check(p([:]).actions == [.signIn] && p(["signedIn": true]).actions == [.signOut] && p(["signedIn": true]).row.tone == .good, "sign in and out")
        check(p(["busy": "installing", "installed": false]).actions == [.cancel] && p(["busy": "signingIn"]).actions == [.cancel], "busy: only Cancel")
        check(p(["busy": "signingIn", "link": "https://a.example/x"]).link?.host == "a.example" && p(["busy": "signingIn", "link": "file:///x"]).link == nil, "only a web page is opened")
        check(BackgroundAgentsLogic.pi(NSNull()).actions.isEmpty, "no answer, no buttons")
        check(BackgroundAgentsLogic.piModels(["models": [["id": "groq/a"], ["id": "openai/b"], ["name": "x"]]]) == ["openai/b", "groq/a"], "the plan's models first")
    }
    test("background agents: Pi's words for a change and for a missing sign-in") {
        let a = agent(["engine": "pi", "state": "waiting", "asks": [["id": "p", "tool": "edit", "input": ["path": "/w/f", "edits": [["oldText": "a", "newText": "b"], ["oldText": "c", "newText": "d"]]]]]])
        check(a.asks[0].detail == "/w/f\nReplace:\na\nWith:\nb\nReplace:\nc\nWith:\nd", a.asks[0].detail)
        let odd = agent(["engine": "pi", "state": "waiting", "asks": [["id": "p", "tool": "edit", "input": ["path": "/w/f", "edits": [["oldText": "a", "newText": "b", "all": true]]]]]])
        check(odd.asks[0].detail.contains("\"all\":true"), "an unknown part is still shown: \(odd.asks[0].detail)")
        let out = agent(["engine": "pi", "error": "No API key found for openai."])
        check(out.signedOut && out.problem!.contains("ChatGPT"), out.problem ?? "-")
    }
    test("background agents: who started it and what it used") {
        check(agent(["owner": ""]).startedBy == "started by you" && agent(["owner": "0123456789", "ownerName": "Release work"]).startedBy == "started by Release work", "names")
        check(agent(["owner": "0123456789"]).startedBy == "started by session 01234567", "no name known")
        check(agent([:]).spent == nil, "nothing yet")
        check(agent(["tokens": ["read": 26_580, "cached": 24_060, "written": 868]]).spent == "26.6k tokens read (24.1k from cache), 868 written", agent(["tokens": ["read": 26_580, "cached": 24_060, "written": 868]]).spent ?? "-")
        check(agent(["tokens": ["read": 999_960, "written": 1000]]).spent == "1.0M tokens read, 1.0k written", "large")
    }
    test("background agents: permissions") {
        check(BackgroundAgentsLogic.permissions(engine: "claude").map(\.id) == ["auto", "ask"], "Claude")
        check(BackgroundAgentsLogic.permissions(engine: "pi").map(\.id) == ["auto", "bypass", "ask"], "Pi")
    }
    test("background agents: ready-made roles") {
        func role(_ j: [String: Any]) -> BackgroundRole { BackgroundRole(json: ["id": "recheck", "name": "Recheck", "claudeDefault": "opus", "engines": ["pi", "claude"], "files": "read"].merging(j) { $1 })! }
        check(role([:]).line == "Pi, else Claude · opus  ·  Not used yet" && role([:]).readsOnly, role([:]).line)
        let mine = role(["engine": "claude", "claudeModel": "fable", "changed": true, "uses": ["started": 2, "failed": 1] as [String: Any]])
        check(mine.line == "Claude · fable  ·  Used 2 times, 1 failed  ·  changed by you", mine.line)
        check(role([:]).automatic == "Pi, or Claude when Pi is not ready or its plan is almost used up.", role([:]).automatic)
        check(BackgroundAgentsLogic.permissions(engine: "").map(\.id) == ["auto", "ask"], "automatic")
        let a = agent(["role": "verifier", "engine": "pi", "note": "N.", "touched": ["a", "b", "c", "d", "e"]])
        check(a.engineLabel.hasPrefix("Verifier · Pi") && a.hint == "N. Files changed while it was only checking: a, b, c, d and 1 more", a.hint ?? "-")
        check(agent([:]).hint == nil, "nothing to say")
    }
    test("background agents: what is left of a plan") {
        let now = Date(timeIntervalSince1970: 1_000_000), utc = TimeZone(identifier: "UTC")!   // 12 Jan 1970 13:46:40
        let r: [String: Any] = ["claude": [["minutes": 300, "used": 41.4, "resetsAt": 1_003_600] as [String: Any]], "chatgpt": [["minutes": 300, "used": 20, "resetsAt": 1_003_600] as [String: Any], ["minutes": 10080, "used": 89.6, "resetsAt": 1_200_000] as [String: Any]]]
        let c = BackgroundAgentsLogic.usage(r, "claude", now: now, zone: utc), g = BackgroundAgentsLogic.usage(r, "chatgpt", now: now, zone: utc)
        check(c == .init(text: "5-hour limit 41% used, resets 14:46", isLow: false), c?.text ?? "-")
        check(g == .init(text: "5-hour limit 20% used, resets 14:46  ·  Weekly limit 90% used, resets 14 Jan 21:20  ·  as Codex reports it", isLow: true), g?.text ?? "-")
        check(BackgroundAgentsLogic.usage(["claude": NSNull()], "claude") == nil && BackgroundAgentsLogic.usage(NSNull(), "chatgpt") == nil, "unknown shows nothing")
    }
    test("background agents: the form names the first missing part") {
        check(BackgroundAgentsLogic.formProblem(name: " ", folder: "/w", task: "t")!.contains("name") && BackgroundAgentsLogic.formProblem(name: "n", folder: "", task: "t")!.contains("folder")
              && BackgroundAgentsLogic.formProblem(name: "n", folder: "/w", task: "\n")!.contains("task") && BackgroundAgentsLogic.formProblem(name: "n", folder: "/w", task: "t") == nil, "form")
    }
    test("background agents: a cut reply, an older daemon, and who the result is for") {
        func agent(_ more: [String: Any]) -> BackgroundAgent { BackgroundAgent(json: ["id": "a", "name": "A", "state": "idle"].merging(more) { $1 })! }
        let cut = agent(["lastReply": "abc", "replyLength": 9000]), old = agent(["lastReply": String(repeating: "x", count: 9000)])
        check(cut.replyIsCut && !old.replyIsCut && old.replyLength == 9000, "an older daemon sends the whole reply and no length")
        check(cut.preview == "abc" && cut.resultLine == nil, "the operator is the reader of their own agent")
        let handed = agent(["lastReply": "one\ntwo", "owner": "s-1", "ownerName": "docs tab"])
        check(handed.resultLine == "The result is for docs tab." && handed.preview.isEmpty, handed.resultLine ?? "-")
        check(agent(["owner": "s-1"]).resultLine == nil, "no result, no line")
        let failed = agent(["state": "failed", "lastReply": "boom", "replyLength": 500, "error": "boom and much more"])
        check(failed.body.isEmpty, "an error that is the reply is said once, also when the list cut it")
    }
}
