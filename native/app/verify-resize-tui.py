#!/usr/bin/env python3
# verify-resize.sh: stands in for a TUI that repaints itself in the normal screen, as Claude Code 2.1.358 does without its
# full-screen mode (from a recording): on SIGWINCH it goes home, erases each visible row (CSI 2 K) and prints the last `rows`
# lines of its transcript for the new width.
#   verify-resize-tui.py <log dir>   keys: t = redraw a status row every 20 ms with moves relative to the cursor, s = stop that,
#                                    n = print the transcript again from the top, Ctrl-C = end
# <log dir>/sizes = one "time cols rows" line per size it was told; <log dir>/ops = its bytes and sizes, for a fresh terminal.
import fcntl, os, select, signal, struct, sys, termios, time, tty
d = sys.argv[1]; tick = False
os.makedirs(d, exist_ok=True)
sizes = open(d + "/sizes", "a", buffering=1); ops = open(d + "/ops", "ab", buffering=0)
ROWS = [("Apples", "kept in the cold room behind the second door", "seven crates, two of them open since Monday", "count them again"),
        ("Pears and quinces", "unknown (the list is closed)", "green 4 (green labels only; outside the green-* shelf), yellow 9, brown 2", "sorted by size, colour, weight"),
        ("Plums", "sold out", "three crates", "not checked"),
        ("Walnuts (shelled)", "in the dry room (door code changed last week, ask at the desk)", "eleven sacks", "not checked"),
        ("Honey", "not for sale", "forty jars, readable labels", "forty-two jars, readable labels")] * 3
W = [16, 30, 42, 24]
def cells(cols):
    room = cols - 3 - 3 * len(W) - 1; return [max(4, room * w // sum(W)) for w in W]
def wrap(s, w):
    out, cur = [], ""
    for word in s.split():
        while len(word) > w: out += [cur] if cur else []; cur = ""; out.append(word[:w]); word = word[w:]
        if len(cur) + len(word) + (1 if cur else 0) > w: out.append(cur); cur = word
        else: cur += (" " if cur else "") + word
    return out + [cur]
def transcript(cols):
    w = cells(cols); bar = lambda a, b, c: "  " + a + b.join("─" * (x + 2) for x in w) + c
    out = ["", "● Here is the stock list:", "", bar("┌", "┬", "┐")]
    for i, r in enumerate(ROWS):
        if i: out.append(bar("├", "┼", "┤"))
        parts = [wrap(c, x) for c, x in zip(r, w)]
        for k in range(max(map(len, parts))):
            out.append("  │" + "│".join(" " + (p[k] if k < len(p) else "").ljust(x) + " " for p, x in zip(parts, w)) + "│")
    return out + [bar("└", "┴", "┘"), "", "  That is all.", "", "─" * cols, "❯ ", "─" * cols, "  ⏵⏵ mode on"]
def put(s): b = s.encode(); ops.write(b"O %d\n" % len(b) + b); os.write(1, b)
def size():
    r, c = struct.unpack("HHHH", fcntl.ioctl(1, termios.TIOCGWINSZ, b"\0" * 8))[:2]
    sizes.write(f"{time.time():.3f} {c} {r}\n"); ops.write(b"S %d %d\n" % (c, r)); return c, r
flag = [False]; signal.signal(signal.SIGWINCH, lambda *_: flag.__setitem__(0, True))
def row(t): # cells of a table row are placed with CHA over the erased row, blanks are not written
    if not t.startswith("  │"): return t
    out, i = "", 0
    while i < len(t):
        if t[i] == " ": i += 1; continue
        j = i
        while j < len(t) and t[j] != " ": j += 1
        out += f"\x1b[{i + 1}G{t[i:j]}"; i = j
    return out
def paint(first):
    c, r = size(); t = transcript(c)
    o = "\x1b[?2026h"
    if first: o += "\r\n".join(map(row, t))
    else: o += "\x1b[H" + "\x1b[1B".join(["\x1b[2K"] * r) + "\x1b[H" + "\r\n".join(map(row, t[-r:]))
    put(o + "\r\x1b[2C\x1b[2A\x1b[?2026l")
old = termios.tcgetattr(0); tty.setraw(0)
put("\x1b[2J\x1b[3J\x1b[H"); paint(True); n = 0
while True:
    if flag[0]: flag[0] = False; paint(False)
    try: got = select.select([0], [], [], 0.02 if tick else 0.2)[0]
    except InterruptedError: continue
    keys = os.read(0, 4096) if got else b""
    if b"\x03" in keys: break
    if b"n" in keys: put("\x1b[2J\x1b[3J\x1b[H"); paint(True)
    if b"t" in keys: tick = True
    if b"s" in keys: tick = False
    if tick and not flag[0]: n += 1; put(f"\r\x1b[4A\x1b[2KWorking {n}\r\x1b[4B\x1b[2C")
termios.tcsetattr(0, termios.TCSADRAIN, old)
