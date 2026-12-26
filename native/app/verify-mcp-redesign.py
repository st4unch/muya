"""Live checks for verify-mcp-redesign.sh (docs/prd-mcp-redesign.md)."""
import json
from pathlib import Path
import socket
import struct
import sys
import time

SIDECAR, HOME, BROKER, CONTROL, APP, SHOTS = sys.argv[1:]
HOME = Path(HOME)
SHOTS = Path(SHOTS)
fails = 0


def check(good, label):
    global fails
    print(("PASS " if good else "FAIL ") + label, flush=True)
    fails += not good


def until(predicate, secs=15):
    deadline = time.monotonic() + secs
    while time.monotonic() < deadline:
        try:
            if predicate():
                return True
        except Exception:
            pass
        time.sleep(0.15)
    return False


def debug(command):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(15)
        client.connect(APP)
        client.sendall((command + "\n").encode())
        client.shutdown(socket.SHUT_WR)
        with client.makefile("r") as answer:
            return answer.read().strip()


def jdebug(command):
    return json.loads(debug(command))


def send(sock, value):
    frame = b"\x01" + json.dumps(value).encode()
    sock.sendall(struct.pack(">I", len(frame)) + frame)


def rpc(method, params=None):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(25)
        sock.connect(CONTROL)
        send(sock, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "layout-verify"})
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


def rows():
    return jdebug("mcp-rows")


def add(arg=""):
    return jdebug("mcp-add " + arg)


def imp(arg=""):
    return jdebug("mcp-import " + arg)


def gw(arg=""):
    return jdebug("mcp-gateway " + arg)


def servers():
    return {s["definition"]["name"]: s for s in rpc("gateway.servers")["servers"]}


def shot(name, command="snap"):
    for theme in ("dark", "light"):
        debug("appearance " + theme)
        time.sleep(0.35)
        path = SHOTS / f"mcp-redesign-{name}-{theme}.png"
        debug(f"{command} {path}")
        if not path.is_file() or path.stat().st_size < 3000:
            return False
    debug("appearance dark")
    return True


def clean(where, over=False):
    """text-audit: no text over other text, cut, or outside the window. `over`: the details lie over the table on purpose."""
    out = debug("text-audit " + where).splitlines()
    bad = [x for x in out[1:] if x.startswith(("OVERLAP", "CLIPPED", "OUTSIDE")) and not (over and x.startswith("OVERLAP") and x.count("McpTableRowView") == 1)]
    return out[0].startswith("window=") and not bad, f"{len(bad)} " + " | ".join(bad[:4])[:500]


def said(info, text):
    return any(text in t for t in info["texts"])


# --- fixtures ------------------------------------------------------------------------------------------------------------------
SECRET = "fixture-value-7f3a91c2"
rpc("vault.init", {"master": "redesign-local-password"})
rpc("vault.add", {"label": "fixture-entry", "secret": "fixture-store-5d10", "description": "", "secretKind": "api_key"})
config = json.loads((HOME / ".claude.json").read_text())
config["mcpServers"].update({
    "docs": {"command": "/bin/echo", "args": ["plain"]},
    "key-in-args": {"command": "/bin/echo", "args": ["--api-key", SECRET]},
    "taken": {"command": "/bin/echo"},
    "with-secret": {"command": "/bin/echo", "env": {"API_TOKEN": "fixture-token-22b8"}},
    "odd": {"command": "/bin/sh", "args": ["-c", "PASS=1 echo hidden-part"]},
    "zz-last": {"command": "/bin/echo"},
})
(HOME / ".claude.json").write_text(json.dumps(config))
taken = {"name": "taken", "kind": "stdio", "command": "/bin/echo", "args": [], "envRefs": [], "sandbox": {"enabled": True, "paths": []}}
rpc("gateway.server_save", {"definition": taken, "consentHash": rpc("gateway.server_preview", {"definition": taken})["definitionHash"]})

