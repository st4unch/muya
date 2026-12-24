"""Checks of verify-background-agents.sh: the Agents page and the Control page's bar, through the app's debug socket."""
import glob
import json
import os
import socket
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
check(len(rows) == 11 and all(int(a[2]) <= int(b[1]) for a, b in zip(rows, rows[1:])), "the rail's items and Settings do not overlap", rows)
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
check(set(card("Tester")["buttons"]) == {"stop", "close"}, "Stop and Close, no Remove", card("Tester"))
check(bar()["hidden"], "the Control bar stays away from other pages", bar())
start("Worker", "TASK-WORK")
check(until(lambda: card("Worker").get("state") == "Working"), "a second agent works", card("Worker"))
start("Signin", "TASK-OUT")
check(until(lambda: card("Signin").get("state") == "Not signed in") and "not signed in" in card("Signin")["problem"], "a missing sign-in is named", card("Signin"))
check([c["name"] for c in state()["cards"]] == ["Tester", "Signin", "Worker"], "the waiting agent is on top", state())
check(state()["summary"].lower().endswith("1 working · 1 needs permission · 1 not signed in"), "the header does not call a signed-out agent ready", state()["summary"])
dbg("bg-type Worker half a mess")
shots("agents")

dbg("rail Control")
check(until(lambda: not bar()["hidden"]) and bar()["rows"] == [{"agent": "Tester", "tool": "Bash", "buttons": ["allow", "deny", "review"]}] and bar()["height"] > 30, "Control shows the question", bar())
shots("control")
check(dbg("bg-bar-press allow") == "ok" and until(lambda: bar()["hidden"]), "Allow on Control, and the bar leaves", bar())
dbg("rail Agents")
check(until(lambda: card("Tester").get("state") == "Ready" and card("Tester")["body"].startswith("All 12 tests passed")), "the answer reached the agent", card("Tester"))
check(card("Tester")["place"].startswith("started by you  ·  ") and card("Tester")["place"].endswith("12.5k tokens read (10.0k from cache), 420 written"), "the card says who started it and what it used", card("Tester")["place"])
check(card("Tester")["task"] == "Task: TASK-ASK", "and the task", card("Tester")["task"])
check(card("Worker")["draft"] == "half a mess", "a message being typed survives changes", card("Worker"))

dbg("bg-type Tester TASK-LONG-ASK")
check(dbg("bg-press Tester send") == "ok" and until(lambda: card("Tester").get("asks")) and card("Tester")["draft"] == "", "a message to a ready agent starts a turn", card("Tester"))
dbg("rail Control")
check(until(lambda: bar()["rows"]) and bar()["rows"][0]["buttons"] == ["deny", "review"], "a long request has no Allow in the bar", bar())
dbg("bg-bar-press review")
check("pages=agents" in dbg("screens"), "Review opens the Agents page", dbg("screens"))
check(dbg("bg-press Tester deny") == "ok" and until(lambda: card("Tester")["body"].startswith("I was not allowed")), "Deny on the page", card("Tester"))

check(dbg("bg-press Worker stop") == "ok" and until(lambda: card("Worker")["state"] == "Ready"), "Stop ends the turn, the agent stays", card("Worker"))
check("stop" not in card("Worker")["buttons"], "no Stop without a turn", card("Worker"))
check(dbg("bg-press Worker close") == "ok" and until(lambda: card("Worker")["state"] == "Closed" and card("Worker")["buttons"] == ["remove"]), "Close, then only Remove", card("Worker"))
dbg("bg-press Worker fold"); dbg("bg-type Worker go on")
check(dbg("bg-press Worker send") == "ok" and until(lambda: card("Worker")["body"] == "resumed=yes"), "a message reopens it with its conversation", card("Worker"))
dbg("bg-press Worker close")
check(until(lambda: "remove" in card("Worker").get("buttons", [])) and dbg("bg-press Worker remove") == "ok" and until(lambda: not card("Worker")), "Remove takes it off the list", card("Worker"))

def pi():
    return state()["pi"].split("|")


def there(name):
    return os.path.exists(HOME + "/" + name)


def touch(name):
    open(HOME + "/" + name, "w").close()


