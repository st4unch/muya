#!/usr/bin/env python3 -I
"""The checks of verify-history-search.sh: invented histories of the three agents, the page, the preview and the tools of agents.

  verify-history-search.py data <home>
  verify-history-search.py check <home> <app debug socket> <broker socket> <muya-ssh-mcp> <screenshots>
"""
import json, os, socket, sqlite3, stat, subprocess, sys, time

NOW = time.time()
CODEX, CODEX_OLD = "019a0000-0000-7000-8000-000000000001", "019a0000-0000-7000-8000-000000000002"


def iso(t):
    return time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(t))


def write(path, lines, age):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.writelines(json.dumps(l, ensure_ascii=False, separators=(",", ":")) + "\n" for l in lines)
    os.utime(path, (NOW - age, NOW - age))


def data(home):
    def claude(sid, name, folder, age, turns):
        cwd = f"{home}/work/{folder}"
        os.makedirs(cwd, exist_ok=True)
        lines = [{"type": "user" if who == "tool" else who, "timestamp": iso(NOW - age - len(turns) + i), "cwd": cwd, "sessionId": sid,
                  "message": {"role": "user" if who == "tool" else who, "content": [{"type": "tool_result", "content": t} if who == "tool" else {"type": "text", "text": t}]}}
                 for i, (who, t) in enumerate(turns)]
        write(os.path.join(home, ".claude/projects", cwd.replace("/", "-"), sid + ".jsonl"), lines + [{"type": "custom-title", "customTitle": name, "sessionId": sid}], age)

    long = [("user" if i % 2 == 0 else "assistant", f"step {i} of the migration, nothing special here") for i in range(900)]
    long[100] = ("user", "Why did the nightly backup fail? The upload stops after ten minutes.")
    long[101] = ("assistant", "The backup failed because the token expires after ten minutes. " + "I will refresh it before each upload. " * 5)
    long[640] = ("tool", "$ tail backup.log\n" + "line\n" * 30 + "backup failed: 401\n")
    claude("hist-best-0001", "Storage migration", "storage", 20 * 86400, long)
    claude("hist-tool-0002", "Read the logs", "ops", 3600, [("user", "show me the logs"), ("tool", "backup failed\n" * 40), ("assistant", "Here they are."), ("user", "[message from boss via Muya] is the gibbon fed?"), ("user", "the wombat key is " + "ghp_" + "Q7W8e9r0T1y2U3i4O5p6")])
    claude("hist-apart-0003", "Weekend work", "ops", 7200, [("user", "make a backup of the photos"), ("assistant", "One upload failed, the others are done.")])
    claude("hist-tr-0004", "Türkçe konuşma", "notlar", 9000, [("user", "yedekleme dün gece ÇALIŞTI mı?"), ("assistant", "Evet, gece çalıştı.")])
    for i in range(9):
        claude(f"hist-more-{i:04}", f"Service {i}", f"service-{i}", (i + 2) * 40000, [("user", f"the backup of service {i} failed again, look at the timeout"), ("assistant", "I found the cause and fixed it.")])

    def codex(sid, cwd, age, turns):
        lines = [{"timestamp": iso(NOW - age), "type": "session_meta", "payload": {"id": sid, "cwd": cwd, "originator": "codex-tui"}}]
        lines += [{"timestamp": iso(NOW - age + i), "type": "response_item", "payload": {"type": "message", "role": who, "content": [{"type": "input_text", "text": t}]}} for i, (who, t) in enumerate(turns)]
        write(f"{home}/.codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{sid}.jsonl", lines, age)

    codex(CODEX, f"{home}/work/api", 5000, [("user", "review the walrus endpoint, backup failed there too"), ("assistant", "The endpoint is fine.")])
    codex(CODEX_OLD, f"{home}/work/api", 90 * 86400, [("user", "where is the pelican stored?"), ("assistant", "In the pelican table.")])

    db = f"{home}/.local/share/opencode/opencode.db"
    os.makedirs(os.path.dirname(db))
    c = sqlite3.connect(db)
    c.executescript("create table session_message(id, session_id, type, seq, time_created, data); create table session_v2(id, directory, title, parent_id, time_updated);")
    ms = int((NOW - 8000) * 1000)
    c.execute("insert into session_v2 values('ses_histopen1', ?, 'Auth clean-up', null, ?)", (f"{home}/work/auth", ms))
    c.execute("insert into session_message values('a', 'ses_histopen1', 'user', 1, ?, ?)", (ms, json.dumps({"text": "the ibex login: why has the backup failed?"})))
    c.execute("insert into session_message values('b', 'ses_histopen1', 'assistant', 2, ?, ?)", (ms + 1, json.dumps({"content": [{"type": "text", "text": "The ibex login needs a new key."}]})))
    c.commit()

    os.makedirs(f"{home}/bin", exist_ok=True)
    listed = json.dumps([{"id": "ses_histopen1", "title": "Auth clean-up", "updated": ms, "created": ms, "directory": f"{home}/work/auth"}])
    thread = json.dumps({"id": 2, "result": {"data": [{"id": CODEX, "name": "Endpoint review", "cwd": f"{home}/work/api", "createdAt": int(NOW - 5000), "status": {"type": "idle"}}]}})
    for name, body in {
        "claude": 'case "$1" in agents) cat "$HOME/registry" 2>/dev/null || echo "[]";; --version) echo "2.1.300 (Claude Code)";; esac',
        "codex": f"[ \"$2\" = --help ] && exit\nwhile read -r l; do case \"$l\" in *'\"id\":2'*) echo '{thread}'; exit;; esac; done",
        "opencode": f"case \"$*\" in *'session list'*) echo '{listed}';; esac",
    }.items():
        p = f"{home}/bin/{name}"
        open(p, "w").write("#!/bin/sh\n" + body + "\n")
        os.chmod(p, os.stat(p).st_mode | stat.S_IXUSR)


