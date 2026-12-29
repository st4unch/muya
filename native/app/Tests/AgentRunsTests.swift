import Foundation

func runAgentRunsTests() {
    typealias L = AgentRunsLogic
    func agent(_ id: String, _ state: String, _ more: [String: Any] = [:]) -> BackgroundAgent {
        BackgroundAgent(json: ["id": id, "name": id, "state": state, "engine": "claude", "cwd": "/w/shop"].merging(more) { $1 })!
    }
    func run(_ id: String, _ state: String, _ more: [String: Any] = [:]) -> CrewRun { CrewRun(json: ["id": id, "crew": "Developer", "state": state, "goal": "Dark theme"].merging(more) { $1 })! }
    let ask: [String: Any] = ["asks": [["id": "p", "tool": "Bash"]]]

    test("agent runs: Running holds what is open, who asks first; History by its end") {
        let all: [L.Item] = [.agent(agent("old", "idle", ["createdMs": 1, "changedMs": 90])), .agent(agent("new", "working", ["createdMs": 5, "changedMs": 6])),
                             .agent(agent("asks", "waiting", ["createdMs": 2].merging(ask) { $1 })), .crew(run("r1", "needsYou", ["createdMs": 0])), .crew(run("r2", "done", ["createdMs": 1, "endedMs": 50])),
                             .agent(agent("closed", "closed", ["createdMs": 9, "changedMs": 40])), .agent(agent("failed", "failed", ["createdMs": 1, "changedMs": 60]))]
        check(L.items(all, .running).map(\.id) == ["agent:asks", "crew:r1", "agent:new", "agent:old"], "\(L.items(all, .running).map(\.id))")
        check(L.items(all, .history).map(\.id) == ["agent:failed", "crew:r2", "agent:closed"], "\(L.items(all, .history).map(\.id))")
    }
    test("agent runs: search looks at every word, in names, engine, folder, task and state") {
        let a = L.Item.agent(agent("Totals", "closed", ["model": "opus", "task": "Sum the invoices"])), c = L.Item.crew(run("r", "done"))
        check(L.matches(a, "") && L.matches(a, "  ") && L.matches(a, "opus TOTAL") && L.matches(a, "invoices shop") && L.matches(a, "closed"), "found")
        check(!L.matches(a, "opus working") && L.matches(a, "proxy", engine: "Pi · Example proxy") && L.matches(c, "crew dark") && !L.matches(c, "invoices"), "not found")
    }
    test("agent runs: whose details are open") {
        let a = L.Item.agent(agent("a", "idle")), b = L.Item.agent(agent("b", "closed"))
        check(L.selection("agent:b", all: [a, b], listed: [a], closed: false, wide: true) == "agent:b", "a run stays open although the search hides it")
        check(L.selection("agent:x", all: [a, b], listed: [a], closed: false, wide: true) == nil && L.selection(nil, all: [a, b], listed: [a], closed: false, wide: true) == "agent:a", "nothing takes the place of a run that is gone")
        check(L.selection(nil, all: [a], listed: [a], closed: true, wide: true) == nil && L.selection(nil, all: [a], listed: [a], closed: false, wide: false) == nil, "the list alone")
    }
    test("agent runs: the numbers and facts of the details") {
        check(L.short(842) == "842" && L.short(11_300) == "11.3K" && L.short(1_240_000) == "1.2M" && L.short(999_960) == "1.0M", "short")
        let u = L.Usage(read: 11_300, cached: 0, written: 5000)!
        check(u.total == "16.3K" && u.readText == "11.3K read" && u.writtenText == "5.0K written" && abs(u.readShare - 0.693) < 0.001, u.total)
        check(L.Usage(read: 0, cached: 0, written: 0) == nil && L.Usage(read: 12_500, cached: 10_000, written: 420)!.readText == "12.5K read (10.0K from cache)", "usage")
        let f = L.facts(agent("a", "closed", ["owner": "s-1", "ownerName": "docs tab", "tools": ["skills", "mcp"], "secrets": ["shop key"], "projectRules": true]), engine: "Claude · opus")
        check(f == [.init("Model", "Claude · opus"), .init("Started by", "docs tab"), .init("Folder", "/w/shop"), .init("Tools", "Skills, MCP"), .init("May use", "shop key"), .init("Rules", "This project's rules")], "\(f)")
        check(L.facts(agent("a", "closed"), engine: "Claude").map(\.value) == ["Claude", "You", "/w/shop", "No Muya tools"], "started by you")
        check(L.facts(agent("a", "closed", ["owner": "0123456789"]), engine: "Claude")[1].value == "Session 01234567", "a session without a name")
    }
    test("agent runs: attached groups and servers actually used are separate") {
        let a = agent("a", "idle", ["tools": ["mcp", "ssh"], "usedServers": ["docs", "tracker"]])
        check(L.toolLabels(a.tools) == ["MCP", "SSH"], "small labels")
        check(L.rowLabels([]).isEmpty && L.rowLabels(["mcp", "skills", "ssh"]) == ["MCP", "Skills", "SSH"] && L.rowLabels(["mcp", "skills", "ssh", "secrets"]) == ["MCP", "Skills", "+2"], "a row holds three")
        check(L.facts(a, engine: "Claude").contains(.init("Used", "docs, tracker")), "names actually called")
        check(!L.facts(agent("a", "idle"), engine: "Claude").contains { $0.label == "Used" }, "no calls yet")
    }
    test("agent runs: a pending message to the session is the last fact") {
        let label = "Message"
        let message = "Not delivered yet: there is unsent text in the prompt box of its session."
        let expected = L.Fact(label, message)
        check(L.facts(agent("a", "closed", ["message": message, "projectRules": true]), engine: "Claude").last == expected, "agent message")
        check(L.facts(run("r", "stopped", ["message": message, "secrets": ["shop key"]])).last == expected, "crew message")
        for more in [[:], ["message": ""]] {
            check(!L.facts(agent("a", "closed", more), engine: "Claude").contains { $0.label == label }, "no agent message")
            check(!L.facts(run("r", "stopped", more)).contains { $0.label == label }, "no crew message")
        }
    }
    test("agent runs: Run again only for what ended and had no entries of the Password Store") {
        check(L.canRunAgain(agent("a", "closed")) && L.canRunAgain(agent("a", "failed")) && L.canRunAgain(agent("a", "idle", ["error": "boom"])), "ended")
        check(!L.canRunAgain(agent("a", "working")) && !L.canRunAgain(agent("a", "idle")) && !L.canRunAgain(agent("a", "closed", ["seat": ["crew": "Developer"]])), "open, or a member")
        let role = BackgroundRole(json: ["id": "verifier", "name": "Verifier"])!
        check(L.roleIsGone(agent("a", "closed", ["role": "verifier"]), roles: []) && !L.roleIsGone(agent("a", "closed", ["role": "verifier"]), roles: [role]) && !L.roleIsGone(agent("a", "closed"), roles: []), "a role that is not there now")
        // The names are gone after a day; the mark stays.
        for more in [["limited": true], ["limited": true, "secrets": ["shop key"]], ["secrets": ["shop key"]]] as [[String: Any]] {
            let a = agent("a", "closed", more), r = run("r", "done", more)
            check(!L.canRunAgain(a) && L.whyNotAgain(a) != nil && !L.canRunAgain(r, crewExists: true) && L.whyNotAgain(r) != nil, "limited: \(more)")
        }
        check(L.whyNotAgain(agent("a", "closed")) == nil && L.canRunAgain(run("r", "done"), crewExists: true) && !L.canRunAgain(run("r", "done"), crewExists: false) && !L.canRunAgain(run("r", "running"), crewExists: true), "crews")
    }
    test("agent runs: tools without a button go along and are named") {
        let other = L.otherTools(["skills", "ssh_run", "all"], groups: ["ssh", "skills"])
        check(other == ["ssh_run", "all"] && L.otherToolsNote(other)?.contains("ssh_run, all of Muya's tools.") == true && L.otherToolsNote([]) == nil, "\(other)")
    }
    test("agent runs: the form says when the task is gone or cut") {
        check(L.taskNote("") != nil && L.taskNote("Short…") == nil && L.taskNote(String(repeating: "x", count: 4000) + "…") != nil && L.taskNote(String(repeating: "x", count: 4000)) == nil, "note")
    }
}
