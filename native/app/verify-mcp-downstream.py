"""Live stdio downstream checks. All files and sockets come from the verifier's throwaway stack."""
import concurrent.futures
from contextlib import contextmanager
import json
import os
from pathlib import Path
from runpy import run_path
import shutil
import socket
import struct
import subprocess
import sys
import time

SIDECAR, HOME, BROKER, CONTROL, DAEMON, FIXTURE, *UI = sys.argv[1:]
HOME = Path(HOME)
STATE = HOME.parent
TOOL = "fixture.inspect_fixture"
VAULT_MARKER = "fixture-vault-value-891"
fails = 0
payload = run_path(str(Path(__file__).with_name("mcp_tool_text.py")))["payload"]


def check(good, label):
    global fails
    print(("PASS " if good else "FAIL ") + label, flush=True)
    fails += not good


def send(sock, value):
    frame = b"\x01" + json.dumps(value).encode()
    sock.sendall(struct.pack(">I", len(frame)) + frame)


def rpc(method, params=None, reject=False):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(25)
        sock.connect(CONTROL)
        send(sock, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "gateway-fixture"})
        with sock.makefile("rb") as reader:
            sent = False
            while True:
                header = reader.read(4)
                if not header:
                    raise RuntimeError("The control socket closed")
                data = reader.read(struct.unpack(">I", header)[0])
                if data[0] != 1:
                    continue
                response = json.loads(data[1:])
                if response["type"] == "welcome" and not sent:
                    send(sock, {"type": "rpc", "req": 1, "method": method, "params": json.dumps(params or {})})
                    sent = True
                elif response["type"] == "rpc_reply":
                    if reject:
                        return response["result"] if not response["ok"] else ""
                    if not response["ok"]:
                        raise RuntimeError(f"{method}: {response['result']}")
                    return json.loads(response["result"])


@contextmanager
def tool_session(reply_override=None):
    env = {"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER}
    if reply_override is not None:
        env["MUYA_MCP_TEXT_FORMAT"] = reply_override
    with subprocess.Popen([SIDECAR], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env) as p:
        request_id = 0

        def call(name, args):
            nonlocal request_id
            request_id += 1
            request = {"jsonrpc": "2.0", "id": request_id, "method": "tools/call",
                       "params": {"name": name, "arguments": args}}
            p.stdin.write(json.dumps(request) + "\n")
            p.stdin.flush()
            return json.loads(p.stdout.readline())["result"]

        try:
            yield call
        finally:
            time.sleep(.06)  # Let the asynchronous audit queue send before stdio EOF.
            p.stdin.close()


def tool(name, args):
    with tool_session() as call:
        return call(name, args)


def run(id=TOOL, **args):
    return tool("run_tool", {"id": id, "arguments": args})


def error(reply):
    if not reply.get("isError"):
        return None
    if "structuredContent" not in reply and len(reply["content"]) < 2:
        return None
    return payload(reply).get("error", {}).get("kind")


def children():
    """The daemon's child processes, without the short `git rev-parse` the open window asks for every three seconds."""
    rows = subprocess.run(["ps", "-axo", "pid=,ppid=,command="], text=True, capture_output=True).stdout.splitlines()
    found = [row.split(None, 2) for row in rows]
    return [r[0] for r in found if len(r) == 3 and r[1] == str(DAEMON) and not (r[2].startswith("git -C ") or r[2] == "(git)")]


def rss():
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", DAEMON], text=True).strip())


def until(predicate, secs=5):
    deadline = time.monotonic() + secs
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(.04)
    return False


def put(definition):
    preview = rpc("gateway.server_preview", {"definition": definition})
    return rpc("gateway.server_save", {"definition": definition, "consentHash": preview["definitionHash"]})


def reply_is_json(result):
    return "structuredContent" in result


with tool_session() as call:
    check(not reply_is_json(call("list_sessions", {})), "Default reply is text-only in a new sidecar")
    check(rpc("prefs.set", {"mcpReplyFormat": "json"})["mcpReplyFormat"] == "json"
          and reply_is_json(call("list_sessions", {})),
          "Settings RPC selects JSON on the next call of the same sidecar")
    invalid = call("set_reply_format", {"format": "yaml"})
    check(invalid["isError"] and reply_is_json(call("list_sessions", {})),
          "Invalid agent format leaves the saved setting unchanged")
    changed = call("set_reply_format", {"format": "toon"})
    check(payload(changed) == {"format": "toon", "savedFormat": "toon", "overridden": False}
          and not reply_is_json(call("list_sessions", {}))
          and rpc("prefs.get")["mcpReplyFormat"] == "toon",
          "Agent tool selects TOON on the next call and updates Settings")
    check(rpc("prefs.set", {"mcpReplyFormat": "xml"}, reject=True)
          and rpc("prefs.get")["mcpReplyFormat"] == "toon",
          "Settings RPC rejects an unsupported format")

with tool_session("json") as call:
    check(reply_is_json(call("list_sessions", {})), "JSON env override wins over saved TOON")
with tool_session("toon") as call:
    changed = call("set_reply_format", {"format": "json"})
    check(payload(changed) == {"format": "toon", "savedFormat": "json", "overridden": True}
          and not reply_is_json(call("list_sessions", {})),
          "TOON env override wins over saved JSON and the setter reports the effective format")
rpc("prefs.set", {"mcpReplyFormat": "toon"})


def format_audit_found():
    rows = [json.loads(line) for path in (HOME / ".claude/muya-audit").glob("*.jsonl")
            for line in path.read_text().splitlines()]
    matches = [row for row in rows if row["tool"] == "set_reply_format"]
    return len(matches) == 3 and all(
        row["server"] == "muya" and row["via"] == "set_reply_format"
        and row["argsSummary"] == {"format": {"type": "string", "len": 4}}
        for row in matches
    ) and sorted(row["outcome"] for row in matches) == ["invalid_arguments", "ok", "ok"]


check(until(format_audit_found), "Agent format changes are audited with argument shape and outcome")

rpc("vault.init", {"master": "fixture-local-password"})
rpc("vault.add", {"label": "fixture-reference", "secretKind": "password", "secret": VAULT_MARKER})
listed = tool("list_secrets", {})
metadata = payload(listed).get("secrets", [])
text = listed["content"][0]["text"]
check(any(row["name"] == "fixture-reference" for row in metadata) and text.startswith("secrets[1]{") and "structuredContent" not in listed
      and "fixture-reference" in text and VAULT_MARKER not in json.dumps(listed),
      "TOON list_secrets shows vault metadata without the stored value")
(HOME / ".ssh").mkdir(exist_ok=True)
(HOME / ".ssh/id_test").write_text("fixture")
(HOME / "gateway-allowed").mkdir(exist_ok=True)
(HOME / "gateway-allowed/value").write_text("fixture")
fixture = {"name": "fixture", "kind": "stdio", "command": FIXTURE, "args": [],
           "envRefs": [{"name": "FIXTURE_VALUE", "vaultRef": "fixture-reference"}],
           "sandbox": {"enabled": True, "paths": []}}
check("consent_required" in rpc("gateway.server_save", {"definition": fixture}, reject=True),
      "AC3.1 server save refuses missing consent")
old = rpc("gateway.server_preview", {"definition": fixture})["definitionHash"]
saved = put(fixture)
if saved["discoveryWarning"]:
    raise RuntimeError(saved["discoveryWarning"])
check(not saved["discoveryWarning"] and saved["servers"][0]["toolCount"] == 1,
      "AC3.1 consented server saves and discovers its tool")

look = tool("search_tools", {"query": "inspect fixture runtime"})
check(any(h["id"] == TOOL for h in payload(look)["hits"]) and until(lambda: not children()),
      "AC3.2 keyword search finds the cached tool with zero running children")
described = tool("describe_tool", {"id": TOOL})
details = payload(described).get("tool", {})
check(details.get("id") == TOOL and isinstance(details.get("inputSchema"), dict)
      and "structuredContent" not in described,
      "Describe includes the downstream input schema in compact JSON text")
with concurrent.futures.ThreadPoolExecutor(5) as pool:
    replies = list(pool.map(lambda _: run(delayMs=250), range(5)))
outputs = [r.get("structuredContent", {}) for r in replies]
check(all(out.get("pid") for out in outputs) and len({out["pid"] for out in outputs}) == 1 and len(children()) == 1,
      "AC3.2 five sidecar sessions share one live child")
check(all(out.get("valuePresent") is True and out.get("echo") == "[redacted]" for out in outputs),
      "AC3.3/3.12 vault env reaches the child and the reply is redacted")
pids = {out.get("pid") for out in outputs}
pid_list = ",".join(str(pid) for pid in pids if pid)
argv = subprocess.run(["ps", "-p", pid_list, "-o", "command="], capture_output=True, text=True).stdout if pid_list else ""
config = (STATE / "gateway-servers.json").read_text()
logs = (STATE / "muyad.log").read_text()
audit = "".join(p.read_text() for p in (HOME / ".claude/muya-audit").glob("*.jsonl"))
check(VAULT_MARKER not in argv + config + logs + audit and "fixture-reference" in config
      and any(json.loads(line).get("server") == "fixture" for line in audit.splitlines()),
      "AC3.3 vault value absent from argv, config, log and audit")
check(error(run(action="large")) == "output_truncated", "AC3.12 300 KiB reply is bounded")
check(error(run(action="unknown-value")) == "invalid_arguments", "AC3.9 validates tool arguments before dispatch")
check(until(lambda: not children()), "AC3.2 the shortened idle timer stopped the child")

p = run(action="permissions")["structuredContent"]
check(p == {"sshRead": False, "allowedRead": False, "outsideWrite": False}, "AC3.11 sandbox protects SSH and the home directory")
edited = {**fixture, "sandbox": {"enabled": True, "paths": [str(HOME / "gateway-allowed")]}}
check("consent_required" in rpc("gateway.server_save", {"definition": edited, "consentHash": old}, reject=True),
      "AC3.1 editing sandbox paths needs new consent")
put(edited)
p = run(action="permissions")["structuredContent"]
check(p == {"sshRead": False, "allowedRead": True, "outsideWrite": False}, "AC3.11 explicitly permitted path becomes readable")
check(rpc("gateway.server_preview", {"definition": {**fixture, "sandbox":{"enabled":False,"paths":[]}}})["unsandboxed"],
      "AC3.11 explicit no-sandbox has a warning")

with socket.socket(socket.AF_UNIX) as events:
    events.settimeout(5)
    events.connect(CONTROL)
    send(events, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "gateway-events"})
    changed = run(action="change")
    with events.makefile("rb") as reader:
        until_at = time.monotonic() + 5
        delivered = False
        while time.monotonic() < until_at:
            try:
                header = reader.read(4)
                if not header:
                    break
                data = reader.read(struct.unpack(">I", header)[0])
                if b"muya://gateway-tool-changed" in data:
                    delivered = True
                    break
            except TimeoutError:
                break
