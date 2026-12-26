# The steps of verify-resize.sh. Arguments: the dev stack's folder, a work folder, the stand-in program.
import json, os, re, shlex, socket, struct, subprocess, sys, time, unicodedata

dev, work, tui = sys.argv[1:4]
log = work + "/tui"
fails = 0


def dbg(line):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(10)
    s.connect(dev + "/app-debug.sock")
    s.sendall((line + "\n").encode())
    s.shutdown(socket.SHUT_WR)
    out = b""
    while d := s.recv(65536):
        out += d
    return out.decode()[:-1]


def check(ok, what, more=""):
    global fails
    print(("PASS " if ok else "FAIL ") + what + ("" if ok or not more else ": " + str(more)), flush=True)
    fails += not ok


def told():
    return [tuple(map(int, l.split()[1:])) for l in open(log + "/sizes")]


def muyad_rows(sid):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(5)
    s.connect(dev + "/muyad.sock")
    frame = lambda c: struct.pack(">IB", len(c) + 1, 1) + c
    s.sendall(frame(json.dumps({"type": "hello", "major": 1, "minor": 3, "role": "app", "build": "verify-resize"}).encode()))
    s.sendall(frame(json.dumps({"type": "rpc", "req": 1, "method": "sessions.tail", "params": json.dumps({"id": sid, "lines": 200})}).encode()))
    buf = b""
    while True:
        buf += s.recv(65536)
        while len(buf) >= 4 and len(buf) >= 4 + (n := struct.unpack(">I", buf[:4])[0]):
            f, buf = buf[4:4 + n], buf[4 + n:]
            if f[0] == 1 and (c := json.loads(f[1:])).get("type") == "rpc_reply":
                r = c["result"]
                return (json.loads(r) if isinstance(r, str) else r)["lines"]


def trimmed(rows):
    rows = [r.rstrip() for r in rows]
    while rows and not rows[-1]:
        rows.pop()
    return rows


def differ(a, b):
    for i in range(max(len(a), len(b))):
        x, y = a[i] if i < len(a) else "<none>", b[i] if i < len(b) else "<none>"
        if x != y:
            return f"row {i}: |{x[:70]}| and |{y[:70]}|"
    return ""


def view():
    return next(tuple(map(int, l.split("\t")[2].split("x"))) for l in dbg("tiles").split("\n") if l.endswith("*"))


def same(what, fresh=True):
    """The view, the app's copy, muyad's terminal, the PTY and a fresh terminal agree."""
    app, muyad = trimmed(dbg("text").split("\n")), trimmed(muyad_rows(1))
    check(view() == told()[-1], f"{what}: the program has the size of the view", f"view {view()}, program {told()[-1]}")
    check(app == muyad, f"{what}: the app's copy has muyad's rows", differ(app, muyad))
    if fresh:
        out = subprocess.run([work + "/vt-replay", log + "/ops"], capture_output=True, text=True).stdout
        plain = trimmed(out.replace("\r", "").split("\n"))
        check(app == plain, f"{what}: a fresh terminal shows the same rows", differ(app, plain))


def history():
    """Every row the app's copy holds, read by scrolling it."""
    state = lambda: tuple(map(int, re.findall(r"=(\d+)", dbg("scrollstate"))))
    dbg("wheel 100000")
    top, rows = state()[1], []
    high = view()[1]
    while True:
        screen = dbg("text").split("\n")
        screen += [""] * (high - len(screen))
        rows += screen[high - (top - state()[1] + high - len(rows)) if len(rows) else 0:]
        if state()[1] == 0:
            break
        dbg(f"wheel {-(high - 1)}")
    return trimmed(rows)


def joined(rows):
    """Rows with the end of one table row (or rule) and the beginning of the next."""
    return [r for r in rows if re.search(r"[┐┤┘] *[│├┌└]", r) or re.search(r"│ {3,}[├┌└]", r) or re.search(r"[┐┤┘] *\S", r) or r.count("│") > 5]


def step(what, sizes, act, settle=1.3):
    """`act`, then the number of sizes the program was told."""
    before = len(told())
    act()
    time.sleep(settle)
    new = told()[before:]
    check(len(new) == sizes, f"{what}: the program is told {sizes} size{'' if sizes == 1 else 's'}", f"{len(new)}: {new}")


def window(w, h):
    dbg(f"window {w} {h}")


def drag(widths, h):
    for w in widths:
        window(w, h)
        time.sleep(0.04)


def key(c):
    dbg("type " + json.dumps(c))
    time.sleep(0.3)


