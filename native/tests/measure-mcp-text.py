#!/usr/bin/env python3
"""Compare decoded MCP text using two standalone sidecars and tiktoken o200k_base."""
import argparse
import json
from pathlib import Path
import socketserver
import subprocess
import tempfile
import threading


def fixtures():
    names = ("reporting", "inventory", "reconcile", "notifications", "forecast", "exports")
    sessions = [
        dict(id=f"f1870000-9387-418f-b057-1100000000{i:02}" if i < 6 else f"shell:{84 + i}",
             name=name, kind="claude" if i < 6 else "shell", cwd=f"/work/projects/{name}",
             status="waiting-for-input" if i == 1 else "idle" if i % 2 else "working",
             isCurrent=i == 0, **({"waitingFor": "permission prompt"} if i == 1 else {}))
        for i, name in enumerate((*names, "build-terminal", "service-log"))
    ]
    transcript = """User: Check the export job and identify the missing records.
Assistant: The hourly job completed at 08:15. Its input included 1,230 entries.
Tool: {"processed":1227,"retries":3,"complete":true}
Assistant: Three records went through the retry queue. I will compare the input and output IDs.
User: Keep the report in the workspace and include the counts.
Assistant: Wrote exports/check-results.md. The retry queue is now empty."""
    now = 1791271200
    now_ms = now * 1000
    runs = [
        dict(started=now_ms - i * 3600000, ended=now_ms - i * 3600000 + 12000, durationMs=12000,
             status="failed" if i == 2 else "success", exitCode=int(i == 2), costUsd=round(0.014 + i * 0.001, 3),
             trigger="schedule", output=f"Loaded {900 + i * 7} records.\nReport saved to artifacts/check-{i}.md."
             if i != 2 else "The API rejected the request for {{muya-secret:data-api}}.\nRetry budget exhausted.")
        for i in range(5)
    ]
    jobs = [
        dict(id=f"s1a8e2280{i:02}", name=name.title(), prompt=f"Summarize the current {name} data and write a report.",
             provider="claude", folder=f"/work/projects/{name}",
             schedule={"kind": "daily", "time": "08:30"} if i % 2 else {"kind": "interval", "minutes": 120},
             enabled=i != 4, timeoutMin=30, bypass=False, agent=True, model="haiku", effort="low",
             chrome=False, created=now_ms - 86400000, updated=now_ms - 3600000)
        for i, name in enumerate(names)
    ]
    schedule_views = [
        dict(job, nextRun=now_ms + 3600000 * i, running=False, queued=False, runs=24, ok=22, failed=2,
             last={"started": now_ms, "ended": now_ms + 12000, "status": "success"} if i else None)
        for i, job in enumerate(jobs)
    ]
    servers = [
        dict(alias=f"{name}-staging", host=f"{name}.example.net", username="deploy", port=22,
             connectionType="psmp" if i % 2 else "direct", group="Staging", agentAccess=i != 4,
             **({"psmpProfile": "staging proxy"} if i % 2 else {}))
        for i, name in enumerate(names)
    ]
    profiles = [dict(name=f"{group} proxy", psmpAddress=f"{group}.example.net:22")
                for group in ("staging", "reports", "build")]
    secrets = [dict(name=f"{name}-api", description=f"Read-only {name} service access",
                    kind="api_key", group="Staging") for name in names]
    operations = [dict(name=f"check-{name}", description=f"Read the latest {name} health metrics.") for name in names]
    history = {"id": jobs[0]["id"], "running": False, "totalRuns": 24, "runs": runs}
    return [
        ("list_sessions", {}, "list_sessions", {"sessions": sessions}, None),
        ("read_session", {"target": "exports"}, "read_session",
         {"session": sessions[5], "content": transcript}, None),
        ("usage", {}, "usage",
         {"windows": {"fiveHour": {"usedPercentage": 23.5, "resetsAt": now},
                      "sevenDay": {"usedPercentage": 8.2, "resetsAt": now + 86400},
                      "spendLimit": {"usedPercentage": 3.5, "resetsAt": now + 3600, "usedUsd": 0.7, "limitUsd": 20}},
          "sessionId": sessions[0]["id"], "ageSeconds": 72, "capturedAt": now - 72}, None),
        ("ssh_list_servers", {}, "list_servers", {"servers": servers}, servers),
        ("ssh_list_psmp_profiles", {}, "list_psmp_profiles", {"profiles": profiles}, profiles),
        ("list_secrets", {}, "list_secrets", {"secrets": secrets}, secrets),
        ("list_operations", {}, "list_operations", {"operations": operations}, operations),
        ("schedules_list", {}, "schedules_list", {"result": {"jobs": schedule_views, "timersActive": True, "runner": "here"}}, None),
        ("schedule_history", {"schedule_ref": "daily"}, "schedule_history",
         {"result": history}, history),
        ("schedule_create", {"name": "Daily", "prompt": "Write a report", "folder": "/work/projects",
                             "schedule": {"kind": "interval", "minutes": 120}},
         "schedule_create", {"result": jobs[0]}, None),
        ("schedule_update", {"schedule_ref": "daily", "enabled": True}, "schedule_update",
         {"result": jobs[0]}, None),
        ("schedule_set_enabled", {"schedule_ref": "daily", "enabled": False}, "schedule_set_enabled",
         {"result": {"id": jobs[0]["id"], "enabled": False}}, None),
        ("schedule_run_now", {"schedule_ref": "daily"}, "schedule_run_now",
         {"result": {"started": jobs[0]["id"], "note": "The run continues in the background; read its result with schedule_history."}}, None),
        ("schedule_delete", {"schedule_ref": "daily"}, "schedule_delete",
         {"result": {"deleted": jobs[0]["id"]}}, None),
        ("search_tools", {"query": "run a command on a server"}, None, {}, None),
        ("describe_tool", {"id": "muya.ssh_list_servers"}, None, {}, None),
        ("run_tool", {"id": "muya.list_sessions"}, "list_sessions", {"sessions": sessions}, None),
    ]