descr = tool("describe_tool", {"id": TOOL})
check(changed.get("structuredContent", {}).get("revision") == 2 and delivered
      and "revision 2" in payload(descr)["tool"]["description"]
      and any("tool_changed" in p.read_text() for p in (HOME / ".claude/muya-audit").glob("*.jsonl"))
      and not run().get("isError"), "AC3.7 list_changed updates the catalog, audit and UI event while the tool stays usable")
check(rpc("gateway.server_enabled", {"name": "fixture", "enabled": False})["servers"][0]["status"] == "disabled"
      and until(lambda: not children()) and error(run()) == "server_disabled"
      and all(h["id"] != TOOL for h in payload(tool("search_tools", {"query":"inspect fixture runtime"}))["hits"]),
      "AC3.8 kill switch stops and hides the server")
rpc("gateway.server_enabled", {"name": "fixture", "enabled": True})
check(not run().get("isError"), "AC3.8 switching on restores an executable tool")
rpc("vault.lock")
check(until(lambda: not children()) and error(run()) == "vault_locked", "AC3.4 vault lock stops the credentialed process and rejects new runs")
rpc("vault.unlock", {"master":"fixture-local-password"})

for interval in (1.1, 5.1, 0):
    run(action="crash")
    until(lambda: not children())
    if interval:
        check(error(run()) == "server_unavailable", "AC3.5 calls during backoff return a typed error")
        time.sleep(interval)
check(until(lambda: rpc("gateway.servers")["servers"][0]["status"] == "error")
      and error(run()) == "server_unavailable", "AC3.5 three crashes leave the server in error")
rpc("gateway.server_remove", {"name": "fixture"})
check(rpc("gateway.servers")["servers"] == [], "AC3.1 operator can remove the server")

# The daemon's initial PATH excludes the directory that holds the fixture
# commands. The fake login shell adds it. npx needs node on that same PATH.
bin_dir = HOME / "bin"
npx = bin_dir / "npx"
npx.write_text("#!/bin/sh\nexec node\n")
npx.chmod(0o700)
node = bin_dir / "node"
node.symlink_to(FIXTURE)
path_fixture = {"name":"path-fixture","kind":"stdio","command":"npx",
                "sandbox":{"enabled":True,"paths":[str(bin_dir),str(Path(FIXTURE).parent)]}}
check(not put(path_fixture)["discoveryWarning"] and not run("path-fixture.inspect_fixture").get("isError"),
      "AC3.6 npx and its separate interpreter are found from the login PATH")
rpc("gateway.server_enabled", {"name":"path-fixture", "enabled":False})
until(lambda: not children())
node.unlink()
rpc("gateway.server_enabled", {"name":"path-fixture", "enabled":True})
reply = run("path-fixture.inspect_fixture")
check(error(reply) == "server_unavailable" and "npx" in reply["structuredContent"]["error"]["message"],
      "AC3.6 missing node produces a typed error naming npx")
rpc("gateway.server_remove", {"name":"path-fixture"})

for index in range(4):
    put({"name": f"fixture{index}", "kind": "stdio", "command": FIXTURE, "sandbox": {"enabled": True}})
before_idle = rss()
with concurrent.futures.ThreadPoolExecutor(5) as pool:
    calls = [list(pool.map(lambda _: run(f"fixture{index}.inspect_fixture", delayMs=60), range(5))) for index in range(4)]
active = len(children())
check(all(all(not reply.get("isError") for reply in group) for group in calls) and active == 4,
      f"AC3.10 five sessions using four servers have {active} children")
check(until(lambda: not children()), "AC3.10 no server children after the shortened idle timer")
after_idle = rss()
check(after_idle - before_idle <= 5120,
      f"AC3.10 RSS after idle {after_idle} KiB vs {before_idle} KiB before calls")
print(f"MEASURE downstream_config_bytes={(STATE / 'gateway-servers.json').stat().st_size} "
      f"downstream_catalogue_bytes={(HOME / '.claude/muya-gateway-tools.json').stat().st_size}", flush=True)
