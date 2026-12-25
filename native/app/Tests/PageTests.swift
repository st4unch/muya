// Unit tests of the Sessions / Schedules / Settings view models and the command palette
// (Sources/Logic/PageLogic.swift) plus the rpc round trip against a live muyad (MUYA_TEST_SOCKET).

import Foundation

private func entry(_ id: String, cwd: String, name: String? = nil, at: Int64 = 0) -> HistoryEntry {
    var d: [String: Any] = ["sessionId": id, "cwd": cwd, "path": "/p/\(id).jsonl", "lastModified": NSNumber(value: at), "sizeBytes": 10]
    if let name { d["name"] = name }
    return HistoryEntry(json: d)!
}

private func rich(_ id: String, agent: String = "claude", cwd: String = "/w/a", at: Int64 = 0, branch: String? = nil, cwdKnown: Bool? = nil, name: String? = nil) -> HistoryEntry {
    var d: [String: Any] = ["sessionId": id, "cwd": cwd, "path": agent == "claude" ? "/p/\(id).jsonl" : "", "lastModified": NSNumber(value: at), "sizeBytes": 10, "agent": agent]
    if let branch { d["gitBranch"] = branch }
    if let cwdKnown { d["cwdKnown"] = cwdKnown }
    if let name { d["name"] = name }
    if agent != "claude" { d["resumeCommand"] = "\(agent) resume \(id)" }
    return HistoryEntry(json: d)!
}