audit = HOME / ".claude" / "muya-audit"
audit.mkdir(parents=True, exist_ok=True)
audit.chmod(0o700)
stamp = time.gmtime(time.time() - 300)
calls = [{"ts": time.strftime("%Y-%m-%dT%H:%M:%S.000Z", stamp), "session": "11111111-2222-3333-4444-555555555555", "sessionVerified": True, "via": "run_tool",
          "tool": f"a_tool_with_a_long_name_{i}", "outcome": o, "server": "taken", "durationMs": 40 + i} for i, o in enumerate(["ok", "timeout", "server_disabled", "ok"])]
day = audit / (time.strftime("%Y-%m-%d", stamp) + ".jsonl")
day.write_text("".join(json.dumps(c) + "\n" for c in calls))
day.chmod(0o600)
debug("mcp-open")
debug("window 1440 900")
debug("appearance dark")
check(until(lambda: len(jdebug("mcp-rows")) >= 17), "the page lists the servers: " + str(len(jdebug("mcp-rows"))))

# --- Add Server ------------------------------------------------------------------------------------------------------------------
info = add("open")
check(info["open"] and info["step"] == "form" and not info["advanced"] and info["footer"], "AC16 Add Server opens with Advanced closed")
check(shot("add-empty", "mcp-add snap"), "Add Server pictures")
info = add("review")
check(info["step"] == "form" and "name" in info["errors"] and "address" in info["errors"], "AC16 an empty form names its fields: " + json.dumps(info["errors"]))
form = {"name": "taken", "kind": "stdio", "command": "/bin/echo", "args": ["--api-key", SECRET, "hello world"],
        "envRefs": [{"name": "API_KEY", "vaultRef": "fixture-entry"}, {"name": "API_KEY", "vaultRef": "fixture-entry"}], "sandbox": {"enabled": True, "paths": []}}
add("fill " + json.dumps(form))
check("env.1" in add("review")["errors"], "AC16 a variable that is there twice is refused at its row")
check(shot("add-errors", "mcp-add snap"), "Add Server with problems pictures")
ok, why = clean("top")
check(ok, "AC20 no text of the form is cut or covered " + why)
form["envRefs"].pop()
add("fill " + json.dumps(form))
add("review")
check(until(lambda: "already has a server named taken" in add()["errors"].get("name", "")), "AC16 a taken name is refused before Review: " + json.dumps(add()["errors"]))
form["name"] = "added-here"
add("fill " + json.dumps(form))
add("review")
check(until(lambda: add()["step"] == "review"), "AC17 Review opens: " + add()["status"])
info = add()
check(said(info, "This server can use the network.") and said(info, "API_KEY from fixture-entry") and said(info, "Nothing has been started so far."), "AC17/22 Review lists permissions and Password Store entries")
check(not any(SECRET in t for t in info["texts"]), "AC17 a credential in an argument is hidden")
check("added-here" not in servers(), "Review stored nothing")
check(shot("add-review", "mcp-add snap"), "Review pictures")
check(said(info, "Choose Reveal and read all of it"), "Review says that a part is hidden")
add("confirm")
time.sleep(2)
check(add()["step"] == "review" and "added-here" not in servers(), "nothing with a hidden part can be added before Reveal")
check(any(SECRET in t for t in add("reveal")["texts"]), "Reveal shows the whole definition")
add("reveal")
add("confirm")
check(until(lambda: "added-here" in servers(), 40), "AC17 Add Server stores the server")
check(servers()["added-here"]["definition"]["args"] == form["args"], "AC17 with exactly the arguments that were typed")
check(until(lambda: not add()["open"], 40), "and the dialog closes")
check(until(lambda: any(r["name"] == "added-here" for r in jdebug("mcp-rows"))), "and the list shows it")
info = add("edit added-here")
check(info["open"] and info["step"] == "form" and "added-here" in info["texts"], "Edit opens with the stored values")
form["sandbox"] = {"enabled": False, "paths": []}
check(add("fill " + json.dumps(form))["advanced"], "AC16 Advanced is open when it holds something")
add("review")
check(until(lambda: said(add(), "Sandbox disabled. This process can read and write files accessible to your account.")), "AC22 the sandbox text, word for word")
add("back")
add("review")
check(until(lambda: add()["step"] == "review"), "Review again")
add("default")
time.sleep(1)
check(add()["step"] == "review" and servers()["added-here"]["definition"]["sandbox"]["enabled"], "a second Command-Return right after Review opened allows nothing")
add("close")
check(servers()["added-here"]["definition"]["sandbox"]["enabled"], "closing the review changes nothing")
add("open")
add("fill " + json.dumps({"name": "far", "kind": "remote", "url": "https://mcp.example.invalid/x", "auth": {"method": "oauth", "options": {"callbackPort": 4100}}}))
check(add()["advanced"] and shot("add-oauth", "mcp-add snap"), "Remote with OAuth pictures")
add("close")

