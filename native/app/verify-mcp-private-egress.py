"""Live checks for verify-mcp-private-egress.sh: an HTTPS MCP stand-in on this Mac's private LAN address, reached by
a real DNS name, through the gateway (operator server, client relay, agent-added server) and a denied name beside it."""
import json
import os
from pathlib import Path
from runpy import run_path
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SIDECAR, HOME, BROKER, CONTROL, IP, HOST, DENIED, TLS = sys.argv[1:]
HOME = Path(HOME)
TOKEN = "egress-standin-token-7731"
payload = run_path(str(Path(__file__).with_name("mcp_tool_text.py")))["payload"]
fails = 0
seen = []      # (path, authorized) for every request the stand-in received


def check(good, label):
    global fails
    print(("PASS " if good else "FAIL ") + label, flush=True)
    fails += not good


def send(sock, value):
    frame = b"\x01" + json.dumps(value).encode()
    sock.sendall(struct.pack(">I", len(frame)) + frame)


def rpc(method, params=None, reject=False):
    """An operator call on the control socket, as the app's Settings > MCP makes it."""
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(25)
        sock.connect(CONTROL)
        send(sock, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "egress-verify"})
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


def tool(name, args):
    """One tools/call through the sidecar over stdio, as an agent's MCP client makes it."""
    env = {"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER}
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}
    out = subprocess.run([SIDECAR], input=json.dumps(request) + "\n", capture_output=True, text=True, timeout=90, env=env)
    return json.loads(out.stdout.splitlines()[0])["result"]


def run(id, **args):
    return tool("run_tool", {"id": id, "arguments": args})


def text(reply):
    return "".join(block.get("text", "") for block in reply.get("content", []))


def kind(reply):
    if not reply.get("isError"):
        return None
    try:
        return payload(reply).get("error", {}).get("kind")
    except Exception:
        return text(reply)[:120]