def tool_count(dbg):
    """What the card of the long conversation says."""
    return next((int(l.split("\t")[8]) for l in dbg("sessions-view").split("\n") if l.strip().startswith("hist-best-0001")), -1)


def check(home, sock, broker, mcp, shots):
    fails = []

    def dbg(line):
        s = socket.socket(socket.AF_UNIX)
        s.settimeout(10)
        s.connect(sock)
        s.sendall(line.encode() + b"\n")
        s.shutdown(socket.SHUT_WR)
        out = b""
        while True:
            b = s.recv(1 << 16)
            if not b:
                return out.decode().strip()
            out += b

    def ok(what, good, seen=""):
        print(("PASS " if good else "FAIL ") + what + ("" if good else f": {seen}"), flush=True)
        if not good:
            fails.append(what)

    def until(what, fn, good, seconds=12):
        end = time.time() + seconds
        while True:
            v = fn()
            if good(v) or time.time() > end:
                ok(what, good(v), v)
                return v
            time.sleep(0.1)

    def rows():
        return [l.strip().split("\t")[0] for l in dbg("sessions-view").split("\n") if l.startswith("  ")]

    def search(q):
        dbg("sessions-search " + q)
        return until(f"the search for {q!r} ends", lambda: dbg("sessions-view"), lambda v: "searching=false" in v and "matches=nil" not in v)

    def both(name):
        for theme in ("dark", "light"):
            dbg("appearance " + theme)
            time.sleep(0.7)
            subprocess.run(["screencapture", "-x", "-o", "-l", dbg("windowid"), f"{shots}/history-search-{name}-{theme}.png"])

    dbg("window 1400 900")
    dbg("page sessions")
    until("the three agents are listed", lambda: (dbg("sessions-reload"), time.sleep(0.5), rows())[2], lambda r: {"hist-best-0001", CODEX, "ses_histopen1"} <= set(r), 40)
    ok("Codex does not list its old conversation", CODEX_OLD not in rows())

    for q, want in [("walrus", CODEX), ("pelican", CODEX_OLD), ("ibex", "ses_histopen1"), ("calisti", "hist-tr-0004"), ("ÇALIŞTI gece", "hist-tr-0004"), ("photos upload", "hist-apart-0003"), ("storage token", "hist-best-0001")]:
        search(q)
        ok(f"{q!r} finds that session alone", rows() == [want], rows())
    search('"photos upload"')
    ok("in quotes it is a phrase", rows() == [], rows())

    v = search("backup failed")
    r = rows()
    ok("conversations are above tool output", len(r) == 14 and r[-1] == "hist-tool-0002" and r[-2] == "hist-apart-0003", r)
    ok("the card counts messages, as the preview does", tool_count(dbg) == 2, tool_count(dbg))
    ok("the list says that it is a result", "backup" in v and "past\t14" in v, v[:200])
    both("results")

    # The filters of the page are part of the question: another one is another search.
    dbg("sessions-filter agent=codex date=any group=off")
    until("the agent filter leaves Codex's", rows, lambda r: r == [CODEX])
    dbg("sessions-filter agent=all date=week group=off")
    until("...and seven days leave out the old one", rows, lambda r: len(r) > 5 and "hist-best-0001" not in r)
    dbg("sessions-filter agent=all date=any group=off")
    until("...and without a filter all are back", rows, lambda r: len(r) == 14)
    search("backup failed path=work/ops")
    ok("a folder in the box is a filter too", sorted(rows()) == ["hist-apart-0003", "hist-tool-0002"], rows())
    v = search("backup failed")

    dbg("sessions-select hist-best-0001"); dbg("sessions-focus list"); dbg("press space")
    p = until("the preview opens at a hit far from the end", lambda: dbg("sessions-preview"), lambda v: "hit=" in v and "/0" not in v and "highlights=0" not in v)
    t = dbg("transcript-view")
    ok("...with that message and what was said around it", "nightly backup fail" in t and "step 99 " in t and "step 105 " in t, t[:300])
    ok("...and says what is not shown", "Hit 1 of 2 · earlier and later messages are not shown" in t, t[:200])
    both("preview")
    seen = {p.split("hit=")[1]}
    for _ in range(1):
        before = dbg("sessions-preview")
        dbg("sessions-hit next")
        seen.add(until("Next goes on", lambda: dbg("sessions-preview"), lambda v: v != before and "highlights=0" not in v).split("hit=")[1])
    ok("Next goes through all hits", seen == {"1/2", "2/2"}, seen)
    until("...also to one in tool output", lambda: dbg("transcript-view"), lambda v: "$ tail backup.log" in v)
    dbg("transcript-close")

    dbg("sessions-search ")
    until("without a search the whole list is back", rows, lambda r: len(r) > 14)
    dbg("sessions-select ses_histopen1"); dbg("sessions-focus list"); dbg("press space")
    until("an opencode conversation can be read", lambda: dbg("transcript-view"), lambda v: "The ibex login needs a new key." in v)
    dbg("transcript-close")
    a = dbg("ax-audit")
    ok("every control has a name", "unlabelled=0" in a, a)

    # An agent, over the real MCP program and the daemon.
    def tool(name, args):
        msgs = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}},
                {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": args}}]
        e = {"HOME": home, "PATH": "/usr/bin:/bin", "MUYA_SSH_BROKER_SOCK": broker}
        r = subprocess.run([mcp], input="".join(json.dumps(m) + "\n" for m in msgs), capture_output=True, text=True, env=e, timeout=30)
        res = next(json.loads(l)["result"] for l in r.stdout.splitlines() if json.loads(l).get("id") == 2)
        return res if res.get("isError") or name == "read_history" else json.loads(res["content"][0]["text"])

    def found(args):
        r = tool("search_history", args)
        return [s["session"] for s in r["sessions"]], r

    search("backup failed")
    best = rows()
    r = tool("search_history", {"query": "backup failed"})
    ok("one that Muya does not know must say which folder", r.get("isError") is True and "all_folders" in r["content"][0]["text"], r)
    everywhere = {"query": "backup failed", "all_folders": True, "tool_output": True}
    ids, r = found({**everywhere, "limit": 3})
    ok("an agent gets the same order, cut to its limit", ids == best[:3] and r["more"] == 11 and r["complete"] is True, r)
    ids, r = found({**everywhere, "tool_output": False, "limit": 50})
    ok("...without what only tools wrote, and it says so", len(ids) == 13 and "hist-tool-0002" not in ids and "tool_output" in json.dumps(r["notes"]), r["notes"])
    ok("...filtered by agent", found({**everywhere, "agent": "codex"})[0] == [CODEX])
    ok("...by folder", sorted(found({"query": "backup failed", "folder": "work/ops", "tool_output": True})[0]) == ["hist-apart-0003", "hist-tool-0002"])
    ok("...by days", "hist-best-0001" not in found({**everywhere, "days": 7, "limit": 50})[0])
    s = found({"query": "token expires", "agent": "claude", "all_folders": True})[1]["sessions"][0]
    at = {"session": s["session"], "message": s["passages"][0]["message"], "limit": 4}
    text = json.dumps(tool("read_history", {**at, "all_folders": True}))
    ok("...and reads around the passage", "nightly backup fail" in text and "token expires" in text and "step 102" in text, text[:400])
    ok("an unknown session is an error", tool("read_history", {"session": "nope", "all_folders": True}).get("isError") is True)

    # The same as a session that works in work/ops: this program is what the stand-in claude lists.
    with open(f"{home}/registry", "w") as f:
        json.dump([{"sessionId": "hist-apart-0003", "pid": os.getpid(), "kind": "interactive", "cwd": f"{home}/work/ops", "status": "idle"}], f)
    ids, r = found({"query": "logs"})
    ok("a session gets its own folder", ids == ["hist-tool-0002"] and r["scope"].endswith("/work/ops"), r)
    ids, r = found({"query": "backup failed"})
    ok("...not the others, nor tool output, nor itself", ids == [] and "all_folders" in json.dumps(r["notes"]), r)
    r = tool("read_history", at)
    ok("...and reads no other folder without saying so", r.get("isError") is True and "all_folders" in r["content"][0]["text"], r)
    r = found({"query": "gibbon"})[1]
    ok("a message of another session is not the person's", [p["who"] for p in r["sessions"][0]["passages"]] == ["session"], r)
    r = found({"query": "wombat key"})[1]
    ok("without the Password Store what looks like a key is masked", "[masked key]" in json.dumps(r) and "Q7W8" not in json.dumps(r) and r["masking"] == "patterns", r)
    ok("...and cannot be asked for", found({"query": "Q7W8e9r0"})[0] == [])
    search("Q7W8e9r0")
    ok("the operator's own search still finds it", rows() == ["hist-tool-0002"], rows())

    # A database that cannot be read is no "nothing found".
    db = f"{home}/.local/share/opencode/opencode.db"
    os.rename(db, db + ".good")
    open(db, "w").write("no database")
    v = search("ibex")
    ok("the page says that OpenCode could not be read, and keeps what it knew", "OpenCode's conversations could not be read" in v and rows() == ["ses_histopen1"], v[:300])
    both("unreadable")
    r = found({"query": "ibex", "all_folders": True})[1]
    ok("...and so does the tool", r["unreadable"] == ["opencode"] and len(r["sessions"]) == 1, r)
    os.replace(db + ".good", db)
    v = search("ibex login")
    ok("...until it can be read again", "could not be read" not in v and rows() == ["ses_histopen1"], v[:300])
    print(f"{len(fails)} failed")
    return 1 if fails else 0


if sys.argv[1] == "data":
    data(sys.argv[2])
else:
    sys.exit(check(*sys.argv[2:]))