# --- Import -----------------------------------------------------------------------------------------------------------------------
imp("open")
check(until(lambda: not imp()["loading"]), "Import lists the servers of other clients")
info = imp()
check("claude:user:taken" in info["refused"] and info["footer"], "AC18 a name Muya has cannot be chosen: " + json.dumps(info["refused"]))
check(shot("import-select", "mcp-import snap"), "Import pictures")
ok, why = clean("top")
check(ok, "AC20 no text of Import is cut or covered " + why)
check(all(k.startswith("codex:") for k in imp("client codex")["shown"]), "AC18 the provider filter")
imp("client ")
check(imp("query zz-l")["shown"] == ["claude:user:zz-last"], "AC18 search")
check(imp("all on")["selected"] == ["claude:user:zz-last"], "AC18 Select all visible takes what is visible")
imp("query ")
imp("toggle claude:user:docs")
info = imp("toggle codex:user:docs")
check("codex:user:docs" not in info["selected"] and "already selected" in info["refused"]["codex:user:docs"], "AC18 one name can be chosen once")
imp("toggle claude:user:with-secret")
imp("toggle claude:user:key-in-args")
imp("toggle claude:user:odd")
imp("review")
check(until(lambda: set(imp()["steps"].values()) == {"Waiting", "Cannot be moved"} and imp()["steps"]["claude:user:key-in-args"] == "Cannot be moved"), "AC19 Review reads every server and refuses a credential in an argument: " + json.dumps(imp()["steps"]))
info = imp()
odd = "claude:user:odd"
if info["steps"][odd] == "Waiting":
    imp("agree " + odd)
    check(odd not in imp()["accepted"], "a server with a hidden part cannot be accepted before Reveal")
    imp("reveal")
    check(said(imp(), "hidden-part"), "Reveal shows the hidden part")
    imp("agree " + odd)
    check(odd in imp()["accepted"], "and then it can")
    imp("back")
    imp("toggle " + odd)
    imp("review")
    until(lambda: "Waiting" in imp()["steps"].values() and "claude:user:docs" in imp()["steps"])
    time.sleep(1)
    info = imp()
else:
    print("INFO the daemon refuses the odd server itself: " + info["steps"][odd])
