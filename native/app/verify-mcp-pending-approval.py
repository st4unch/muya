"""Live checks for verify-mcp-pending-approval.sh: agent-added MCP servers waiting for approval, shown and answered on the
Control page and the MCP page of the real dev app (docs/prd-pending-approvals-everywhere.md, AC1-AC7)."""
import json
import os
from pathlib import Path
from runpy import run_path
import socket
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SIDECAR, HOME, BROKER, CONTROL, APP, SHOTS = sys.argv[1:]
HOME = Path(HOME)
SHOTS = Path(SHOTS)
TOKEN = "pending-standin-token-4417"
payload = run_path(str(Path(__file__).with_name("mcp_tool_text.py")))["payload"]
fails = 0
seen = []      # (path, authorized) for every request the stand-in received


def check(good, label):
    global fails
    print(("PASS " if good else "FAIL ") + label, flush=True)
    fails += not good


def until(predicate, secs=12):
    deadline = time.monotonic() + secs
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.1)
    return False


def debug(command):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(10)
        client.connect(APP)
        client.sendall((command + "\n").encode())
        client.shutdown(socket.SHUT_WR)
        with client.makefile("r") as answer:
            return answer.read().strip()


def cards(page):
    """{name: network} of the cards a page shows now."""
    out = {}
    for line in debug("gw-pending-rows " + page).splitlines():
        parts = line.split("\t")
        if len(parts) >= 2:
            out[parts[0]] = parts[1]
    return out


def fields(page):
    return dict(part.split("=") for part in debug("gw-pending-size " + page).split())


def size(page):
    f = fields(page)
    return int(f["height"]), f["hidden"] == "true", int(f["cards"])


def send(sock, value):
    frame = b"\x01" + json.dumps(value).encode()
    sock.sendall(struct.pack(">I", len(frame)) + frame)


def rpc(method, params=None):
    """An operator call on the control socket, as the app's pages make it."""
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(25)
        sock.connect(CONTROL)
        send(sock, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "pending-verify"})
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
                    if not response["ok"]:
                        raise RuntimeError(f"{method}: {response['result']}")
                    return json.loads(response["result"])


def tool(name, args):
    """One tools/call through the sidecar over stdio, as an agent's MCP client makes it."""
    env = {"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER}
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}
    out = subprocess.run([SIDECAR], input=json.dumps(request) + "\n", capture_output=True, text=True, timeout=90, env=env)
    return json.loads(out.stdout.splitlines()[0])["result"]


def text(reply):
    return "".join(block.get("text", "") for block in reply.get("content", []))


def row(name):
    return next((s for s in rpc("gateway.servers")["servers"] if s["definition"]["name"] == name), None)


