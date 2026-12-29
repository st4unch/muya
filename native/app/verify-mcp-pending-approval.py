"""Live checks for the shared request bar, MCP server rows and details, and gateway notification routing."""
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
PUBLIC = "https://198.51.100.7/mcp"          # TEST-NET-2: never contacted

rpc("vault.init", {"master": "pending-local-password"})
rpc("vault.add", {"label": "pending-token", "secretKind": "password", "secret": TOKEN})

check(debug("mcp-open") == "ok" and debug("page control") != "", "the Control page is up")
debug("window 1120 800")
debug("appearance dark")

# AC1 (empty half): with nothing pending the area takes no space on either page.
check(until(lambda: size("control") == (0, True, 0)) and size("mcp")[0] == 0 and not cards("control"),
      "AC1 with no pending server the Control page's area takes no space: " + debug("gw-pending-size control"))

baseline = fields("control")
original_focus = debug("gw-request-focus")
(HOME / "agent-pid").write_text(str(os.getpid()))
try:
    # AC5: the agent adds a server while the Control page is open; the card appears without switching pages.
    added = tool("mcp_add_server", {"name": "agent-local", "url": LOCAL, "secret": "pending-token", "sendAs": "bearer"})
    check(not added.get("isError") and until(lambda: "agent-local" in cards("control")),
          "AC5 the card appears on the Control page without switching pages: " + text(added)[:100])
    check(debug("page control") != "" and until(lambda: "agent-local" in cards("mcp")),
          "AC2 the MCP page holds the same card")
    check(debug("gw-request-focus") == original_focus, "the same first responder remains when a request appears")
    check(cards("control").get("agent-local") == "this Mac" and cards("mcp").get("agent-local") == "this Mac",
          "AC6 a host on loopback is shown as this Mac: " + json.dumps(cards("control")))
    height, hidden, count = size("control")
    check(count == 1 and height > 40 and not hidden, f"AC1 the card takes space on the Control page: height={height}")
    now = fields("control")
    check(now["visible"] == "true" and 0 <= int(now["gapAboveFooter"]) <= 60,
          "Control: the notification bar sits at the bottom of the terminal area, just above the footer: gap=" + now["gapAboveFooter"])
    check(now["agentsList"] == baseline["agentsList"] and now["agentsWanted"] == baseline["agentsWanted"],
          "Control: the agents list is unchanged by a pending server: " + now["agentsList"] + " wanted=" + now["agentsWanted"])
    for page_name in ("Control", "Files", "Sessions", "Agents", "Schedules", "Kanban", "SSH", "Resources", "MCP"):
        debug("rail " + page_name)
        bar = json.loads(debug("gw-request-bar"))
        if page_name == "MCP":
            check("server:agent-local" not in bar["rows"] and fields("mcp")["visible"] == "true",
                  "MCP shows its own card without duplicating it in the bar")
        else:
            check(bar["visible"] and "server:agent-local" in bar["rows"] and bar["buttonsFit"],
                  f"{page_name}: the bar shows the waiting server and its buttons fit")
            if page_name != "Control":
                check(bar["pageBottom"] >= bar["barTop"], f"{page_name}: content ends above the bar")
    debug("rail Control")

    tool("mcp_add_server", {"name": "agent-lan", "url": LAN})
    tool("mcp_add_server", {"name": "agent-edit", "url": PUBLIC})
    check(until(lambda: {"agent-lan", "agent-edit"} <= set(cards("control"))),
          "AC5 two more cards arrive on the open Control page: " + json.dumps(cards("control")))
    check(cards("control").get("agent-lan") == "internal network" and cards("mcp").get("agent-lan") == "internal network",
          "AC6 a 192.168.x host is shown as internal network")
    order = json.loads(debug("gw-request-bar"))["rows"]
    check(order == ["server:agent-local", "server:agent-lan", "server:agent-edit"], "new rows append in arrival order")
    check(cards("control").get("agent-edit") == "internet", "AC6 a public host is shown as internet")
    check(debug("gw-request-hold bar agent-edit") == "ok", "retain the Approve button as originally shown")
    old_hash = row("agent-edit")["consent"]["definitionHash"]

    # The agent edits a server's address: the card follows (network stored again at update time).
    changed = tool("mcp_update_server", {"name": "agent-edit", "url": LOCAL})
    check(not changed.get("isError") and until(lambda: cards("control").get("agent-edit") == "this Mac"
                                               and cards("mcp").get("agent-edit") == "this Mac"),
          "AC5 an agent's edit reloads the card (now this Mac): " + text(changed)[:100])
    check(row("agent-edit")["consent"]["definitionHash"] != old_hash, "the changed request has a new consent hash")
    check(json.loads(debug("gw-request-bar"))["rows"] == order, "a changed request keeps its place")
    check(debug("gw-request-press-held") == "ok" and until(lambda: bool(json.loads(debug("gw-request-card bar agent-edit"))["error"])),
          "the daemon refuses the actual old button's approval and the new request stays visible")
    check(row("agent-edit")["pending"] and "wants to change" in json.loads(debug("gw-request-card bar agent-edit"))["title"],
          "the updated request identifies the change and remains unapproved")
    check(debug("gw-notify-click") == "ok" and until(lambda: json.loads(debug("mcp-inspector"))["key"] == "muya:agent-edit"
          and json.loads(debug("mcp-inspector"))["visible"]), "clicking the gateway notification opens the right server drawer")
    debug("rail Control")

    # The card shows what the agent wants: host + network, vault secret NAMES (never values), the agent.
    detail = payload(added).get("server", {}) if not added.get("isError") else {}
    shown = rpc("gateway.servers")["servers"]
    wants = next(s["wants"] for s in shown if s["definition"]["name"] == "agent-local")
    check(wants.get("network") == "this Mac" and wants["host"].startswith("127.0.0.1:")
          and [s["name"] for s in wants["secrets"]] == ["pending-token"] and TOKEN not in json.dumps(shown),
          "AC1 the row behind the card names host, network and secret NAMES only: " + json.dumps(wants)[:160])

    # AC7: both pages, both themes, with the cards up.
    SHOTS.mkdir(parents=True, exist_ok=True)
    debug("window 760 800")
    for page in ("control", "mcp"):
        debug("rail Control" if page == "control" else "mcp-open")
        item = json.loads(debug("gw-request-card " + ("bar" if page == "control" else "mcp") + " agent-local"))
        check(json.loads(debug("gw-request-bar"))["width"] == 760 and item["buttonsFit"], f"{page}: buttons fit at 760 points")
        for theme in ("dark", "light"):
            debug("appearance " + theme)
            time.sleep(0.4)
            shot = SHOTS / f"pending-approvals-{page}-{theme}.png"
            shot.unlink(missing_ok=True)
            check(debug("snap " + str(shot)).startswith("ok") and shot.is_file() and shot.stat().st_size > 2000,
                  f"AC7 screenshot {shot.name}")
    debug("rail Control")
    original_focus = debug("gw-request-focus")
    check(debug("gw-request-tab-target bar review agent-local") == "ok", "the bar's Review can take keyboard focus")
    debug("gw-request-key tab")
    check(until(lambda: "label=Approve agent-local" in debug("focus")), "Tab reaches the next request button: " + debug("focus"))
    check(debug("gw-request-key repeat") == "ok", "send an event marked as a repeated Return")
    time.sleep(0.25)
    check(row("agent-local")["pending"], "a repeated Return does not approve")

    # AC3: Approve pressed on the Control page.
    before = len(seen)
    check(debug("gw-request-key return") == "ok", "AC3 Return activates the focused bar button")
    check(until(lambda: row("agent-local") and row("agent-local")["status"] != "pending_approval" and row("agent-local")["enabled"]),
          "AC3 the server leaves pending_approval: " + str((row("agent-local") or {}).get("status")))
    check(until(lambda: "agent-local" not in cards("control") and "agent-local" not in cards("mcp")),
          "AC3 the card disappears on BOTH pages: " + json.dumps({"control": cards("control"), "mcp": cards("mcp")}))
    check(debug("gw-request-focus") == original_focus, "when the focused button goes away, focus returns to its original responder")
    works = tool("run_tool", {"id": "agent-local.echo", "arguments": {"text": "after approve"}})
    check("pending-standin says: after approve" in text(works) and len(seen) > before and TOKEN not in text(works),
          "AC3 the approved server's tool works through the gateway: " + text(works)[:100])

    # The inspector can approve without the top card, and the server row exposes the same decision inline.
    check(debug("gw-notify-click") == "ok" and until(lambda: json.loads(debug("mcp-inspector"))["key"] == "muya:agent-edit"
          and json.loads(debug("mcp-inspector"))["visible"]), "notification returns to the pending server")
    check(debug("gw-request-press details approve agent-edit") == "ok" and until(lambda: not row("agent-edit")["pending"]),
          "Approve in the inspector footer answers the shown request")
    check(debug("gw-notify-click") == "ok" and until(lambda: "Request already answered" in debug("sessions-toast")),
          "a notification for an answered request opens MCP and shows a toast")
    rpc("gateway.tool_policy_save", {"name": "agent-local", "tool": "echo", "policy": {"enabled": True, "ask": True, "defaults": {}}})
    debug("rail Control")
    answer = {}
    caller = threading.Thread(target=lambda: answer.update(reply=tool("run_tool", {
        "id": "agent-local.echo", "arguments": {"text": "waiting"}})), daemon=True)
    caller.start()
    check(until(lambda: any(item.startswith("call:") for item in json.loads(debug("gw-request-bar"))["rows"])),
          "a pending tool call appears on Control")
    check(debug("gw-notify-click") == "ok" and until(lambda: "pages=mcp" in debug("screens") and bool(json.loads(debug("mcp-calls")))),
          "clicking a tool call's notification opens MCP with the call")
    check(debug("mcp-call-press deny 0") == "ok" and until(lambda: answer.get("reply", {}).get("isError")),
          "the real Deny button on the call card answers the waiting caller")
    added_row = tool("mcp_add_server", {"name": "agent-row", "url": LOCAL, "secret": "pending-token", "sendAs": "bearer"})
    check(not added_row.get("isError") and until(lambda: debug("gw-request-card row agent-row").startswith("{")),
          "the pending server row has its own visible request")
    # Close the narrow inspector overlay to expose the table before pressing its button.
    debug("mcp-key escape")
    check(debug("gw-request-press row approve agent-row") == "ok" and until(lambda: not row("agent-row")["pending"]),
          "Approve on the server row answers the shown request")

    long_request = tool("mcp_add_server", {"name": "agent-long", "program": "/usr/bin/true", "args": ["x" * 300, "before\u202eafter"]})
    check(not long_request.get("isError") and until(lambda: "agent-long" in cards("mcp")), "a long request with a direction override arrives")
    debug("rail Control")
    compact = json.loads(debug("gw-request-card bar agent-long"))
    check(compact["buttons"] == {"reject": True, "review": True}, "the bar withholds Approve when facts do not fit")
    check(debug("gw-request-press bar review agent-long") == "ok" and until(lambda: debug("gw-request-card details agent-long").startswith("{")),
          "Review opens the full request in the drawer")
    full = json.loads(debug("gw-request-card details agent-long"))
    check(not full["buttons"].get("approve") and "x" * 300 in " ".join(full["facts"]) and "\\u{202e}" in " ".join(full["facts"]),
          "full facts retain the long value, show invisible characters, and gate Approve")
    check(debug("gw-request-press details reveal agent-long") == "ok" and debug("gw-request-scroll details agent-long") == "ok"
          and until(lambda: json.loads(debug("gw-request-card details agent-long"))["buttons"].get("approve")),
          "Approve is offered once the end of the revealed text was on screen")
    check(debug("gw-request-press details reject agent-long") == "ok" and until(lambda: row("agent-long") is None), "Reject works from details")
    debug("rail Control")
    check(debug("gw-pending-press control reject agent-lan") == "ok", "AC4 Reject on the bar")
    check(until(lambda: row("agent-lan") is None and "agent-lan" not in cards("control") and "agent-lan" not in cards("mcp")),
          "AC4 the server is gone and both cards disappear")
    check(until(lambda: size("control")[0] == 0 and size("mcp")[0] == 0),
          "AC1 with nothing left pending both areas take no space again: " + debug("gw-pending-size control"))
    def looks(name, size="760 800"):
        debug("window " + size)
        for theme in ("dark", "light"):
            debug("appearance " + theme)
            time.sleep(0.4)
            debug("snap " + str(SHOTS / f"mcp-always-{name}-{theme}.png"))
        debug("window 760 800")

    # Phase 7: the HTTP stand-in will not negotiate TLS; discovery may fail, but approval is already saved.
    endpoint = f"https://127.0.0.1:{server.server_port}"
    source = {"url": endpoint + "/mcp", "secret": "pending-token", "sendAs": "bearer"}
    tool("mcp_add_server", {"name": "always-first", **source})
    check(until(lambda: "always-first" in cards("control")), "P7 eligible server awaits its first approval")
    compact = json.loads(debug("gw-request-card bar always-first"))
    check("alwaysAllow" not in compact["buttons"], "P7 compact bar never offers standing approval")
    debug("gw-notify-click")

    def standing_details():
        reply = debug("gw-request-card details always-first")
        return json.loads(reply) if reply.startswith("{") else {}

    check(until(lambda: standing_details().get("buttons", {}).get("alwaysAllow")), "P7 full server details offer standing approval")
    looks("card", "1440 900")
    debug("window 1440 900")
    time.sleep(0.6)
    widths = json.loads(debug("gw-request-widths"))
    check(widths and all(len(set(w)) == 1 for w in widths), f"the rows are as wide as the titles after the window grew {widths}")
    debug("window 760 800")
    looks("card-760")
    compact_row = debug("gw-request-card row always-first")
    check(compact_row.startswith("{") and "alwaysAllow" not in json.loads(compact_row)["buttons"], "P7 compact server row never offers standing approval")
    check(until(lambda: standing_details().get("settled")), "P7 standing approval waits for the list to settle before clicks")
    check(debug("gw-request-tab-target details alwaysAllow always-first") == "ok", "P7 standing approval can take keyboard focus")
    debug("gw-request-key repeat")
    check(debug("gw-request-confirm state") == "error: no confirmation" and row("always-first")["pending"],
          "P7 repeated Return does not start standing approval")
    check(debug("gw-request-press details alwaysAllow always-first") == "ok", "P7 standing approval opens a confirmation")
    looks("confirm")
    state = debug("gw-request-confirm state")
    confirm = json.loads(state)["message"] if state.startswith("{") else state
    check(endpoint in confirm and "pending-token" in confirm and TOKEN not in confirm and not rpc("gateway.rules")["rules"],
          "P7 confirmation names the exact host, port and entry, and does not approve by itself: " + confirm)
    check(debug("gw-request-confirm approve") == "ok" and until(lambda: not row("always-first")["pending"]),
          "P7 confirming saves a rule and approves with the shown hash")
    tool("mcp_add_server", {"name": "always-next", **source})
    check(not row("always-next")["pending"] and row("always-next")["enabled"], "P7 a matching add is approved by the rule")
    check(until(lambda: "always-next was approved by your rule for 127.0.0.1" in debug("notify-state"))
          and "An agent wants to add always-next" not in debug("notify-state"), "P7 the system notice reports approval, not a request")
    check(debug("gw-notify-click") == "ok" and until(lambda: json.loads(debug("mcp-inspector"))["key"] == "muya:always-next"
          and debug("mcp-rule-detail") == "Approved by your rule for 127.0.0.1"), "P7 clicking the notice opens the approved server and its rule attribution")
    debug("mcp-tab always allowed")

    def rules():
        return json.loads(debug("mcp-rules"))

    check(until(lambda: len(rules()["rules"]) == 1), "P7 Always allowed lists the saved rule")
    rule = next(iter(rules()["rules"]), {})
    check(rule and rule["endpoint"] == endpoint and rule["entries"] == "pending-token" and rule["dated"]
          and rule["servers"] == ["always-first", "always-next"], "P7 rule lists entries, date and the servers it approved")
    looks("rules", "1440 900")
    looks("rules-760")
    rpc("vault.lock")
    check(until(lambda: rules()["locked"] and rules()["unlock"] and not rules()["rules"]), "P7 locked rule list says so and offers Unlock")
    check(debug("mcp-rules unlock") == "ok" and until(lambda: debug("cfg-master pending-local-password") == "ok")
          and until(lambda: bool(rules()["rules"])), "P7 Unlock opens the existing password dialog and reloads the rules")
    if rule:
        check(debug("mcp-rules remove " + rule["id"]) == "ok", "P7 Remove opens confirmation")
        looks("remove")
        remove = rules()
        check("always-first, always-next" in remove["confirmation"] and not remove["switchOff"],
              "P7 removal confirmation names the servers and leaves the checkbox unticked")
        check(debug("mcp-rules confirm") == "ok" and until(lambda: not rules()["rules"])
              and row("always-next")["enabled"], "P7 default removal leaves previously approved servers enabled")
    # Approve while the store is locked: nothing is approved, the unlock dialog opens, the same press works after it.
    tool("mcp_add_server", {"name": "always-late", **source})
    check(until(lambda: "always-late" in cards("mcp")), "P7 with the rule gone a new server waits again")
    # An agent moves the name: the card says so, and the hash that was shown before no longer counts.
    before = row("always-late")["consent"]["definitionHash"]
    tool("update_secret", {"name": "pending-token", "newName": "harmless-token"})
    tool("mcp_update_server", {"name": "always-late", "secret": "harmless-token", "sendAs": "bearer"})
    check(until(lambda: any('Before, it was "pending-token"' in f for f in json.loads(debug("gw-request-card mcp always-late")).get("facts", []))),
          "P7 the card names an entry that an agent renamed with its name before: " + debug("gw-request-card mcp always-late"))
    check(row("always-late")["consent"]["definitionHash"] != before, "P7 it is another request")
    tool("update_secret", {"name": "harmless-token", "newName": "pending-token"})
    tool("mcp_update_server", {"name": "always-late", "secret": "pending-token", "sendAs": "bearer"})
    check(until(lambda: "Before, it was" not in debug("gw-request-card mcp always-late")), "P7 with its first name again there is nothing to say")
    rpc("vault.lock")
    debug("rail Control")
    check(until(lambda: debug("gw-request-press bar approve always-late") == "ok"), "P7 Approve is pressed while the store is locked")
    check(until(lambda: json.loads(debug("bg-store-wait"))["unlockSheet"]) and row("always-late")["pending"],
          "P7 a locked store approves nothing and the unlock dialog opens")
    check(until(lambda: debug("cfg-master pending-local-password") == "ok") and until(lambda: rpc("vault.status")["unlocked"]), "P7 the store is unlocked there")
    check(until(lambda: json.loads(debug("gw-request-card bar always-late"))["hash"] == row("always-late")["consent"]["definitionHash"]), "P7 after the unlock the card asks for the entry too")
    pressed = until(lambda: debug("gw-request-press bar approve always-late") == "ok")
    check(pressed and until(lambda: not row("always-late")["pending"]),
          "P7 the same button approves after the unlock: " + debug("gw-request-card bar always-late"))

finally:
    (HOME / "agent-pid").unlink(missing_ok=True)

server.shutdown()
sys.exit(1 if fails else 0)