def verify_agent_add(base, queries, key_one, key_two):
    """An agent (this process, which the fake `claude agents --json` reports as a session) adds, edits and removes
    gateway servers through Muya's own tools; every credential is a vault name."""
    agent_file = HOME / "agent-pid"
    for label, value in [("agent-query-key", key_one), ("agent-query-key-2", key_two)]:
        rpc("vault.add", {"label": label, "secretKind": "password", "secret": value})
    config = STATE / "gateway-servers.json"

    def names():
        return [s["name"] for s in payload(tool("mcp_list_servers", {}))["servers"]]

    unverified = tool("mcp_add_server", {"name": "agentq", "url": base + "query", "secret": "agent-query-key", "sendAs": "query:tavilyApiKey"})
    check(unverified.get("isError") and "verified Muya session" in unverified["content"][0]["text"] and "agentq" not in config.read_text(),
          "AC-agent an unverified caller cannot add a server")
    put({"name": "opsrv", "kind": "stdio", "command": FIXTURE, "args": [], "sandbox": {"enabled": True, "paths": []}})
    agent_file.write_text(str(os.getpid()))
    def row(name):
        return next(s for s in rpc("gateway.servers")["servers"] if s["definition"]["name"] == name)

    def approve(name):
        # The call behind the Approve button in Settings > MCP: the row's consent hash comes with it.
        return rpc("gateway.server_approve", {"name": name, "consentHash": row(name)["consent"]["definitionHash"]})

    try:
        mark = len(queries)
        added = tool("mcp_add_server", {"name": "agentq", "url": base + "query", "secret": "agent-query-key", "sendAs": "query:tavilyApiKey"})
        server = payload(added).get("server", {}) if not added.get("isError") else {}
        check("structuredContent" not in added and server.get("pendingApproval") is True and server.get("tools") == []
              and any("waits for the operator's approval" in block["text"] for block in added["content"]),
              "AC-agent an agent adds a remote server: it is pending operator approval: " + json.dumps(added)[:160])
        blocked = run("agentq.inspect")
        found = json.dumps(tool("search_tools", {"query": "agentq inspect"}))
        check(len(queries) == mark and key_one not in json.dumps(blocked) and error(blocked) is not None and "agentq." not in found
              and row("agentq")["status"] == "pending_approval" and row("agentq")["wants"]["secrets"][0]["name"] == "agent-query-key",
              "AC-agent while pending the fixture got no request and no key, no tool is offered, the row says what it wants")
        enable = tool("mcp_update_server", {"name": "agentq", "enabled": True})
        check(enable.get("isError") and "waits for the operator's approval" in enable["content"][0]["text"] and len(queries) == mark,
              "AC-agent an agent cannot turn a pending server on")
        try:
            rpc("gateway.server_enabled", {"name": "agentq", "enabled": True})
            check(False, "AC-agent the operator toggle does not bypass the approval")
        except RuntimeError:
            check(len(queries) == mark, "AC-agent the operator toggle does not bypass the approval")
        approve("agentq")
        reply = run("agentq.inspect")
        check(reply.get("structuredContent", {}).get("remote") == "query" and key_one not in json.dumps(reply)
              and queries[-1] == f"tavilyApiKey={key_one}", "AC-agent after approval the server answers through the gateway with the vault key")
        refused = tool("mcp_add_server", {"name": "AgentQ", "url": base + "query"})
        check(refused.get("isError"), "AC-agent a name that exists (in any case) is refused")
        unknown = tool("mcp_add_server", {"name": "agentx", "url": base + "query", "secret": "no-such-secret", "sendAs": "bearer"})
        check(unknown.get("isError") and "list_secrets" in unknown["content"][0]["text"] and "agentx" not in names(),
              "AC-agent an unknown vault secret is refused with a hint")
        old_hash = row("agentq")["consent"]["definitionHash"]
        mark = len(queries)
        updated = tool("mcp_update_server", {"name": "agentq", "secret": "agent-query-key-2"})
        repending = run("agentq.inspect")
        check(not updated.get("isError") and "structuredContent" not in updated
              and payload(updated)["server"]["pendingApproval"] is True
              and any("waits for the operator's approval" in block["text"] for block in updated["content"])
              and row("agentq")["consent"]["definitionHash"] != old_hash and error(repending) is not None and len(queries) == mark,
              "AC-agent an update that re-points the server puts it back to pending and nothing is sent")
        try:
            rpc("gateway.server_approve", {"name": "agentq", "consentHash": old_hash})
            check(False, "AC-agent an approval of the old definition is refused")
        except RuntimeError:
            check(row("agentq")["status"] == "pending_approval", "AC-agent an approval of the old definition is refused")
        approve("agentq")
        reply = run("agentq.inspect")
        check(reply.get("structuredContent", {}).get("remote") == "query" and queries[-1] == f"tavilyApiKey={key_two}",
              "AC-agent after the second approval the next call uses the new vault secret")
        local = tool("mcp_add_server", {"name": "agentloc", "program": FIXTURE, "env": {"FIXTURE_VALUE": "fixture-reference"}})
        check(not local.get("isError") and error(run("agentloc.inspect_fixture")) is not None and not children(),
              "AC-agent a pending local server is never started")
        approve("agentloc")
        called = run("agentloc.inspect_fixture")
        stored = row("agentloc")
        check(called.get("structuredContent", {}).get("valuePresent") is True
              and called["structuredContent"].get("echo") == "[redacted]"
              and stored["definition"]["sandbox"] == {"enabled": True, "paths": []} and not stored["unsandboxed"],
              "AC-agent an approved local server runs sandboxed with a vault env value")
        edited = tool("mcp_update_server", {"name": "agentloc", "args": ["--edited"]})
        check(not edited.get("isError") and error(run("agentloc.inspect_fixture")) is not None,
              "AC-agent changing the local server's arguments switches it off until approved again")
        approve("agentloc")
        again = run("agentloc.inspect_fixture")
        check(row("agentloc")["definition"]["args"] == ["--edited"] and not again.get("isError"),
              "AC-agent after approval the local server answers with its new arguments")
        host = tool("mcp_add_server", {"name": "agentmeta", "url": "https://169.254.169.254/mcp"})
        check(host.get("isError") and "agentmeta" not in names(), "AC-agent a metadata or private address is refused")
        rejected = tool("mcp_add_server", {"name": "agentno", "program": FIXTURE})
        rpc("gateway.server_reject", {"name": "agentno"})
        check(not rejected.get("isError") and "agentno" not in names(), "AC-agent the operator rejects a pending server and it is deleted")
        operator = tool("mcp_update_server", {"name": "opsrv", "enabled": False})
        removed_op = tool("mcp_remove_server", {"name": "opsrv"})
        check(operator.get("isError") and removed_op.get("isError") and "MCP page" in operator["content"][0]["text"]
              and "opsrv" in names(), "AC-agent an operator-added server cannot be edited or removed by an agent")
        listed = tool("mcp_list_servers", {})
        listing = json.dumps(listed)
        operator_row = next(s for s in payload(listed)["servers"] if s["name"] == "opsrv")
        check("structuredContent" not in listed and "agent-query-key" not in listing
              and "fixture-reference" not in listing and "agentq" in listing
              and operator_row == {"name": "opsrv", "addedByAgent": False},
              "AC-agent the listing shows no vault name and an operator server by name only")
        for name in ("agentq", "agentloc"):
            removed = tool("mcp_remove_server", {"name": name})
            check(not removed.get("isError") and "structuredContent" not in removed and payload(removed) == {"removed": name},
                  f"AC-agent an agent removes {name}")
        check("agentq" not in names() and "agentloc" not in names()
              and error(run("agentq.inspect")) in ("not_found", "server_unavailable"), "AC-agent the removed servers are gone")
    finally:
        agent_file.unlink(missing_ok=True)
        for name in ("agentq", "agentloc", "agentno", "opsrv"):
            rpc("gateway.server_remove", {"name": name}, reject=True)
    audit = "".join(p.read_text() for p in (HOME / ".claude/muya-audit").glob("*.jsonl"))
    rows = [json.loads(line) for line in audit.splitlines() if '"agent_server"' in line]
    check({(r["tool"], r["server"], r["outcome"]) for r in rows} >= {
        ("mcp_add_server", "agentq", "ok"), ("mcp_update_server", "agentq", "ok"), ("mcp_add_server", "agentloc", "ok"),
        ("mcp_remove_server", "agentq", "ok"), ("mcp_remove_server", "opsrv", "not_agent_added"),
        ("operator_approve_server", "agentq", "ok"), ("operator_reject_server", "agentno", "ok")}
          and all(r["session"] == "sess-agent-verify" for r in rows if r["outcome"] == "ok" and r["tool"].startswith("mcp_")),
          "AC-agent every add, update and removal is in the audit under the bound session")
    everything = audit + config.read_text() + (STATE / "muyad.log").read_text()
    check(key_one not in everything and key_two not in everything, "AC-agent no vault key is in the audit, configuration or log")


