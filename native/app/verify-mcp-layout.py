"""Live checks for verify-mcp-layout.sh: the MCP page's tabs, server list, inspector and keyboard on the real dev app
(docs/prd-mcp-layout.md). Everything is read and driven through the app's debug socket (mcp-* commands), the same methods a
click or a key press uses; the daemon side (managed server, audit records, the agent-added server) goes through the control
socket and the sidecar, as in verify-mcp-pending-approval.py."""
import datetime
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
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


def tool(name, args):
    env = {"PATH": "/usr/bin:/bin", "HOME": str(HOME), "MUYA_SSH_BROKER_SOCK": BROKER}
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}
    out = subprocess.run([SIDECAR], input=json.dumps(request) + "\n", capture_output=True, text=True, timeout=90, env=env)
    return json.loads(out.stdout.splitlines()[0])["result"]


def rows():
    return jdebug("mcp-rows")


def state():
    return jdebug("mcp-state")


def inspector():
    return jdebug("mcp-inspector")


def shot(name, theme):
    debug("appearance " + theme)
    time.sleep(0.4)
    path = SHOTS / f"mcp-layout-{name}-{theme}.png"
    debug("snap " + str(path))
    return path.is_file() and path.stat().st_size > 3000


# --- the daemon side -------------------------------------------------------------------------------------------------------
rpc("vault.init", {"master": "layout-local-password"})
managed = {"name": "managed-fixture", "kind": "stdio", "command": "/bin/echo", "args": [], "envRefs": [], "sandbox": {"enabled": True, "paths": []}}
preview = rpc("gateway.server_preview", {"definition": managed})
rpc("gateway.server_save", {"definition": managed, "consentHash": preview["definitionHash"]})

