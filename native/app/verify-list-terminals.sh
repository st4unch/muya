#!/usr/bin/env bash
# muya-verify: headless
# docs/prd-list-terminals.md AC 2-4, live: the REAL muyad + muya-ptyd + the REAL muya-ssh-mcp sidecar, in a throwaway HOME with
# its own short sockets (the operator's Muya is never touched). Four tabs are opened: a plain shell, an opencode-kind tab (a
# stand-in `opencode` process, which is how Muya recognises one), a Claude tab (a stand-in `claude` the fake registry lists) and
# a "caller" tab, from which the sidecar is run as an MCP client would run it.
#   AC2  list_terminals lists all tabs with the right kind, name, cwd and numeric id; the ids work with send_terminal and
#        read_session shell:<id>.
#   AC3  called from inside the caller tab, exactly that row has isCurrent true.
#   AC4  TOON by default, JSON when the saved setting mcpReplyFormat is "json"; the same fields and rows both ways.
#   native/app/verify-list-terminals.sh [dir with muyad, muya-ptyd and muya-ssh-mcp]     default: native/target/debug
set -uo pipefail
cd "$(dirname "$0")/.."            # native/
BIN=${1:-$PWD/target/debug}
for b in muyad muya-ptyd muya-ssh-mcp; do
  [ -x "$BIN/$b" ] || { echo "FAIL no $b in $BIN (build it: cargo build --workspace)"; exit 1; }