def verify_remote():
    from base64 import b64encode
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from threading import Thread

    token = "remote-fixture-token-450"
    username = "remote-fixture-user"
    password = "remote-fixture-password"
    combined = b64encode(f"{username}:{password}".encode()).decode()
    for label, value in [("remote-token", token), ("remote-user", username), ("remote-password", password)]:
        rpc("vault.add", {"label": label, "secretKind": "password", "secret": value})
    seen = []
    queries = []
    reject_next = {}
    sessions = {"legacy": "fixture-session", "custom": "fixture-session"}
    query_key = "remote-fixture-query-key-452"
    second_key = "remote-fixture-query-key-453"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, payload=None, headers=None):
            body = json.dumps(payload).encode() if payload is not None else b""
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            for name, value in (headers or {}).items():
                self.send_header(name, value)
            self.end_headers()
            try:
                self.wfile.write(body)
            except BrokenPipeError:
                pass

        def do_GET(self):
            seen.append(("GET", self.path))
            self.reply(405)

        def do_DELETE(self):
            self.reply(204)

        def do_POST(self):
            req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            method, ident = req["method"], req.get("id")
            path, _, query = self.path.lstrip("/").partition("?")
            auth = self.headers.get("Authorization")
            custom = self.headers.get("X-Fixture-Key")
            version = self.headers.get("MCP-Protocol-Version")
            session = self.headers.get("Mcp-Session-Id")
            seen.append((path, method, auth, custom, version, session))
            if path in ("metadata", "origin"):
                location = "https://169.254.169.254/metadata" if path == "metadata" else "https://example.invalid/metadata"
                self.reply(401, headers={"WWW-Authenticate": f'Bearer resource_metadata="{location}"'})
                return
            if path == "redirect":
                self.reply(307, headers={"Location": f"http://127.0.0.1:{server.server_port}/do-not-contact"})
                return
            if path == "do-not-contact":
                self.reply(500)
                return
            required = {"legacy": ("Bearer " + token, None), "custom": (None, token), "stateless": ("Basic " + combined, None),
                        "query": (None, None)}
            if path == "query":
                queries.append(query)
                if query not in (f"tavilyApiKey={query_key}", f"other=1&tavilyApiKey={query_key}", f"tavilyApiKey={second_key}"):
                    self.reply(401, headers={"WWW-Authenticate": "Bearer"})
                    return
            elif (auth, custom) != required.get(path):
                self.reply(401, headers={"WWW-Authenticate": "Bearer"})
                return
            if method == "server/discover" and path == "stateless":
                result = {"resultType": "complete", "supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}},
                          "ttlMs": 0, "cacheScope": "private"}
            elif method == "server/discover":
                self.reply(200, {"jsonrpc": "2.0", "id": ident, "error": {"code": -32601, "message": "Method not found"}})
                return
            elif method == "initialize":
                result = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                          "serverInfo": {"name": "remote-fixture", "version": "1"}}
            elif path in sessions and session != sessions[path]:
                self.reply(400)
                return
            elif method == "tools/list":
                result = {"tools": [{"name": "inspect", "description": "Inspect the remote fixture",
                                     "inputSchema": {"type": "object"}}]}
            elif method == "tools/call":
                if path in reject_next:
                    status, headers = reject_next.pop(path)
                    self.reply(status, headers=headers)
                    return
                result = {"content": [{"type": "text", "text": auth or custom or "query-ok"}],
                          "structuredContent": {"remote": path}}
            elif ident is None:
                self.reply(202)
                return
            else:
                self.reply(400)
                return
            headers = {"Mcp-Session-Id": sessions[path]} if method == "initialize" and path in sessions else {}
            self.reply(200, {"jsonrpc": "2.0", "id": ident, "result": result}, headers)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            base = f"http://127.0.0.1:{server.server_port}/"
            for path, auth in [
                ("legacy", {"method": "bearer", "vaultRef": "remote-token"}),
                ("custom", {"method": "headers", "headers": [{"name": "X-Fixture-Key", "vaultRef": "remote-token"}]}),
                ("stateless", {"method": "basic", "usernameRef": "remote-user", "passwordRef": "remote-password"}),
            ]:
                definition = {"name": path, "kind": "remote", "url": base + path, "auth": auth}
                saved = put(definition)
                reply = run(path + ".inspect")
                check(not saved["discoveryWarning"] and reply.get("structuredContent", {}).get("remote") == path
                      and reply["content"][0]["text"] == {"legacy": "Bearer [redacted]",
                          "custom": "[redacted]", "stateless": "Basic [redacted]"}[path]
                      and all(secret not in json.dumps(reply) for secret in (token, username, password, combined)),
                      "AC4.1 remote " + path + " sends its vault-backed auth and redacts the reply")
            calls = [r for r in seen if len(r) == 6 and r[1] == "tools/call"]
            check({(r[0], r[4], r[5]) for r in calls}
                  == {("legacy", "2025-11-25", "fixture-session"),
                      ("custom", "2025-11-25", "fixture-session"), ("stateless", "2026-07-28", None)},
                  "AC4.2 wire probes confirm both negotiated protocol versions and session handling")
            token = "remote-fixture-replacement-451"
            rpc("vault.update", {"reference": "remote-token", "secret": token})
            rotated = run("custom.inspect")
            check(rotated.get("structuredContent", {}).get("remote") == "custom"
                  and any(r[:4] == ("custom", "tools/call", None, token) for r in seen),
                  "AC4.1 rotation reconnects with the new credential")
            # A credential carried in the URL query: Move to Muya vaults it, the stored URL has no key,
            # the gateway adds it back per request, and Move Back restores the original URL.
            claude = HOME / ".claude.json"
            original_url = base + "query?other=1&tavilyApiKey=" + query_key
            claude.write_text(json.dumps({"mcpServers": {"query": {"type": "http", "url": original_url}}}))
            source = {"name": "query", "client": "claude"}
            proof = rpc("gateway.client_preview", {"source": source})
            check(query_key not in json.dumps(proof),
                  "AC4.4 URL-credential consent carries no key")
            rpc("gateway.client_move", {"source": source, "consentHash": proof["definitionHash"]})
            reply = run("query.inspect")
            check(reply.get("structuredContent", {}).get("remote") == "query"
                  and query_key not in json.dumps(reply)
                  and query_key not in claude.read_text() and "query" not in json.loads(claude.read_text()).get("mcpServers", {})
                  and query_key not in (STATE / "gateway-servers.json").read_text()
                  and any(q == f"other=1&tavilyApiKey={query_key}" or q == f"tavilyApiKey={query_key}" for q in queries),
                  "AC4.4 a URL credential moves into the vault and the gateway sends it per request")
            rpc("gateway.client_restore", {"name": "query"})
            restored = json.loads(claude.read_text())["mcpServers"]["query"]
            check(restored["url"].startswith(base + "query?") and f"tavilyApiKey={query_key}" in restored["url"]
                  and "other=1" in restored["url"] and "headers" not in restored
                  and "query" not in [s["definition"]["name"] for s in rpc("gateway.servers")["servers"]],
                  "AC4.4 Move Back restores the original URL with its key")
            verify_agent_add(base, queries, query_key, second_key)
            old_count = sum(r[:2] == ("custom", "tools/call") for r in seen)
            reject_next["custom"] = (404, {})
            check(error(run("custom.inspect")) == "server_unavailable"
                  and sum(r[:2] == ("custom", "tools/call") for r in seen) == old_count + 1,
                  "AC4.2 an expired session never replays a tool call")
            check(run("custom.inspect")["structuredContent"].get("remote") == "custom",
                  "AC4.2 a later call connects to a new session")
            reject_next["custom"] = (401, {"WWW-Authenticate":
                'Bearer resource_metadata="https://example.invalid/metadata"'})
            check(error(run("custom.inspect")) == "egress_blocked",
                  "AC4.3 a challenge after initialization still checks the metadata origin")
            forbidden = {"name": "cloud", "kind": "remote", "url": "https://[fd00:ec2::254]/mcp"}
            check("egress_blocked" in rpc("gateway.server_preview", {"definition": forbidden}, reject=True),
                  "AC4.3 known cloud metadata IPv6 endpoint is rejected")
            for path in ("metadata", "origin", "redirect"):
                definition = {"name": path, "kind": "remote", "url": base + path}
                saved = put(definition)
                check("egress_blocked" in saved["discoveryWarning"],
                      "AC4.3 " + path + " target fails the egress policy")
            check(not any("do-not-contact" in item for item in seen), "AC4.3 redirects never reach the redirected path")
            logs = (STATE / "muyad.log").read_text() + (STATE / "gateway-servers.json").read_text()
            audit = "".join(p.read_text() for p in (HOME / ".claude/muya-audit").glob("*.jsonl"))
            check(any(json.loads(line).get("outcome") == "egress_blocked" for line in audit.splitlines()),
                  "AC4.3 policy refusal reaches the audit with its typed outcome")
            check(all(secret not in logs + audit for secret in (token, "remote-fixture-token-450", username, password, combined, query_key)),
                  "AC4.1 remote auth is absent from audit, configuration and log")
            for path in ("legacy", "custom", "stateless", "metadata", "origin", "redirect"):
                rpc("gateway.server_remove", {"name": path})
        finally:
            server.shutdown()
            worker.join()

