#!/usr/bin/env bash
# muya-verify: gui
# Tab in Muya's own windows, against the real app (Sources/Theme/KeyWalk.swift, Sources/App/MenuKeys.swift), whatever macOS' "Keyboard
# navigation" setting is:
#   1 in every dialog, card and page Tab goes over every control and comes back to the first, Shift-Tab goes the other way
#   2 no enabled control of a dialog is left out
#   3 Space and Return press the focused control: Return on Cancel cancels, Escape closes a card
#   4 in an open menu Tab goes to the next entry, Shift-Tab to the one before; in the command palette too
#   5 on the Control page Tab stays with the terminal
# Runs in a throwaway HOME (run-dev.sh); starts and stops only its own processes.
#   native/app/verify-tab.sh [folder for screenshots]    (build first: native/app/build.sh; cargo build -p muyad -p muya-ptyd)
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-tab.XXXXXX); WORK=$(cd "$WORK" && pwd -P); export TMPDIR=$WORK
trap './run-dev.sh stop >/dev/null 2>&1; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
./run-dev.sh start >"$WORK/start.log" 2>&1 || { tail -5 "$WORK/start.log"; echo "FAIL the dev stack did not start"; exit 1; }
. "$WORK/muya-native-dev.state"
python3 - "$DEV/app-debug.sock" "$WORK" "${1:-}" <<'PY'
import socket, subprocess, sys, time

sock, work, shots = sys.argv[1:4]
fails = 0

def d(line):
    s = socket.socket(socket.AF_UNIX); s.settimeout(20); s.connect(sock); s.sendall((line + "\n").encode()); s.shutdown(socket.SHUT_WR)
    out = b""
    while True:
        try: part = s.recv(65536)
        except OSError: break
        if not part: break
        out += part
    return out.decode().strip()

def check(name, good, why=""):
    global fails
    print(("PASS " if good else "FAIL ") + name + ("" if good else f": {why}"), flush=True)
    fails += not good

def until(what, want, within=5):
    end = time.time() + within
    while time.time() < end:
        got = d(what)
        if want(got): return got
        time.sleep(0.05)
    return d(what)

def stops(target): return d("tab-stops " + target).split("\n")

def shot(name, target):
    if not shots: return
    for mode in ("dark", "light"):
        d("appearance " + mode); time.sleep(0.3)
        n = d("windowid") if target == "main" else d("tab-window " + target)
        subprocess.run(["screencapture", "-x", "-o", "-l", n, f"{shots}/tab-{name}-{mode}.png"])
    d("appearance dark")

def walk(name, target, least):
    until("tab-stops " + target, lambda t: "\n" in t)
    all_ = stops(target)[1:]
    seen = []
    for _ in range(len(all_) + 1):
        d(f"pressin {target} tab"); seen.append(d("focusin " + target))
    check(f"{name}: Tab reaches {len(all_)} controls and comes round", len(all_) >= least and seen[-1] == seen[0] and "none" not in seen and len(set(seen)) >= len(set(all_)), f"{all_} / {seen}")
    d(f"pressin {target} shift-tab")
    check(f"{name}: Shift-Tab goes back", d("focusin " + target) == seen[-2], f"{d('focusin ' + target)} / {seen[-2]}")
    if target != "main":
        d(f"pressin {target} tab")   # a box that is being typed in says it cannot take the keyboard; ask with another control marked
        left = [l for l in d("keycontrols " + target).split("\n") if l.endswith("\tno")]
        check(f"{name}: nothing is left out", not left, left)

for _ in range(200):   # the app opens its debug socket a moment after its start
    try: d("sessions"); break
    except OSError: time.sleep(0.1)
d("new /tmp"); time.sleep(1.5)

check("Control page: Tab belongs to the terminal", d("tab-stops main") == "none", d("tab-stops main"))

for name, page, least in [("Sessions", "Sessions", 6), ("Agents", "Agents", 10), ("Kanban", "Kanban", 2), ("Resources", "Resources", 6), ("SSH", "SSH", 3), ("Schedules", "Schedules", 3)]:
    d("rail " + page); time.sleep(0.4)
    check(f"{name} page: has the keyboard, not the terminal behind it", "TerminalView" not in d("focusin main"), d("focusin main"))
    walk(name + " page", "main", least)
shot("page", "main")
d("rail Control"); time.sleep(0.2)
check("Control page: the terminal has the keyboard again", "TerminalView" in d("focusin main"), d("focusin main"))

d("appearance-popover"); walk("Appearance card", "main", 8); shot("card", "main")
d("pressin main esc")
check("Appearance card: Escape closes it", d("tab-stops main") == "none", d("tab-stops main"))

for name, opens, target, least, closes in [
    ("Settings", ["settings-open"], "settings", 15, []),
    ("Licences", ["licences-open"], "settings-sheet", 2, ["pressin settings-sheet esc"]),
    ("Notes vault", ["vault-open"], "settings-sheet", 3, ["vault-close", "settings-close"]),
    ("New agent", ["newagent-open"], "sheet", 10, ["newagent-close"]),
    ("New schedule", ["rail Schedules", "sched-new"], "sheet", 12, ["pressin sheet esc"]),
    ("Scheduled prompt", ["rail Control", "sprompt-open"], "sheet", 5, ["pressin sheet esc"]),
    ("Broadcast", ["dialog broadcast"], "dialog", 3, ["dialog close"]),
    ("Rename", ["dialog rename"], "dialog", 3, ["dialog close"]),
    ("Question", ["dialog confirm"], "dialog", 2, ["dialog close"]),
    ("Command", ["dialog command"], "dialog", 3, ["dialog close"]),
]:
    for o in opens: d(o)
    walk(name, target, least)
    if name in ("New agent", "Question"): shot(name.lower().replace(" ", "-"), target)
    for c in closes: d(c)
    time.sleep(0.4)

# The keys on a focused control.
d("rail Agents"); d("bg-form open"); walk("Start an agent", "sheet", 15)
def go(target, label):
    for _ in range(40):
        if label in d("focusin " + target): return True
        d(f"pressin {target} tab")
    return False
check("Start an agent: Tab gets to a switch", go("sheet", "project's rules"), d("focusin sheet"))
before = d("keyvalue sheet"); d("pressin sheet space")
check("Start an agent: Space turns the focused switch", d("keyvalue sheet") != before, before)
d("bg-form task do nothing"); d("bg-form name tabtest")
go("sheet", "label=Cancel"); d("pressin sheet return"); time.sleep(0.6)
check("Start an agent: Return on Cancel cancels", d("tab-stops sheet") == "none" and "tabtest" not in d("bg-state"), d("tab-stops sheet"))
d("rail Control")

d("palette-open"); first = d("palette-selected"); d("pressin main tab"); second = d("palette-selected"); d("pressin main shift-tab")
check("Command palette: Tab marks the next entry, Shift-Tab the one before", first != second and d("palette-selected") == first, second[:200])
d("palette-close")

d("menu-tab start")
got = until("menu-tab", lambda t: len(t.split()) >= 3, 8)
check("Menu: Tab goes entry by entry", got == "One Two One", got)
print("ALL PASS" if not fails else f"{fails} FAILED")
sys.exit(1 if fails else 0)
PY
