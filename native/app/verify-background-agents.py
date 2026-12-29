"""Checks of verify-background-agents.sh: the Agents page and the Control page's bar, through the app's debug socket."""
import glob
import json
import os
import socket
import struct
import sys
import time

HOME, APP, SHOTS = sys.argv[1:]
fails = 0


def check(good, label, seen=""):
    global fails
    print(("PASS " if good else f"FAIL [{seen}] ") + label, flush=True)
    fails += not good


def dbg(command):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(15)
        s.connect(APP)
        s.sendall((command + "\n").encode())
        s.shutdown(socket.SHUT_WR)
        return s.makefile("r").read().strip()


def state():
    return json.loads(dbg("bg-state"))


def card(name):
    return next((c for c in state()["cards"] if c["name"] == name), {})


def runs():
    return state()["runs"]


def bar():
    return json.loads(dbg("bg-bar"))


def until(f, secs=10):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if f():
            return True
        time.sleep(0.1)
    return False


def shots(name):
    for look in ("dark", "light"):
        dbg("appearance " + look)
        time.sleep(0.6)
        print("shot", dbg(f"snap {SHOTS}/background-{name}-{look}.png"))


def start(name, task, folder=HOME + "/project", engine="claude"):
    dbg("bg-form open")
    dbg("bg-form engine " + engine)
    for k, v in (("name", name), ("task", task), ("folder", folder)):
        dbg(f"bg-form {k} {v}")
    return dbg("bg-form start")


check(until(lambda: "connected" in dbg("status").lower() or dbg("rail Agents").startswith("ok")), "the app is up")
check(dbg("rail Agents") == "ok Agents" and "pages=agents" in dbg("screens"), "the rail opens the Agents page", dbg("screens"))
check(until(lambda: state()["claude"].startswith("Signed in|Uses your Claude Max plan")), "Claude: signed in, with the plan", state()["claude"])
check(state()["message"] == "" and state()["cards"] == [], "no agents at first", state())
check(state()["claudeUsage"] == "", "no usage line before a Claude session has reported", state()["claudeUsage"])
report = {"rate_limits": {"five_hour": {"used_percentage": 40.2, "resets_at": int(time.time()) + 3000}, "seven_day": {"used_percentage": 10, "resets_at": int(time.time()) + 300000}}}
dbg("new " + HOME + "/project")   # the first terminal sets up the folder Claude's status line reports into
until(lambda: glob.glob(os.path.dirname(APP) + "/muya-status-*"))
for d in glob.glob(os.path.dirname(APP) + "/muya-status-*"):
    with open(d + "/pty-99.json", "w") as f:
        json.dump(report, f)
dbg("rail Control"); dbg("rail Agents")
check(until(lambda: state()["claudeUsage"].startswith("5-hour limit 40% used, resets ") and "Weekly limit 10% used" in state()["claudeUsage"]), "what is left of the Claude plan", state()["claudeUsage"])
rows = [r.rsplit(" ", 2) for r in dbg("bg-rail").splitlines()]
main_items = ["Control", "Files", "Sessions", "Agents", "Kanban", "Resources", "SSH", "Schedules", "MCP", "Settings"]
check([r[0] for r in rows if r[0] != "Labs"] == main_items and all(int(a[2]) <= int(b[1]) for a, b in zip(rows, rows[1:])), "the rail's items and Settings do not overlap", rows)
shots("empty")

start("", "x")
check(dbg("bg-form error") == "Give the agent a name.", "the form asks for a name")
dbg("bg-form name Lost"); dbg("bg-form folder /no/such/folder"); dbg("bg-form start")
check(until(lambda: dbg("bg-form error") == "That folder does not exist."), "the daemon's reason stays in the form", dbg("bg-form error"))
shots("form")
dbg("bg-form cancel")

start("Tester", "TASK-ASK")
check(until(lambda: card("Tester").get("state") == "Needs permission" and not state()["form"]), "a started agent asks, the form is gone", card("Tester"))
check(card("Tester")["asks"] == [{"tool": "Bash", "detail": "npm test -- --run"}], "the card shows the whole command", card("Tester"))
check(set(card("Tester")["buttons"]) - {"send"} == {"stop", "close"}, "Stop and Close, no Remove", card("Tester"))
check(bar()["hidden"], "the Control bar stays away from other pages", bar())
start("Worker", "TASK-WORK")
check(until(lambda: card("Worker").get("state") == "Working"), "a second agent works", card("Worker"))
start("Signin", "TASK-OUT")
check(until(lambda: card("Signin").get("state") == "Not signed in") and "not signed in" in card("Signin")["problem"], "a missing sign-in is named", card("Signin"))
check([r["name"] for r in runs()["rows"]] == ["Tester", "Signin", "Worker"] and runs()["running"] == 3 and runs()["calls"], "the waiting agent is on top, and the tab calls for it", runs())
opened = lambda: [c["name"] for c in state()["cards"] if c["open"]]
check(opened() == ["Signin"], "the agent the user started last is open", opened())
dbg("bg-runs find haiku nothing"); check(runs()["rows"] == [] and runs()["empty"] == "No run matches" and not runs()["detailsHidden"] and opened() == ["Signin"], "a search without a match says so, beside the open details", runs())
shots("no-match")
dbg("bg-runs find task-work"); check([r["name"] for r in runs()["rows"]] == ["Worker"], "the search finds a run by its task", runs())
dbg("bg-runs find")
dbg("rail Control"); dbg("rail Agents")
check(until(lambda: opened() == ["Tester"]), "when the page opens, the details of the agent that asks are open", opened())
check(state()["summary"].lower().endswith("1 working · 1 needs permission · 1 not signed in"), "the header does not call a signed-out agent ready", state()["summary"])
dbg("bg-type Worker half a mess")
shots("agents")

