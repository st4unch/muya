"""Live checks for verify-mcp-tools.sh: the per-server Tools UI of the MCP page (docs/prd-mcp-layout.md, "per-server tools") on the real
dev app. The UI is read and driven through the app's debug socket (mcp-* commands, the same methods a click uses). The agent side is this
script, calling the local MCP fixture server through the broker socket as a verified session; the fixture counts the calls it really
receives (its own `calls` tally), so "never called" and "called exactly once" are read from the server's side, not from Muya's."""
import json
import os
from pathlib import Path
import socket
import struct
import sys
import subprocess
import threading
import time

FIXTURE, HOME, BROKER, CONTROL, APP, SHOTS, SIDECAR = sys.argv[1:]
HOME = Path(HOME)
SHOTS = Path(SHOTS)
fails = 0


def check(good, label):
    global fails
    print(("PASS " if good else "FAIL ") + label, flush=True)
    fails += not good


def until(predicate, secs=20):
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
        client.settimeout(30)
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
        sock.settimeout(60)
        sock.connect(CONTROL)
        send(sock, {"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "tools-verify"})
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


def raw(request):
    """One broker request as the agent session (this process is the pid the fake `claude` reports)."""
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(90)
        sock.connect(BROKER)
        sock.sendall((json.dumps(request) + "\n").encode())
        data = b""
        while not data.endswith(b"\n"):
            chunk = sock.recv(65536)
            if not chunk:
                break
            data += chunk
    return json.loads(data)


def sidecar(name, args):
    """A tool call through the muya-mcp sidecar, which writes the audit record (via run_tool, canonicalTool, decision)."""
    env = {"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER}
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}
    out = subprocess.run([SIDECAR], input=json.dumps(request) + "\n", capture_output=True, text=True, timeout=90, env=env)
    return json.loads(out.stdout.splitlines()[0])["result"]


def run(tool_id, arguments=None):
    return raw({"op": "gw.run", "id": tool_id, "arguments": arguments or {}})


def kind(reply):
    return ((reply.get("structuredContent") or {}).get("error") or {}).get("kind")


def calls_of(reply):
    return (reply.get("structuredContent") or {}).get("calls")


def background(tool_id, arguments=None):
    box = {}
    thread = threading.Thread(target=lambda: box.update(reply=run(tool_id, arguments)))
    thread.start()
    return thread, box


def tools():
    return jdebug("mcp-tools")


def row0():
    return tools()["rows"][0]


def editor():
    return jdebug("mcp-tool-editor")


def policy():
    return rpc("gateway.tool_policies", {"name": "loc"})["tools"][0]


def state():
    return jdebug("mcp-state")


def inspector():
    return jdebug("mcp-inspector")


def calls():
    return jdebug("mcp-calls")


def shot(name, theme, size):
    debug("appearance " + theme)
    time.sleep(0.4)
    path = SHOTS / f"mcp-tools-{name}-{size}-{theme}.png"
    debug("snap " + str(path))
    return path.is_file() and path.stat().st_size > 3000


def both(name, size):
    ok = shot(name, "dark", size) and shot(name, "light", size)
    debug("appearance dark")
    return ok


def open_editor():
    ok = debug("mcp-tool-edit inspect_fixture") == "ok" and until(lambda: editor()["tool"] == "inspect_fixture")
    time.sleep(0.3)
    return ok


def save_editor(expect_closed=True):
    debug("mcp-tool-save")
    return until(lambda: not tools()["editor"]) if expect_closed else True


# --- the daemon side: the fixture as a managed server --------------------------------------------------------------------------------
(HOME / "agent-pid").write_text(str(os.getpid()))
added = raw({"op": "gw.mcp_add", "arguments": {"name": "loc", "program": FIXTURE}})
check(added.get("ok") is True, "the agent adds the fixture server: " + json.dumps(added)[:100])
entry = next(s for s in rpc("gateway.servers")["servers"] if s["definition"]["name"] == "loc")
rpc("gateway.server_approve", {"name": "loc", "consentHash": entry["consent"]["definitionHash"]})
check(until(lambda: rpc("gateway.tool_policies", {"name": "loc"})["discovered"]), "the operator approves it and its tool is discovered")
first = run("loc.inspect_fixture")
count = calls_of(first)
check(first.get("isError") is False and count == 1, f"baseline: the fixture counted {count} call")

# a second managed server that never ran: undiscovered
cold = {"name": "cold-fixture", "kind": "stdio", "command": "/bin/echo", "args": [], "envRefs": [], "sandbox": {"enabled": True, "paths": []}}
preview = rpc("gateway.server_preview", {"definition": cold})
rpc("gateway.server_save", {"definition": cold, "consentHash": preview["definitionHash"]})
# A server that is a gateway itself, for T10. The page reads its list when it opens.
NESTED = r'''import json, sys
TOOLS = [{"name": "search_tools", "description": "Search", "annotations": {"readOnlyHint": True},
          "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}},
         {"name": "run_tool", "description": "Run",
          "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}, "arguments": {"type": "object"}}}}]
for line in sys.stdin:
    r = json.loads(line)
    if "id" not in r:
        continue
    out = {}
    if r["method"] == "initialize":
        out = {"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}, "serverInfo": {"name": "nested-fixture", "version": "1"}}
    elif r["method"] == "tools/list":
        out = {"tools": TOOLS}
    print(json.dumps({"jsonrpc": "2.0", "id": r["id"], "result": out}), flush=True)
'''
(HOME / "nested_fixture.py").write_text(NESTED)
nested = {"name": "nested-fixture", "kind": "stdio", "command": sys.executable, "args": ["-I", str(HOME / "nested_fixture.py")], "envRefs": [],
          "sandbox": {"enabled": False, "paths": []}}
preview = rpc("gateway.server_preview", {"definition": nested})
rpc("gateway.server_save", {"definition": nested, "consentHash": preview["definitionHash"]})

# --- T1 the Tools tab ------------------------------------------------------------------------------------------------------------------
check(debug("mcp-open") == "ok", "the MCP page opens")
debug("window 1440 900")
debug("appearance dark")
check(until(lambda: any(r["key"] == "muya:loc" for r in jdebug("mcp-rows"))), "T1 the fixture server is listed")
check(debug("mcp-select muya:loc") == "ok" and debug("mcp-subtab tools") == "ok", "T1 select the server, open Tools")
check(until(lambda: tools()["state"] == "ready" and len(tools()["rows"]) == 1), "T1 the Tools tab lists the discovered tool: " + json.dumps(tools())[:160])
t = tools()
check(t["rows"][0]["name"] == "inspect_fixture" and t["rows"][0]["enabled"] is True and t["rows"][0]["badges"] == [], "T1 original name, enabled, no badges")
check("only to calls routed through Muya" in t["note"] and "new sessions" in t["note"] and "apply immediately" in t["note"], "T1 the routing note is shown")
check(t["summary"] == "1 tool discovered." and t["refreshTitle"] == "Refresh" and t["refreshEnabled"], "T1 summary and Refresh: " + t["summary"])
i = inspector()
check(i["overlay"] or i["width"] >= 540, f"T1 the inspector is wide on Tools (docked width {i['width']}, overlay {i['overlay']})")
debug("mcp-tools-query zzz")
check(until(lambda: tools()["rows"] == [] and tools()["count"] == "0 of 1 tools"), "T1 a search without a match lists nothing")
debug("mcp-tools-query INSPECT")
check(until(lambda: len(tools()["rows"]) == 1), "T1 search is case-insensitive over the original name")
debug("mcp-tools-query ")
check(until(lambda: len(tools()["rows"]) == 1 and tools()["query"] == ""), "T1 clearing the search restores the list")

# --- T2 alias, description, defaults ------------------------------------------------------------------------------------------------
check(open_editor(), "T2 Edit opens the editor for the tool")
e = editor()
check(e["originalName"] == "inspect_fixture" and e["effectiveName"] == "inspect_fixture" and not e["dirty"], "T2 original and effective values start equal")
check(debug("mcp-tool-field alias has space") == "ok" and editor()["aliasProblem"] != "", "T2 a bad alias is explained at once: " + editor()["aliasProblem"])
debug("mcp-tool-save")
check(until(lambda: editor()["message"] != ""), "T2 saving it shows the problem inside the sheet: " + editor()["message"])
check(tools()["editor"] and policy()["alias"] is None, "T2 nothing was stored")
debug("mcp-tool-field alias look")
debug("mcp-tool-field description Look at the fixture")
debug("mcp-tool-field default:action inspect")
debug("mcp-tool-field default:delayMs 7")
e = editor()
check(e["aliasProblem"] == "" and e["effectiveName"] == "look" and e["effectiveDescription"] == "Look at the fixture", "T2 the Effective column follows the form")
check(e["message"] == "", "T2 the earlier save error clears once the form changes: " + e["message"])
check(both("editor", "1440x900"), "T9 editor screenshots 1440x900")
debug("mcp-tool-editor-scroll end")
check(both("editor-lower", "1440x900"), "T9 editor (defaults and input schema) screenshots 1440x900")
debug("mcp-tool-editor-scroll top")
check(save_editor(), "T2 Save closes the sheet")
check("updated the definition" not in state()["banner"], "T2 a policy save is not reported as a changed definition: " + state()["banner"][:60])
check(until(lambda: row0()["alias"] == "look" and row0()["description"] == "Look at the fixture"), "T2 the row shows alias and description: " + json.dumps(row0())[:160])
check(policy()["defaults"] == {"action": "inspect", "delayMs": 7}, "T2 the daemon stored the defaults: " + json.dumps(policy()["defaults"]))
described = raw({"op": "gw.describe", "id": "loc.look"})
check((described.get("structuredContent") or {}).get("tool", {}).get("description") == "Look at the fixture", "T2 agents (gw.describe) see the alias and the description")
found = raw({"op": "gw.search", "query": "look at the fixture", "limit": 3})
check(found.get("hits") and found["hits"][0]["id"] == "loc.look", "T2 agents find the tool by its alias (gw.search)")
reply = run("loc.look")
check(calls_of(reply) == count + 1 and reply["structuredContent"]["received"] == {"action": "inspect", "delayMs": 7}, "T2 a call by alias carries the defaults: " + json.dumps(reply["structuredContent"].get("received")))
count = calls_of(reply)
count = calls_of(reply)
via_sidecar = sidecar("run_tool", {"id": "loc.look", "arguments": {}})
check(not via_sidecar.get("isError"), "T2 an agent's run_tool by alias works through the sidecar: " + json.dumps(via_sidecar)[:100])
reply = run("loc.look", {"delayMs": 0})
check(reply["structuredContent"]["received"] == {"action": "inspect", "delayMs": 0} and calls_of(reply) == count + 2, "T2 an explicit 0 wins over the default")
count = calls_of(reply)
check(both("list", "1440x900"), "T9 Tools list screenshots 1440x900")
debug("mcp-tools-query look")
check(until(lambda: len(tools()["rows"]) == 1), "T1 search finds the tool by its alias")
debug("mcp-tools-query ")

# --- T3 Ask every time ----------------------------------------------------------------------------------------------------------------------
check(open_editor(), "T3 open the editor again")
debug("mcp-tool-field ask true")
check(save_editor() and until(lambda: row0()["ask"] is True and "Ask every time" in row0()["badges"]), "T3 Ask every time is on and shown as a badge")
before_ask = count
thread, box = background("loc.look")
check(until(lambda: len(calls()) == 1), "T3 the agent's call appears in the pending list")
card = calls()[0]
check(card["tool"] == "inspect_fixture" and card["alias"] == "look" and card["server"] == "loc" and len(card["hash"]) >= 32, "T3 the card names server, tool, alias and carries a hash")
check("inspect" in card["arguments"] and card["session"] != "", "T3 the card shows the effective arguments and the session: " + card["arguments"].replace("\n", " "))
check("A call to" not in state()["banner"], "T3 a pending call leaves no banner behind: " + state()["banner"][:60])
check(state()["pendingHeight"] > 40, "T3 the pending call stays above the tabs: " + str(state()["pendingHeight"]))
check(both("pending-call", "1440x900"), "T9 pending call screenshots 1440x900")
try:
    rpc("gateway.call_decide", {"id": card["id"], "hash": "0" * 64, "allow": True})
    wrong = "accepted"
except RuntimeError as error:
    wrong = str(error)
check("hash_mismatch" in wrong and len(calls()) == 1, "T3 a wrong hash answers nothing: " + wrong[:80])
check(debug("mcp-call-press deny 0") == "ok", "T3 Deny is pressed in the UI")
thread.join(30)
check(box["reply"].get("isError") is True and kind(box["reply"]) == "approval_denied", "T3 the agent is told the call was denied: " + str(kind(box["reply"])))
check(until(lambda: calls() == []), "T3 the card is gone after the answer")
thread, box = background("loc.look")
check(until(lambda: len(calls()) == 1), "T3 a second call waits")
check(debug("mcp-call-press approve 0") == "ok", "T3 Approve is pressed in the UI")
thread.join(30)
reply = box["reply"]
print(f"INFO fixture tally: before the ask round {before_ask}, after deny + approve {calls_of(reply)}", flush=True)
check(reply.get("isError") is False and calls_of(reply) == before_ask + 1, f"T3 deny added 0 calls and approve exactly 1 (fixture tally {before_ask} -> {calls_of(reply)})")
count = calls_of(reply)
check(until(lambda: calls() == []), "T3 the list is empty again")

# --- T4 disabled --------------------------------------------------------------------------------------------------------------------------------
check(open_editor(), "T4 open the editor")
debug("mcp-tool-field enabled false")
debug("mcp-tool-field ask false")
check(save_editor() and until(lambda: row0()["enabled"] is False and "Disabled" in row0()["badges"]), "T4 the tool shows Disabled")
bad = [run("loc.look"), run("loc.inspect_fixture")]
check(all(r.get("isError") is True and kind(r) == "tool_disabled" for r in bad), "T4 refused by alias and by original id: " + str([kind(r) for r in bad]))
check(raw({"op": "gw.describe", "id": "loc.look"}).get("isError") is True or kind(raw({"op": "gw.describe", "id": "loc.look"})) == "tool_disabled", "T4 gw.describe refuses it too")
check(open_editor(), "T4 open the editor again")
debug("mcp-tool-field enabled true")
check(save_editor() and until(lambda: row0()["enabled"] is True), "T4 enabled again")
reply = run("loc.inspect_fixture")
print(f"INFO fixture tally: before the disabled round {count}, after two refused calls and one allowed {calls_of(reply)}", flush=True)
check(calls_of(reply) == count + 1, f"T4 the two refused calls never reached the server (tally {count} -> {calls_of(reply)})")
count = calls_of(reply)

# --- T5 Test Tool ---------------------------------------------------------------------------------------------------------------------------------
check(debug('mcp-tool-test inspect_fixture {"delayMs": 0}') == "ok", "T5 Test opens from the row")
ts = jdebug("mcp-tool-test-state")
preview_args = json.loads(ts["preview"])
check(preview_args == {"action": "inspect", "delayMs": 0}, "T5 the preview merges the defaults and an explicit 0 wins: " + json.dumps(preview_args))
check("destructive" in ts["warning"] and ts["phase"] == "idle", "T5 the side-effect warning is shown and nothing ran yet: " + ts["warning"][:60])
check(both("test", "1440x900"), "T9 Test Tool screenshots 1440x900")
tally_before = count
debug("mcp-tool-test-run")
check(until(lambda: jdebug("mcp-tool-test-state")["phase"] == "done"), "T5 Run finishes: " + json.dumps(jdebug("mcp-tool-test-state"))[:160])
ts = jdebug("mcp-tool-test-state")
check('"calls"' in ts["result"] and ts["duration"] != "", f"T5 result and duration are shown ({ts['duration']})")
shown_calls = int(ts["result"].split('"calls" : ')[1].split(",")[0].split("\n")[0])
check(shown_calls == tally_before + 1, f"T5 the test made exactly one real call (tally {tally_before} -> {shown_calls})")
count = shown_calls
audit = rpc("gateway.audit_query", {"filters": {"server": "loc"}, "limit": 50})["records"]
check(any(r.get("via") == "test" and r.get("outcome") == "ok" for r in audit), "T5 the audit has a row with via test")
check(not any("hunter2" in json.dumps(r) for r in audit), "T5 no raw argument values are in the audit")
debug("mcp-tool-test-close")
check(until(lambda: not tools()["test"]), "T5 the sheet closes")
# a test of a tool that asks: the approval is answered inside the sheet (a sheet blocks the page behind it)
check(open_editor(), "T5 open the editor")
debug("mcp-tool-field ask true")
check(save_editor(), "T5 Ask every time on")
debug("mcp-tool-test inspect_fixture {}")
debug("mcp-tool-test-run")
check(until(lambda: jdebug("mcp-tool-test-state")["phase"] == "waiting"), "T5 a test of an ask tool says it waits for approval: " + jdebug("mcp-tool-test-state")["status"][:70])
check(until(lambda: jdebug("mcp-tool-test-state")["card"]), "T5 the approval card appears inside the sheet")
check(both("test-waiting", "1440x900"), "T9 waiting-for-approval screenshots 1440x900")
check(debug("mcp-tool-test-card deny") == "ok" and until(lambda: jdebug("mcp-tool-test-state")["phase"] == "failed"), "T5 Deny ends the test")
check("denied" in jdebug("mcp-tool-test-state")["error"].lower() and "not called" in jdebug("mcp-tool-test-state")["error"], "T5 the error says nothing was called: " + jdebug("mcp-tool-test-state")["error"][:90])
debug("mcp-tool-test-run")
check(until(lambda: jdebug("mcp-tool-test-state")["card"]), "T5 running again asks again")
check(debug("mcp-tool-test-card approve") == "ok" and until(lambda: jdebug("mcp-tool-test-state")["phase"] == "done"), "T5 Approve lets the test run")
approved_calls = int(jdebug("mcp-tool-test-state")["result"].split('"calls" : ')[1].split(",")[0].split("\n")[0])
check(approved_calls == count + 1, f"T5 deny added 0 calls, approve exactly 1 (tally {count} -> {approved_calls})")
count = approved_calls
debug("mcp-tool-test-close")
check(until(lambda: not tools()["test"]), "T5 the sheet closes")

# the Activity sub-tab: the tool filter and the via/decision detail
debug("mcp-subtab diagnostics")
check(until(lambda: any("via=test" in l for l in jdebug("mcp-inspector-detail")["activity"])), "T5 Diagnostics shows the test call: " + json.dumps(jdebug("mcp-inspector-detail")["activity"])[:200])
check(any("decision: deny" in l for l in jdebug("mcp-inspector-detail")["activity"]), "T5 Diagnostics shows a denied decision")
check(any("alias for inspect_fixture" in l for l in jdebug("mcp-inspector-detail")["activity"]), "T3 Diagnostics shows the canonical tool of a call made by alias")
check(until(lambda: {"inspect_fixture", "look"} <= set(jdebug("mcp-inspector-detail")["toolFilter"])), "T5 the Diagnostics tool filter offers the original name and the alias: " + json.dumps(jdebug("mcp-inspector-detail")["toolFilter"]))
check(debug("mcp-activity-tool inspect_fixture") == "ok" and all("inspect_fixture" in l for l in jdebug("mcp-inspector-detail")["activity"]) and len(jdebug("mcp-inspector-detail")["activity"]) == 4
      and any(l.startswith("look ") for l in jdebug("mcp-inspector-detail")["activity"]),
      "T5 filtering by the original name keeps calls made by alias: " + str(len(jdebug("mcp-inspector-detail")["activity"])))
debug("mcp-activity-tool")
debug("mcp-subtab tools")

# --- T6 Reset to Original -------------------------------------------------------------------------------------------------------------------------
check(open_editor(), "T6 open the editor")
check(debug("mcp-tool-reset") == "ok", "T6 Reset to Original asks first")
e = editor()
joined = " ".join(e["resetLines"])
check(e["confirmingReset"] and "look" in joined and "delayMs" in joined and "Ask every time" in joined and "description" in joined, "T6 it lists exactly what changes: " + json.dumps(e["resetLines"]))
check(policy()["alias"] == "look", "T6 nothing is removed before the confirmation")
check(both("reset-confirm", "1440x900"), "T9 reset confirmation screenshots 1440x900")
debug("mcp-tool-reset-confirm")
check(until(lambda: not tools()["editor"]) and until(lambda: row0()["alias"] == ""), "T6 confirming resets the tool")
p = policy()
check(p["alias"] is None and p["defaults"] == {} and p["enabled"] is True and p["ask"] is False and p["descriptionOverride"] is None, "T6 the policy is gone: " + json.dumps({k: p[k] for k in ("alias", "defaults", "enabled", "ask")}))
check(kind(raw({"op": "gw.describe", "id": "loc.look"})) is not None, "T6 the alias no longer resolves for agents")
reply = run("loc.inspect_fixture")
check(calls_of(reply) == count + 1 and reply["structuredContent"]["received"] == {}, "T6 the original name works with no defaults")
count = calls_of(reply)

# --- T7 read-only rows ---------------------------------------------------------------------------------------------------------------------------------
check(debug("mcp-select client:claude:user:tavily") == "ok" and debug("mcp-subtab tools") == "ok", "T7 a Claude row opens its Tools tab")
t = tools()
check(t["kind"] == "client" and "not routed through Muya" in t["note"], "T7 it is read-only and says Muya's controls do not apply: " + t["note"][:80])
check(debug("mcp-tool-edit anything").startswith("error"), "T7 no editor can be opened for a client's server")
check(debug("mcp-select builtin:muya") == "ok" and tools()["kind"] == "builtin", "T7 the built-in row is read-only too")

# --- T8 states -------------------------------------------------------------------------------------------------------------------------------------------
check(debug("mcp-select muya:cold-fixture") == "ok" and debug("mcp-subtab tools") == "ok", "T8 open a server that never ran")
check(until(lambda: tools()["state"] == "undiscovered"), "T8 undiscovered state: " + tools()["summary"])
check(tools()["refreshTitle"] == "Discover Tools" and tools()["refreshEnabled"], "T8 the button says Discover Tools")
check(debug("mcp-toggle muya:cold-fixture") == "ok" and until(lambda: tools()["refreshEnabled"] is False), "T8 a turned-off server cannot be refreshed")
check("turned off" in tools()["blocked"], "T8 and says why: " + tools()["blocked"])
debug("mcp-toggle muya:cold-fixture")
check(until(lambda: tools()["refreshEnabled"]), "T8 it can again once turned on")
check(debug("mcp-select muya:loc") == "ok" and debug("mcp-subtab tools") == "ok", "T8 back to the fixture")
check(until(lambda: tools()["state"] == "ready"), "T8 cached tools are shown at once")
check(debug("mcp-tools-refresh") == "ok" and until(lambda: tools()["state"] == "ready" and len(tools()["rows"]) == 1), "T8 Refresh asks the server and the list stays")


# --- T9 the same four scenes at 900 x 900 ----------------------------------------------------------------------------------------------------------
def scenes(size):
    """Alias + ask on, a waiting call, the editor and the Test sheet, in both themes."""
    global count
    rpc("gateway.tool_policy_save", {"name": "loc", "tool": "inspect_fixture", "policy": {"alias": "look", "description": "Look at the fixture", "enabled": True, "ask": True, "defaults": {"action": "inspect", "delayMs": 7}}})
    debug("mcp-select muya:loc"); debug("mcp-subtab tools")
    until(lambda: row0()["alias"] == "look")
    ok = both("list", size)
    thread, box = background("loc.look")
    until(lambda: len(calls()) == 1)
    ok = both("pending-call", size) and ok
    debug("mcp-call-press deny 0")
    thread.join(30)
    open_editor()
    ok = both("editor", size) and ok
    debug("mcp-tool-editor-scroll end")
    ok = both("editor-lower", size) and ok
    debug("mcp-tool-editor-close")
    until(lambda: not tools()["editor"])
    debug('mcp-tool-test inspect_fixture {"delayMs": 0}')
    until(lambda: tools()["test"])
    ok = both("test", size) and ok
    debug("mcp-tool-test-close")
    until(lambda: not tools()["test"])
    rpc("gateway.tool_policy_reset", {"name": "loc", "tool": "inspect_fixture"})
    return ok


debug("window 900 900")
time.sleep(0.8)
debug("mcp-key escape")
check(scenes("900x900"), "T9 Tools list, editor, Test sheet and pending call screenshots at 900x900")
inspector_900 = inspector()
check(inspector_900["overlay"], "T9 at 900 the Tools detail is a full-width overlay with Back")
check(debug("mcp-key escape").startswith("ok handled=true") and state()["selection"] == "muya:loc", "T9 Back keeps the selection")
debug("window 1440 900")

# --- T10 search inside a gateway and the rules of its inner tools (docs/prd-agent-reach.md 5.2) ----------------------------------------


def server(name):
    return next(s for s in rpc("gateway.servers")["servers"] if s["definition"]["name"] == name)


def inner():
    return jdebug("mcp-inner")


def saved_inner():
    return rpc("gateway.tool_policies", {"name": "nested-fixture"})["inner"]


check(until(lambda: server("nested-fixture")["nested"]) and server("nested-fixture")["searchInside"] is False, "T10 the pair is recognised and the switch is off")
debug("window 1440 900")
debug("mcp-open")
check(until(lambda: any(r["key"] == "muya:nested-fixture" for r in jdebug("mcp-rows"))), "T10 the nested server is listed")
check(debug("mcp-select muya:loc") == "ok" and debug("mcp-subtab overview") == "ok" and jdebug("mcp-search-inside")["offered"] is False, "T10 no switch without a pair")
check(debug("mcp-select muya:nested-fixture") == "ok" and debug("mcp-subtab overview") == "ok"
      and until(lambda: jdebug("mcp-search-inside") == {"offered": True, "on": False}), "T10 a recognised pair offers the switch, off")
check(both("search-inside-off", "1440x900"), "T10 switch screenshots")
debug("mcp-subtab tools")
check(until(lambda: tools()["state"] == "ready") and inner()["visible"] is False, "T10 no inner rules while the switch is off")
debug("mcp-subtab overview")
check(debug("mcp-search-inside on") == "ok" and until(lambda: server("nested-fixture")["searchInside"] and jdebug("mcp-search-inside")["on"]), "T10 the switch turns it on")
debug("mcp-subtab tools")
check(until(lambda: inner()["visible"] and inner()["rules"] == []), "T10 Tools behind this gateway, without rules")
check(debug("mcp-inner add bad!id Off") == "ok" and inner()["error"] != "" and saved_inner() == [], "T10 a bad id is explained and not saved: " + inner()["error"])
check(debug("mcp-inner add docs/read Off") == "ok" and until(lambda: saved_inner() == [{"id": "docs/read", "mode": "off"}]), "T10 a rule is added")
check(until(lambda: inner()["rules"] == [{"id": "docs/read", "mode": "Off"}] and inner()["field"] == "" and inner()["error"] == ""), "T10 it is listed and the field is free: " + json.dumps(inner()))
check(debug("mcp-inner set docs/read Ask every time") == "ok" and until(lambda: saved_inner() == [{"id": "docs/read", "mode": "ask"}]), "T10 the rule is changed")
check(both("inner-rules", "1440x900"), "T10 inner rule screenshots")
debug("window 760 900")
time.sleep(0.8)
check(both("inner-rules", "760x900"), "T10 inner rule screenshots at 760 points")
debug("window 1440 900")
check(until(lambda: debug("mcp-inner remove docs/read") == "ok") and until(lambda: saved_inner() == []), "T10 the rule is removed")
debug("mcp-subtab overview")
check(debug("mcp-search-inside off") == "ok" and until(lambda: server("nested-fixture")["searchInside"] is False), "T10 the switch turns it off")
debug("mcp-subtab tools")
check(until(lambda: inner()["visible"] is False), "T10 the part is gone again")

print(f"verify-mcp-tools.py: {fails} failure(s)", flush=True)
sys.exit(1 if fails else 0)