check(pi()[0] == "Not installed" and state()["piButtons"] == ["install"] and "170 MB" in pi()[1], "Pi: not installed, says what Install does", state()["pi"])
check(state()["piWidth"] > 600, "Pi's text uses the width of the row", state()["piWidth"])
check(not there("npm-args") and not there("codex-asked"), "nothing is downloaded and Codex is not asked before Pi is used")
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
check(dbg("bg-pi signOut") == "ok" and until(lambda: pi()[0] == "Not signed in"), "sign out", state()["pi"])

dbg("settings-open"); dbg("settings-set autoApprove on"); dbg("settings-close"); dbg("rail Control")
before = int(dbg("autoallow-state").split("=")[1])
dbg("rail Agents"); start("Hands-off", "TASK-ASK"); dbg("rail Control")
check(until(lambda: bar()["rows"] and bar()["rows"][0]["agent"] == "Hands-off"), "auto-allow on: the question still shows on Control", bar())
check(until(lambda: bar()["hidden"] and int(dbg("autoallow-state").split("=")[1]) == before + 1), "and is allowed by itself, once", dbg("autoallow-state"))
dbg("rail Agents")
check(until(lambda: card("Hands-off").get("state") == "Ready" and card("Hands-off")["body"].startswith("All 12 tests passed")), "the agent went on", card("Hands-off"))
dbg("settings-open"); dbg("settings-set autoApprove off"); dbg("settings-close")

# Ready-made agents. Pi is signed out here, so Recheck has to move to Claude.
def roles():
    return dbg("bg-roles").split("\n")


def see():
    return dbg("bg-form see").split("|")


args = lambda: open(HOME + "/claude-args").read()
dbg("rail Agents")
check(until(lambda: [r.split("|")[0] for r in roles()] == ["Planner", "Worker", "Verifier", "Recheck"]), "the four ready-made agents", roles())
check(roles()[3] == "Recheck|Pi, else Claude · opus  ·  Not used yet", "each says what it runs on and its use", roles())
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
check("mcp-config" in args() and "--agent" in args() and "Muya tools: skills, schedules" in card("Mine")["place"], "with the picked tools, shown on the card", card("Mine"))
check(until(lambda: card("Mine")["place"].endswith("420 written")) and not any(c["placeCut"] for c in state()["cards"]), "no part of a card's info line is cut away", [(c["name"], c["placeCut"], c["place"]) for c in state()["cards"]])
check(dbg("bg-role Worker edit") == "ok" and dbg("bg-role - reset") == "ok" and until(lambda: roles()[1] == "Worker|Claude · sonnet, else Pi  ·  Used 1 time"), "Back to default", roles())

crews = lambda: json.loads(dbg("bg-crews"))
crew_run = lambda n=0: (crews()["runs"] + [{}] * 9)[n]
before = len(state()["cards"])
check(until(lambda: [c["name"] for c in crews()["crews"]] == ["Developer", "Daily jobs", "Video"]), "Muya's own crews", crews())
check(crews()["crews"][0]["line"] == "4 members  ·  Plan the work (pm) → Review the change (reviewer) → Test the result (qa)" and not crews()["crews"][0]["delete"], "with who does what in which order; they cannot be deleted", crews()["crews"][0])
dbg("bg-crew see"); time.sleep(0.3)
shots("crews")
check(dbg("bg-crew new") == "ok" and dbg("bg-crew go") == "ok" and until(lambda: dbg("bg-crew error") == "Describe what the crew should do."), "New crew needs a description", dbg("bg-crew error"))
dbg("bg-crew text A crew that counts fruit and checks the number")
shots("crew-new")
dbg("bg-crew go")
check(until(lambda: not crews()["form"] and crew_run().get("state") == "Done"), "the crew is written", crew_run())
check(until(lambda: crews()["crews"][0]["name"] == "Counters") and crews()["crews"][0]["delete"], "and is in the list", crews()["crews"])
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
dbg("bg-crew run 0 fold"); dbg("bg-crew run 0 fold"); time.sleep(0.3)
shots("crew-question")
dbg("bg-crew type 0 Apples"); check(dbg("bg-crew run 0 send") == "ok", "Answer")
check(until(lambda: crew_run()["state"] == "Done"), "the answer lets it go on to the end", crew_run())
check(crew_run()["lines"] == ["✓ Count them|counter|There are 42.", "✓ Check the number|judge|There are 42."] and crew_run()["ask"] == "", "with the results", crew_run())
dbg("bg-crew run 0 fold"); time.sleep(0.3)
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
sys.exit(1 if fails else 0)