def clean(what):
    rows = history()
    bad = joined(rows)
    if bad and os.environ.get("MUYA_RESIZE_DUMP"):
        open(os.environ["MUYA_RESIZE_DUMP"] + "/" + what + ".txt", "w").write("\n".join(rows))
    check(not bad, f"{what}: no two table rows on one line ({len(rows)} rows)", f"{len(bad)}, e.g. |{bad[0][:150] if bad else ''}|")


def wait(ready, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        try:
            if ready():
                return True
        except OSError:
            pass
        time.sleep(0.1)
    return False


wait(lambda: dbg("windowid"))
BIG, LAPTOP, SCALED = (1900, 1000), (1512, 870), (1147, 680)
window(*BIG)
time.sleep(1)
wait(lambda: dbg("new").startswith("ok"))
wait(lambda: "%" in dbg("text"))
dbg("type " + json.dumps(f"python3 {shlex.quote(tui)} {shlex.quote(log)}\n"))
if not wait(lambda: os.path.exists(log + "/sizes")):
    sys.exit("FAIL the stand-in program did not start")
time.sleep(1)

same("start")
step("1 to the laptop display", 1, lambda: window(*LAPTOP))
same("1")
step("1 back to the large display", 1, lambda: window(*BIG))
clean("1")
step("2 to the scaled display (below the inspector's breakpoint)", 1, lambda: window(*SCALED))
same("2")
step("2 back over the breakpoint", 1, lambda: window(*BIG))
same("2 back")
clean("2")

key("n")
step("3 dragging the window's edge in", 1, lambda: drag(range(1880, 1500, -20), 1000))
same("3")
step("3 dragging it out again", 1, lambda: drag(range(1520, 1901, 20), 1000))
clean("3")
step("3 out and back within one drag", 0, lambda: drag([*range(1880, 1700, -20), *range(1700, 1901, 20)], 1000))

key("n")
panels = lambda: re.findall(r"(?:agentsW|inspectorW)=(\d+)", dbg("p4-state"))
dbg("p4-agents-width 340")
dbg("p4-inspector-width 420")
time.sleep(1)
chosen = panels()
step("4 the sidebar goes", 1, lambda: dbg("p4-toggle-sidebar"))
step("4 the sidebar comes back", 1, lambda: dbg("p4-toggle-sidebar"))
step("4 the inspector goes", 1, lambda: dbg("p4-inspector"))
step("4 the inspector comes back", 1, lambda: dbg("p4-inspector"))
same("4")
check(panels() == chosen, "4: the panels have the widths they were given", f"{chosen}, now {panels()}")
clean("4")

key("n")
step("5 a page over the terminal", 0, lambda: dbg("rail Resources"))
step("5 back from the page", 0, lambda: dbg("rail Control"))
step("5 a page, and the window changes under it", 0, lambda: (dbg("rail Schedules"), time.sleep(0.5), window(*LAPTOP)))
step("5 back from that page", 1, lambda: dbg("rail Control"))
same("5")
window(*BIG)
time.sleep(1.3)
check(panels() == chosen, "5: and still after the laptop display and pages", f"{chosen}, now {panels()}")
window(*LAPTOP)
time.sleep(1.3)

key("n")
step("6 another tab, and the window changes", 0, lambda: (dbg("new"), time.sleep(1), window(*BIG)))
step("6 the tab is shown again", 1, lambda: dbg("select 1"))
same("6")
step("6 a split", 1, lambda: dbg("split-add"))
step("6 another tab over the split", 0, lambda: dbg("select 2"))
step("6 back to the split", 0, lambda: dbg("select 1"))
same("6 split")
step("6 the split ends", 1, lambda: dbg("split-close 3"))
clean("6")

key("n")
key("t")
for size in [LAPTOP, SCALED, BIG, LAPTOP, BIG]:   # sizes while output is on its way
    window(*size)
    time.sleep(0.6)
key("s")
time.sleep(0.5)
same("7 sizes while the program writes")
clean("7")

for _ in range(4):   # out of the app's cache of recent tabs: detached
    dbg("new")
    time.sleep(0.4)
window(*LAPTOP)
time.sleep(1)
step("8 attached again after a size change", 1, lambda: dbg("select 1"), 2)
same("8")
clean("8")
key("t")
time.sleep(0.4)
key("s")
time.sleep(0.4)
same("8 and it writes on")

print(f"verify-resize: {fails} check(s) FAILED" if fails else "verify-resize: all checks passed")
sys.exit(1 if fails else 0)
