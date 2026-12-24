import Foundation

func runCrewsTests() {
    func run(_ state: String, _ items: [[String: Any]], _ more: [String: Any] = [:]) -> CrewRun {
        CrewRun(json: ["id": "r1", "crew": "Developer", "state": state, "goal": "g", "cwd": "/w", "items": items].merging(more) { $1 })!
    }
    func item(_ id: String, _ state: String, _ more: [String: Any] = [:]) -> [String: Any] { ["id": id, "title": "Do \(id)", "member": "coder", "state": state, "tries": 1].merging(more) { $1 } }

    test("crews: a row says who does what in which order") {
        let c = Crew.parse(["crews": [["name": "Two", "builtIn": true, "members": [["id": "a"]], "steps": [["id": "x", "title": "First", "member": "a"], ["id": "y", "title": "Then", "member": "a"], ["title": "no id"]]], ["description": "no name"]]])
        check(c.count == 1 && c[0].builtIn && c[0].line == "1 member  ·  First (a) → Then (a)", "\(c)")
        let own = Crew(json: ["name": "O", "by": "codex-tab-4", "members": [["id": "a", "tools": ["ssh", "secrets"]], ["id": "b", "tools": ["ssh"]]], "steps": [["id": "x", "title": "First", "member": "a"]]])!
        check(own.line == "2 members  ·  First (a)  ·  can use secrets, ssh  ·  written by codex-tab-4", own.line)
        check(Crew.parse(NSNull()).isEmpty && CrewRun.parse(["runs": [["id": "x", "state": "new kind"]]]).isEmpty, "unknown data is left out")
    }
    test("crews: a question comes before a failure, also while others work, and needs an answer") {
        let r = run("running", [item("a", "failed", ["reason": "no"]), item("b", "blocked", ["reason": "Which?"]), item("c", "working")])
        check(r.ask?.item == "b" && r.ask?.button == "Answer" && !r.canSend("  ") && r.canSend("x") && r.isActive, "\(String(describing: r.ask))")
        let two = run("running", [item("a", "blocked", ["reason": "New?"]), item("b", "blocked", ["reason": "Which?"])])
        check(two.ask(keeping: "")?.item == "a" && two.ask(keeping: "b")?.item == "b" && two.ask(keeping: "gone")?.item == "a", "an answer that is being written stays with its question")
        let f = run("needsYou", [item("a", "failed", ["tries": 3])])
        check(f.ask?.item == "a" && f.ask?.button == "Try again" && f.canSend("") && f.canStop && f.items[0].who == "coder  ·  try 3", "\(String(describing: f.ask))")
        check(run("needsYou", [item("a", "open")]).ask?.button == "Go on" && run("stopped", [item("a", "blocked")]).ask?.item == "", "out of turns, or stopped")
        check(run("done", [item("a", "done")]).ask == nil && run("running", [item("a", "working")]).ask == nil, "nothing to say")
    }
    test("crews: what a line shows, and who started a run") {
        let r = run("done", [item("a", "done", ["summary": "ok", "reason": "old"]), item("b", "open", ["reason": "The title is missing"])], ["owner": "codex-tab-4", "tokens": ["read": 1500, "cached": 0, "written": 20]])
        check(r.items.map(\.detail) == ["ok", "The title is missing"] && r.items[1].stateWord == "Again" && r.progress == "1 of 2 done", "\(r.items)")
        check(r.startedBy == "started by codex-tab-4" && r.spent == "1.5k tokens read, 20 written", "\(r.startedBy) \(r.spent ?? "-")")
    }
    test("crews: members have a card only while they work, and news comes once") {
        func a(_ state: String, _ seat: [String: Any]?) -> BackgroundAgent { BackgroundAgent(json: ["id": state, "name": "n", "state": state].merging(seat.map { ["seat": $0] } ?? [:]) { $1 })! }
        let all = [a("closed", nil), a("closed", ["crew": "Dev"]), a("waiting", ["crew": "Dev"])]
        check(CrewsLogic.shown(all).map(\.crew) == ["", "Dev"] && all[2].startedBy == "works for the crew Dev", "\(CrewsLogic.shown(all))")
        let on = run("running", []), off = run("done", [])
        check(CrewsLogic.news([on], [off]).count == 1 && CrewsLogic.news([off], [off]).isEmpty && CrewsLogic.news([], [off]).isEmpty && CrewsLogic.news([off], [on]).isEmpty, "news")
        check(CrewsLogic.startProblem(goal: " ", folder: "/w", steps: 1) != nil && CrewsLogic.startProblem(goal: "g", folder: "", steps: 1) != nil && CrewsLogic.startProblem(goal: "g", folder: "/w", steps: 0) != nil && CrewsLogic.startProblem(goal: "g", folder: "/w", steps: 2) == nil, "form")
    }
}
