"""Checks of verify-session-refresh.sh, through the app's debug socket."""
import json
import os
import socket
import sys
import time

HOME, APP, SHOTS = sys.argv[1:]
OLD = f"{HOME}/claude/versions/999.0.1/claude"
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


def until(f, secs=15):
    end = time.time() + secs
    while time.time() < end and not f():
        time.sleep(0.2)
    return f()


def rows():
    return [r.split("\t") for r in dbg("refresh-rows").splitlines() if "\t" in r]


def argv():
    return open(f"{HOME}/argv").read().splitlines() if os.path.exists(f"{HOME}/argv") else []


def tabs():
    return [r.split("\t")[:2] for r in dbg("ui-sessions").splitlines()]


def stored():
    return next((e.get("resume_argv") for e in json.load(open(os.path.dirname(HOME) + "/session-registry.json"))["sessions"]), None)


def shot(name):
    for theme in ("dark", "light"):
        dbg(f"appearance {theme}")
        time.sleep(0.8)
        dbg(f"snap {SHOTS}/refresh-{name}-{theme}.png")


def start(args, conv="1"):
    before = len(argv())
    dbg("type " + json.dumps(f"{OLD} --session-id verify-refresh-{conv} {args}\n"))
    until(lambda: len(argv()) > before)


def bar():
    return dbg("refresh-bar").split("\t")


check(until(lambda: dbg("list") is not None), "the app answers")
dbg(f"new {HOME}/project")
time.sleep(2)
start("--model opus --odd")
check(until(lambda: stored() is not None, 40), "Muya knows the conversation of the tab", dbg("restore-state"))
# The next look of the app is up to a minute away.
check(until(lambda: rows() and rows()[0][1:3] == ["ready", "Update"], 75), "an old Claude is marked", rows())
if fails:
    sys.exit(1)
uuid = rows()[0][0]
check(rows()[0][3] == "Claude 999.0.1 is running, 999.0.2 is installed", "the mark says both versions", rows())
dialog = dbg(f"refresh-dialog {uuid}")
check("title=Restart Claude in this tab?" in dialog and "--odd" in dialog and "buttons=Cancel|When idle|Restart now" in dialog, "the confirmation names what is lost", dialog)
shot("ready")
for theme in ("dark", "light"):
    dbg(f"appearance {theme}")
    time.sleep(0.5)
    said = dbg(f"refresh-click {uuid}")
    check(said == "ok", f"a click on the mark asks first ({theme})", said)
    dbg(f"refresh-shot {SHOTS}/refresh-dialog-{theme}.png")
check(len(argv()) == 1, "asking alone restarts nothing, and the app started no Claude of its own", argv())
before = tabs()
dbg(f"refresh-now {uuid}")
check(until(lambda: not rows(), 40), "the mark goes", rows())
check(argv()[-1] == "999.0.2 --resume verify-refresh-1 --permission-mode plan --model opus" or argv()[-1] == "999.0.2 --resume verify-refresh-1 --model opus", "the new one resumes the conversation", argv())
check(tabs() == before, "the tab is the same", (before, tabs()))
time.sleep(7)
check((stored() or [])[:3] == ["claude", "--resume", "verify-refresh-1"], "its stored facts are kept", stored())

# One that does not end.
dbg(f"close {before[0][0]}")
time.sleep(1)
dbg(f"new {HOME}/project")
time.sleep(2)
start("STUBBORN")
check(until(lambda: rows() and rows()[0][1] == "ready", 75), "the second one is marked", rows())
uuid = rows()[0][0]
n = len(argv())
dbg(f"refresh-now {uuid}")
check(until(lambda: rows() and rows()[0][1] == "failed", 25), "a program that does not end is a failure", rows())
check("did not end" in rows()[0][3] and len(argv()) == n, "it says so and nothing was started", rows())
shot("failed")
dbg(f"refresh-cancel {uuid}")
check(until(lambda: rows() and rows()[0][1] == "ready"), "the failure can be put away", rows())
check(bar() == ["1 update ready", "Update"], "one tab: the line offers one update", bar())

# Ten tabs at once.
dbg(f"close {tabs()[0][0]}")
names = ["notes", "web shop checkout", "lodestar", "api", "docs site", "billing", "mobile app release", "search", "infra", "qa"]
for i, name in enumerate(names):
    os.makedirs(f"{HOME}/{name}", exist_ok=True)
    said = dbg(f"new {HOME}/{name}")
    time.sleep(1)
    dbg(f"ac-rename {said.split()[-1]} {name}")
    start("", f"m{i}")
check(until(lambda: bar() == ["10 updates ready", "Update all"], 90), "ten tabs: one line for all", bar())
shot("all")
dbg("refresh-bar-hide")
check(until(lambda: bar() == ["none"], 5), "the line can be put away", bar())
check(len([r for r in rows() if r[1] == "ready"]) == 10, "the signs on the rows stay", rows())
dbg("refresh-bar-again")
until(lambda: bar() != ["none"], 5)
said = dbg("refresh-bar-press")
check("title=Update 10 agents?" in said and "buttons=Cancel|Restart now|When idle" in said, "it asks once for all", said)
for theme in ("dark", "light"):
    dbg(f"appearance {theme}")
    time.sleep(0.5)
    dbg(f"refresh-shot {SHOTS}/refresh-all-dialog-{theme}.png keep")
before, n = tabs(), len(argv())
dbg("refresh-press When idle")
check(until(lambda: bar()[0].endswith("waiting"), 5), "the line shows what is under way", bar())
shot("busy")
seen = 0
end = time.time() + 70
while rows() and time.time() < end:
    seen = max(seen, len([r for r in rows() if r[1] == "working"]))
    time.sleep(0.1)
check(not rows() and bar() == ["none"], "all are new and the line is gone", (rows(), bar()))
check(1 <= seen <= 3, "a few at a time", seen)
new = argv()[n:]
check(sorted(a.split()[2] for a in new) == sorted(f"verify-refresh-m{i}" for i in range(10)) and all(a.startswith("999.0.2 --resume") for a in new), "each conversation once", new)
check(tabs() == before, "the same tabs", (before, tabs()))
sys.exit(1 if fails else 0)