def call(binary, home, sock, mode, name, args):
    req = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}
    env = {"HOME": home, "PATH": "/usr/bin:/bin", "MUYA_SSH_BROKER_SOCK": sock}
    if mode:
        env["MUYA_MCP_TEXT_FORMAT"] = mode
    result = json.loads(subprocess.check_output([binary], input=json.dumps(req) + "\n", text=True, env=env, timeout=5))["result"]
    assert not result["isError"], result
    return result


def main():
    import tiktoken

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    baseline, candidate = args.baseline.resolve(), args.candidate.resolve()
    cases = fixtures()
    replies = {op: value for _, _, op, value, _ in cases if op is not None}
    encoding = tiktoken.get_encoding("o200k_base")

    class Broker(socketserver.StreamRequestHandler):
        def handle(self):
            line = self.rfile.readline()
            if not line:
                return
            op = json.loads(line)["op"]
            self.wfile.write(json.dumps({"ok": True, **replies.get(op, {})}).encode() + b"\n")

    def count(text):
        return len(encoding.encode_ordinary(text))

    with tempfile.TemporaryDirectory(prefix="muya-text-") as home:
        sock = str(Path(home, "b.sock"))
        with socketserver.UnixStreamServer(sock, Broker) as server:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                print("| Tool | Before | Compact JSON | After | Text change |")
                print("|---|---:|---:|---:|---:|")
                for name, args, _, _, flat in cases:
                    before = call(baseline, home, sock, "", name, args)
                    after = call(candidate, home, sock, "", name, args)
                    assert before == call(candidate, home, sock, "json", name, args), name
                    assert json.dumps(before.get("structuredContent")) == json.dumps(after.get("structuredContent")), name
                    old, new = (count(r["content"][0]["text"]) for r in (before, after))
                    if name in ("list_sessions", "run_tool"):
                        rows = before["structuredContent"]["sessions"]
                        flat = {
                            "sessions": [{key: row.get(key) for key in ("name", "status", "id", "cwd", "waitingFor")} for row in rows],
                            "yourRow": 1,
                            "replyWith": 'send_to_session deliver:"muya"',
                        }
                    if name == "search_tools":
                        flat = {"hits": [
                            dict(id=hit["id"], access="read-only" if hit.get("readOnly") else
                                 "destructive" if hit.get("destructive") else None,
                                 description=hit["description"][:100] + ("..." if len(hit["description"]) > 100 else ""))
                            for hit in before["structuredContent"]["hits"]
                        ]}
                    if isinstance(flat, list) and flat:
                        columns = dict.fromkeys(key for row in flat for key in row)
                        flat = [{key: row.get(key) for key in columns} for row in flat]
                    compact = count(json.dumps(flat, ensure_ascii=False, separators=(",", ":"))) if flat is not None else "–"
                    print(f"| `{name}` | {old} | {compact} | {new} | {(new / old - 1):+.1%} |")
            finally:
                server.shutdown()
                worker.join()


if __name__ == "__main__":
    main()