dbg("rail Control")
check(until(lambda: not bar()["hidden"]) and bar()["rows"] == [{"agent": "Tester", "tool": "Bash", "buttons": ["allow", "deny", "review"]}] and bar()["height"] > 30, "Control shows the question", bar())
shots("control")
check(dbg("bg-bar-press allow") == "ok" and until(lambda: bar()["hidden"]), "Allow on Control, and the bar leaves", bar())
dbg("rail Agents")
check(until(lambda: card("Tester").get("state") == "Ready" and card("Tester")["body"].startswith("All 12 tests passed")), "the answer reached the agent", card("Tester"))
check(card("Tester")["facts"]["Started by"] == "You" and card("Tester")["usage"] == "12.9K: 12.5K read (10.0K from cache), 420 written", "the details say who started it and what it used", card("Tester"))
check(card("Tester")["task"] == "TASK-ASK", "and the task", card("Tester")["task"])
check(card("Worker")["draft"] == "half a mess", "a message being typed survives changes", card("Worker"))

dbg("bg-type Tester TASK-LONG-ASK")
check(dbg("bg-press Tester send") == "ok" and until(lambda: card("Tester").get("asks")) and card("Tester")["draft"] == "", "a message to a ready agent starts a turn", card("Tester"))
dbg("rail Control")
check(until(lambda: bar()["rows"]) and bar()["rows"][0]["buttons"] == ["deny", "review"], "a long request has no Allow in the bar", bar())
dbg("bg-bar-press review")
check("pages=agents" in dbg("screens"), "Review opens the Agents page", dbg("screens"))
check([c["name"] for c in state()["cards"] if c["open"]] == ["Tester"], "at the request that was to be reviewed", [(c["name"], c["open"]) for c in state()["cards"]])
check(dbg("bg-press Tester deny") == "ok" and until(lambda: card("Tester")["body"].startswith("I was not allowed")), "Deny on the page", card("Tester"))

check(dbg("bg-press Worker stop") == "ok" and until(lambda: card("Worker")["state"] == "Ready"), "Stop ends the turn, the agent stays", card("Worker"))
check("stop" not in card("Worker")["buttons"], "no Stop without a turn", card("Worker"))
check(dbg("bg-press Worker close") == "ok" and until(lambda: card("Worker")["state"] == "Closed" and set(card("Worker")["buttons"]) - {"send"} == {"remove", "again"}), "Close, then Remove and Run again", card("Worker"))
check("Worker" not in [r["name"] for r in runs()["rows"]] or runs()["tab"] == "history", "a closed agent leaves Running", runs())
dbg("bg-runs tab history"); check([r["name"] for r in runs()["rows"]] == ["Worker"], "and is in History", runs())
check(dbg("bg-press Worker again") == "ok" and dbg("bg-form see-task") == "TASK-WORK" and dbg("bg-form see").split("|")[1] == "Worker", "Run again fills in the form, nothing starts yet", dbg("bg-form see"))
dbg("bg-form cancel")
dbg("bg-type Worker go on")
check(dbg("bg-press Worker send") == "ok" and until(lambda: card("Worker")["body"] == "resumed=yes"), "a message reopens it with its conversation", card("Worker"))
dbg("bg-press Worker close")
check(until(lambda: "remove" in card("Worker").get("buttons", [])) and dbg("bg-press Worker remove") == "ok" and until(lambda: not card("Worker")), "Remove takes it off the list", card("Worker"))

def pi():
    return state()["pi"].split("|")


def there(name):
    return os.path.exists(HOME + "/" + name)


def touch(name):
    open(HOME + "/" + name, "w").close()


def look_again():
    dbg("rail Control"); dbg("rail Agents"); dbg("cfg-view config")


# A Node.js in one of these is found whatever this script takes away.
OTHER_NODE = any(os.path.exists(d + "/node") for d in ("/opt/homebrew/bin", "/usr/local/bin")) or glob.glob("/opt/homebrew/opt/node@*/bin/node") or glob.glob("/usr/local/n/versions/node/*")


def without_node(steps):
    if OTHER_NODE:
        print("SKIP this Mac has a Node.js for all users: the row without one is not shown")
        return
    os.rename(HOME + "/bin/node", HOME + "/node-away")
    look_again()
    steps()
    os.rename(HOME + "/node-away", HOME + "/bin/node")
    look_again()