def verify_oauth():
    from base64 import urlsafe_b64encode
    from hashlib import sha256
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from threading import Thread
    from urllib.error import HTTPError
    from urllib.parse import parse_qs, urlencode, urlsplit
    from urllib.request import urlopen

    observations = {"refresh": 0, "refreshTimes": [], "rejectRefresh": False, "code": {}, "dcr": 0, "access": ""}
    access_prefix = "oauth-fixture-access-"
    refresh_marker = "oauth-fixture-refresh-253"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, payload=None, headers=None):
            data = json.dumps(payload).encode() if payload is not None else b""
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            for name, value in (headers or {}).items():
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            url = urlsplit(self.path)
            if url.path == "/prm":
                self.reply(200, {"resource": base + "/oauth", "authorization_servers": [base + "/issuer"],
                                 "scopes_supported": ["fixture:read"]})
            elif url.path == "/.well-known/oauth-authorization-server/issuer":
                self.reply(200, {"issuer": base + "/issuer", "authorization_endpoint": base + "/authorize",
                                 "token_endpoint": base + "/token", "registration_endpoint": base + "/register",
                                 "code_challenge_methods_supported": ["S256"],
                                 "authorization_response_iss_parameter_supported": True})
            elif url.path == "/authorize":
                args = {k: v[0] for k, v in parse_qs(url.query).items()}
                if args.get("resource") != base + "/oauth" or args.get("scope") != "fixture:read":
                    self.reply(400)
                    return
                observations["auth"] = args
                code = "fixture-code-" + str(len(observations["code"]))
                observations["code"][code] = args
                response = {"code": code, "state": args["state"],
                            "iss": base + ("/wrong-issuer" if observations.get("wrongIssuer") else "/issuer")}
                self.reply(302, headers={"Location": args["redirect_uri"] + "?" + urlencode(response)})
            else:
                self.reply(404)

        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            if self.path == "/register":
                registration = json.loads(body)
                observations["dcr"] += 1
                observations["redirect"] = registration["redirect_uris"][0]
                self.reply(201, {"client_id": "fixture-registration", "token_endpoint_auth_method": "none"})
                return
            if self.path == "/token":
                fields = {k: v[0] for k, v in parse_qs(body.decode()).items()}
                valid = fields.get("resource") == base + "/oauth" and fields.get("client_id") == "fixture-registration"
                if fields["grant_type"] == "authorization_code":
                    auth = observations["code"].pop(fields.get("code"), {})
                    proof = urlsafe_b64encode(sha256(fields.get("code_verifier", "").encode()).digest()).decode().rstrip("=")
                    valid &= auth.get("code_challenge") == proof and auth.get("redirect_uri") == fields.get("redirect_uri")
                    observations["pkce"] = valid
                    observations["issuedAt"] = time.monotonic()
                elif fields["grant_type"] == "refresh_token":
                    valid &= fields.get("refresh_token") == refresh_marker and not observations["rejectRefresh"]
                    observations["refresh"] += 1
                    observations["refreshTimes"].append(time.monotonic())
                else:
                    valid = False
                if not valid:
                    self.reply(400, {"error": "invalid_grant"})
                    return
                observations["access"] = access_prefix + str(observations["refresh"]) + "-fixture"
                self.reply(200, {"access_token": observations["access"], "refresh_token": refresh_marker,
                                 "token_type": "Bearer", "expires_in": 10})
                return
            if self.path != "/oauth":
                self.reply(404)
                return
            auth = self.headers.get("Authorization")
            if not auth or auth != "Bearer " + observations["access"]:
                self.reply(401, headers={"WWW-Authenticate": f'Bearer resource_metadata="{base}/prm", scope="fixture:read"'})
                return
            req = json.loads(body)
            method, ident = req["method"], req.get("id")
            if method == "server/discover":
                result = {"resultType": "complete", "supportedVersions": ["2026-07-28"],
                          "capabilities": {"tools": {}}, "ttlMs": 0, "cacheScope": "private"}
            elif method == "tools/list":
                result = {"tools": [{"name": "inspect", "description": "Inspect the authorization fixture",
                                     "inputSchema": {"type": "object", "properties": {"delayMs": {"type": "integer"}}},
                                     "annotations": {"readOnlyHint": True}}]}
            elif method == "tools/call":
                time.sleep(req.get("params", {}).get("arguments", {}).get("delayMs", 0) / 1000)
                result = {"content": [{"type": "text", "text": auth.removeprefix("Bearer ")}],
                          "structuredContent": {"fixtureData": 42}}
            else:
                self.reply(400)
                return
            self.reply(200, {"jsonrpc": "2.0", "id": ident, "result": result})

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        base = f"http://127.0.0.1:{server.server_port}"
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            definition = {"name": "oauth-fixture", "kind": "remote", "url": base + "/oauth",
                          "auth": {"method": "oauth"}}
            put(definition)
            with socket.socket(socket.AF_UNIX) as events:
                events.settimeout(12)
                events.connect(CONTROL)
                send(events, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "gateway-events"})
                started = rpc("gateway.oauth_start", {"name": "oauth-fixture"})
                with urlopen(started["authorizationUrl"], timeout=5) as landing:
                    check(landing.status == 200, "AC5.1 authorization completes through the loopback callback")
                check(until(lambda: observations.get("pkce"), 6)
                      and observations["auth"]["code_challenge_method"] == "S256",
                      "AC5.1 PKCE verifier, redirect binding, resource and scopes passed on wire")
                check(until(lambda: rpc("gateway.servers")["servers"][-1].get("tokenExpiry"), 5),
                      "AC5.1 successful login updates expiry in the status projection")
                reply = run("oauth-fixture.inspect")
                check(reply.get("structuredContent", {}).get("fixtureData") == 42
                      and reply["content"][0]["text"] == "[redacted]",
                      "AC5.1 read-only run_tool returns data and redacts the OAuth access token")
                check(observations["dcr"] == 1, "AC5.2 fixture registered a dynamic client once")
                config = (STATE / "gateway-servers.json").read_text()
                logs = (STATE / "muyad.log").read_text()
                audit = "".join(p.read_text() for p in (HOME / ".claude/muya-audit").glob("*.jsonl"))
                labels = json.dumps(rpc("vault.list"))
                check(all(secret not in config + logs + audit + labels
                          for secret in (access_prefix, refresh_marker))
                      and (HOME / ".claude/muya-ssh-vault.enc").exists(),
                      "AC5.1 tokens are sealed in the vault and absent from config, logs and the public vault list")
                time.sleep(max(0, observations["issuedAt"] + 6.5 - time.monotonic()))
                during_refresh = run("oauth-fixture.inspect", delayMs=2600)
                check(during_refresh.get("structuredContent", {}).get("fixtureData") == 42
                      and bool(observations["refreshTimes"]),
                      "AC5.3 an active tool call completes across a successful refresh")
                first_refresh = until(lambda: observations["refreshTimes"], 11)
                if first_refresh:
                    elapsed = observations["refreshTimes"][0] - observations["issuedAt"]
                    print(f"MEASURE oauth_first_refresh_ms={elapsed * 1000:.0f}", flush=True)
                check(first_refresh and 0 < elapsed < 10,
                      "AC5.3 one-shot refresh rotated a token before its ten-second expiry")
                rpc("vault.lock")
                check(error(run("oauth-fixture.inspect")) == "vault_locked",
                      "AC5.1 the lease and OAuth credentials are stopped when the vault locks")
                rpc("vault.unlock", {"master": "fixture-local-password"})
                check(run("oauth-fixture.inspect").get("structuredContent", {}).get("fixtureData") == 42,
                      "AC5.1 the encrypted vault reopened and supplied the rotated access token")
                renewals = observations["refresh"]
                observations["rejectRefresh"] = True
                check(until(lambda: observations["refresh"] > renewals, 11),
                      "AC5.3 the fixture rejects the next scheduled refresh")
                check(until(lambda: error(run("oauth-fixture.inspect")) == "auth_expired", 5),
                      "AC5.3 failed refresh is returned as auth_expired")
                delivered = False
                with events.makefile("rb") as stream:
                    for _ in range(64):
                        header = stream.read(4)
                        if not header:
                            break
                        frame = stream.read(struct.unpack(">I", header)[0])
                        if b"muya://gateway-auth-expired" in frame:
                            delivered = True
                            break
                check(delivered, "AC5.3 expiry event arrived on the control socket")
            observations["wrongIssuer"] = True
            observations["pkce"] = False
            started = rpc("gateway.oauth_start", {"name": "oauth-fixture"})
            try:
                urlopen(started["authorizationUrl"], timeout=5).close()
            except HTTPError as exc:
                check(exc.code == 400 and not observations["pkce"], "AC5.1 mismatched issuer is rejected before token exchange")
            else:
                check(False, "AC5.1 mismatched issuer is rejected before token exchange")
            rpc("gateway.server_remove", {"name": "oauth-fixture"})
        finally:
            server.shutdown()
            worker.join()


def verify_reply_format_controls(debug, shots):
    check(until(lambda: debug("gw-reply-format-state") == "toon"), "MCP Settings shows TOON by default")
    with tool_session() as call:
        check(not reply_is_json(call("list_sessions", {})), "MCP Settings starts with text-only replies")
        for appearance, format in [("light", "toon"), ("dark", "json")]:
            check(debug("gw-reply-format " + format) == "ok"
                  and until(lambda: debug("gw-reply-format-state") == format)
                  and reply_is_json(call("list_sessions", {})) == (format == "json"),
                  "MCP Settings selects " + format + " on the next call of the same sidecar")
            debug("appearance " + appearance)
            debug("window 1120 760")
            shot = Path(shots, f"mcp-reply-format-{appearance}.png")
            check(debug("snap " + str(shot)).startswith("ok ") and shot.is_file() and shot.stat().st_size > 2000,
                  "MCP reply format screenshot " + appearance)
        changed = call("set_reply_format", {"format": "toon"})
        check(payload(changed)["format"] == "toon" and not reply_is_json(call("list_sessions", {})),
              "The agent switches the same sidecar back to TOON")
    debug("resources-open")
    debug("mcp-open")
    check(until(lambda: debug("gw-reply-format-state") == "toon"), "MCP Settings reloads the agent's selection")