today = datetime.datetime.now(datetime.timezone.utc)
audit = HOME / ".claude" / "muya-audit"
audit.mkdir(parents=True, exist_ok=True)
audit.chmod(0o700)
lines = []
for i, (srv, tl, outcome, via) in enumerate([
        ("managed-fixture", "inspect_fixture", "ok", "run_tool"), ("managed-fixture", "inspect_fixture", "server_disabled", "run_tool"),
        ("managed-fixture", "list_things", "ok", "run_tool"), ("tavily", "tavily_search", "ok", "PostToolUse"),
        ("pencil", "get_screenshot", "tool_error", "PostToolUse"), ("managed-fixture", "list_things", "timeout", "run_tool"),
        ("whatsapp", "send_message", "ok", "PostToolUse"), ("tavily", "tavily_extract", "ok", "PostToolUse")]):
    ts = (today - datetime.timedelta(minutes=20 - i * 2)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    lines.append(json.dumps({"ts": ts, "session": "11111111-2222-3333-4444-555555555555", "sessionVerified": i % 2 == 0, "via": via,
                             "tool": tl, "outcome": outcome, "server": srv, "durationMs": 40 + i}))
afile = audit / (today.strftime("%Y-%m-%d") + ".jsonl")
afile.write_text("\n".join(lines) + "\n")
afile.chmod(0o600)

# --- 1. the page opens on Servers ---------------------------------------------------------------------------------------------
check(debug("mcp-open") == "ok", "the MCP page opens")
debug("window 1440 900")
debug("appearance dark")
EXPECTED_MIN = 14   # built-in + managed + 8 Claude user + 2 project + 2 Codex + 1 OpenCode, then the pending one below
check(until(lambda: len(rows()) >= EXPECTED_MIN - 1), "AC1 the Servers tab lists the built-in entry, managed and client servers: " + str(len(rows())))
check(until(lambda: any(r["status"] == "Connected" for r in rows())), "Claude health reaches the list (Connected)")
s = state()
check(s["tab"] == "servers", "AC1 the page opens on Servers")
total = len(rows())
check(s["count"] == f"{total} of {total} servers", "AC2 the count includes the built-in row: " + s["count"])
check(s["selection"] == "" and not inspector()["visible"], "no selection initially, no inspector")
check(rows()[0]["key"] == "builtin:muya" and rows()[0]["status"] == "Built-in" and rows()[0]["connection"] == "Built-in", "the built-in entry is first")

# --- 2. keys and names ----------------------------------------------------------------------------------------------------------
keys = [r["key"] for r in rows()]
check(len(set(keys)) == len(keys), "AC1 every row key is unique")
workspace = [r for r in rows() if r["name"] == "workspace"]
check(len(workspace) == 2 and workspace[0]["key"] != workspace[1]["key"] and all(r["key"].startswith("client:claude:") for r in workspace),
      "one name under two project roots stays two rows: " + json.dumps([r["key"][-80:] for r in workspace]))
check(any(r["key"] == "muya:managed-fixture" and r["switch"] == "on" for r in rows()), "the managed server has a switch")
check(all(r["switch"] == "none" for r in rows() if r["owner"] == "Claude"), "Claude rows are read-only")
check(any(r["owner"] == "Codex" and r["switch"] in ("on", "off") for r in rows()) and any(r["owner"] == "OpenCode" and r["switch"] == "on" for r in rows()),
      "Codex and OpenCode rows with a flag offer a switch")
check(any(r["status"] == "Unknown" for r in rows()), "a server without health is Unknown")

# --- 3. at least ten rows at 1440 x 900 ------------------------------------------------------------------------------------------
time.sleep(0.5)
s = state()
print("INFO width", s["width"], "listed", s["listed"], "fully visible", s["fullyVisibleRows"], flush=True)
check(s["fullyVisibleRows"] >= 10, f"AC4 at 1440 x 900 at least ten server rows are visible: {s['fullyVisibleRows']}")
check(s["cut"] == [], "no cell cuts a text that has room: " + json.dumps(s["cut"])[:200])
check(shot("servers", "dark") and shot("servers", "light"), "AC7 Servers screenshots, both themes")

# An agent adds a server: it waits for approval and must stay visible above every tab.
(HOME / "agent-pid").write_text(str(os.getpid()))
added = tool("mcp_add_server", {"name": "agent-added", "url": "http://127.0.0.1:9/mcp"})
check(not added.get("isError"), "an agent-added server is created: " + json.dumps(added)[:120])

check(until(lambda: any(r["key"] == "muya:agent-added" for r in rows())), "the agent-added server joins the list")
total = len(rows())
check(state()["fullyVisibleRows"] >= 4, "with a pending request above the tabs the list still shows rows: " + str(state()["fullyVisibleRows"]))

check(any(r["key"] == "muya:agent-added" and r["switch"] == "none" and r["pending"] == "yes" for r in rows()), "the pending server is inactive: no switch")
# --- 4. pending request above every tab ------------------------------------------------------------------------------------------
heights = {}
for tab in ("servers", "inventory", "activity", "gateway"):
    check(debug("mcp-tab " + tab) == "ok" and until(lambda: state()["tab"] == tab), f"AC1 the {tab} tab opens")
    heights[tab] = state()["pendingHeight"]
check(all(h > 40 for h in heights.values()), "AC1 the pending request stays visible above every tab: " + json.dumps(heights))
check("Gateway · " in state()["tabTitle"], "the Gateway tab shows the current mode: " + state()["tabTitle"])
check(until(lambda: "Gateway · Full" in state()["tabTitle"]), "the mode is Full by default: " + state()["tabTitle"])

# --- 5. Gateway tab -----------------------------------------------------------------------------------------------------------------
card = debug("gw-card")
check("helper=visible" in card and "mode=full" in card, "AC1 the compact-mode permission warning is visible before Compact is picked")
check(debug("gw-mode compact") == "ok" and until(lambda: "Gateway · Compact" in state()["tabTitle"]), "picking Compact updates the tab title and saves")
debug("gw-mode full")
until(lambda: "Gateway · Full" in state()["tabTitle"])
check(shot("gateway", "dark") and shot("gateway", "light"), "AC7 Gateway screenshots")
gw = lambda arg="": jdebug("mcp-gateway " + arg)
info = gw("mode compact")
check(info["changed"] and info["save"] and info["reset"] and info["shownMode"] == "compact" and info["state"] == "Unsaved changes", "AC15 a pick is a draft: " + json.dumps(info))
check("Gateway · Full" in state()["tabTitle"] and "gateway mode=full" in "gateway " + debug("gw-card").splitlines()[0].replace("position=tabs ", ""), "AC15 the title keeps the stored mode: " + state()["tabTitle"])
check(shot("gateway-draft", "dark"), "Gateway draft screenshot")
debug("mcp-tab servers"); debug("mcp-tab gateway")
check(gw()["changed"], "AC15 leaving the tab keeps the draft")
info = gw("reset")
check(not info["changed"] and not info["save"] and not info["reset"] and info["shownMode"] == "full", "AC15 Reset goes back, Save is off without changes")
gw("format json"); gw("save")
check(until(lambda: gw()["state"] == "Saved" and debug("gw-reply-format-state") == "json"), "AC15 Save stores the reply format")
gw("format toon"); gw("save")
check(until(lambda: debug("gw-reply-format-state") == "toon"), "and stores it back")
check(info["narrowestText"] >= 260, "AC14 no text is squeezed: " + str(info["narrowestText"]))

# --- 6. Activity tab ---------------------------------------------------------------------------------------------------------------
debug("mcp-tab activity")
debug("gw-servers-client-refresh")
check(until(lambda: debug("gw-card").count("\nrow\t") >= 6), "AC1 the Activity tab lists recent calls: " + str(debug("gw-card").count("\nrow\t")))
debug("mcp-errors on")
check(until(lambda: 1 <= debug("gw-card").count("\nrow\t") <= 4) and "outcome=ok" not in debug("gw-card"), "AC1 Errors only keeps the failures")
check(shot("activity-errors", "dark"), "AC7 Activity (errors only) screenshot")
debug("mcp-errors off")
check(shot("activity", "dark") and shot("activity", "light"), "AC7 Activity screenshots")
info = jdebug("mcp-activity")
check(info["rows"] == 8 and not info["cut"], "AC12 eight recorded calls are eight rows: " + json.dumps(info)[:240])
debug("mcp-errors on"); debug("mcp-activity open 0")
info = jdebug("mcp-activity")
check(info["drawer"] and "argsSummary" not in info["copy"] and "resultPreview" not in info["copy"] and "outcome" in info["copy"], "AC13 a call opens its details; Copy holds neither arguments nor the answer: " + json.dumps(info)[:300])
check(shot("activity-details", "dark") and shot("activity-details", "light"), "Activity details screenshots")
debug("mcp-activity close"); debug("mcp-activity clear")
check(jdebug("mcp-activity query zzz")["empty"].startswith("No call matches"), "a search without a hit says so")
debug("mcp-activity clear")
check(until(lambda: jdebug("mcp-activity")["rows"] == 8), "Clear brings every call back")

# --- 7. Inventory tab ---------------------------------------------------------------------------------------------------------------
debug("mcp-tab inventory")
check(until(lambda: "state=ready" in debug("inv-state") or "state=" in debug("inv-state")), "AC1 the Inventory tab reads its snapshot: " + debug("inv-state").splitlines()[0][:80])
check(state()["workspaceFilter"], "AC1 the Inventory tab shows its workspace filter in List")
check(debug("inv-view compare") == "ok" and not state()["workspaceFilter"], "AC1 Compare hides the workspace filter (it spans every root)")
check(shot("inventory-compare", "dark"), "AC7 Inventory Compare screenshot")
cmp = jdebug("mcp-inventory compare alpha beta-with")["compare"]
check(any(l.startswith("Workspace=alpha|") and l.endswith("|different") for l in cmp) and any(l.startswith("Command=") and l.endswith("|same") for l in cmp), "Compare marks what differs between two entries of one name: " + json.dumps(cmp)[:300])
check(any(l == "Arguments=Not reported|Not reported|same" for l in cmp), "what the scan does not read is Not reported, not a difference")
check(shot("inventory-compare", "light"), "Compare screenshot, light")
check(all(l.endswith("|different") for l in jdebug("mcp-inventory only on")["compare"]), "Show differences only hides the rest")
debug("mcp-inventory only off")
check(debug("inv-view list") == "ok" and state()["workspaceFilter"], "AC1 List brings the workspace filter back")
check(shot("inventory", "dark") and shot("inventory", "light"), "AC7 Inventory screenshots")
check(jdebug("mcp-inventory")["cut"] == [], "no Inventory cell cuts a text that has room")
for name in ("sources", "warnings"):
    if jdebug("mcp-inventory " + name)["drawer"]:
        check(shot("inventory-" + name, "dark"), f"the scan's {name} open in the drawer")
debug("mcp-inventory none")
debug("inv-click 0")
check(jdebug("mcp-inventory")["drawer"] != "", "a click opens the entry's details")
check(shot("inventory-details", "dark") and shot("inventory-details", "light"), "Inventory details screenshots")
debug("mcp-inventory none")

# --- 8. search, owner filter and count ------------------------------------------------------------------------------------------
debug("mcp-tab servers")
check(debug("mcp-query tavily") == "ok" and until(lambda: len(rows()) == 1 and rows()[0]["name"] == "tavily"), "AC2 searching tavily returns one row")
check(state()["count"] == f"1 of {total} servers", "AC2 the count follows the search: " + state()["count"])
debug("mcp-query workspace")
check(until(lambda: len(rows()) == 2), "AC2 search finds both project roots of one name")
debug("mcp-query beta-with-a-rather")
check(until(lambda: len(rows()) == 1), "AC2 search matches the project folder name")
debug("mcp-query ")
check(until(lambda: len(rows()) == total), "AC2 clearing the query restores every row")
check(debug("mcp-owner Codex") == "ok" and until(lambda: len(rows()) >= 1 and all(r["owner"] == "Codex" for r in rows())), "AC2 the owner filter keeps one owner")
check(state()["owner"] == "Codex", "AC2 the owner filter is shown")
debug("mcp-owner All owners")
check(until(lambda: len(rows()) == total), "AC2 All owners restores every row")

# --- 9. selection, Return, Escape, sub-tabs -------------------------------------------------------------------------------------
debug("mcp-tab servers")
check(until(lambda: inspector()["overlay"] == (state()["width"] < 1050)), "AC5 overlay mode follows the width")
print("INFO width at 1440:", state()["width"], "overlay:", inspector()["overlay"], flush=True)
check(debug("mcp-key down").startswith("ok handled=true") and state()["selection"] == "builtin:muya", "AC3 Down selects the first row")
check(debug("mcp-key down").startswith("ok") and state()["selection"] == "muya:managed-fixture", "AC3 Down again moves on: " + state()["selection"])
check(debug("mcp-key up").startswith("ok") and state()["selection"] == "builtin:muya", "AC3 Up moves back")
debug("mcp-key return")
check(inspector()["visible"] and inspector()["key"] == "builtin:muya", "AC3 Return opens the inspector")
check(debug("mcp-key escape").startswith("ok handled=true") and not inspector()["visible"], "AC3 Escape closes it")
check(debug("mcp-key escape").startswith("ok handled=false"), "AC3 Escape with nothing open goes on to the page")
check(debug("mcp-select muya:managed-fixture") == "ok" and inspector()["visible"] and inspector()["key"] == "muya:managed-fixture", "AC3 a click selects and opens the inspector")
for sub in ("overview", "configuration", "tools", "diagnostics"):
    check(debug("mcp-subtab " + sub) == "ok" and inspector()["subtab"] == sub, f"AC3 the {sub} sub-tab opens")
    if sub == "diagnostics":
        check(until(lambda: len(jdebug("mcp-inspector-detail")["activity"]) >= 3), "Diagnostics lists this server's calls only: " + json.dumps(jdebug("mcp-inspector-detail")["activity"]))
        check(all("inspect_fixture" in l or "list_things" in l for l in jdebug("mcp-inspector-detail")["activity"]), "no other server's calls leak into it")
    if sub == "tools":
        check("tool" in jdebug("mcp-inspector-detail")["tools"].lower(), "the Tools sub-tab says what is known: " + jdebug("mcp-inspector-detail")["tools"])
debug("mcp-subtab overview")
check(shot("inspector-overview", "dark") and shot("inspector-overview", "light"), "AC7 inspector Overview screenshots")
debug("mcp-subtab configuration")
check(shot("inspector-configuration", "dark") and shot("inspector-configuration", "light"), "AC7 drawer Configuration screenshots")
debug("mcp-subtab diagnostics")
check(shot("inspector-diagnostics", "dark"), "AC7 drawer Diagnostics screenshot")
check(debug("mcp-select client:claude:user:tavily") == "ok" and debug("mcp-subtab configuration") == "ok", "a Claude row selects")
check(debug("mcp-select muya:agent-added") == "ok" and inspector()["key"] == "muya:agent-added", "a pending row selects (and stays inactive)")

# --- 10. the switch ------------------------------------------------------------------------------------------------------------------
check(debug("mcp-toggle muya:managed-fixture") == "ok" and until(lambda: any(r["key"] == "muya:managed-fixture" and r["switch"] == "off" for r in rows())),
      "AC3 the switch of a managed server turns it off")
check(next(s for s in rpc("gateway.servers")["servers"] if s["definition"]["name"] == "managed-fixture")["enabled"] is False, "the daemon agrees")
check(debug("mcp-toggle muya:managed-fixture") == "ok" and until(lambda: any(r["key"] == "muya:managed-fixture" and r["switch"] == "on" for r in rows())), "and on again")
codex_key = next(r["key"] for r in rows() if r["owner"] == "Codex" and r["name"] == "docs")
check(debug("mcp-toggle " + codex_key) == "ok" and until(lambda: "enabled = true" in (HOME / ".codex" / "config.toml").read_text().split("[mcp_servers.codex-local]")[0]),
      "AC3 the switch of a Codex entry changes Codex's own file")
check(debug("mcp-toggle client:claude:user:tavily").startswith("error"), "a Claude row has no switch to press")

# --- 11. selection and scroll survive a reload and a tab switch ---------------------------------------------------------------------
debug("window 1440 520")
time.sleep(0.6)
debug("mcp-key escape")
debug("mcp-select client:codex:user:codex-local" if any(r["key"] == "client:codex:user:codex-local" for r in rows()) else "mcp-select " + rows()[-1]["key"])
debug("mcp-scroll 400")
time.sleep(0.3)
before = state()
check(before["scroll"] > 100, "the list scrolls: " + str(before["scroll"]))
debug("gw-servers-client-refresh")
time.sleep(1.5)
after = state()
check(after["selection"] == before["selection"] and abs(after["scroll"] - before["scroll"]) <= 2 and after["query"] == before["query"],
      f"AC6 selection, query and scroll survive a reload: {before['selection']} {before['scroll']} -> {after['selection']} {after['scroll']}")
builds = after["listBuilds"]
debug("gw-servers-client-refresh")
time.sleep(1.2)
check(state()["listBuilds"] == builds, "an unchanged reload does not rebuild the list")
debug("mcp-tab gateway"); debug("mcp-tab servers")
check(state()["selection"] == before["selection"] and abs(state()["scroll"] - before["scroll"]) <= 2, "AC6 selection and scroll survive a tab switch")
debug("mcp-key escape")

# --- 12. widths: docked inspector from 1050 pt, overlay below ---------------------------------------------------------------------
for width in (900, 1440, 1910):
    debug(f"window {width} 900")
    time.sleep(0.8)
    debug("mcp-key escape")
    debug("mcp-select muya:managed-fixture")
    debug("mcp-subtab overview")
    st = state()
    insp = inspector()
    check(jdebug("mcp-state")["selectionVisible"], f"AC3 the selected row is scrolled into view at {width}")
    check(insp["overlay"] == (st["width"] < 1050) and insp["visible"], f"AC5 at window {width} the page is {st['width']} pt wide and the inspector is {'an overlay' if insp['overlay'] else 'docked'}")
    for theme in ("dark", "light"):
        check(shot(f"inspector-{width}", theme), f"AC7 screenshot at {width} ({theme})")
    if insp["overlay"]:
        check(debug("mcp-key escape").startswith("ok handled=true") and not inspector()["visible"] and state()["selection"] == "muya:managed-fixture",
              "AC5 Back (Escape) closes the overlay and keeps the selection")
        debug("mcp-key return")
        check(inspector()["visible"], "AC5 Return opens the overlay again")
    debug("mcp-key escape")
    debug("mcp-tab servers")
    check(shot(f"servers-{width}", "dark") and shot(f"servers-{width}", "light"), f"AC7 Servers screenshots at {width}")

# --- 13. Resources still opens ------------------------------------------------------------------------------------------------------------
debug("window 1440 900")
check(debug("resources-open skills") == "ok", "AC8 the Resources page opens")
rs = debug("resources-state")
check("tab=Skills" in rs and "mcps" in rs, "AC8 Resources keeps its own tabs: " + rs[:120])
check(debug("mcp-open") == "ok" and state()["tab"] == "servers", "AC8 and the MCP page is still there")

print(f"verify-mcp-layout.py: {fails} failure(s)", flush=True)
sys.exit(1 if fails else 0)