dbg("cfg-view config")   # AC-36: the Connections rows moved under Configuration
check(pi()[0] == "Not installed" and state()["piButtons"] == ["install"] and "170 MB" in pi()[1], "Pi: not installed, says what Install does", state()["pi"])
check(state()["piWidth"] > 600, "Pi's text uses the width of the row", state()["piWidth"])
check(not there("npm-args") and not there("codex-asked"), "nothing is downloaded and Codex is not asked before Pi is used")
def no_node():
    check(until(lambda: "from nodejs.org" in pi()[1]) and state()["piButtons"] == ["install"] and pi()[2] == "", "without Node.js the row says that Install brings it, and offers it", state()["pi"])
    shots("pi-no-node")


without_node(no_node)
check(until(lambda: "nodejs.org" not in pi()[1]), "with Node.js nothing about it", state()["pi"])
start("Early", "x", engine="pi")
check(until(lambda: "not installed" in dbg("bg-form error")), "an agent on Pi needs Pi", dbg("bg-form error"))
dbg("bg-form cancel")
touch("npm-fails")
dbg("bg-pi install")
check(until(lambda: pi()[2] == "Pi could not be downloaded: npm error network is down") and state()["piButtons"] == ["install"], "a failed download says why and can be repeated", state()["pi"])
shots("pi-install")
os.remove(HOME + "/npm-fails")
check(dbg("bg-pi install") == "ok" and until(lambda: pi()[0] == "Installing") and state()["piButtons"] == ["cancel"], "Installing, with Cancel", state()["pi"])
check(until(lambda: pi()[0] == "Not signed in") and pi()[2] == "" and state()["piButtons"] == ["signIn"], "installed, now the sign-in", state()["pi"])
check(open(HOME + "/npm-args").read().startswith("ci --ignore-scripts"), "from the lock file, without install scripts", open(HOME + "/npm-args").read())
check(dbg("bg-pi signIn") == "ok" and until(lambda: "openLink" in state()["piButtons"]) and pi()[0] == "Signing in", "the browser sign-in runs, with a way to open the page again", state()["pi"])
check(until(lambda: there("opened")) and open(HOME + "/opened").read().strip() == "https://auth.example.com/authorize?x=1", "Pi opened its page")
shots("pi-signin")
check(dbg("bg-pi cancel") == "ok" and until(lambda: pi()[0] == "Not signed in") and pi()[2] == "", "Cancel ends the sign-in without an error", state()["pi"])
dbg("bg-pi signIn"); until(lambda: pi()[0] == "Signing in")
touch("browser-done")
check(until(lambda: pi()[0] == "Signed in") and state()["piButtons"] == ["signOut"], "signed in", state()["pi"])
check(until(lambda: state()["piUsage"].startswith("5-hour limit 97% used")) and state()["piUsage"].endswith("as Codex reports it"), "what is left of the ChatGPT plan", state()["piUsage"])
def node_gone():
    check(until(lambda: pi()[0] == "Node.js is missing") and state()["piButtons"] == ["installNode"], "an installed Pi whose Node.js disappeared offers a new one", state()["pi"])
    shots("pi-node-gone")


without_node(node_gone)
check(until(lambda: pi()[0] == "Signed in"), "signed in as before once there is one", state()["pi"])
dbg("cfg-view agents")
dbg("bg-form open")
check(dbg("bg-form low") == "", "no warning for a plan with room", dbg("bg-form low"))
dbg("bg-form engine pi")
check(dbg("bg-form low").startswith("This plan is almost used up"), "a warning before an agent starts on a used-up plan", dbg("bg-form low"))
check(until(lambda: dbg("bg-form pi-model x") == "Default OpenAI model,openai/gpt-one,openai/gpt-two"), "the form lists Pi's models", dbg("bg-form pi-model x"))
dbg("bg-form pi-model openai/gpt-two")
shots("pi-form")
for k, v in (("name", "Sums"), ("task", "PI-ASK"), ("folder", HOME + "/project")):
    dbg(f"bg-form {k} {v}")
dbg("bg-form start")
check(until(lambda: card("Sums").get("state") == "Needs permission") and card("Sums")["engine"] == "Pi · openai/gpt-two", "an agent on Pi asks", card("Sums"))
check(card("Sums")["asks"] == [{"tool": "edit", "detail": "total.txt\nReplace:\n41\nWith:\n42"}], "the change is shown in plain words", card("Sums"))
shots("pi-agent")
check(dbg("bg-press Sums allow") == "ok" and until(lambda: card("Sums")["body"] == "The total is 42 now."), "Allow reaches Pi", card("Sums"))
check("--no-approve" in open(HOME + "/pi-args").read() and "PI-ASK" not in open(HOME + "/pi-args").read(), "the task is not on the command line")
dbg("bg-press Sums close")
dbg("cfg-view config")
check(dbg("bg-pi signOut") == "ok" and until(lambda: pi()[0] == "Not signed in"), "sign out", state()["pi"])