class StandIn(BaseHTTPRequestHandler):
    """A plain-http MCP server on loopback (allowed for localhost): one tool, `echo`, bearer token required."""
    def log_message(self, *args):
        pass

    def reply(self, status, body=None, headers=None):
        data = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        seen.append((self.path, self.headers.get("Authorization") == "Bearer " + TOKEN))
        self.reply(405)

    def do_DELETE(self):
        self.reply(200)

    def do_POST(self):
        authorized = self.headers.get("Authorization") == "Bearer " + TOKEN
        seen.append((self.path, authorized))
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        if not authorized:
            self.reply(401, {"error": "unauthorized"}, {"WWW-Authenticate": "Bearer"})
            return
        method, ident = body.get("method"), body.get("id")
        if ident is None:
            self.reply(202)
            return
        if method == "server/discover":
            self.reply(200, {"jsonrpc": "2.0", "id": ident, "error": {"code": -32601, "message": "Method not found"}})
            return
        if method == "initialize":
            result = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                      "serverInfo": {"name": "pending-standin", "version": "1"}}
        elif method == "tools/list":
            result = {"tools": [{"name": "echo", "description": "Echo text back from the pending-approval stand-in",
                                 "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]}
        elif method == "tools/call":
            said = body["params"].get("arguments", {}).get("text", "")
            result = {"content": [{"type": "text", "text": f"pending-standin says: {said}"}]}
        else:
            result = {}
        self.reply(200, {"jsonrpc": "2.0", "id": ident, "result": result}, {"Mcp-Session-Id": "standin-session"})


server = ThreadingHTTPServer(("127.0.0.1", 0), StandIn)
threading.Thread(target=server.serve_forever, daemon=True).start()
LOCAL = f"http://127.0.0.1:{server.server_port}/mcp"
LAN = "https://192.168.254.254:8443/mcp"      # a private address that is NOT one of this Mac's: never contacted (RFC 1918 test value, git-verify:allow)
PUBLIC = "https://93.184.216.34/mcp"           # a public address literal: never contacted

rpc("vault.init", {"master": "pending-local-password"})
rpc("vault.add", {"label": "pending-token", "secretKind": "password", "secret": TOKEN})

check(debug("mcp-open") == "ok" and debug("page control") != "", "the Control page is up")
debug("window 1120 800")
debug("appearance dark")

# AC1 (empty half): with nothing pending the area takes no space on either page.
check(until(lambda: size("control") == (0, True, 0)) and size("mcp")[0] == 0 and not cards("control"),
      "AC1 with no pending server the Control page's area takes no space: " + debug("gw-pending-size control"))

baseline = fields("control")
(HOME / "agent-pid").write_text(str(os.getpid()))
try:
    # AC5: the agent adds a server while the Control page is open; the card appears without switching pages.
    added = tool("mcp_add_server", {"name": "agent-local", "url": LOCAL, "secret": "pending-token", "sendAs": "bearer"})
    check(not added.get("isError") and until(lambda: "agent-local" in cards("control")),
          "AC5 the card appears on the Control page without switching pages: " + text(added)[:100])
    check(debug("page control") != "" and until(lambda: "agent-local" in cards("mcp")),
          "AC2 the MCP page holds the same card")
    check(cards("control").get("agent-local") == "this Mac" and cards("mcp").get("agent-local") == "this Mac",
          "AC6 a host on loopback is shown as this Mac: " + json.dumps(cards("control")))
    height, hidden, count = size("control")
    check(count == 1 and height > 40 and not hidden, f"AC1 the card takes space on the Control page: height={height}")
    now = fields("control")
    check(now["visible"] == "true" and 0 <= int(now["gapAboveFooter"]) <= 60,
          "Control: the notification bar sits at the bottom of the terminal area, just above the footer: gap=" + now["gapAboveFooter"])
    check(now["agentsList"] == baseline["agentsList"] and now["agentsWanted"] == baseline["agentsWanted"],
          "Control: the agents list is unchanged by a pending server: " + now["agentsList"] + " wanted=" + now["agentsWanted"])
    debug("mcp-open")
    check(until(lambda: fields("control")["visible"] == "false") and fields("mcp")["cards"] == "1",
          "Control: switching to another page hides the bar (the MCP page keeps its own card)")
    debug("page control")
    check(until(lambda: fields("control")["visible"] == "true"), "Control: back on the Control page the bar is up again")

    tool("mcp_add_server", {"name": "agent-lan", "url": LAN})
    tool("mcp_add_server", {"name": "agent-edit", "url": PUBLIC})
    check(until(lambda: {"agent-lan", "agent-edit"} <= set(cards("control"))),
          "AC5 two more cards arrive on the open Control page: " + json.dumps(cards("control")))
    check(cards("control").get("agent-lan") == "internal network" and cards("mcp").get("agent-lan") == "internal network",
          "AC6 a 192.168.x host is shown as internal network")
    check(cards("control").get("agent-edit") == "internet", "AC6 a public host is shown as internet")

    # The agent edits a server's address: the card follows (network stored again at update time).
    changed = tool("mcp_update_server", {"name": "agent-edit", "url": LOCAL})
    check(not changed.get("isError") and until(lambda: cards("control").get("agent-edit") == "this Mac"
                                               and cards("mcp").get("agent-edit") == "this Mac"),
          "AC5 an agent's edit reloads the card (now this Mac): " + text(changed)[:100])
    # The Mac's own LAN address is this Mac, not another machine on the network.
    own = subprocess.run("for i in $(ifconfig -l); do ipconfig getifaddr $i 2>/dev/null; done | head -1",
                         shell=True, capture_output=True, text=True).stdout.strip()
    if own and not own.startswith("127."):
        tool("mcp_add_server", {"name": "agent-own", "url": f"https://{own}:8443/mcp"})
        check(until(lambda: cards("control").get("agent-own") == "this Mac"),
              f"AC6 this Mac's own interface address {own} is this Mac, not internal network: " + json.dumps(cards("control")))
        debug("appearance dark"); time.sleep(0.4)
        debug("snap " + str(SHOTS / "pending-approvals-control-four.png"))   # four pending: three rows and "+1 more"
        rpc("gateway.server_reject", {"name": "agent-own"})
        until(lambda: "agent-own" not in cards("control"))

    # The card shows what the agent wants: host + network, vault secret NAMES (never values), the agent.
    detail = payload(added).get("server", {}) if not added.get("isError") else {}
    shown = rpc("gateway.servers")["servers"]
    wants = next(s["wants"] for s in shown if s["definition"]["name"] == "agent-local")
    check(wants.get("network") == "this Mac" and wants["host"].startswith("127.0.0.1:")
          and [s["name"] for s in wants["secrets"]] == ["pending-token"] and TOKEN not in json.dumps(shown),
          "AC1 the row behind the card names host, network and secret NAMES only: " + json.dumps(wants)[:160])

    # AC7: both pages, both themes, with the cards up.
    SHOTS.mkdir(parents=True, exist_ok=True)
    for page in ("control", "mcp"):
        debug("page control" if page == "control" else "mcp-open")
        for theme in ("dark", "light"):
            debug("appearance " + theme)
            time.sleep(0.4)
            shot = SHOTS / f"pending-approvals-{page}-{theme}.png"
            shot.unlink(missing_ok=True)
            check(debug("snap " + str(shot)).startswith("ok") and shot.is_file() and shot.stat().st_size > 2000,
                  f"AC7 screenshot {shot.name}")
    debug("page control")

    # AC3: Approve pressed on the Control page.
    before = len(seen)
    check(debug("gw-pending-press control approve agent-local") == "ok", "AC3 the real Approve button on the Control page is pressed")
    check(until(lambda: row("agent-local") and row("agent-local")["status"] != "pending_approval" and row("agent-local")["enabled"]),
          "AC3 the server leaves pending_approval: " + str((row("agent-local") or {}).get("status")))
    check(until(lambda: "agent-local" not in cards("control") and "agent-local" not in cards("mcp")),
          "AC3 the card disappears on BOTH pages: " + json.dumps({"control": cards("control"), "mcp": cards("mcp")}))
    works = tool("run_tool", {"id": "agent-local.echo", "arguments": {"text": "after approve"}})
    check("pending-standin says: after approve" in text(works) and len(seen) > before and TOKEN not in text(works),
          "AC3 the approved server's tool works through the gateway: " + text(works)[:100])

    # AC4: Reject on each page.
    check(debug("gw-pending-press mcp reject agent-lan") == "ok", "AC4 the real Reject button on the MCP page is pressed")
    check(until(lambda: row("agent-lan") is None and "agent-lan" not in cards("control") and "agent-lan" not in cards("mcp")),
          "AC4 the server is gone and both cards disappear (Reject on the MCP page)")
    check(debug("gw-pending-press control reject agent-edit") == "ok", "AC4 the real Reject button on the Control page is pressed")
    check(until(lambda: row("agent-edit") is None and "agent-edit" not in cards("control") and "agent-edit" not in cards("mcp")),
          "AC4 the server is gone and both cards disappear (Reject on the Control page)")
    check(until(lambda: size("control")[0] == 0 and size("mcp")[0] == 0),
          "AC1 with nothing left pending both areas take no space again: " + debug("gw-pending-size control"))
finally:
    (HOME / "agent-pid").unlink(missing_ok=True)

server.shutdown()
sys.exit(1 if fails else 0)