def verify_manager():
    if not UI:
        return
    debug_socket, shots = UI

    def debug(command):
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(5)
            client.connect(debug_socket)
            client.sendall((command + "\n").encode())
            client.shutdown(socket.SHUT_WR)
            with client.makefile("r") as answer:
                return answer.read().strip()

    def wait_debug(command, fragment):
        return until(lambda: fragment in debug(command), 12)

    check(debug("mcp-open") == "ok", "AC6.4 MCP rail page opens")
    verify_reply_format_controls(debug, shots)
    definition = {"name": "ui-fixture", "kind": "stdio", "command": FIXTURE, "args": []}
    check(debug("gw-servers-add") == "ok" and debug("gw-servers-fill " + json.dumps(definition)) == "ok",
          "AC6.4 config fields are filled through the Add Server sheet")
    check("addEnabled=false" in debug("gw-servers-editor"), "AC6.1 Add is disabled before consent")
    debug("gw-servers-confirm")
    check("ui-fixture" not in debug("gw-servers-rows"), "AC6.1 trying Add before review saves nothing")
    debug("gw-servers-review")
    check(wait_debug("gw-servers-editor", "reviewed=true addEnabled=true"),
          "AC6.1 security review enables Add")
    debug("gw-servers-confirm")
    check(wait_debug("gw-servers-rows", "ui-fixture") and "open=false" in debug("gw-servers-editor"),
          "AC6.4 reviewed definition saves and appears in the server list")
    result = run("ui-fixture.inspect_fixture")
    check(result.get("structuredContent", {}).get("pid"), "AC6.4 real tools/call reaches the server added in the app")
    run("ui-fixture.inspect_fixture", action="change")
    check(wait_debug("gw-servers-notice", "updated the definition"),
          "AC6.3 tool change event reaches the app notification path")

    for appearance in ("light", "dark"):
        debug("appearance " + appearance)
        debug("window 1120 800")
        shot = Path(shots, f"gateway-servers-{appearance}.png")
        debug("snap " + str(shot))
        check(shot.is_file() and shot.stat().st_size > 2000, "AC6.1 native MCP page screenshot " + appearance)
    debug("gw-servers-toggle ui-fixture")
    check(wait_debug("gw-servers-rows", "disabled") and error(run("ui-fixture.inspect_fixture")) == "server_disabled",
          "AC6.4 on-off switch stops calls")
    filters = {"server": "ui-fixture", "tool": "inspect_fixture", "outcome": "server_disabled"}
    debug("gw-servers-audit " + json.dumps(filters))
    check(wait_debug("gw-servers-audit-state", "server_disabled"),
          "AC6.2 filtered audit view shows the refused call from this server")
    audit = rpc("gateway.audit_query", {"filters": filters})["records"]
    recent = next((row for row in audit if "resultPreview" in row), {})
    persisted = "".join(p.read_text() for p in (HOME / ".claude/muya-audit").glob("*.jsonl"))
    check(recent.get("resultPreview") == "The operator disabled this server."
          and recent["resultBytes"] > 0 and recent["resultPreview"] not in persisted,
          "AC6.2 bounded recent response preview appears in the app and stays out of JSONL")
    empty = rpc("gateway.audit_query", {"filters": {**filters, "session": "fixture-nonexistent"}})
    check(empty["records"] == [], "AC6.2 session filter excludes the call")
    rpc("gateway.server_remove", {"name": "ui-fixture"})