dbg("settings-open"); dbg("settings-set autoApprove on"); dbg("settings-close"); dbg("rail Control")
before = int(dbg("autoallow-state").split("=")[1])
dbg("rail Agents"); start("Hands-off", "TASK-ASK"); dbg("rail Control")
check(until(lambda: bar()["rows"] and bar()["rows"][0]["agent"] == "Hands-off"), "auto-allow on: the question still shows on Control", bar())
check(until(lambda: bar()["hidden"] and int(dbg("autoallow-state").split("=")[1]) == before + 1), "and is allowed by itself, once", dbg("autoallow-state"))
dbg("rail Agents")
check(until(lambda: card("Hands-off").get("state") == "Ready" and card("Hands-off")["body"].startswith("All 12 tests passed")), "the agent went on", card("Hands-off"))
dbg("settings-open"); dbg("settings-set autoApprove off"); dbg("settings-close")

dbg("cfg-view agents")
# Ready-made agents. Pi is signed out here, so Recheck has to move to Claude.
def roles():
    return dbg("bg-roles").split("\n")


def see():
    return dbg("bg-form see").split("|")


args = lambda: open(HOME + "/claude-args").read()
dbg("rail Agents")
check(until(lambda: [r.split("|")[0] for r in roles()] == ["Planner", "Worker", "Verifier", "Recheck"]), "the four ready-made agents", roles())
check(roles()[3] == "Recheck|Pi, else Claude · opus  ·  Not used yet", "each says what it runs on and its use", roles())
check(dbg("bg-role Recheck start").startswith("error"), "they stand behind the switch, which shows the crews first")
dbg("bg-runs kind agents"); time.sleep(0.3)
shots("roles")
check(dbg("bg-role Recheck start") == "ok" and see()[:4] == ["Recheck", "Recheck", "Automatic,Claude,Pi", ""] and see()[4] == "fixed", "Start fills the form; a reading role has no permission choice", see())
shots("role-form")
dbg("bg-form role None")
check(see() == ["None", "", "Claude,Pi", "claude", "Bypass permissions,Ask before each change"], "without a role the form is as before", see())
dbg("bg-form role Recheck"); dbg("bg-form task look"); dbg("bg-form folder " + HOME + "/project"); dbg("bg-form start")
check(until(lambda: card("Recheck").get("state") == "Ready") and card("Recheck")["engine"] == "Recheck · Claude · opus", "it runs on the engine that is ready", card("Recheck"))
check(card("Recheck")["hint"] == "Pi is not ready, so Claude does this.", "and says why", card("Recheck"))
check("Your role is Recheck" in args() and "denyWrite" in args() and "Edit,Write" not in args(), "with its instructions, a closed folder and no editing tools", args())
check(until(lambda: "Used 1 time" in roles()[3]), "its use is counted", roles())
check(dbg("bg-role Worker edit") == "ok", "Edit opens")
shots("role-edit")
dbg("bg-role - claude --bad"); dbg("bg-role - save")
check(until(lambda: dbg("bg-role - error") == "That is not a model name."), "a wrong model stays in the window", dbg("bg-role - error"))
dbg("bg-role - engine 1"); dbg("bg-role - claude haiku"); dbg("bg-role - text Only_my_words"); dbg("bg-role - save")
check(until(lambda: roles()[1] == "Worker|Claude · haiku  ·  Not used yet  ·  changed by you"), "a change shows on the row", roles())
dbg("bg-role Worker start"); dbg("bg-form name Mine"); dbg("bg-form task look")
t = dbg("bg-form tools Skills,Schedules")
check(t == "SSH servers,Password Store,MCP servers,+Skills,Sessions and terminals,Operations,+Schedules,Other Macs,Plan board and usage", "Muya's tools can be picked", t)
shots("tools-form")
dbg("bg-form folder " + HOME + "/project"); dbg("bg-form start")
check(until(lambda: card("Mine").get("state") == "Ready") and "Only_my_words" in args() and "haiku" in args() and "denyWrite" not in args(), "and is used", args())
check("mcp-config" in args() and "--agent" in args() and card("Mine")["facts"].get("Tools", "").lower() == "skills, schedules", "with the picked tools, shown in its details", card("Mine"))
check(until(lambda: card("Mine")["usage"].endswith("420 written")) and dbg("bg-press Mine open") == "ok" and not any(c["factsCut"] for c in state()["cards"]), "no fact is cut away", card("Mine"))
check(dbg("bg-role Worker edit") == "ok" and dbg("bg-role - reset") == "ok" and until(lambda: roles()[1] == "Worker|Claude · sonnet, else Pi  ·  Used 1 time"), "Back to default", roles())