check(sum("This server can use the network." in t for t in info["texts"]) == 3 and said(info, "Leaves the user settings of Claude."), "AC19 each server has its own consent texts")
check(not info["moveEnabled"], "AC19 nothing can be moved before it is accepted")
check(not any("fixture-token" in t or SECRET in t for t in info["texts"]), "AC19 credentials are hidden")
before = (HOME / ".claude.json").read_text()
check(shot("import-review", "mcp-import snap"), "Import review pictures")
imp("agree claude:user:zz-last")
imp("agree claude:user:docs")
check(imp()["accepted"] == ["claude:user:zz-last", "claude:user:docs"], "AC19 only what was accepted is moved: " + json.dumps(imp()["accepted"]))
check((HOME / ".claude.json").read_text() == before, "AC19 the client's file is untouched so far")
# The configuration of one of them changes while its review is open.
now = json.loads(before)
now["mcpServers"]["docs"]["args"] = ["changed"]
(HOME / ".claude.json").write_text(json.dumps(now))
imp("move")
check(until(lambda: imp()["page"] == "result", 60), "AC19 the move ends")
steps = imp()["steps"]
check(steps["claude:user:zz-last"].startswith("Moved") and steps["claude:user:docs"] == "Changed, read it again", "AC19 a changed server goes back to Review, the other is moved: " + json.dumps(steps))
check("zz-last" in servers() and "docs" not in servers(), "AC19 the daemon agrees")
left = json.loads((HOME / ".claude.json").read_text())["mcpServers"]
check("zz-last" not in left and "docs" in left and "with-secret" in left, "AC19 only the moved server left its client")
check(shot("import-result", "mcp-import snap"), "Import result pictures")
imp("again")
check(until(lambda: imp()["steps"].get("claude:user:docs") == "Waiting") and imp()["accepted"] == [], "AC19 it has to be accepted again")
imp("close")
# A locked Password Store stops the rest.
rpc("vault.lock")
imp("open")
until(lambda: not imp()["loading"])
imp("toggle claude:user:with-secret")
imp("toggle claude:user:figma")
imp("review")
until(lambda: set(imp()["steps"].values()) == {"Waiting"})
imp("agree all")
imp("move")
check(until(lambda: imp()["page"] == "result", 60), "a run with a locked store ends")
steps = imp()["steps"]
check(steps == {"claude:user:with-secret": "Failed", "claude:user:figma": "Not started"}, "AC19 a locked store fails the first and starts no other: " + json.dumps(steps))
rpc("vault.unlock", {"master": "redesign-local-password"})
imp("retry")
check(until(lambda: imp()["page"] == "result" and all(s.startswith("Moved") for s in imp()["steps"].values()), 60), "AC19 Retry moves both after unlocking: " + json.dumps(imp()["steps"]))
env = servers()["with-secret"]["definition"]["envRefs"]
check(len(env) == 1 and "fixture-token" not in json.dumps(env), "the credential went into the Password Store")
imp("close")

# --- Gateway: a change from elsewhere ----------------------------------------------------------------------------------------------
debug("mcp-tab gateway")
check(until(lambda: gw("mode compact")["changed"]), "AC15 a draft")
rpc("prefs.set", {"mcpReplyFormat": "json"})
gw("reload")
check(until(lambda: gw()["shownFormat"] == "json") and gw()["shownMode"] == "compact", "AC15 an untouched setting follows, the draft stays")
rpc("prefs.set", {"mcpReplyFormat": "toon"})
gw("save")
check(until(lambda: rpc("prefs.get")["mcpToolMode"] == "compact"), "AC15 Save stores the mode")
check(rpc("prefs.get")["mcpReplyFormat"] == "toon", "AC15 and does not write back what changed elsewhere")
gw("mode full")
gw("save")
until(lambda: rpc("prefs.get")["mcpToolMode"] == "full")

# --- sizes -------------------------------------------------------------------------------------------------------------------------
for width, height in ((1024, 640), (1024, 768), (1280, 800), (1440, 900), (1728, 1000), (1920, 1080), (2560, 1300)):
    debug(f"window {width} {height}")
    time.sleep(0.5)
    for tab in ("servers", "inventory", "activity", "gateway"):
        debug("mcp-tab " + tab)
        for drawer in (False, True) if tab in ("servers", "activity") else (False,):
            if drawer:
                debug("mcp-select muya:added-here" if tab == "servers" else "mcp-activity open 0")
            time.sleep(0.35)
            if drawer and tab == "activity":
                check(any("a_tool_with_a_long_name" in x for x in jdebug("mcp-activity")["texts"]), "the details of a call are open")
            ok, why = clean("main", over=drawer and width < 1200)
            check(ok, f"AC20 {tab}{' with details' if drawer else ''} at {width} x {height} {why}")
            debug(f"snap {SHOTS}/mcp-redesign-{tab}{'-details' if drawer else ''}-{width}x{height}.png")
            if drawer:
                debug("mcp-key escape" if tab == "servers" else "mcp-activity close")
    if height == 640:
        info = add("open")
        check(info["footer"], "AC20 the footer of Add Server is in sight at 640 points")
        add("close")
        imp("open")
        check(imp()["footer"], "AC20 and that of Import")
        imp("close")