def relay(name):
    """What a client runs after Move Back: `muya-ssh-mcp --client-server <name>`."""
    requests = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "echo", "arguments": {"text": "via relay"}}},
    ]
    out = subprocess.run([SIDECAR, "--client-server", name], input="".join(json.dumps(r) + "\n" for r in requests),
                         capture_output=True, text=True, timeout=120,
                         env={"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER})
    return [json.loads(line) for line in out.stdout.splitlines()]


def put(definition):
    preview = rpc("gateway.server_preview", {"definition": definition})
    return rpc("gateway.server_save", {"definition": definition, "consentHash": preview["definitionHash"]})


def row(name):
    return next(s for s in rpc("gateway.servers")["servers"] if s["definition"]["name"] == name)


def move_back(name, url):
    """Move a Claude Code entry with a bearer header into Muya, then back: the entry becomes a client relay."""
    claude = HOME / ".claude.json"
    claude.write_text(json.dumps({"mcpServers": {name: {"type": "http", "url": url,
                                                        "headers": {"Authorization": "Bearer " + TOKEN}}}}))
    source = {"name": name, "client": "claude"}
    proof = rpc("gateway.client_preview", {"source": source})
    rpc("gateway.client_move", {"source": source, "consentHash": proof["definitionHash"]})
    rpc("gateway.client_restore", {"name": name})
    entry = json.loads(claude.read_text())["mcpServers"][name]
    return entry, TOKEN not in claude.read_text()


class StandIn(BaseHTTPRequestHandler):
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
        if method == "server/discover":   # a 2025-11-25 server: the client falls back to initialize
            self.reply(200, {"jsonrpc": "2.0", "id": ident, "error": {"code": -32601, "message": "Method not found"}})
            return
        if method == "initialize":
            result = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                      "serverInfo": {"name": "internal-standin", "version": "1"}}
        elif method == "tools/list":
            result = {"tools": [{"name": "echo", "description": "Echo text back from the internal stand-in",
                                 "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]}
        elif method == "tools/call":
            said = body["params"].get("arguments", {}).get("text", "")
            result = {"content": [{"type": "text", "text": f"internal-standin says: {said}"}]}
        else:
            result = {}
        self.reply(200, {"jsonrpc": "2.0", "id": ident, "result": result}, {"Mcp-Session-Id": "standin-session"})


server = ThreadingHTTPServer((IP, 0), StandIn)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(os.path.join(TLS, "leaf.pem"), os.path.join(TLS, "leaf-key.pem"))
server.socket = context.wrap_socket(server.socket, server_side=True)
threading.Thread(target=server.serve_forever, daemon=True).start()
PORT = server.server_port
URL = f"https://{HOST}:{PORT}/mcp"
META_URL = f"https://{DENIED}:{PORT}/mcp"
check(server.server_address[0] == IP and not IP.startswith("127."),
      f"stand-in listens on the private LAN address {IP}:{PORT}, not loopback, as {URL}")

rpc("vault.init", {"master": "egress-local-password"})   # the throwaway stack's own new vault
rpc("vault.add", {"label": "egress-token", "secretKind": "password", "secret": TOKEN})

# a) An operator-added server on the internal name: discovery and a call through the gateway.
saved = put({"name": "internal", "kind": "remote", "url": URL, "auth": {"method": "bearer", "vaultRef": "egress-token"}})
count = row("internal").get("toolCount")
found = json.dumps(tool("search_tools", {"query": "echo text internal stand-in"}))
check(not saved.get("discoveryWarning") and count == 1 and "internal.echo" in found,
      "a) discovery over the internal name finds the stand-in's tool: " + json.dumps({"warning": saved.get("discoveryWarning"),
                                                                                        "toolCount": count, "searchHit": "internal.echo" in found}))
answer = run("internal.echo", text="hello internal")
check(not answer.get("isError") and "internal-standin says: hello internal" in text(answer) and TOKEN not in json.dumps(answer),
      "a) a call through the gateway reaches the stand-in and answers: " + text(answer)[:120])
check(any(authorized for path, authorized in seen) and all(authorized for path, authorized in seen if path == "/mcp"),
      "a) every request the stand-in got carried the vault's bearer token")
rpc("gateway.server_remove", {"name": "internal"})

# b) The same server as a client relay: Move to Muya, Move Back, then the client's own command.
entry, clean = move_back("relay-internal", URL)
argv = [entry.get("command", ""), *entry.get("args", [])]
check(clean and "--client-server" in argv, "b) Move Back leaves a secret-free relay entry: " + json.dumps(argv)[-80:])
calls = relay("relay-internal")
listed = [t["name"] for t in calls[1].get("result", {}).get("tools", [])] if len(calls) > 1 else []
called = text(calls[2].get("result", {})) if len(calls) > 2 else ""
check(listed == ["echo"], "b) the relay's tools/list returns the stand-in's tool: " + json.dumps(calls[1] if len(calls) > 1 else None)[:200])
check("internal-standin says: via relay" in called, "b) the relay's tools/call reaches the stand-in: " + called[:100])

# c) A name that resolves to cloud metadata: refused for the operator's server and through the relay.
before = len(seen)
put({"name": "meta", "kind": "remote", "url": META_URL, "auth": {"method": "bearer", "vaultRef": "egress-token"}})
refused = run("meta.echo", text="x")
state = row("meta")
check(kind(refused) == "egress_blocked" or "network policy" in json.dumps(state),
      "c) the gateway refuses the metadata name: " + json.dumps({"call": kind(refused), "status": state.get("status"),
                                                                  "error": str(state.get("error"))[:100]}))
rpc("gateway.server_remove", {"name": "meta"})
entry, _ = move_back("relay-meta", META_URL)
calls = relay("relay-meta")
error = calls[1].get("error", {}) if len(calls) > 1 else {}
check(error.get("data", {}).get("kind") == "egress_blocked" and "network policy" in error.get("message", "")
      and "client relay is unavailable" not in json.dumps(calls),
      "c) the relay passes on the broker's real refusal: " + json.dumps(error)[:200])
check(len(seen) == before, "c) nothing was sent anywhere for the denied name")

# d) An agent adds a server on the internal name: pending, contacts nothing, then works after Approve.
(HOME / "agent-pid").write_text(str(os.getpid()))
try:
    before = len(seen)
    added = tool("mcp_add_server", {"name": "agentint", "url": URL, "secret": "egress-token", "sendAs": "bearer"})
    server_row = payload(added).get("server", {}) if not added.get("isError") else {}
    check(server_row.get("pendingApproval") is True, "d) the agent's server on the internal name is pending approval: " + text(added)[:160])
    blocked = run("agentint.echo", text="too early")
    check(len(seen) == before and blocked.get("isError") and row("agentint")["status"] == "pending_approval",
          "d) while pending the stand-in got no request and the call is refused: " + str(kind(blocked)))
    rpc("gateway.server_approve", {"name": "agentint", "consentHash": row("agentint")["consent"]["definitionHash"]})
    works = run("agentint.echo", text="after approve")
    check("internal-standin says: after approve" in text(works) and len(seen) > before,
          "d) after Approve the agent's server answers through the gateway: " + text(works)[:100])
finally:
    (HOME / "agent-pid").unlink(missing_ok=True)

server.shutdown()
sys.exit(1 if fails else 0)