crews = lambda: json.loads(dbg("bg-crews"))
crew_run = lambda n=0: (crews()["runs"] + [{}] * 9)[n]
before = len(state()["cards"])
check(until(lambda: [c["name"] for c in crews()["crews"]] == ["Developer", "Daily jobs", "Video"]), "Muya's own crews", crews())
check(crews()["crews"][0]["line"] == "4 members  ·  Plan the work (pm) → Review the change (reviewer) → Test the result (qa)" and "Delete" not in " ".join(crews()["crews"][0]["menu"]), "with who does what in which order; they cannot be deleted", crews()["crews"][0])
dbg("bg-runs kind crews"); time.sleep(0.3)
shots("crews")
check(dbg("bg-crew new") == "ok" and dbg("bg-crew go") == "ok" and until(lambda: dbg("bg-crew error") == "Describe what the crew should do."), "New crew needs a description", dbg("bg-crew error"))
dbg("bg-crew text A crew that counts fruit and checks the number")
shots("crew-new")
dbg("bg-crew go")
check(until(lambda: not crews()["form"] and crew_run().get("state") == "Done"), "the crew is written", crew_run())
check(until(lambda: crews()["crews"][0]["name"] == "Counters") and "Delete" in " ".join(crews()["crews"][0]["menu"]), "and is in the list", crews()["crews"])
check(dbg("bg-crew row 0 start") == "ok" and dbg("bg-crew folder " + HOME + "/project") == "ok" and dbg("bg-crew go") == "ok" and dbg("bg-crew error") == "Describe the goal.", "Start asks for a goal", dbg("bg-crew error"))
dbg("bg-crew text Count the fruit in the basket and write the number to total.txt")
shots("crew-start")
dbg("bg-crew step 0"); dbg("bg-crew step 1"); dbg("bg-crew go")
check(dbg("bg-crew error") == "Pick at least one step.", "at least one step", dbg("bg-crew error"))
check(crews()["runs"][-1]["goal"] == "A crew that counts fruit and checks the number", "its card shows what was asked for", crews()["runs"][-1])
dbg("bg-crew step 0"); dbg("bg-crew step 1"); dbg("bg-crew go")
check(until(lambda: crew_run().get("state") == "Needs you"), "a question stops the run", crew_run())
r = crew_run()
check(r["lines"] == ["? Count them|counter|Apples or pears?", "○ Check the number|judge|"] and r["ask"] == "Answer the question of “Count them”" and r["progress"] == "0 of 2 done", "it says who asks what", r)
check(len(state()["cards"]) == before, "members have no cards of their own when they are done", state()["cards"])
check(dbg("bg-crew run 0 send").startswith("error"), "no empty answer")
dbg("bg-crew run 0 open"); time.sleep(0.3)
shots("crew-question")
dbg("bg-crew type 0 Apples"); check(dbg("bg-crew run 0 send") == "ok", "Answer")
check(until(lambda: crew_run()["state"] == "Done"), "the answer lets it go on to the end", crew_run())
check(crew_run()["lines"] == ["✓ Count them|counter|There are 42.", "✓ Check the number|judge|There are 42."] and crew_run()["ask"] == "", "with the results", crew_run())
dbg("bg-crew run 0 open"); time.sleep(0.3)
shots("crew-done")
check(dbg("bg-crew run 0 remove") == "ok" and until(lambda: len(crews()["runs"]) == 1), "Remove takes the run off the list", crews()["runs"])
check(crews()["crews"][0]["line"].endswith("·  can use misc"), "a row says what a crew may use", crews()["crews"][0])
# A part of a crew, and Stop.
def begin(goal, *off):
    dbg("bg-crew row 0 start"); dbg("bg-crew folder " + HOME + "/project"); dbg("bg-crew text " + goal)
    for n in off:
        dbg(f"bg-crew step {n}")
    dbg("bg-crew go")
    return until(lambda: crew_run().get("goal") == goal)
check(begin("Only look", 0) and until(lambda: crew_run()["state"] == "Done") and crew_run()["lines"] == ["✓ Check the number|judge|There are 42."], "a step that is switched off does not run", crew_run())
check(begin("Count again") and until(lambda: crew_run()["state"] == "Needs you"), "another run asks", crew_run())
check(dbg("bg-crew run 0 stop") == "ok" and until(lambda: crew_run()["state"] == "Stopped"), "Stop ends it", crew_run())
# Change, Delete.
check(dbg("bg-crew row 0 change") == "ok" and dbg("bg-crew text Shorter") == "ok" and dbg("bg-crew go") == "ok" and until(lambda: crew_run().get("goal") == "Shorter" and crew_run()["state"] == "Done"), "Change has the crew written again", crew_run())
check([c["name"] for c in crews()["crews"]] == ["Counters", "Developer", "Daily jobs", "Video"], "in the place of the old one", crews()["crews"])
dbg("bg-crew new"); dbg("bg-crew text Another one"); dbg("bg-crew go")
check(until(lambda: crew_run().get("goal") == "Another one" and crew_run()["state"] == "Needs you", 20) and "already" in crew_run()["lines"][0], "a new crew never replaces one with the same name", crew_run())
check(dbg("bg-crew row 0 delete") == "ok" and until(lambda: dbg("editor-sheet first") == "ok") and until(lambda: [c["name"] for c in crews()["crews"]] == ["Developer", "Daily jobs", "Video"]), "Delete, after a question", crews()["crews"])

