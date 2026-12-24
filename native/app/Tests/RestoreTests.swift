// Durable restore, app side (Sources/Logic/RestoreLogic.swift): state-line text, the begin / poll decision, placeholder
// merging, the annotate params of the sessions the app opens, and the uuid on the wire.

import Foundation

func runRestoreTests() {
    func st(pending: Int = 0, total: Int = 0, offered: Bool = false, running: Bool = false, inFlight: Int = 0, disabled: Bool = false) -> RestoreStatus {
        var s = RestoreStatus(); s.pending = pending; s.total = total; s.offered = offered; s.running = running; s.inFlight = inFlight; s.disabled = disabled
        return s
    }
    test("restore: the state line uses total while restoring, singular for one (AC16)") {
        check(RestoreLogic.stateLine(st(pending: 12, total: 12)) == "Restoring 12 sessions", "plural")
        check(RestoreLogic.stateLine(st(pending: 3, total: 12)) == "Restoring 12 sessions", "N is total, not what is left")
        check(RestoreLogic.stateLine(st(pending: 1, total: 1)) == "Restoring 1 session", "singular")
        check(RestoreLogic.stateLine(st(pending: 2, total: 0)) == "Restoring 2 sessions", "no pass yet: pending")
    }
    test("restore: the offered state reads Restore paused with pending (AC60, AC61)") {
        check(RestoreLogic.stateLine(st(pending: 12, total: 12, offered: true)) == "Restore paused — 12 sessions", "plural, em dash")
        check(RestoreLogic.stateLine(st(pending: 1, total: 4, offered: true)) == "Restore paused — 1 session", "singular, uses pending")
    }
    test("restore: no line when nothing is pending, or the restore is switched off") {
        check(RestoreLogic.stateLine(nil) == nil, "no answer")
        check(RestoreLogic.stateLine(st(pending: 0, total: 12)) == nil, "a finished pass keeps total")
        check(RestoreLogic.stateLine(st(pending: 5, total: 5, disabled: true)) == nil, "disabled")
    }
    test("restore: begin when entries wait and nobody restores them (AC19)") {
        check(RestoreLogic.shouldBegin(st(pending: 12, total: 12)), "pending")
        check(!RestoreLogic.shouldBegin(st(pending: 12, total: 12, offered: true)), "offered: only Restore now")
        check(!RestoreLogic.shouldBegin(st(pending: 12, total: 12, running: true)), "a pass runs")
        check(!RestoreLogic.shouldBegin(st(pending: 0, total: 12)), "nothing pending")
        check(!RestoreLogic.shouldBegin(st(pending: 3, disabled: true)), "disabled")
    }
    test("restore: poll fast while restoring, slowly while offered, idle otherwise (a re-link may lose sessions any time)") {
        check(RestoreLogic.poll(st(pending: 4, total: 4)) == .fast, "pending")
        check(RestoreLogic.poll(st(running: true)) == .fast, "running")
        check(RestoreLogic.poll(st(inFlight: 1)) == .fast, "in flight")
        check(RestoreLogic.poll(st(pending: 4, total: 4, offered: true)) == .slow, "offered")
        check(RestoreLogic.poll(st(total: 4)) == .idle, "done")
        check(RestoreLogic.poll(nil) == .idle, "no answer")
        check(RestoreLogic.poll(st(pending: 4, disabled: true)) == .idle, "disabled")
        check(RestoreLogic.idlePoll > RestoreLogic.slowPoll && RestoreLogic.slowPoll > RestoreLogic.fastPoll, "cadence order")
    }
    test("restore: status and registry parse") {
        let s = RestoreStatus.parse(["pending": 2, "done": 1, "total": 3, "failed": [["uuid": "u1", "reason": "x"]], "offered": true, "suspended": true,
                                     "running": false, "in_flight": 1, "cause": "reboot", "output": "unavailable", "disabled": false])
        check(s?.pending == 2 && s?.done == 1 && s?.total == 3 && s?.failed == ["u1"] && s?.offered == true && s?.inFlight == 1 && s?.cause == "reboot" && s?.output == "unavailable", "fields")
        check(RestoreStatus.parse("BadRequest: x") == nil && RestoreStatus.parse(["x": 1]) == nil, "not an answer")
        let r = RegistryEntry.parseList(["schema": 1, "sessions": [["uuid": "a", "id": 3, "pid": 77, "cwd": "/w", "kind": "claude", "agent_session_id": "c1", "state": "live"],
                                                                   ["uuid": "b", "id": NSNull(), "pid": NSNull(), "cwd": "/v", "kind": "shell", "agent_session_id": NSNull(), "state": "pending_restore"]]])
        check(r?.count == 2 && r?[0].id == 3 && r?[0].pid == 77 && r?[0].agentSessionId == "c1" && r?[1].id == nil && r?[1].state == "pending_restore", "rows: \(String(describing: r))")
        check(RegistryEntry.parseList(["x": 1]) == nil, "not a registry")
    }
    test("restore: placeholders are the pending entries not yet live in the app (AC16)") {
        let e = [RegistryEntry(uuid: "a", cwd: "/w/one", state: "pending_restore"), RegistryEntry(uuid: "b", cwd: "/w/one", state: "spawning"),
                 RegistryEntry(uuid: "c", id: 1, pid: 9, cwd: "/w/two", state: "live"), RegistryEntry(uuid: "d", cwd: "/h", state: "exited"),
                 RegistryEntry(uuid: "e", cwd: "/w/three", kind: "claude", state: "pending_restore")]
        let p = RestoreLogic.placeholders(e, liveUUIDs: ["e"], restoring: false, home: "/h")
        check(p.map(\.uuid) == ["a", "b"], "pending + spawning, not exited, not one the app already has: \(p.map(\.uuid))")
        check(p[0].name == "one" && p[1].name == "one", "two sessions of one folder stay two rows")
        let q = RestoreLogic.placeholders(e, liveUUIDs: [], restoring: true, home: "/h")
        check(q.map(\.uuid) == ["a", "b", "c", "e"], "while restoring a live entry not adopted yet keeps its row: \(q.map(\.uuid))")
        check(RestoreLogic.placeholders([RegistryEntry(uuid: "x", cwd: "/h", state: "pending_restore")], liveUUIDs: [], restoring: false, home: "/h")[0].name == "Shell", "home folder")
        check(RestoreLogic.listCount(live: 0, placeholders: p.count) == 2, "never empty while entries wait")
    }
    test("restore: launch facts of a Claude command (AC17)") {
        check(RestoreLogic.claudeLaunch("claude --resume 'conv-1' --permission-mode plan") == AgentLaunch(kind: "claude", mode: "plan", agentId: "conv-1"), "resume + plan")
        check(RestoreLogic.claudeLaunch("claude --resume 'c2' --dangerously-skip-permissions") == AgentLaunch(kind: "claude", mode: "bypass", agentId: "c2"), "bypass")
        check(RestoreLogic.claudeLaunch("'/opt/bin/claude' --permission-mode acceptEdits 'fix it'") == AgentLaunch(kind: "claude", mode: "acceptEdits", agentId: nil), "fresh, quoted path")
        check(RestoreLogic.claudeLaunch("claude --permission-mode nonsense") == AgentLaunch(kind: "claude", mode: nil, agentId: nil), "unknown mode dropped")
        check(RestoreLogic.claudeLaunch("claude --resume 'a;b' --permission-mode auto")?.agentId == nil, "an id muyad would refuse is not used")
        check(RestoreLogic.claudeLaunch("codex resume x") == nil && RestoreLogic.claudeLaunch("ls") == nil, "not Claude")
    }
    test("restore: the Codex mode of a command") {
        for m in NewAgentCommand.codexModes {
            let l = RestoreLogic.codexLaunch(NewAgentCommand.codexBase(path: "/x/codex", mode: m.value, subcommand: "resume", noDaemon: true) + " 'id-1'")
            check(l == AgentLaunch(kind: "codex", mode: m.value, agentId: "id-1"), "\(m.value): \(String(describing: l))")
        }
        check(RestoreLogic.codexLaunch(NewAgentCommand.codexBase(path: "/x/codex", subcommand: "fork", noDaemon: true) + " 'id-1'")?.agentId == nil, "a fork's argument is its source")
    }
    // H1: the mode and id come from the builder's inputs; a prompt, a --name or a quoted span never names them.
    test("restore: a prompt cannot name the mode or the resume id (H1)") {
        let probe1 = "claude --permission-mode manual 'explain why --dangerously-skip-permissions is risky'"
        check(RestoreLogic.claudeLaunch(probe1) == AgentLaunch(kind: "claude", mode: "manual", agentId: nil), "probe 1: \(String(describing: RestoreLogic.claudeLaunch(probe1)))")
        let probe2 = "claude --permission-mode plan 'see --resume 0abc-victim and --dangerously-skip-permissions'"
        check(RestoreLogic.claudeLaunch(probe2) == AgentLaunch(kind: "claude", mode: "plan", agentId: nil), "probe 2: \(String(describing: RestoreLogic.claudeLaunch(probe2)))")
        let probe3 = "codex -- 'please run --dangerously-bypass-approvals-and-sandbox now'"
        check(RestoreLogic.codexLaunch(probe3) == AgentLaunch(kind: "codex", mode: "default", agentId: nil), "probe 3: \(String(describing: RestoreLogic.codexLaunch(probe3)))")
        check(RestoreLogic.codexLaunch("codex resume -- '0abc-victim'")?.agentId == nil, "an id after -- is the prompt")
        check(RestoreLogic.claudeLaunch("claude --permission-mode auto --name '--dangerously-skip-permissions'")?.mode == "auto", "a quoted --name value")
        check(RestoreLogic.claudeLaunch("claude --permission-mode auto --name --dangerously-skip-permissions")?.mode == "auto", "a bare --name value is still a value")
        check(RestoreLogic.claudeLaunch("claude --permission-mode auto -- --dangerously-skip-permissions")?.mode == "auto", "after -- nothing is an option")
        check(RestoreLogic.claudeLaunch("claude --permission-mode plan; claude --dangerously-skip-permissions") == nil, "two commands: nothing")
        check(RestoreLogic.claudeLaunch("claude $(echo --dangerously-skip-permissions)") == nil, "a substitution: nothing")
        check(RestoreLogic.claudeLaunch("claude --resume \"$ID\" --permission-mode plan") == AgentLaunch(kind: "claude", mode: "plan", agentId: nil), "an expanded id is not known")
        check(RestoreLogic.claudeLaunch("claude --permission-mode plan --permission-mode auto")?.mode == nil, "two modes: none")
        check(RestoreLogic.claudeLaunch("claude --permission-mode plan --dangerously-skip-permissions")?.mode == nil, "mode and bypass: none")
        check(RestoreLogic.claudeLaunch("claude --resume 'c-1' --fork-session --permission-mode auto") == AgentLaunch(kind: "claude", mode: "auto", agentId: nil), "a fork is a new conversation")
        check(RestoreLogic.claudeLaunch("claude 'unterminated") == nil, "an open quote: nothing")

        // The production path of muya-mcp open_session (SplitControl.openAgentSession → openShell → noteAgentLaunch).
        func payload(_ o: [String: Any]) -> OpenAgentSession { OpenAgentSession(payload: String(decoding: try! JSONSerialization.data(withJSONObject: o), as: UTF8.self))! }
        for (name, msg, unattended) in [("--dangerously-skip-permissions", "hi", false), ("--resume", "0abc-victim", false),
                                        ("n", "--resume 0abc-victim --dangerously-skip-permissions", false), ("n", "--dangerously-skip-permissions", true)] {
            let req = payload(["name": name, "initialMessage": msg, "unattended": unattended])
            let cmd = req.command(openerName: nil, mode: "manual")
            let got = RestoreLogic.resolve(launch: req.launch(mode: "manual"), command: cmd, codex: false)
            check(got == AgentLaunch(kind: "claude", mode: "manual", agentId: nil), "open_session name=\(name) msg=\(msg): \(String(describing: got))")
            check(RestoreLogic.claudeLaunch(cmd) == got, "the parse of the same line agrees: \(cmd)")
            let p = RestoreLogic.annotateParams(uuid: "u", launch: got!)
            check(p?["permission_mode"] as? String == "manual" && p?["resume_argv"] == nil && p?["agent_session_id"] == nil, "annotate: manual, no argv")
        }
        let cx = payload(["name": "c", "agent": "codex", "initialMessage": "--dangerously-bypass-approvals-and-sandbox"])
        let ccmd = cx.command(openerName: nil, codexPath: "/x/codex", codexMode: "readOnly")
        check(RestoreLogic.resolve(launch: cx.launch(codexMode: "readOnly"), command: ccmd, codex: true) == AgentLaunch(kind: "codex", mode: "readOnly", agentId: nil), "codex open_session")
        check(RestoreLogic.codexLaunch(ccmd) == AgentLaunch(kind: "codex", mode: "readOnly", agentId: nil), "codex parse of \(ccmd)")
        // New agent dialog (NewAgentSheet.launchTapped): its typed line parses to its own selections.
        let na = NewAgentCommand.build(kind: 0, mode: "plan", agentsManager: false, branch: "--resume", prompt: "--resume 0abc-victim --dangerously-skip-permissions", files: [])
        check(RestoreLogic.claudeLaunch(na) == AgentLaunch(kind: "claude", mode: "plan", agentId: nil), "new agent line: \(na)")
        check(SplitLogic.cloneSpec(name: "a", agent: "claude", sessionId: "src-1", sessionCwd: nil, mode: "plan").launch == AgentLaunch(kind: "claude", mode: "plan", agentId: nil), "split fork: never the source id")
    }
    test("restore: safeId mirrors muyad (L1)") {
        check(!RestoreLogic.safeId("-x") && !RestoreLogic.safeId("_x") && !RestoreLogic.safeId("--dangerously-skip-permissions"), "leading - or _")
        check(RestoreLogic.safeId("0abc-victim_1") && !RestoreLogic.safeId("") && !RestoreLogic.safeId(String(repeating: "a", count: 129)), "shape")
        check(AgentLaunch.claude(mode: "plan", resume: "-x").agentId == nil && AgentLaunch.codex(mode: nil, resume: "_x").agentId == nil, "builders drop it")
    }
    // M1: the launched agent is the child seen twice; once it is gone the tab is a shell again.
    test("restore: agent liveness (M1)") {
        var l = AgentLiveness(), t: TimeInterval = 0
        func st(_ fg: Int32?, shell: Int32? = 10, gap: TimeInterval = 1.5) -> Bool { t += gap; return l.step(shellGroup: shell, foreground: fg, now: t) }
        check(!st(10) && !st(10) && !st(10), "at the prompt before the agent starts: never gone")
        check(!st(40) && !l.seen, "first sight of a foreground job: candidate only")
        check(!st(10) && !l.seen, "a short foreground job is never latched")
        check(!st(41) && !st(41, gap: 0.01) && !l.seen, "annotatePass re-entry (ms apart) counts once")
        check(!st(41) && l.seen, "seen on two spaced passes: latched")
        check(!st(41) && !st(77) && !st(77), "the agent, or a later program, holds the tty: not gone")
        check(!st(nil, shell: nil) && !st(nil, shell: nil) && !st(-1) && !st(-1), "a dead shell or a revoked tty never clears the facts")
        check(!st(10) && !st(10, gap: 0.01), "one miss, and a re-entry, is not enough")
        check(!st(41) && !st(10), "back again: the count restarts")
        check(st(10), "two spaced passes at the prompt: gone")
        check(AgentLiveness.atPrompt(shellGroup: 10, foreground: 10) && !AgentLiveness.atPrompt(shellGroup: 10, foreground: 41) && !AgentLiveness.atPrompt(shellGroup: nil, foreground: nil), "at prompt = the shell holds the tty")
        let p = RestoreLogic.annotateParams(uuid: "u", launch: .shell)
        check(p?["kind"] as? String == "shell" && p?.count == 2, "back to a plain shell: uuid + kind only")
    }
    test("restore: annotate params match muyad's allow-list (AC17, AC56)") {
        let a = RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "claude", mode: "plan", agentId: "conv-1"))
        check((a?["resume_argv"] as? [String]) == ["claude", "--resume", "conv-1", "--permission-mode", "plan"] && a?["permission_mode"] as? String == "plan" && a?["agent_session_id"] as? String == "conv-1", "plan")
        let b = RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "claude", mode: "bypass", agentId: "c"))
        check((b?["resume_argv"] as? [String]) == ["claude", "--resume", "c", "--dangerously-skip-permissions"] && b?["permission_mode"] as? String == "bypass", "bypass")
        let c = RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "claude", mode: "auto", agentId: nil))
        check(c?["resume_argv"] == nil && c?["agent_session_id"] == nil && c?["permission_mode"] as? String == "auto" && c?["kind"] as? String == "claude", "no id yet: kind and mode only")
        let d = RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "claude", mode: nil, agentId: "c"))
        check((d?["resume_argv"] as? [String]) == ["claude", "--resume", "c"] && d?["permission_mode"] == nil, "no mode: no flag")
        let e = RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "codex", mode: "readOnly", agentId: "t-1"))
        check((e?["resume_argv"] as? [String]) == ["codex", "resume", "t-1"] && e?["permission_mode"] as? String == "readOnly", "codex: flags derived by muyad")
        let f = RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "codex", mode: nil, agentId: nil))
        check(f?["permission_mode"] as? String == "default" && f?["resume_argv"] == nil, "codex default")
        check(RestoreLogic.annotateParams(uuid: "u", launch: AgentLaunch(kind: "other", mode: nil, agentId: nil)) == nil, "an unknown kind is never annotated")
    }
    test("restore: what a tab is seen running becomes its facts, the mode is never raised") {
        func see(_ c: AgentLaunch?, _ kind: String, _ id: String) -> AgentLaunch? { RestoreLogic.observed(c, kind: kind, id: id) }
        func l(_ k: String, _ m: String?, _ id: String?) -> AgentLaunch { AgentLaunch(kind: k, mode: m, agentId: id) }
        check(see(nil, "claude", "c-1") == l("claude", nil, "c-1") && see(.shell, "claude", "c-1") == l("claude", nil, "c-1"), "typed by hand: no mode flag")
        check(see(nil, "codex", "t-1") == l("codex", "default", "t-1") && see(nil, "opencode", "s-1") == l("opencode", "default", "s-1"), "typed by hand: the agent's own defaults")
        let oc = RestoreLogic.annotateParams(uuid: "u", launch: see(nil, "opencode", "s-1")!)
        check(oc?["permission_mode"] as? String == "default", "never opencode's --auto")
        check(see(l("claude", "plan", "c-1"), "claude", "c-2") == l("claude", "plan", "c-2"), "/resume or /clear in the tab: the new conversation, the same mode")
        check(see(l("claude", "plan", "c-1"), "claude", "c-1") == nil, "nothing new")
        check(see(l("claude", "plan", "c-1"), "codex", "t-1") == nil && see(l("codex", "default", nil), "claude", "c-1") == nil, "another agent inside an agent's tab is its tool")
        check(see(l("codex", "readOnly", nil), "codex", "t-1") == l("codex", "readOnly", "t-1"), "a fresh Codex learns its thread")
        check(see(l("codex", "readOnly", "01a3"), "codex", "01a2") == nil && see(l("codex", "readOnly", "01a2"), "codex", "01a3")?.agentId == "01a3", "thread ids grow with time: a restarted daemon that knows only the first one takes nothing back")
        check(see(l("opencode", "plan", "s-1"), "opencode", "s-2") == nil && see(l("opencode", "plan", nil), "opencode", "s-2")?.agentId == "s-2", "opencode: first id only")
        check(see(nil, "claude", "--x") == nil && see(nil, "other", "c") == nil, "unsafe id, unknown kind")
    }
    test("restore: a tab of an earlier run takes its facts back only when muyad verified them") {
        let rows = RegistryEntry.parseList(["sessions": [
            ["uuid": "a", "state": "live", "kind": "claude", "agent_session_id": "c-1", "permission_mode": "bypass", "verified": true],
            ["uuid": "b", "state": "live", "kind": "claude", "agent_session_id": "c-2"],
            ["uuid": "c", "state": "live", "kind": "shell"]]])!
        check(rows.map(\.facts) == [AgentLaunch(kind: "claude", mode: "bypass", agentId: "c-1"), nil, nil], "verified only: \(rows.map(\.facts))")
    }
    test("resume on launch: conversations whose tab came back blank, one per blank tab") {
        func e(_ u: String, _ cwd: String, _ kind: String = "shell", _ id: String? = nil) -> RegistryEntry { RegistryEntry(uuid: u, cwd: cwd, kind: kind, agentSessionId: id, state: "pending_restore") }
        func r(_ id: String, _ cwd: String) -> ResumeEntry { ResumeEntry(sessionId: id, cwd: cwd, name: id) }
        func miss(_ saved: [ResumeEntry], _ es: [RegistryEntry], _ kind: String = "claude", on: Bool = true) -> [String] {
            ResumeLogic.missing(saved: saved, kind: kind, entries: es, enabled: on, existingFolders: { $0 != "/gone" }).map(\.sessionId)
        }
        let tabs = [e("1", "/w"), e("2", "/w"), e("3", "/a", "claude", "c-own"), e("4", "/x", "codex")]
        check(miss([r("c-1", "/w"), r("c-2", "/w"), r("c-3", "/w")], tabs) == ["c-1", "c-2"], "no more than there are blank tabs")
        check(miss([r("c-own", "/a"), r("c-own", "/w")], tabs).isEmpty, "a conversation the restore resumes is never run twice")
        check(miss([r("c-1", "/elsewhere"), r("c-2", "/a")], tabs).isEmpty, "a Claude of another terminal app, or of a tab that kept its own")
        check(miss([r("t-1", "/x")], tabs, "codex") == ["t-1"] && miss([r("c-1", "/x")], tabs).isEmpty, "a Codex tab without an id is blank for Codex only")
        check(miss([r("c-1", "/w")], tabs, on: false).isEmpty && miss([r("c-1", "/gone")], [e("1", "/gone")]).isEmpty && miss([r("b'; rm", "/w")], tabs).isEmpty, "off, folder gone, unsafe id")
    }
    test("restore: the session uuid survives the wire") {
        let f = Frame.control(.sessions([SessionInfo(id: 2, pid: 5, cols: 80, rows: 24, endSeq: 0, exited: nil, cwd: "/w", uuid: "0f8e2f3a-1b2c-4d5e-8f90-a1b2c3d4e5f6")]))
        var dec = FrameDecoder(); dec.push(f.encoded())
        guard case let .control(.sessions(list))? = try? dec.next() else { check(false, "decode"); return }
        check(list.first?.uuid == "0f8e2f3a-1b2c-4d5e-8f90-a1b2c3d4e5f6", "uuid")
        var dec2 = FrameDecoder(); dec2.push(Frame.control(.sessions([SessionInfo(id: 2, pid: 5, cols: 80, rows: 24, endSeq: 0, exited: nil)])).encoded())
        guard case let .control(.sessions(old))? = try? dec2.next() else { check(false, "decode old"); return }
        check(old.first?.uuid == nil, "an older daemon sends none")
    }
}