func runPageTests() {
    sessionsPolishTests()
    test("session query parses filters and free text") {
        let q = SessionQuery.parse("deploy session=muya include=v4.1 path=work id=ab12 branch=main s2=x")
        check(q.text == "deploy s2=x", "free text \(q.text)")
        check(q.name == "muya" && q.include == "v4.1" && q.path == "work" && q.id == "ab12" && q.branch == "main", "filters")
        check(q.contentTerm == "v4.1", "include wins as the content term")
        check(SessionQuery.parse("a").contentTerm == nil, "one character is no search")
        check(SessionQuery.parse("zebra").contentTerm == "zebra", "free text is the term")
        check(SessionQuery.parse("name=").text == "" && SessionQuery.parse("name=").name == "", "a filter being typed filters nothing yet")
    }

    test("sessions filter by name, path, id prefix and content hits") {
        let es = [entry("aaa111", cwd: "/w/alpha", name: "Zebra work"), entry("bbb222", cwd: "/w/beta"), entry("ccc333", cwd: "/w/alpha", name: "other")]
        func ids(_ q: String, _ m: [String: ContentMatch]? = nil) -> [String] { SessionsLogic.filter(es, .parse(q), matches: m).map(\.sessionId) }
        check(ids("") == ["aaa111", "bbb222", "ccc333"], "no query keeps all")
        check(ids("session=zebra") == ["aaa111"], "name")
        check(ids("path=beta") == ["bbb222"], "path")
        check(ids("id=CCC") == ["ccc333"], "id prefix, case-insensitive")
        check(ids("alpha") == ["aaa111", "ccc333"], "free text hits the folder")
        let hit = ContentMatch(json: ["sessionId": "bbb222", "snippet": "..zebra..", "matchCount": 2])!
        check(ids("zebra", ["bbb222": hit]).sorted() == ["aaa111", "bbb222"], "free text: name hit or content hit")
        check(ids("include=zebra", ["bbb222": hit]) == ["bbb222"], "include requires the content hit")
        check(ids("include=zebra", nil).count == 3, "include does not hide anything while the search runs")
    }

    test("search results: best first, unlisted ones too, marks and hits") {
        func match(_ id: String, _ score: Double, _ more: [String: Any] = [:]) -> ContentMatch { ContentMatch(json: ["sessionId": id, "score": score, "matchCount": 1].merging(more) { $1 })! }
        let es = [entry("a", cwd: "/w/one", at: 900), entry("b", cwd: "/w/two", at: 100), entry("c", cwd: "/w/one", at: 500)]
        let old = match("old", 70, ["entry": ["sessionId": "old", "path": "", "cwd": "/w/two", "agent": "codex", "resumeCommand": "codex resume old"]])
        let found = ["a": match("a", 10), "b": match("b", 90), "c": match("c", 50), "old": old, "gone": match("gone", 99)]
        let all = SessionsLogic.withFound(es, found)
        check(all.map(\.sessionId) == ["a", "b", "c", "old"], "one the program did not list is added once: \(all.map(\.sessionId))")
        check(SessionsLogic.withFound(all, found).count == 4 && SessionsLogic.withFound(es, nil) == es, "nothing twice, nothing without a search")
        let flat = SessionsLogic.sections(all, pinned: ["a"], grouped: false, matches: found)
        check(flat.count == 1 && flat[0].entries.map(\.sessionId) == ["b", "old", "c", "a"], "best first, whatever is pinned")
        let groups = SessionsLogic.sections(all, pinned: ["a"], grouped: true, matches: found)
        check(groups.map(\.cwd) == ["/w/two", "/w/one"] && groups[1].entries.map(\.sessionId) == ["c", "a"], "the folder with the best result first")

        let p = ["message": 7, "role": "tool", "at": 5, "snippet": "😀 vault", "marks": [[3, 5], [6, 9], [-1, 2], [1]]] as [String: Any]
        let m = match("x", 1, ["passages": [p, ["role": "user"]]]).passages
        check(m.count == 1 && m[0].marks == [NSRange(location: 3, length: 5)], "a mark outside the text is dropped: \(m)")
        check(m[0].who("codex") == "Tool" && MarkedText(json: ["message": 1, "role": "assistant", "text": ""])!.who("codex") == "Codex", "who said it")
        let part = ConversationPart(json: ["messages": [["message": 3, "role": "user", "text": "çok 😀"], ["message": 9, "role": "assistant", "at": 1, "text": "a vault", "marks": [[2, 5]]]], "earlier": true, "later": false, "hits": [9, 40]])!
        let r = part.render(agent: "opencode") { _ in "noon" }
        check(r.text == "You\nçok 😀\n\nopencode · noon\na vault", r.text)
        check(r.marks.map { (r.text as NSString).substring(with: $0) } == ["vault"] && r.starts == [3: 0, 9: 12], "marks and starts are in the whole text: \(r.marks) \(r.starts)")
        check(part.earlier && !part.later && part.hits == [9, 40], "hits of the whole conversation")
    }

    test("sessions group per project, newest first") {
        let es = [entry("a", cwd: "/w/old", at: 100), entry("b", cwd: "/w/new", at: 900), entry("c", cwd: "/w/old", at: 500), entry("d", cwd: "", at: 50)]
        let g = SessionsLogic.group(es)
        check(g.map(\.cwd) == ["/w/new", "/w/old", ""], "groups ordered by their newest session: \(g.map(\.cwd))")
        check(g[1].entries.map(\.sessionId) == ["c", "a"], "sessions newest first")
        check(g[0].title == "new" && g[2].title == "Unknown folder", "titles")
    }

    test("resume command only for safe ids; export file names") {
        check(SessionsLogic.resumeCommand("0a1b-2c_3") == "claude --resume '0a1b-2c_3' --permission-mode auto", "resume")
        check(SessionsLogic.resumeCommand("x'; touch /tmp/pwn; '") == nil, "quote injection refused")
        check(SessionsLogic.resumeCommand("") == nil, "empty id")
        check(SessionsLogic.exportFilename(label: "Zebra work / v2", id: "abcdef123456") == "Zebra-work-v2.md", SessionsLogic.exportFilename(label: "Zebra work / v2", id: "abcdef123456"))
        check(SessionsLogic.exportFilename(label: "", id: "abcdef123456") == "abcdef12.md", "falls back to the first 8 characters")
        let now = Date(timeIntervalSince1970: 10_000_000)
        check(SessionsLogic.relativeTime(ms: 9_999_990_000, now: now) == "just now", "now")
        check(SessionsLogic.relativeTime(ms: 9_996_400_000, now: now) == "1 h ago", "hour")
        check(SessionsLogic.byteSize(1536) == "2 KB" && SessionsLogic.byteSize(5 << 20) == "5.0 MB", "sizes")
    }

    func job(_ extra: [String: Any] = [:], schedule: [String: Any] = ["kind": "daily", "time": "09:30"]) -> ScheduleJob {
        var d: [String: Any] = ["id": "s1", "name": "Nightly", "prompt": "p", "folder": "/tmp", "schedule": schedule, "enabled": true,
                                "timeoutMin": 30, "bypass": true, "chrome": false, "runs": 0, "ok": 0, "failed": 0, "running": false, "queued": false]
        for (k, v) in extra { d[k] = v }
        return ScheduleJob(json: d)!
    }

    test("schedule descriptions match the Tauri page") {
        check(job(schedule: ["kind": "interval", "minutes": 60]).describe == "Every hour", "hour")
        check(job(schedule: ["kind": "interval", "minutes": 15]).describe == "Every 15 min", "15 min")
        check(job().describe == "Every day at 09:30", "daily")
        check(job(schedule: ["kind": "daily", "time": "09:00", "extraTimes": ["17:00"]]).describe == "Every day at 09:00, 17:00", "extra times")
        check(job(schedule: ["kind": "weekly", "days": [0, 1, 2, 3, 4], "time": "08:00"]).describe == "Weekdays at 08:00", "weekdays")
        check(job(schedule: ["kind": "weekly", "days": [5, 6], "time": "10:00"]).describe == "Weekends at 10:00", "weekends")
        check(job(schedule: ["kind": "weekly", "days": [2, 0], "time": "10:00"]).describe == "Mon, Wed at 10:00", "named days sorted")
        check(job(schedule: ["kind": "interval", "minutes": 120]).describe == "Every 2 hours" && job(schedule: ["kind": "interval", "minutes": 90]).describe == "Every 90 min" && job(schedule: ["kind": "interval", "minutes": 1440]).describe == "Every 24 hours", "interval hours like describeSchedule")
        check(job(schedule: ["kind": "daily", "time": "17:00", "extraTimes": ["09:00", "17:00"]]).describe == "Every day at 09:00, 17:00", "dayTimes sorted, no duplicates")
        let rn = Date(timeIntervalSince1970: 1_000_000_000)
        func rel(_ deltaMs: Int64) -> String { ScheduleFormat.relTime(ms: Int64(rn.timeIntervalSince1970 * 1000) + deltaMs, now: rn) }
        check(rel(-10_000) == "just now" && rel(10_000) == "in a moment" && rel(-300_000) == "5 min ago" && rel(-86_040_000) == "24 h ago" && rel(-93_600_000) == "1 d ago" && rel(7_200_000) == "in 2 h" && rel(3 * 86_400_000) == "in 3 d", "relTime like relTime() of schedules.ts")
    }

    test("schedule state labels, next run text and stats") {
        check(job().stateLabel == "Never run", "never")
        check(job(["runs": 2, "ok": 2, "last": ["status": "success", "started": 5]]).stateLabel == "Success", "success")
        check(job(["runs": 2, "last": ["status": "timeout", "started": 5]]).stateLabel == "Timed out", "timeout")
        check(job(["runs": 2, "last": ["status": "failed", "started": 5]]).stateLabel == "Failed", "failed")
        check(job(["running": true, "queued": true]).stateLabel == "Running" && job(["queued": true]).stateLabel == "Waiting", "running / waiting")
        var cal = Calendar(identifier: .gregorian); cal.timeZone = TimeZone(identifier: "UTC")!
        let now = Date(timeIntervalSince1970: 1_700_000_000) // 2023-11-14 22:13 UTC
        func ms(_ plusHours: Double) -> NSNumber { NSNumber(value: Int64((now.timeIntervalSince1970 + plusHours * 3600) * 1000)) }
        check(job(["nextRun": ms(1)]).nextRunText(now: now, calendar: cal) == "today 23:13", job(["nextRun": ms(1)]).nextRunText(now: now, calendar: cal))
        check(job(["nextRun": ms(4)]).nextRunText(now: now, calendar: cal) == "tomorrow 02:13", "tomorrow")
        check(job(["nextRun": ms(72)]).nextRunText(now: now, calendar: cal) == "17 Nov 22:13", job(["nextRun": ms(72)]).nextRunText(now: now, calendar: cal))
        check(job(["enabled": false, "nextRun": ms(1)]).nextRunText(now: now, calendar: cal) == "off", "off")
        check(job().nextRunText(now: now, calendar: cal) == "—", "no next run")
        let a = job(["id": "a", "name": "A", "nextRun": 3000]), b = job(["id": "b", "name": "B", "nextRun": 1000]), c = job(["id": "c", "name": "C", "enabled": false, "nextRun": 500]), r = job(["id": "r", "name": "R", "running": true, "nextRun": 9000])
        check(sortedForList([c, a, b, r]).map(\.name) == ["R", "B", "A", "C"], "running first, then soonest next run, off last")
        check(scheduleSummaryParts([job(["runs": 4, "ok": 3])]) == ["1 schedule", "1 on", "4 runs", "75% success"] && scheduleSummaryParts([]) == ["0 schedules", "0 on", "0 runs"], "summary line")
        for w in [1200, 900, 700, 560, 520] as [CGFloat] {
            let f = ScheduleListLayout.frames(width: w)
            let cols = f.map(\.0)
            check(cols.contains(.actions) && cols.contains(.name) && cols.contains(.enable) && cols.contains(.next), "essential columns kept at \(w)")
            check((f.last.map { $0.1 + $0.2 } ?? 0) <= w - ScheduleListLayout.pad + 0.5, "columns fit \(w)")
        }
        check(ScheduleListLayout.frames(width: 1200).count == 8 && !ScheduleListLayout.frames(width: 560).map(\.0).contains(.folder), "wide shows all, narrow drops the folder")
        let st = ScheduleStats([job(["runs": 4, "ok": 3]), job(["id": "s2", "name": "Broken", "enabled": false, "runs": 1, "ok": 0, "last": ["status": "failed", "started": 9]])])
        check(st.schedules == "2 (1 on · 1 off)" && st.runs == "5" && st.successRate == "60%" && st.lastFailure == "Broken", "\(st)")
        let none = ScheduleStats([])
        check(none.successRate == "—" && none.lastFailure == "None", "empty stats")
    }

    test("schedule draft builds the save parameters and caps the times") {
        var d = ScheduleDraft()
        d.name = "N"; d.prompt = "p"; d.folder = "/tmp"
        var p = d.toParams()["job"] as! [String: Any]
        var sch = p["schedule"] as! [String: Any]
        check(sch["kind"] as? String == "daily" && sch["time"] as? String == "09:00" && (sch["extraTimes"] as? [String])?.isEmpty == true, "daily default 09:00")
        check(p["enabled"] as? Bool == true && p["bypass"] as? Bool == true && p["chrome"] as? Bool == true && p["timeoutMin"] as? Int == 30, "defaults on, 30 min")
        check(p["id"] == nil, "a new job has no id")
        d.kind = "weekly"; d.days = [4, 0]; d.times = ["08:00", "12:00"]
        sch = (d.toParams()["job"] as! [String: Any])["schedule"] as! [String: Any]
        check(sch["days"] as? [Int] == [0, 4] && sch["extraTimes"] as? [String] == ["12:00"], "weekly days sorted, extra times")
        d.kind = "interval"; d.minutes = 15
        sch = (d.toParams()["job"] as! [String: Any])["schedule"] as! [String: Any]
        check(sch["minutes"] as? Int == 15 && sch["time"] == nil, "interval")
        d.kind = "once"; d.date = "2026-12-05"; d.times = ["08:00", "12:00"]
        sch = (d.toParams()["job"] as! [String: Any])["schedule"] as! [String: Any]
        check(sch["kind"] as? String == "once" && sch["date"] as? String == "2026-12-05" && sch["time"] as? String == "08:00" && sch["extraTimes"] == nil, "once carries a date and one time")
        check(d.summary == "Runs: once, 2026-12-05 at 08:00", "once summary: \(d.summary)")
        check(job(schedule: ["kind": "once", "date": "2026-12-05", "time": "08:00"]).describe == "Once, 2026-12-05 at 08:00", "once describe")
        d.kind = "interval"; d.times = ["08:00", "12:00"]
        for _ in 0 ..< 10 { d.addTime() }
        check(d.times.count == ScheduleDraft.maxTimes, "at most 6 times")
        check(p["model"] as? String == "" && p["effort"] as? String == "", "model and effort default to Claude's own")
        let withME = ScheduleDraft(job(["model": "opus", "effort": "xhigh"]))
        let mp = (withME.toParams()["job"] as? [String: Any]) ?? [:]
        check(mp["model"] as? String == "opus" && mp["effort"] as? String == "xhigh", "model and effort round-trip through the draft")
        let edit = ScheduleDraft(job(["timeoutMin": 7]))
        p = edit.toParams()["job"] as! [String: Any]
        check(p["id"] as? String == "s1" && p["timeoutMin"] as? Int == 7 && edit.summary == "Runs: every day at 09:30", "edit keeps the id: \(edit.summary)")
        check(runnerBanner("other")?.hasPrefix("Another Muya window") == true && runnerBanner("service") == nil && runnerLabel("service") == "Run by the Muya service", "runner texts")
    }

    test("a session schedule carries its target through the draft and back") {
        var d = ScheduleDraft(target: ScheduleTarget(id: 7, name: "shell", cwd: "/work"))
        check(d.name == "shell" && d.folder == "/work" && d.target?.id == 7, "prefilled from the session")
        d.prompt = "echo SCHED"
        let p = d.toParams()["job"] as! [String: Any]
        let t = p["target"] as? [String: Any]
        check(t?["id"] as? UInt64 == 7 && t?["name"] as? String == "shell" && t?["cwd"] as? String == "/work", "target in the save params")
        check((ScheduleDraft().toParams()["job"] as! [String: Any])["target"] == nil, "a plain draft has no target")
        let back = ScheduleJob(json: ["id": "s9", "name": "shell", "schedule": ["kind": "daily", "time": "09:00"], "target": ["id": 7, "name": "shell", "cwd": "/work"]])!
        check(back.target == ScheduleTarget(id: 7, name: "shell", cwd: "/work") && ScheduleDraft(back).target == back.target, "listed job -> draft keeps it")
        check(ScheduleJob(json: ["id": "s9", "name": "n", "schedule": ["kind": "daily", "time": "09:00"]])!.target == nil, "old jobs have none")
    }

    test("schedule runs parse and label") {
        let r = ScheduleRun(json: ["started": 1000, "ended": 66000, "status": "success", "trigger": "manual", "costUsd": 0.5, "output": "hi"])!
        check(r.triggerLabel == "Run now" && r.statusLabel == "Success" && r.duration == "1 min 5 s" && r.costUsd == 0.5, "\(r.duration)")
        check(ScheduleRun(json: ["started": 1, "status": "failed", "trigger": "schedule"])!.triggerLabel == "Scheduled", "scheduled")
    }

    test("command palette ranks fuzzy matches") {
        let items = [PaletteItem(id: "v.sessions", group: "Views", title: "Sessions"), PaletteItem(id: "v.schedules", group: "Views", title: "Schedules"),
                     PaletteItem(id: "v.settings", group: "Views", title: "Settings"), PaletteItem(id: "s.1", group: "Sessions", title: "Zebra work", subtitle: "~/work/alpha"),
                     PaletteItem(id: "c.new", group: "Commands", title: "New terminal")]
        func ids(_ q: String) -> [String] { Fuzzy.rank(items, q).map(\.id) }
        check(ids("").count == 5, "empty query keeps everything")
        check(ids("sch") == ["v.schedules"], "prefix: \(ids("sch"))")
        check(ids("se").first == "v.sessions" || ids("se").first == "v.settings", "prefix beats the rest: \(ids("se"))")
        check(ids("nt") == ["c.new"], "subsequence across words: \(ids("nt"))")
        check(ids("alpha") == ["s.1"], "subtitle matches: \(ids("alpha"))")
        check(ids("xyz").isEmpty, "no match")
        check(Fuzzy.score("sx", "Sessions") == nil, "not a subsequence")
        check((Fuzzy.score("ses", "Sessions") ?? 0) > (Fuzzy.score("ses", "Close all sessions") ?? 0), "word start / prefix wins")
    }

    test("settings rows cover the Tauri Settings and persist") {
        let titles = SettingsSchema.rows.map(\.title)
        for t in ["Keep running when the window is closed", "Resume agent sessions on launch", "Auto-allow permission prompts", "Claude status in Muya's footer",
                  "Delete old Claude sessions after", "Auto-save files", "Log CyberArk + SSH connection steps", "Log file"] { check(titles.contains(t), "row '\(t)'") }
        check(SettingsSchema.rows.contains { $0.id == "codexPermissionMode" && $0.section == "Codex and opencode" }, "Codex permissions have a separate setting")
        check(Set(SettingsSchema.rows.map(\.id)).count == SettingsSchema.rows.count, "unique ids")
        check(SettingsSchema.cleanupLabel(days: 60) == "60 days" && SettingsSchema.cleanupLabel(days: 365) == "1 year" && SettingsSchema.cleanupLabel(days: nil) == "30 days" && SettingsSchema.cleanupLabel(days: 45) == "45 days", "cleanup labels")
        let dir = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("uiprefs-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("prefs.json")
        let a = UIPrefs(url: url)
        check(a.string("appearance") == "System" && a.int("terminalFontSize") == 13 && !a.bool("autoSave"), "defaults")
        a.set("appearance", "Dark"); a.set("autoSave", true); a.set("terminalFontSize", 16)
        check(a.string("appearance") == "Dark", "a change is visible before it is on disk")
        a.flush()
        check(a.writeCount == 1, "a burst of three changes is one write (\(a.writeCount))")
        let mode = { (path: String) in ((try? FileManager.default.attributesOfItem(atPath: path))?[.posixPermissions] as? NSNumber)?.intValue ?? -1 }
        check(mode(url.path) == 0o600 && mode(dir.path) == 0o700, "prefs file 0600 in a 0700 folder (\(String(mode(url.path), radix: 8)) / \(String(mode(dir.path), radix: 8)))")
        let b = UIPrefs(url: url)
        check(b.string("appearance") == "Dark" && b.bool("autoSave") && b.int("terminalFontSize") == 16, "read back after a relaunch")
        check((try? FileManager.default.contentsOfDirectory(atPath: dir.path))?.sorted() == ["prefs.json"], "no temp file left behind")
    }

    if let socket = ProcessInfo.processInfo.environment["MUYA_TEST_SOCKET"] {
        test("live: rpc round trip, errors and cancel against the real daemon") {
            let conn = try MuyadConnection(path: socket, build: "client-test")
            check(conn.serverMinor >= minorRpc, "server speaks minor \(conn.serverMinor)")
            conn.start()
            func call(_ m: String, _ p: [String: Any] = [:]) -> Result<Any, ClientError> {
                let sem = DispatchSemaphore(value: 0)
                nonisolated(unsafe) var out: Result<Any, ClientError> = .failure(.timeout)
                conn.call(m, p) { out = $0; sem.signal() }
                _ = sem.wait(timeout: .now() + 10)
                return out
            }
            if case let .success(v) = call("prefs.get") { check((v as? [String: Any])?["keepRunningInBackground"] != nil, "prefs.get shape") } else { check(false, "prefs.get") }
            if case let .failure(.server(_, m)) = call("nope") { check(m.contains("unknown method"), m) } else { check(false, "unknown method must fail") }
            if case let .success(v) = call("sessions.history") { check(v is [Any], "history is a list") } else { check(false, "history") }
            let req = conn.call("sessions.search", ["query": "zz", "sessions": []]) { _ in }
            conn.cancelCall(req)
            conn.close()
        }
    }
}


private let dayMs: Int64 = 86_400_000

private func sessionsPolishTests() {
    var utc = Calendar(identifier: .gregorian); utc.timeZone = TimeZone(identifier: "UTC")!
    // 2026-12-17 12:00 UTC
    let now = Date(timeIntervalSince1970: 1_797_508_800)
    let nowMs = Int64(now.timeIntervalSince1970 * 1000)

    test("history rows carry agent, branch, resume command and an unknown folder") {
        let c = HistoryEntry(json: ["sessionId": "a1", "path": "/p/a1.jsonl", "cwd": "/w/x", "gitBranch": "main"])!
        check(c.agent == "claude" && c.cwdKnown && c.gitBranch == "main" && c.resumeCommand == nil && c.isClaude, "an old Claude row: defaults")
        let x = HistoryEntry(json: ["sessionId": "c1", "path": "", "cwd": "/w/y", "agent": "codex", "resumeCommand": "codex resume c1"])!
        check(x.agent == "codex" && !x.isClaude && x.resumeCommand == "codex resume c1", "a codex row")
        let u = HistoryEntry(json: ["sessionId": "u1", "path": "/p/u1.jsonl", "cwd": "", "cwdKnown": false])!
        check(!u.cwdKnown && u.folderLabel(home: "/h") == "unknown folder", "no cwd: unknown folder")
        check(HistoryEntry(json: ["sessionId": "u2", "path": "/p", "cwd": ""])!.cwdKnown == false, "an old daemon's empty cwd is unknown too")
        check(c.folderLabel(home: "/w") == "~/x" && c.folderLabel(home: "/other") == "/w/x", "home is abbreviated")
    }

    test("branch= keeps the sessions whose transcript branch matches; path= skips an unknown folder") {
        let es = [rich("a", at: 1, branch: "main"), rich("b", at: 2, branch: "feat/x"), rich("c", at: 3), rich("d", cwd: "", at: 4, cwdKnown: false)]
        func ids(_ q: String) -> [String] { SessionsLogic.filter(es, .parse(q), matches: nil).map(\.sessionId) }
        check(ids("branch=main") == ["a"], "main only: \(ids("branch=main"))")
        check(ids("branch=MAIN") == ["a"], "case-insensitive")
        check(ids("branch=feat/x") == ["b"], "the whole branch name")
        check(ids("path=w") == ["a", "b", "c"], "the unknown folder matches no path: \(ids("path=w"))")
        check(ids("path=unknown") == [], "the label is not a folder")
        check(ids("session=zzz") == [], "name")
        check(SessionQuery.parse("branch=main zebra").text == "zebra", "free text stays")
    }

    test("the search sends the page's filters and says what is missing") {
        var f = SessionFilters(); f.agent = .codex; f.date = .week
        let sent = SessionsLogic.searchFilter(.parse("zebra path=/w/shop name=bill id=ab branch=main"), f, live: ["l1"], now: now, calendar: utc)
        check(sent["agent"] as? String == "codex" && sent["folder"] as? String == "/w/shop" && sent["name"] as? String == "bill" && sent["id"] as? String == "ab", "\(sent)")
        check(sent["since"] as? Int64 == nowMs - 7 * dayMs && sent["keep"] as? [String] == ["l1"], "\(sent)")
        check(SessionsLogic.searchFilter(.parse("zebra"), SessionFilters(), live: [], now: now).keys.sorted() == ["keep"], "no filter, nothing left out")

        let m: [[String: Any]] = [["sessionId": "a", "snippet": "zebra", "matchCount": 1]]
        check(SearchReport(m).matches.keys.sorted() == ["a"] && SearchReport(m).note == nil, "the answer of an older daemon")
        let r = SearchReport(["matches": m, "total": 340, "complete": true, "unreadable": ["opencode", "claude x: larger than 512 MB"], "late": false] as [String: Any])
        check(r.note == "best 1 of 340 matches · OpenCode's conversations could not be read · 1 session could not be read", r.note ?? "nil")
        check(SearchReport(["matches": m, "total": 1, "late": true] as [String: Any]).note == "OpenCode's conversations are still being read", "late")
        check(MarkedText(json: ["message": 1, "role": "session", "text": "x"])!.who("claude") == "Message", "not the person's word")
    }

    test("agent and date filters") {
        let es = [rich("cl", at: nowMs - 3600_000), rich("cx", agent: "codex", at: nowMs - 2 * dayMs), rich("oc", agent: "opencode", at: nowMs - 10 * dayMs), rich("old", at: nowMs - 40 * dayMs)]
        func ids(_ agent: SessionFilters.Agent, _ date: SessionFilters.Recency) -> [String] {
            var f = SessionFilters(); f.agent = agent; f.date = date
            return SessionsLogic.filter(es, f, now: now, calendar: utc).map(\.sessionId)
        }
        check(ids(.all, .any) == ["cl", "cx", "oc", "old"], "no filter")
        check(ids(.claude, .any) == ["cl", "old"] && ids(.codex, .any) == ["cx"] && ids(.opencode, .any) == ["oc"], "one agent")
        check(ids(.all, .today) == ["cl"], "today (since midnight): \(ids(.all, .today))")
        check(ids(.all, .week) == ["cl", "cx"], "7 days")
        check(ids(.all, .month) == ["cl", "cx", "oc"], "30 days")
        check(ids(.codex, .today) == [], "both filters")
        check(SessionFilters(agent: "nonsense", date: "", groupByProject: true) == { var f = SessionFilters(); f.groupByProject = true; return f }(), "unknown stored values fall back")
        check(SessionFilters(agent: "codex", date: "week", groupByProject: false).agent == .codex, "stored values round trip")
    }

    test("only a codex thread a terminal runs is live; the rest are past rows") {
        let rows = ["t1", "t2", "t3"].compactMap { AgentRow(json: ["sessionId": $0, "kind": "codex", "cwd": "/w"]) }
        let live = SessionsLogic.liveCodex(rows, running: [(kind: "codex", sessionId: "t2"), (kind: "claude", sessionId: "t3"), (kind: nil, sessionId: nil)])
        check(live.map(\.sessionId) == ["t2"], "only t2 runs in a terminal (a claude terminal with t3 does not count)")
        check(SessionsLogic.liveCodex(rows, running: []).isEmpty, "no terminal: no live codex row")
        let past = [rich("t1", agent: "codex"), rich("t2", agent: "codex"), rich("t3", agent: "codex")]
        check(SessionsLogic.dedupe(past, live: Set(live.map(\.sessionId))).map(\.sessionId) == ["t1", "t3"], "idle threads stay in the past list; the running one is listed once")
    }
    test("a running codex or opencode session is listed once; Claude rows stay") {
        let es = [rich("cl"), rich("cx", agent: "codex"), rich("oc", agent: "opencode")]
        check(SessionsLogic.dedupe(es, live: ["cl", "cx"]).map(\.sessionId) == ["cl", "oc"], "dedupe by id")
    }

    test("pinned sessions come first, newest first inside each part") {
        let es = [rich("a", at: 10), rich("b", at: 50), rich("c", at: 30), rich("d", at: 20)]
        check(SessionsLogic.pinnedFirst(es, pinned: []).map(\.sessionId) == ["b", "c", "d", "a"], "no pins: newest first")
        check(SessionsLogic.pinnedFirst(es, pinned: ["a", "d"]).map(\.sessionId) == ["d", "a", "b", "c"], "pins on top")
        check(SessionsLogic.toggled([], "x") == ["x"] && SessionsLogic.toggled(["x", "y"], "x") == ["y"], "pin toggles")
    }

    test("grouping by project: one block per folder with counts, pinned block first, unknown folder last-resort block") {
        let es = [rich("a", cwd: "/w/old", at: 100), rich("b", cwd: "/w/new", at: 900), rich("c", cwd: "/w/old", at: 500), rich("d", cwd: "", at: 50, cwdKnown: false), rich("e", agent: "codex", cwd: "/w/new", at: 800)]
        let flat = SessionsLogic.sections(es, pinned: [], grouped: false)
        check(flat.count == 1 && flat[0].key == SessionsLogic.flatKey && flat[0].entries.map(\.sessionId) == ["b", "e", "c", "a", "d"], "flat: one block, newest first")
        let g = SessionsLogic.sections(es, pinned: [], grouped: true, home: "/w")
        check(g.map(\.title) == ["~/new", "~/old", "Unknown folder"], "projects by their newest session: \(g.map(\.title))")
        check(g.map(\.entries.count) == [2, 2, 1], "counts")
        check(g[0].entries.map(\.sessionId) == ["b", "e"] && g[1].entries.map(\.sessionId) == ["c", "a"], "sessions newest first")
        let p = SessionsLogic.sections(es, pinned: ["a"], grouped: true, home: "/w")
        check(p.first?.key == SessionsLogic.pinnedKey && p[0].entries.map(\.sessionId) == ["a"], "a pinned block first")
        check(p.flatMap(\.entries).count == 5 && p.dropFirst().flatMap(\.entries).contains { $0.sessionId == "a" } == false, "a pinned session is not repeated in its project")
        check(SessionsLogic.sections([], pinned: [], grouped: true).isEmpty, "nothing, no block")
        let pf = SessionsLogic.sections(es, pinned: ["d"], grouped: false)
        check(pf[0].entries.first?.sessionId == "d", "flat: the pinned row is on top")
    }

    test("relative time up to 7 days, then a date; the tooltip has date and time") {
        func rel(_ ageSecs: Int) -> String { SessionsLogic.relativeTime(ms: nowMs - Int64(ageSecs) * 1000, now: now, calendar: utc) }
        check(rel(10) == "just now" && rel(120) == "2 min ago" && rel(3 * 3600) == "3 h ago", "short ages")
        check(rel(2 * 86400) == "2 d ago" && rel(7 * 86400) == "7 d ago", "up to 7 days: \(rel(7 * 86400))")
        check(rel(8 * 86400 + 60) == "9 Dec", "older than 7 days: the date \(rel(8 * 86400 + 60))")
        check(rel(40 * 86400) == "7 Nov", "no more 'mo ago': \(rel(40 * 86400))")
        check(rel(400 * 86400) == "12 Nov 2025", "another year has the year: \(rel(400 * 86400))")
        check(SessionsLogic.fullDate(ms: nowMs, calendar: utc) == "Thu 17 Dec 2026, 12:00", SessionsLogic.fullDate(ms: nowMs, calendar: utc))
    }

    test("resume place: the folder, a gone folder, an unknown folder; the notice names it") {
        check(SessionsLogic.resumePlace(cwd: "/w/a", known: true, isDirectory: { _ in true }) == .folder("/w/a"), "exists")
        check(SessionsLogic.resumePlace(cwd: "/w/a", known: true, isDirectory: { _ in false }) == .missing("/w/a"), "gone")
        check(SessionsLogic.resumePlace(cwd: "", known: false, isDirectory: { _ in true }) == .unknown, "unknown")
        check(SessionsLogic.resumePlace(cwd: "/w/a", known: false, isDirectory: { _ in true }) == .unknown, "not known beats a guess")
        let gone = SessionsLogic.folderGoneNotice(name: "Fix login", place: .missing("/w/a"))
        check(gone.title == "Folder no longer exists" && gone.message.contains("/w/a") && gone.message.contains("home folder") && gone.status == "Folder /w/a no longer exists", "gone notice")
        check(SessionsLogic.folderGoneNotice(name: "x", place: .unknown).title == "Folder unknown", "unknown notice")
    }

    test("a live row follows the same filters; content hits find a running session") {
        func row(_ id: String, _ name: String, kind: String = "interactive") -> AgentRow { AgentRow(json: ["sessionId": id, "name": name, "cwd": "/w/a", "kind": kind, "state": "idle"])! }
        let rows = [row("l1", "Zebra work"), row("l2", "Other"), row("l3", "Codex one", kind: "codex")]
        let hit = ContentMatch(json: ["sessionId": "l2", "snippet": "..zebra..", "matchCount": 1])!
        func ids(_ q: String, _ m: [String: ContentMatch]? = nil, _ f: SessionFilters = SessionFilters()) -> [String] { SessionsLogic.filterLive(rows, .parse(q), matches: m, filters: f).map(\.sessionId) }
        check(ids("") == ["l1", "l2", "l3"], "no filter")
        check(ids("zebra") == ["l1"], "the name, while the search runs ... \(ids("zebra"))")
        check(ids("zebra", ["l2": hit]).sorted() == ["l1", "l2"], "name hit or content hit")
        check(ids("include=zebra", ["l2": hit]) == ["l2"], "include= finds a running session by its transcript")
        check(ids("include=zebra", nil).count == 3, "include= hides nothing while the search runs")
        var f = SessionFilters(); f.agent = .codex
        check(ids("", nil, f) == ["l3"], "agent filter")
        check(ids("branch=main") == [], "a live row has no transcript branch")
    }

    test("the filter bar choices are saved in the UI prefs and read back after a restart") {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("sessions-prefs-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: url) }
        let a = UIPrefs(url: url)
        a.set("sessionsAgent", "codex"); a.set("sessionsDate", "week"); a.set("sessionsGroup", true); a.set("sessionsPinned", ["p1", "p2"])
        a.flush()
        let b = UIPrefs(url: url)
        let f = SessionFilters(agent: b.string("sessionsAgent"), date: b.string("sessionsDate"), groupByProject: b.bool("sessionsGroup"))
        check(f.agent == .codex && f.date == .week && f.groupByProject, "filters")
        check((b.get("sessionsPinned") as? [String]) == ["p1", "p2"], "pins")
        check(SessionFilters(agent: UIPrefs(url: url.appendingPathExtension("none")).string("sessionsAgent"), date: "", groupByProject: false) == SessionFilters(), "a fresh install starts with no filter")
    }
}