done
WORK=$(mktemp -d /tmp/muya-lt.XXXXXX)
HOME_=$WORK/home
mkdir -p "$HOME_/.claude" "$HOME_/.opencode/bin" "$WORK/bin"
PIDS=()
cleanup() { for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

printf "PROMPT='%%# '\nunsetopt BEEP\n" >"$HOME_/.zshrc"
# `opencode agents` is probed by the daemon; a stand-in that answers at once keeps a throwaway HOME fast.
printf '#!/bin/sh\necho "[]"\n' >"$HOME_/.opencode/bin/opencode"; chmod +x "$HOME_/.opencode/bin/opencode"
# The Claude registry the daemon asks (`claude agents --json`): empty until the Claude tab writes its process id.
cat >"$WORK/bin/claude" <<EOF
#!/bin/sh
cd '$WORK'
if [ -s claude-tab.pid ]; then
  echo '[{"pid":'"\$(cat claude-tab.pid)"',"cwd":"/tmp","kind":"interactive","startedAt":2,"sessionId":"tab-claude-sess","name":"claude tab","status":"idle"}]'
else
  echo '[]'
fi
EOF
chmod +x "$WORK/bin/claude"

env -i HOME="$HOME_" PATH="$WORK/bin:/usr/bin:/bin" MUYA_PTYD_EXIT_WITH_PARENT=1 "$BIN/muya-ptyd" --socket "$WORK/p.sock" >"$WORK/ptyd.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 100); do [ -S "$WORK/p.sock" ] && break; sleep 0.1; done
env -i HOME="$HOME_" PATH="$WORK/bin:/usr/bin:/bin" MUYA_SSH_BROKER_SOCK="$WORK/b.sock" \
  "$BIN/muyad" --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker >"$WORK/muyad.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 150); do [ -S "$WORK/b.sock" ] && break; sleep 0.1; done
[ -S "$WORK/b.sock" ] || { echo "FAIL the throwaway broker never bound its socket"; sed -n 1,10p "$WORK/muyad.log"; exit 1; }

python3 -I - "$WORK" "$HOME_" "$BIN/muya-ssh-mcp" <<'PY'
import json, os, socket, sys, time

work, home, sidecar = sys.argv[1:4]
fails = 0

def ok(label):
    print("PASS " + label)

def bad(label):
    global fails
    fails += 1
    print("FAIL " + label)

def check(cond, label):
    ok(label) if cond else bad(label)

def broker(req):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(30)
    s.connect(work + "/b.sock")
    s.sendall((json.dumps(req) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        d = s.recv(65536)
        if not d:
            break
        buf += d
    return json.loads(buf.decode())

def wait_for(what, fn, secs=30):
    end = time.time() + secs
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.3)
    bad("timed out: " + what)
    return None

def open_tab(name, command):
    r = broker({"op": "open_terminal", "name": name, "cwd": "/tmp", "command": command})
    assert r.get("ok") is True, r
    return r["id"]

shell = open_tab("lt-shell", "echo SHELL-READY")
oc = open_tab("lt-oc", 'ln -s /bin/sleep "$HOME/opencode" && "$HOME/opencode" 300')
cl = open_tab("lt-claude", "sleep 300 & echo $! > %s/claude-tab.pid; wait" % work)

# The caller tab runs the sidecar the way an MCP client does: initialize, then tools/call list_terminals.
ask = work + "/ask.sh"
with open(ask, "w") as f:
    f.write("""#!/bin/sh
printf '%%s\\n%%s\\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}' \\
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_terminals","arguments":{}}}' \\
  | env -i HOME='%s' PATH=/usr/bin:/bin MUYA_SSH_BROKER_SOCK='%s/b.sock' '%s' > "$1.tmp"
mv "$1.tmp" "$1"
""" % (home, work, sidecar))
os.chmod(ask, 0o755)
caller = open_tab("lt-caller", "echo CALLER-READY")

def rows():
    r = broker({"op": "list_terminals"})
    return r.get("terminals") or []

def kinds_ready():
    # typing without Enter makes the opencode tab's screen re-parse, which is when its kind is noticed
    broker({"op": "send_terminal", "target": str(oc), "command": "x", "enter": False, "includeWaiting": True})
    k = {r["id"]: r["kind"] for r in rows()}
    return k.get(shell) == "shell" and k.get(oc) == "opencode" and k.get(cl) == "claude" and caller in k

wait_for("all four tabs recognised by kind", kinds_ready)
by_id = {r["id"]: r for r in rows()}

# AC2: right kind, name, cwd, numeric id for every tab
for tid, name, kind in [(shell, "lt-shell", "shell"), (oc, "lt-oc", "opencode"), (cl, "lt-claude", "claude"), (caller, "lt-caller", "shell")]:
    r = by_id.get(tid, {})
    check(isinstance(r.get("id"), int) and (r.get("name"), r.get("kind"), r.get("cwd")) == (name, kind, "/tmp"),
          "AC2 %s: id=%s kind=%s name=%s cwd=%s" % (name, r.get("id"), r.get("kind"), r.get("name"), r.get("cwd")))
check(by_id.get(cl, {}).get("claudeSession") == "tab-claude-sess", "AC2 the Claude tab carries its claudeSession")
check(all("pid" not in r for r in by_id.values()), "AC2 no row carries the pid")

# AC2: the ids work with send_terminal and read_session shell:<id>
r = broker({"op": "send_terminal", "target": str(shell), "command": "echo VIA-ID$((6*7))"})
check(r.get("ok") is True, "AC2 send_terminal accepts the id: %s" % json.dumps(r)[:200])
def read_back():
    rr = broker({"op": "read_session", "target": "shell:%d" % shell})
    return rr if rr.get("ok") is True and "VIA-ID42" in (rr.get("content") or "") else None
check(wait_for("read_session shell:<id> shows what send_terminal typed", read_back, 20) is not None,
      "AC2 read_session shell:%d shows the text typed through send_terminal" % shell)

# AC3 + AC4: from inside the caller tab, through the real sidecar, TOON then JSON (the saved setting)
def run_in_caller(out):
    broker({"op": "send_terminal", "target": str(caller), "command": "%s %s" % (ask, out)})
    return wait_for("sidecar answer " + out, lambda: os.path.exists(out), 40)

toon_f, json_f = work + "/toon.out", work + "/json.out"
run_in_caller(toon_f)
with open(home + "/.claude/muya-app.json", "w") as f:
    json.dump({"mcpReplyFormat": "json"}, f)
run_in_caller(json_f)

def result_of(path):
    lines = open(path).read().strip().splitlines()
    return json.loads(lines[1])["result"]

toon, js = result_of(toon_f), result_of(json_f)
FIELDS = ["id", "name", "kind", "cwd", "waitingFor", "isCurrent", "claudeSession"]

text = toon["content"][0]["text"]
check("structuredContent" not in toon, "AC4 TOON mode: text only, no structuredContent")
check(text.startswith("terminals[4]{" + ",".join(FIELDS) + "}:"), "AC4 TOON by default, one table row per tab: " + text.splitlines()[0])
trows = [l.strip().split(",") for l in text.splitlines()[1:]]
check(len(trows) == 4 and sum(1 for r in trows if r[5] == "true") == 1, "AC3 TOON: exactly one isCurrent=true row")
cur = [r for r in trows if r[5] == "true"]
check(cur and cur[0][0] == str(caller) and cur[0][1] == "lt-caller", "AC3 TOON: the isCurrent row is the caller tab (id %d)" % caller)

srows = js.get("structuredContent", {}).get("terminals") or []
check([sorted(r) for r in srows] == [sorted(FIELDS)] * 4, "AC4 JSON mode (saved setting): the same seven fields on every row")
check({r["id"] for r in srows} == {int(r[0]) for r in trows}, "AC4 JSON and TOON list the same tabs")
check([r["id"] for r in srows if r["isCurrent"]] == [caller], "AC3 JSON: only the caller tab has isCurrent true")
check({r["id"]: (r["name"], r["kind"], r["cwd"], r["claudeSession"]) for r in srows} ==
      {r["id"]: (r["name"], r["kind"], r["cwd"], r["claudeSession"]) for r in rows()}, "AC4 JSON rows equal the broker's rows")
check(js["content"][0]["text"].startswith("4 terminal tab(s):"), "AC4 JSON mode keeps the readable text block")

# from outside every tab nothing is current
check(all(r["isCurrent"] is False for r in rows()), "AC3 a caller outside every tab: no row is current")

print("RESULT: " + ("PASS" if fails == 0 else "FAIL (%d)" % fails))
sys.exit(1 if fails else 0)
PY