check(gw()["columns"] == 2, "AC14 two columns when there is room")
debug("window 1024 768")
time.sleep(0.5)
info = gw()
check(info["narrowestText"] >= 260, "AC14 no text narrower than 260 points at 1024: " + json.dumps(info))

# --- Space acts only on what is on view -------------------------------------------------------------------------------------------
debug("mcp-tab servers")
debug("mcp-select muya:added-here")
debug("mcp-key escape")
debug("mcp-query zz-last")
check(debug("mcp-key space") == "ok handled=false", "Space leaves a selected server alone that the search hides")
time.sleep(1)
debug("mcp-query ")
switch = lambda: next(r["switch"] for r in rows() if r["name"] == "added-here")
check(switch() == "on", "and it is still on")
check(debug("mcp-key space") == "ok handled=true" and until(lambda: switch() == "off"), "Space turns it off once it is on view again")
debug("mcp-key space")
check(until(lambda: switch() == "on"), "and on")

# --- keyboard ----------------------------------------------------------------------------------------------------------------------
debug("window 1440 900")
debug("rail Control")
debug("rail MCP")
check(debug("focusin main").startswith("ResourcesPage"), "AC21 the page takes the keyboard when it opens: " + debug("focusin main"))
debug("mcp-tab servers")
debug("mcp-query x")
debug("mcp-query ")
WANT = {"servers": ["MCP sections", "Search", "Add an MCP server"], "inventory": ["MCP sections", "Search"], "activity": ["Search calls", "Errors only", "Open the gateway audit"],
        "gateway": ["Tool visibility", "Tool reply format", "Provider"]}
for tab, want in WANT.items():
    debug("rail Control")
    debug("rail MCP")
    debug("mcp-tab " + tab)
    time.sleep(0.5)
    seen = jdebug("mcp-walk")
    # The same walk with real key events, forwards and back.
    debug("rail Control")
    debug("rail MCP")
    debug("mcp-tab " + tab)
    time.sleep(0.5)
    keys = []
    for _ in range(len(seen) - 1):
        debug("pressin main tab")
        keys.append(debug("focusin main"))
    names = [s.rsplit(" @", 1)[0].split(" ", 1)[1] for s in seen[:-1]]
    check([k.split("label=", 1)[-1] for k in keys] == names, f"AC21 the Tab key takes the same way in {tab}: " + json.dumps(keys)[:1200])
    debug("pressin main shift-tab")
    check(debug("focusin main").split("label=", 1)[-1] == names[-2], f"AC21 Shift-Tab goes back in {tab}: " + debug("focusin main"))
    check(all(any(w in s for s in seen) for w in want), f"AC21 Tab reaches the controls of {tab}: " + json.dumps(seen)[:1500])

for name, want in (("add", ["Server name", "Transport", "Command", "Edit as JSON", "Add Argument", "Advanced", "Cancel", "Review"]), ("import", ["Search servers of other clients", "Provider", "Connection type", "Select all visible servers", "Cancel"])):
    debug(f"mcp-{name} open")
    time.sleep(1)
    seen = jdebug("mcp-walk sheet")
    check(all(any(w in s for s in seen) for w in want), f"AC21 Tab reaches the controls of the {name} dialog: " + json.dumps(seen)[:1200])
    debug(f"mcp-{name} close")

# --- texts that must stay ------------------------------------------------------------------------------------------------------------
debug("mcp-tab gateway")
texts = " ".join(gw()["texts"])
for t in ("Compact lists 9 tools; the rest run through run_tool. Permission rules and hooks that name a single muya-mcp tool will not match those calls, and an allow rule for run_tool allows every tool.",
          "Applies to sessions started after the change.",
          "Each model call uses your plan or API quota. It sends the query and candidate tool names and descriptions to the model provider."):
    check(t in texts, "AC22 Gateway says: " + t[:60])
debug("mcp-tab activity")
check("A failed call says nothing about whether the server is healthy." in " ".join(jdebug("mcp-activity")["texts"]), "AC22 Activity says that a failed call is not health")

print(f"{fails} failure(s)")
sys.exit(1 if fails else 0)