dbg("cfg-view config")
open(HOME + "/signed-out", "w").close()
dbg("rail Control"); dbg("rail Agents")
check(until(lambda: state()["claude"].startswith("Not signed in|")), "Claude: signed out", state()["claude"])
check(state()["claudeStep"] == "Sign in to Claude", "with a way to sign in", state()["claudeStep"])
check(until(lambda: state()["claudeUsage"] == ""), "no plan limits while signed out", state()["claudeUsage"])
shots("claude-signin")
check(dbg("bg-claude-step") == "ok" and until(lambda: "pages=agents" not in dbg("screens")), "the sign-in opens in a terminal tab", dbg("screens"))
check(until(lambda: not there("signed-out")), "and runs there")
dbg("rail Agents")
check(until(lambda: state()["claude"].startswith("Signed in|") and state()["claudeStep"] == ""), "back on the page: signed in, no button", state()["claude"])
check(until(lambda: state()["claudeUsage"].startswith("5-hour limit 40% used")), "and the plan limits are back", state()["claudeUsage"])

# The list stays short whatever an agent answers: 60 lines of Markdown, one of them 500 characters.
WORK = os.path.dirname(APP)
REPLY = "\n".join(["# Report", "", "| File | Result |", "|---|---|"] + [f"| src/file-{i}.rs | ok |" for i in range(20)] + ["", "## Details", "long " * 100] + [f"- finding {i} of the run" for i in range(33)])
assert len(REPLY.split("\n")) == 60 and max(map(len, REPLY.split("\n"))) == 500
with open(HOME + "/long-result", "w") as f:
    f.write(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": REPLY, "session_id": "s", "usage": {"input_tokens": 10, "output_tokens": 420}}) + "\n")


def session_start(name, task):
    """An agent started by a session: a shell in a tab, listed as "docs tab", asks the broker."""
    out = dbg("new " + HOME + "/project")
    dbg("select " + out.split()[1])
    time.sleep(1.0)
    dbg("type " + json.dumps(f"echo $$ > {WORK}/tab.pid\n"))
    assert until(lambda: os.path.exists(WORK + "/tab.pid") and os.path.getsize(WORK + "/tab.pid") > 1), "the tab's shell never answered"
    with open(HOME + "/registry", "w") as f:
        json.dump([{"sessionId": "sess-docs", "pid": int(open(WORK + "/tab.pid").read()), "kind": "interactive", "cwd": HOME + "/project", "name": "docs tab", "status": "idle"}], f)
    with open(WORK + "/start.req", "w") as f:
        f.write(json.dumps({"op": "start_background_agent", "name": name, "task": task, "cwd": HOME + "/project", "engine": "claude", "tools": ["skills", "ssh_run"]}) + "\n")
    dbg("type " + json.dumps(f"/usr/bin/nc -U -w 15 {WORK}/b.sock < {WORK}/start.req > {WORK}/start.out\n"))
    until(lambda: os.path.exists(WORK + "/start.out") and os.path.getsize(WORK + "/start.out") > 0, 20)
    dbg("rail Agents")


def fits(label):
    """The page is as high as the window; only the answer, the list and the details scroll."""
    r = runs()
    check(0 < r["height"] <= 800 and not any(c["factsCut"] for c in state()["cards"]), label + ": the list and the details stay inside the window", r)


def narrow_and_back(shot):
    dbg("window 760 600")
    r = runs()
    check(r["listHidden"] != r["detailsHidden"], "on a narrow page the list or the details, not both", r)
    shots("narrow-" + shot)
    dbg("window 1200 800")


dbg("window 1200 800")
dbg("rail Agents")
dbg("cfg-view agents")
# Room under the limit of open agents.
for c in state()["cards"]:
    if "close" in c["buttons"]:
        dbg(f"bg-press {c['name']} close")
until(lambda: not any("close" in c["buttons"] for c in state()["cards"]))
start("Report", "TASK-LONGREPLY")
check(until(lambda: card("Report").get("state") == "Ready", 20), "the operator's agent answered", card("Report") or dbg("bg-form error"))
session_start("Handed", "TASK-LONGREPLY")
check(until(lambda: card("Handed").get("state") == "Ready", 20), "the session's agent answered", card("Handed") or open(WORK + "/start.out").read())
# Only a shell runs in that tab, so nothing can tell a session there (docs/prd-background-agent-notify.md AC-22).
dbg("bg-press Handed open")
check(until(lambda: card("Handed")["facts"].get("Message", "").startswith("Not delivered yet: "), 40) and "Message" not in card("Report")["facts"], "the details say why its session was not told", card("Handed")["facts"])
fits("idle")
shots("long-list")
narrow_and_back("long-list")
for name in ("Report", "Handed"):
    dbg(f"bg-press {name} close")
    check(until(lambda: card(name).get("state") == "Closed"), f"{name} is closed", card(name))
check(card("Handed")["facts"]["Started by"] == "docs tab" and card("Handed").get("result") == "The result is for docs tab.", "a session's agent says whom the result is for", card("Handed"))
check(dbg("bg-press Handed again") == "ok" and dbg("bg-form see-tools").startswith("skills,ssh_run|") and "also gets ssh_run" in dbg("bg-form see-tools"), "Run again keeps a single tool, and says so", dbg("bg-form see-tools"))
shots("again-tools")
dbg("bg-form role Worker")
check(dbg("bg-form see-tools").startswith("skills|") and "ssh_run" not in dbg("bg-form see-tools"), "another role leaves it out", dbg("bg-form see-tools"))
dbg("bg-form cancel")
check(card("Report").get("result") == "", "the operator's agent has no such line", card("Report"))
check(card("Report").get("held", 9999) <= 300 and card("Handed").get("held", 9999) <= 300, "the list carries no whole reply", [card(n).get("held") for n in ("Report", "Handed")])
shots("long-closed")

# The details: the whole reply in a box with its own scrolling; one run at a time.
dbg("bg-press Report open")
check(until(lambda: card("Report").get("boxLength") == len(REPLY)), "Details fetches the whole reply", (card("Report").get("boxLength"), len(REPLY)))
# 240 of text in a frame with a 1 pt border.
check(0 < card("Report").get("boxHeight", 0) <= 242 and card("Report")["boxSelectable"], "in a selectable box at most 240 high", card("Report"))
fits("opened")
check(dbg("bg-copy Report") == str(len(REPLY)), "Copy takes the whole reply", dbg("bg-copy Report"))
shots("long-opened")
narrow_and_back("long-opened")
dbg("bg-press Handed open")
check(until(lambda: card("Handed").get("boxLength") == len(REPLY) and not card("Report").get("open")), "opening another run closes the first", [(c["name"], c.get("open")) for c in state()["cards"]])
fits("another opened")
shots("long-opened-session")
check([c.get("open") for c in state()["cards"]].count(True) == 1, "only one run is open", [(c["name"], c.get("open")) for c in state()["cards"]])
check(dbg("bg-press Handed shut") == "ok" and opened() == [] and not runs()["detailsHidden"] and runs()["rows"], "× closes the details, the list stays beside the place for them", runs())
dbg("window 760 600")
check(until(lambda: runs()["detailsHidden"] and not runs()["listHidden"]), "on a narrow page only the list is left", runs())
dbg("bg-press Handed open")
check(runs()["listHidden"] and dbg("bg-press Handed shut") == "ok" and not runs()["listHidden"] and runs()["detailsHidden"], "and × goes back to it", runs())
dbg("window 1200 800")

# Phase 5. The standby engine above makes genuine broker calls, with two calls from one agent.
def rpc(method, params=None):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(25)
        client.connect(os.path.join(os.path.dirname(APP), "m.sock"))

        def send(value):
            frame = b"\x01" + json.dumps(value).encode()
            client.sendall(struct.pack(">I", len(frame)) + frame)

        send({"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "background-verify"})
        with client.makefile("rb") as reply:
            while header := reply.read(4):
                frame = reply.read(struct.unpack(">I", header)[0])
                if frame[0] != 1:
                    continue
                msg = json.loads(frame[1:])
                if msg["type"] == "welcome":
                    send({"type": "rpc", "req": 1, "method": method, "params": json.dumps(params or {})})
                elif msg["type"] == "rpc_reply":
                    if not msg["ok"]:
                        raise RuntimeError(f"{method}: {msg['result']}")
                    return json.loads(msg["result"])
    raise RuntimeError(f"{method}: verifier socket closed before the reply")


for previous in state()["cards"]:
    if "close" in previous["buttons"] or previous["state"] not in ("Closed", "Failed"):
        rpc("background.close", {"id": previous["id"]})
master = "background-wait-test-password"
if not rpc("vault.status")["initialized"]:
    rpc("vault.init", {"master": master})
rpc("vault.lock")
notices = dbg("notify-state").count("waits for the Password Store") + dbg("notify-state").count("agents wait for the Password Store")
names = ["StoreAlpha", "StoreBravo", "StoreCharlie"]
for number, name in enumerate(names):
    rpc("background.start", {"name": name, "task": "TASK-STORE-TWO" if number == 0 else "TASK-STORE",
                             "engine": "claude", "cwd": HOME + "/project", "tools": ["secrets"]})


def wait_ui():
    return json.loads(dbg("bg-store-wait"))


check(until(lambda: wait_ui()["names"] == names, 20), "P5 all three agents appear in one request card", wait_ui())
ui = wait_ui()
check(ui["cards"] == 1 and ui["buttons"] == ["unlock"] and ui["title"] == "3 agents wait for the Password Store",
      "P5 the request card names everyone and only offers Unlock", ui)
check(until(lambda: "+1 more call" in card(names[0]).get("state", "")), "P5 extra calls are counted")
check(dbg("bg-press StoreAlpha open") == "ok" and "unlock" in card(names[0])["buttons"], "P5 details offer Unlock too")
check(until(lambda: {r["name"] for r in wait_ui()["rows"] if r["unlock"] and r["state"].startswith("Waits for the Password Store")} == set(names)),
      "P5 each waiting row says why and offers Unlock", wait_ui())
check(dbg("notify-state").count("waits for the Password Store") + dbg("notify-state").count("agents wait for the Password Store") == notices + 1,
      "P5 the three waits produce only one system notification")
shots("waits-for-store")
dbg("rail Control"); shots("waits-for-store-card"); dbg("rail Agents")
check(dbg("bg-store-press StoreBravo") == "ok" and until(lambda: wait_ui()["unlockSheet"]), "P5 the row button opens the existing unlock dialog")
dbg("bg-store-cancel")
check(dbg("bg-store-press card") == "ok" and until(lambda: wait_ui()["unlockSheet"]), "P5 the grouped card opens the existing unlock dialog")
dbg("bg-store-cancel")
check(dbg("bg-store-press notice") == "ok" and until(lambda: wait_ui()["unlockSheet"]) and not rpc("vault.status")["unlocked"],
      "P5 clicking the notification opens the unlock dialog without unlocking")
check(dbg("cfg-master " + master) == "ok" and until(lambda: wait_ui()["cards"] == 0), "P5 unlocking removes the grouped request")
check(until(lambda: all(card(n).get("body") == "Password Store calls returned." for n in names), 20), "P5 the existing agents receive the held replies")

# Phase 6: real requests from two managed agents, starting with no tool groups.
for name in names:
    if card(name):
        rpc("background.close", {"id": card(name)["id"]})
dbg("rail Control")
check(dbg("gw-request-focus-control terminal") == "ok", "P6 keyboard starts in the terminal")
prior = dbg("gw-request-focus")
for name, task in (("AskAttach", "TASK-TOOLS"), ("AskRefuse", "TASK-TOOLS-LONG")):
    rpc("background.start", {"name": name, "task": task, "engine": "claude", "cwd": HOME + "/project", "tools": []})


def tool_card(name, place="bar"):
    answer = dbg(f"gw-request-card tools-{place} {name}")
    return json.loads(answer) if answer.startswith("{") else {}


def agent(name):
    """What the daemon says: the Agents page is not in front here."""
    return next((a for a in rpc("background.list")["agents"] if a["name"] == name), {})


check(until(lambda: tool_card("AskAttach") and tool_card("AskRefuse"), 20), "P6 both agents' requests appear on Control")
check(dbg("gw-request-focus") == prior and "TerminalView" in dbg("focus"), "P6 arriving cards do not take terminal focus")
attach = tool_card("AskAttach")
check(attach.get("title") == "AskAttach asks for Schedules" and 'Reason: "To see what runs tonight."' in attach.get("facts", [])
      and attach.get("buttons") == {"approve": True, "reject": True, "review": True}, "P6 compact card shows the attributed reason and answer buttons", attach)
check(tool_card("AskRefuse").get("buttons") == {"review": True}, "P6 the long compact card only offers Review", tool_card("AskRefuse"))
check(dbg("gw-request-tab-target tools-bar approve AskAttach") == "ok", "P6 Attach can take keyboard focus")
dbg("gw-request-key repeat")
check(bool(tool_card("AskAttach")) and agent("AskAttach").get("state") == "waiting", "P6 repeated Return does not attach tools")
check(dbg("gw-request-focus-control composer") == "ok", "P6 focus the composer before clicking Attach")
composer_focus = dbg("gw-request-focus")
check(until(lambda: dbg("gw-request-click tools-bar approve AskAttach") == "ok"), "P6 click the real Attach button")
check(until(lambda: agent("AskAttach").get("lastReply") == "Resumed and listed schedules.", 25), "P6 automatically resumes and calls the attached group's tool", agent("AskAttach"))
check(not tool_card("AskAttach") and bool(tool_card("AskRefuse")) and dbg("gw-request-focus") == composer_focus,
      "P6 only the answered card goes away; composer focus stays")

dbg("window 760 800")
check(tool_card("AskRefuse").get("buttonsFit") and json.loads(dbg("gw-request-bar"))["width"] == 760, "P6 narrow bar buttons fit")
for look in ("dark", "light"):
    dbg("appearance " + look)
    time.sleep(0.6)
    shot = f"{SHOTS}/bg-agents-tools-request-{look}.png"
    check(dbg(f"snap {shot}").startswith("ok") and os.path.isfile(shot) and os.path.getsize(shot) > 2000, "P6 screenshot at 760 wide: " + look)
check(dbg("gw-request-press tools-bar review AskRefuse") == "ok" and until(lambda: tool_card("AskRefuse", "details")),
      "P6 Review opens the asking agent's details")
full = tool_card("AskRefuse", "details")
check(full.get("buttons", {}).get("reject") and any("final for this agent" in fact for fact in full.get("facts", [])),
      "P6 the details offer Refuse and state that it is final", full)
check(dbg("gw-request-press tools-details reject AskRefuse") == "ok" and until(lambda: card("AskRefuse").get("body") == "Group refused."),
      "P6 Refuse answers the managed agent")
check(until(lambda: card("AskAttach")) and "Schedules" in str(card("AskAttach").get("facts", {}).get("Tools", "")), "P6 details show the newly attached tools", card("AskAttach"))
dbg("bg-type AskRefuse TASK-TOOLS-LONG")
check(dbg("bg-press AskRefuse send") == "ok" and until(lambda: card("AskRefuse").get("body") == "Group already refused."),
      "P6 the same agent cannot ask again for the refused group")
sys.exit(1 if fails else 0)