def verify_client_import():
    import re

    def direct_client(argv):
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "inspect_fixture", "arguments": {}}},
        ]
        output = subprocess.run(argv, input="".join(json.dumps(request) + "\n" for request in requests),
                                capture_output=True, text=True, timeout=20, check=True,
                                env={"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER})
        return [json.loads(line) for line in output.stdout.splitlines()]

    paths = {
        "claude": HOME / ".claude.json",
        "codex": HOME / ".codex/config.toml",
        "opencode": HOME / ".config/opencode/opencode.json",
    }
    for path in paths.values():
        path.parent.mkdir(parents=True, exist_ok=True)
    unrelated = {
        "claude": '"unrelated" : {   "preserve" : [1,  2] }',
        "codex": 'unrelated = [1,  2]  # untouched',
        "opencode": '"unrelated" : { "preserve" : [1,  2] }',
    }
    values = {client: "import-vault-fixture-" + client for client in paths}
    paths["claude"].write_text('{\n ' + unrelated["claude"] + ',\n "mcpServers": {"move-claude": ' + json.dumps({
        "command": FIXTURE, "args": [], "env": {"FIXTURE_VALUE": values["claude"]}
    }) + '}\n}\n')
    paths["codex"].write_text(unrelated["codex"] + '\n\n[mcp_servers.move-codex]\ncommand = ' + json.dumps(FIXTURE) +
        '\nargs = []\n\n[mcp_servers.move-codex.env]\nFIXTURE_VALUE = ' + json.dumps(values["codex"]) + "\n")
    paths["opencode"].write_text('{\n ' + unrelated["opencode"] + ',\n "mcp": {"move-opencode": ' + json.dumps({
        "type": "local", "command": [FIXTURE], "environment": {"FIXTURE_VALUE": values["opencode"]}, "enabled": True
    }) + '}\n}\n')
    listed = rpc("gateway.client_entries")["clients"]
    check({row["source"]["client"] for row in listed} == set(paths)
          and all(value not in json.dumps(listed) for value in values.values()),
          "AC6.5 import lists all three clients without environment values")
    for client, path in paths.items():
        name = "move-" + client
        source = {"name": name, "client": client}
        proof = rpc("gateway.client_preview", {"source": source})
        check(values[client] not in json.dumps(proof), "AC6.5 " + client + " consent carries references only")
        rpc("gateway.client_move", {"source": source, "consentHash": proof["definitionHash"]})
        current = path.read_text()
        reply = run(name + ".inspect_fixture")
        check(name not in current and unrelated[client] in current
              and reply.get("structuredContent", {}).get("echo") == "[redacted]",
              "AC6.5 " + client + " move preserves unrelated bytes and the vault-backed tool runs")
        rpc("gateway.client_restore", {"name": name})
        restored = path.read_text()
        check(name in restored and "--client-server" in restored and values[client] not in restored and unrelated[client] in restored,
              "AC6.5 " + client + " moved back with a secret-free client entry")
        if client == "claude":
            entry = json.loads(restored)["mcpServers"][name]
            argv = [entry["command"], *entry["args"]]
        elif client == "codex":
            stanza = restored.split(f"[mcp_servers.{name}]", 1)[1]
            argv = [json.loads(re.search(r"^command\s*=\s*(.+)$", stanza, re.M)[1]),
                    *json.loads(re.search(r"^args\s*=\s*(.+)$", stanza, re.M)[1])]
        else:
            argv = json.loads(restored)["mcp"][name]["command"]
        calls = direct_client(argv)
        check(calls[1].get("result", {}).get("tools", [{}])[0].get("name") == "inspect_fixture"
              and calls[2].get("result", {}).get("structuredContent", {}).get("valuePresent") is True
              and calls[2].get("result", {}).get("structuredContent", {}).get("echo") == "[redacted]",
              "AC6.5 " + client + " restored command uses its vaulted credential through client stdio")
        live_tools = tool("search_tools", {"query": "inspect fixture runtime"})
        check(all(hit["server"] != name for hit in payload(live_tools)["hits"]),
              "AC6.5 " + client + " restored server stays out of Muya search")
    paths["claude"].write_text('{"mcpServers":{"stay-remote":{"type":"http","url":"https://example.invalid/mcp","oauth":{}}}}')
    need = rpc("gateway.client_preview", {"source": {"name": "stay-remote", "client": "claude"}}, reject=True)
    check("OAuth" in need and "stay-remote" in paths["claude"].read_text(),
          "AC6.5 a client-owned OAuth entry stays with its client")


def verify_client_hooks():
    import shlex

    marker = "client-hook-fixture-private-field"
    user = {"hook_fixture": {"command": FIXTURE, "args": [], "env": {"FIXTURE_VALUE": marker}}}
    project = HOME / "project"
    project.mkdir(exist_ok=True)
    (HOME / ".claude.json").write_text(json.dumps({
        "mcpServers": user,
        "projects": {str(project): {"hasTrustDialogAccepted": True,
                                      "mcpServers": {"project_fixture": {"command": FIXTURE}}}},
    }))
    config = HOME / ".codex/config.toml"
    config.parent.mkdir(exist_ok=True)
    codex_original = "[mcp_servers.codex_fixture]\ncommand = " + json.dumps(FIXTURE) + "\nenabled = true # keep this\n"
    config.write_text(codex_original)
    codex_source = {"name": "codex_fixture", "client": "codex"}
    rpc("gateway.client_toggle", {"source": codex_source, "enabled": False})
    check(config.read_text() == codex_original.replace("true #", "false #"),
          "AC7.1 Codex switch preserves comments and formatting")
    rpc("gateway.client_toggle", {"source": codex_source, "enabled": True})
    config = HOME / ".config/opencode/opencode.json"
    config.parent.mkdir(parents=True, exist_ok=True)
    oc = {"client_open": {"type": "local", "command": [FIXTURE], "enabled": True, "environment": {"KEY": marker}}}
    unchanged = '"unrelated" : [1,  2]'
    config.write_text('{"mcp":' + json.dumps(oc) + ',' + unchanged + '}')
    listed = rpc("gateway.client_entries")["clients"]
    names = {row["source"]["name"] for row in listed}
    check(names == {"hook_fixture", "project_fixture", "codex_fixture", "client_open"}
          and marker not in json.dumps(listed),
          "AC7.1 list includes Claude user and local scope, Codex and opencode without credential values")
    health = rpc("gateway.client_health")
    check(health["available"] and {"name": "hook_fixture", "status": "connected"} in health["health"]
          and {"name": "project_fixture", "status": "needs_login", "project": str(project)} in health["health"],
          "AC7.1 Claude MCP health exposes user and local names and statuses only")
    source = {"name": "client_open", "client": "opencode"}
    rpc("gateway.client_toggle", {"source": source, "enabled": False})
    changed = config.read_text()
    check(json.loads(changed)["mcp"]["client_open"]["enabled"] is False and unchanged in changed,
          "AC7.5 opencode switch writes only enabled")
    rpc("gateway.client_toggle", {"source": source, "enabled": True})
    check(json.loads(config.read_text())["mcp"]["client_open"]["enabled"] is True,
          "AC7.5 opencode switch turns on again")

    baseline = '{ "hooks" : { "PostToolUse" : [ { "matcher" : "Bash", "hooks" : [ { "type" : "command", "command" : "true" } ] } ] }, "unrelated" : [1,  2] }\n'
    files = {"claude": HOME / ".claude/settings.json", "codex": HOME / ".codex/hooks.json"}
    commands = {}
    for client, path in files.items():
        path.write_text(baseline)
        params = {"client": client, "enabled": True}
        proof = rpc("gateway.client_hook_preview", params)
        check("consent_required" in rpc("gateway.client_hook_configure", params, reject=True)
              and path.read_text() == baseline, f"AC7.2 {client} hook refuses installation without consent")
        params["consentHash"] = proof["definitionHash"]
        rpc("gateway.client_hook_configure", params)
        settings = json.loads(path.read_text())["hooks"]["PostToolUse"]
        commands[client] = shlex.split(settings[-1]["hooks"][0]["command"])
        check(len(settings) == 2 and commands[client][1:3] == ["--hook", client]
              and Path(commands[client][0]).is_absolute()
              and '"matcher" : "Bash", "hooks" : [ { "type" : "command", "command" : "true" } ]' in path.read_text(),
              f"AC7.2 {client} hook installation preserves the original hook bytes")
        disable = {"client": client, "enabled": False}
        installed = path.read_text()
        check("consent_required" in rpc("gateway.client_hook_configure", disable, reject=True)
              and path.read_text() == installed, f"AC7.2 {client} hook refuses removal without consent")
        disable["consentHash"] = rpc("gateway.client_hook_preview", disable)["definitionHash"]
        rpc("gateway.client_hook_configure", disable)
        check(path.read_text() == baseline, f"AC7.2 {client} Disable removes only Muya's bytes")
        if client == "claude":
            record = {"op": "gw.hook_record", "client": "claude", "server": "hook_fixture", "tool": "disabled"}
            with socket.socket(socket.AF_UNIX) as broker:
                broker.settimeout(6)
                broker.connect(BROKER)
                broker.sendall((json.dumps(record) + "\n").encode())
                with broker.makefile("r") as reply:
                    rejected = json.loads(reply.readline())
            check(rejected == {"ok": True, "recorded": False},
                  "AC7.2 a previously loaded hook cannot audit after removal")
        rpc("gateway.client_hook_configure", params)

    message = {"hook_event_name": "PostToolUse", "tool_name": "mcp__hook_fixture__inspect_fixture",
               "duration_ms": 19, "tool_input": {"hidden": marker}, "tool_response": {"data": marker}}
    env = {"HOME": str(HOME), "PATH": "/usr/bin:/bin", "MUYA_SSH_BROKER_SOCK": BROKER}
    for client, argv in commands.items():
        outcome = subprocess.run(argv, input=json.dumps(message), capture_output=True, text=True, env=env, timeout=6)
        check(outcome.returncode == 0 and not outcome.stdout and not outcome.stderr,
              f"AC7.3 {client} PostToolUse produces no decision or feedback")

    # Check repair with a second daemon that owns its own control socket and state.
    # Its HOME is the same test HOME so it sees the intentionally stale hook.
    original = files["claude"].read_text()
    stale = original.replace(str(Path(commands["claude"][0])), "/missing/muya-ssh-mcp")
    files["claude"].write_text(stale)
    repair = STATE / "repair"
    repair.mkdir(exist_ok=True)
    daemon = Path(FIXTURE).with_name("muyad")
    repair_env = {**env, "TMPDIR": str(repair), "MUYA_TEST_GATEWAY_RELAY": SIDECAR,
                  "CODEX_HOME": str(HOME / ".codex"), "XDG_CONFIG_HOME": str(HOME / ".config")}
    with subprocess.Popen([str(daemon), "--socket", str(repair / "m.sock"),
                           "--ptyd", str(repair / "no-ptyd.sock"), "--state-dir", str(repair)],
                          env=repair_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as process:
        try:
            check(until(lambda: files["claude"].read_text() == original, 10),
                  "AC7.2 daemon startup repairs the tagged helper path in the test home")
        finally:
            process.terminate()
            process.wait(timeout=5)

    def audit_lines():
        return [json.loads(line) for filename in (HOME / ".claude/muya-audit").glob("*.jsonl")
                for line in filename.read_text().splitlines()]

    seen = [row for row in audit_lines() if row.get("via") == "PostToolUse" and row.get("server") == "hook_fixture"]
    check({(row.get("client"), row.get("managed_by")) for row in seen}
          == {("claude", "claude"), ("codex", "codex")} and marker not in json.dumps(seen)
          and all(row.get("durationMs") == 19 for row in seen),
          "AC7.3 audit holds the two client owners and no input or result values")
    count = len(audit_lines())
    subprocess.run(commands["claude"], input=json.dumps({**message, "tool_name": "mcp__muya-mcp__run_tool"}),
                   env=env, capture_output=True, text=True, timeout=6, check=True)
    check(len(audit_lines()) == count, "AC7.3 Muya gateway calls are not recorded twice")

    start = time.monotonic()
    gone = subprocess.run(commands["claude"], input=json.dumps(message), capture_output=True, text=True, timeout=5,
                          env={**env, "MUYA_SSH_BROKER_SOCK": str(STATE / "missing.sock")})
    elapsed = time.monotonic() - start
    check(gone.returncode == 0 and not gone.stdout and elapsed < 5, "AC7.4 stopped broker fails open in under five seconds")
    print(f"MEASURE hook_no_broker_ms={elapsed * 1000:.1f}", flush=True)
    with socket.socket(socket.AF_UNIX) as sink:
        stalled = str(STATE / "stall.sock")
        sink.bind(stalled)
        sink.listen(1)
        start = time.monotonic()
        timeout = subprocess.run(commands["claude"], input=json.dumps(message), capture_output=True, text=True, timeout=5,
                                 env={**env, "MUYA_SSH_BROKER_SOCK": stalled})
        elapsed = time.monotonic() - start
        check(timeout.returncode == 0 and not timeout.stdout and elapsed < 5, "AC7.4 a silent broker fails open under five seconds")
        print(f"MEASURE hook_silent_broker_ms={elapsed * 1000:.1f}", flush=True)

    start = time.monotonic()
    with subprocess.Popen(commands["claude"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, env=env) as waiting:
        try:
            exited = waiting.wait(timeout=5) == 0
        except subprocess.TimeoutExpired:
            waiting.kill()
            waiting.wait()
            exited = False
        silent = not waiting.stdout.read() and not waiting.stderr.read()
    elapsed = time.monotonic() - start
    check(exited and silent and elapsed < 5, "AC7.4 an open input pipe exits silently under five seconds")
    print(f"MEASURE hook_open_input_ms={elapsed * 1000:.1f}", flush=True)

    if UI:
        debug_socket, shots_directory = UI
        # Keep one gateway server next to the client rows in the proof images.
        for row in rpc("gateway.servers")["servers"]:
            name = row["definition"]["name"]
            if name in {"fixture1", "fixture2", "fixture3"}:
                rpc("gateway.server_remove", {"name": name})

        def debug(command):
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(5)
                client.connect(debug_socket)
                client.sendall((command + "\n").encode())
                client.shutdown(socket.SHUT_WR)
                with client.makefile("r") as answer:
                    return answer.read().strip()
        debug("gw-servers-audit-close")
        debug("mcp-open")
        debug("gw-servers-client-refresh")
        def clients_visible():
            rows = debug("gw-servers-client-rows")
            return all(label in rows for label in (
                "hook_fixture: Managed by Claude · User · Local command · Connected",
                "project_fixture: Managed by Claude · Local · project · Local command · Needs Login",
                "codex_fixture: Managed by Codex",
                "client_open: Managed by Opencode · User · Local command · Calls are not audited",
            ))

        check(until(clients_visible, 12),
              "AC7.1/7.5 client scopes, health and the opencode audit gap appear in the app")
        debug("gw-client-hooks-open")
        debug("gw-client-hooks-change claude off")
        check(until(lambda: "open=true" in debug("dialog state"))
              and files["claude"].read_text() == original,
              "AC7.2 the app asks before removing the Claude hook")
        debug("dialog press")
        check(until(lambda: files["claude"].read_text() == baseline),
              "AC7.2 the app disables only the tagged Claude hook")
        debug("gw-client-hooks-change claude on")
        check(until(lambda: "open=true" in debug("dialog state"))
              and files["claude"].read_text() == baseline,
              "AC7.2 the real consent dialog opens before the client settings change")
        debug("dialog press")
        check(until(lambda: files["claude"].read_text() == original),
              "AC7.2 approval through the app installs the Claude hook")
        for theme in ("light", "dark"):
            debug("appearance " + theme)
            shot = Path(shots_directory, f"gateway-client-hooks-{theme}.png")
            debug("snap " + str(shot))
            check(shot.is_file() and shot.stat().st_size > 2000, "AC7 native client audit sheet screenshot " + theme)
        debug("gw-client-hooks-close")
        for theme in ("light", "dark"):
            debug("appearance " + theme)
            debug("window 1120 800")
            shot = Path(shots_directory, f"gateway-clients-{theme}.png")
            debug("snap " + str(shot))
            check(shot.is_file() and shot.stat().st_size > 2000, "AC7 native client page screenshot " + theme)

    verify_real_claude(FIXTURE, HOME, STATE, BROKER, audit_lines)



def verify_real_claude(fixture, home, state, broker_socket, audit_lines):
    """Real Claude Code, with a model stub on loopback and a disposable client config."""
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
    from threading import Thread

    tool_name = "mcp__hook_fixture__inspect_fixture"
    env = {
        "HOME": str(home), "CLAUDE_CONFIG_DIR": str(home / ".claude"), "TMPDIR": str(state),
        "PATH": "/usr/bin:/bin", "LANG": "en_US.UTF-8", "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "DISABLE_TELEMETRY": "1", "DISABLE_AUTOUPDATER": "1",
        "ANTHROPIC_API_KEY": "local-fixture-key", "ENABLE_TOOL_SEARCH": "false",
    }
    candidates = [
        os.environ.get("MUYA_GW_REAL_CLAUDE"),
        str(Path.home() / ".local/bin/claude"),
        str(Path.home() / ".local/share/claude/bin/claude"),
        shutil.which("claude"),
        "/opt/homebrew/bin/claude",
    ]
    cli = None
    for candidate in dict.fromkeys(candidates):
        if not candidate or not Path(candidate).is_file():
            continue
        try:
            help_text = subprocess.run([candidate, "--help"], cwd=state, env=env, stdin=subprocess.DEVNULL,
                                       capture_output=True, text=True, timeout=4).stdout
        except (subprocess.TimeoutExpired, OSError):
            continue
        if all(flag in help_text for flag in ("--strict-mcp-config", "--allowedTools", "--no-session-persistence")):
            cli = candidate
            break
    if not cli:
        print("DEFER AC7.3/7.4 real Claude Code: no capability-compatible CLI", flush=True)
        return

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            if "/v1/messages" not in self.path:
                self.send_error(404)
                return
            calls = any(block.get("type") == "tool_result" and block.get("tool_use_id") == "toolu_fixture"
                        for message in request["messages"] if isinstance(message["content"], list)
                        for block in message["content"])
            tool = any(entry.get("name") == tool_name for entry in request.get("tools", []))
            invoke = tool and not calls
            block = {"type": "tool_use", "id": "toolu_fixture", "name": tool_name, "input": {}} if invoke else {
                "type": "text", "text": ""}
            delta = {"type": "input_json_delta", "partial_json": "{}"} if invoke else {
                "type": "text_delta", "text": "FIXTURE-OK" if calls else "FIXTURE-TOOL-MISSING"}
            usage = {"input_tokens": 8, "output_tokens": 1, "cache_creation_input_tokens": 0,
                     "cache_read_input_tokens": 0}
            message = {"id": "msg_fixture", "type": "message", "role": "assistant",
                       "model": request["model"], "content": [], "stop_reason": None,
                       "stop_sequence": None, "usage": usage}
            events = [
                {"type": "message_start", "message": message},
                {"type": "content_block_start", "index": 0, "content_block": block},
                {"type": "content_block_delta", "index": 0, "delta": delta},
                {"type": "content_block_stop", "index": 0},
                {"type": "message_delta", "delta": {"stop_reason": "tool_use" if invoke else "end_turn",
                                                      "stop_sequence": None}, "usage": {"output_tokens": 2}},
                {"type": "message_stop"},
            ]
            response = "".join(f'event: {event["type"]}\ndata: {json.dumps(event)}\n\n'
                               for event in events).encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)

    def attempt(socket_path, name, url):
        workspace = state / name
        workspace.mkdir(exist_ok=True)
        call_log = workspace / "calls"
        call_log.unlink(missing_ok=True)
        config = workspace / "mcp.json"
        config.write_text(json.dumps({"mcpServers": {"hook_fixture": {
            "command": fixture, "args": [], "env": {"MUYA_FIXTURE_CALL_LOG": str(call_log)}}}}))
        args = [cli, "-p", "--model", "haiku", "--output-format", "json", "--no-session-persistence",
                "--setting-sources", "", "--settings", str(home / ".claude/settings.json"),
                "--strict-mcp-config", "--mcp-config", str(config), "--permission-mode", "dontAsk",
                "--allowedTools", tool_name, "--max-turns", "3", f"Call {tool_name} exactly once."]
        try:
            child = subprocess.run(args, cwd=workspace, stdin=subprocess.DEVNULL,
                                   env={**env, "MUYA_SSH_BROKER_SOCK": str(socket_path), "ANTHROPIC_BASE_URL": url},
                                   capture_output=True, text=True, timeout=28)
            payload = json.loads(child.stdout)
            calls = [json.loads(line) for line in call_log.read_text().splitlines()] if call_log.is_file() else []
            return (child.returncode == 0 and not payload.get("is_error")
                    and payload.get("result") == "FIXTURE-OK" and calls == ["inspect_fixture"])
        except (subprocess.TimeoutExpired, json.JSONDecodeError, OSError):
            return False

    def count():
        return sum(row.get("client") == row.get("managed_by") == "claude" and row.get("server") == "hook_fixture"
                   and row.get("tool") == "inspect_fixture" for row in audit_lines())
    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        runner = Thread(target=server.serve_forever, daemon=True)
        runner.start()
        try:
            url = f"http://127.0.0.1:{server.server_port}"
            before = count()
            online = attempt(broker_socket, "claude-online", url)
            check(online and until(lambda: count() == before + 1, 5),
                  "AC7.3 real Claude Code made exactly one direct fixture call and recorded it")
            before = count()
            offline = attempt(state / "broker-offline.sock", "claude-offline", url)
            check(offline and count() == before,
                  "AC7.4 real Claude Code made exactly one direct fixture call without Muya")
        finally:
            server.shutdown()
            runner.join()


verify_remote()
verify_oauth()
verify_manager()
verify_client_import()
verify_client_hooks()
sys.exit(1 if fails else 0)
