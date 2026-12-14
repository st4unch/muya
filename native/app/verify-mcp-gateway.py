"""Steps 1-12 (and 14, read_session on a Codex tab) of native/app/verify-mcp-gateway.sh (docs/prd-mcp-gateway.md section 16.7), driven through the real sidecar
over stdio against the throwaway stack the shell wrapper started. Prints one PASS/FAIL/SKIP line per step; exit 1 on a FAIL."""
import json, os, statistics, subprocess, sys, time

SIDECAR, HOME, SOCK, GOLDEN, RELEASE_CHECK = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5] == "1"
CWD = os.path.join(os.path.dirname(HOME), "cwd")
AUDIT = os.path.join(HOME, ".claude", "muya-audit")
SENTINEL = "SENTINEL-7f3a9c"
SESSION = os.environ.get("CLAUDE_CODE_SESSION_ID", "")
KEYS = ["v", "ts", "session", "sessionVerified", "client", "server", "tool", "via", "decision", "outcome",
        "durationMs", "argsSummary", "unknownArgCount", "schemaMismatch"]
fails = 0


def ok(msg):
    print("PASS " + msg, flush=True)


def bad(msg):
    global fails
    fails += 1
    print("FAIL " + msg, flush=True)


def check(cond, good, why):
    ok(good) if cond else bad(f"{good}: {why}")


class Sidecar:
    def __init__(self):
        os.makedirs(CWD, exist_ok=True)
        self.p = subprocess.Popen([SIDECAR], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=CWD,
                                  env={"PATH": "/usr/bin:/bin", "HOME": HOME, "MUYA_SSH_BROKER_SOCK": SOCK})
        self.n = 0

    def send(self, method, params):
        self.n += 1
        self.p.stdin.write((json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n").encode())
        self.p.stdin.flush()
        return self.p.stdout.readline().decode().rstrip("\n")

    def call(self, name, args):
        return self.send("tools/call", {"name": name, "arguments": args})

    def close(self):
        try:
            self.p.stdin.close()
            self.p.wait(timeout=5)
        except Exception:
            self.p.kill()


def audit_lines():
    out = []
    try:
        for f in sorted(os.listdir(AUDIT)):
            with open(os.path.join(AUDIT, f)) as fh:
                out += [json.loads(l) for l in fh if l.strip()]
    except (OSError, ValueError):
        pass
    return out


def wait_lines(n, secs=15):
    end = time.time() + secs
    while len(audit_lines()) < n and time.time() < end:
        time.sleep(0.05)
    return audit_lines()


# ---- the main session -----------------------------------------------------------------------------------------
s = Sidecar()
init = json.loads(s.send("initialize", {"protocolVersion": "2025-11-25", "clientInfo": {"name": "claude-code", "version": "0"}}))
tools_line = s.send("tools/list", {})
tools = json.loads(tools_line)["result"]["tools"]
golden = open(GOLDEN).read().rstrip("\n")
prefix = golden[: golden.rindex("]}}")] if golden.endswith("]}}") else golden
check(len(tools) == 48 and tools_line.startswith(prefix), "step 1 tools/list holds 48 tools, the first 45 byte-identical to 5.0.14",
      f"{len(tools)} tools, prefix match {tools_line.startswith(prefix)}")
ver = subprocess.run([SIDECAR, "--version"], capture_output=True, text=True, env={"PATH": "/usr/bin:/bin", "HOME": HOME}).stdout.strip()
check(ver == "muya-mcp " + init["result"]["serverInfo"]["version"], "step 2 --version equals serverInfo.version", f"{ver!r} vs {init['result']['serverInfo']['version']!r}")

hits = json.loads(s.call("search_tools", {"query": "run a command on a server"}))["result"]["structuredContent"]["hits"]
check("muya.ssh_run" in [h["id"] for h in hits[:3]], "step 3 search finds muya.ssh_run among the first three", [h["id"] for h in hits])

desc = json.loads(s.call("describe_tool", {"id": "muya.ssh_run"}))["result"]["structuredContent"]["tool"]
want = next(t for t in tools if t["name"] == "ssh_run")["inputSchema"]
check(desc["inputSchema"] == want, "step 4 describe_tool returns the schema of tools/list", "schema differs")

via_run = json.loads(s.call("run_tool", {"id": "muya.list_sessions"}))
direct = json.loads(s.call("list_sessions", {}))
check(via_run["result"] == direct["result"] and "error" not in via_run, "step 5 run_tool equals the direct call", f"{via_run} vs {direct}")

# Sentinel calls (the value must never reach the audit); then count: one line per meta-tool call so far.
s.call("run_tool", {"id": "muya.ssh_run", "arguments": {"alias": SENTINEL, "command": "echo " + SENTINEL}})
s.call("search_tools", {"query": SENTINEL})
s.call("describe_tool", {"id": "muya." + SENTINEL})
meta_calls = 6  # search, describe, run (list_sessions) and the three sentinel calls
lines = wait_lines(meta_calls)
shape = all(list(l.keys()) == KEYS and l["v"] == 1 and l["decision"] == "allow" for l in lines)
check(len(lines) == meta_calls and shape, "step 6 one audit line per meta-tool call, each with the exact key set",
      f"{len(lines)} lines for {meta_calls} calls, shape ok {shape}")
leak = any(SENTINEL in open(os.path.join(AUDIT, f)).read() for f in os.listdir(AUDIT)) if os.path.isdir(AUDIT) else True
check(not leak and len(lines) > 0, "step 7 the sentinel passed as an argument value is not in the audit directory", "found, or no audit directory")
bools = all(isinstance(l["sessionVerified"], bool) for l in lines)
if SESSION:
    check(bools and all(l["sessionVerified"] is True and l["session"] == SESSION for l in lines),
          "step 8 sessionVerified is true with this Claude session's id on every line", [(l["session"][:8], l["sessionVerified"]) for l in lines])
else:
    check(bools, "step 8 sessionVerified is a boolean on every line (not run from a Claude session, so no true expected)", "not boolean")
s.close()

# ---- compact mode ---------------------------------------------------------------------------------------------
with open(os.path.join(HOME, ".claude", "muya-app.json"), "w") as f:
    json.dump({"mcpToolMode": "compact"}, f)
c = Sidecar()
c.send("initialize", {"protocolVersion": "2025-11-25"})
names = [t["name"] for t in json.loads(c.send("tools/list", {}))["result"]["tools"]]
check(names == ["search_tools", "describe_tool", "run_tool", "list_sessions", "send_to_session", "bridge_send", "usage"],
      "step 9 compact mode lists exactly the 7 tools", names)
hidden = json.loads(c.call("ssh_list_servers", {}))
check("error" not in hidden and hidden["result"].get("isError") is not True and "servers" in hidden["result"].get("structuredContent", {}),
      "step 10 a hidden tool is still callable in compact mode", hidden)
c.close()
os.remove(os.path.join(HOME, ".claude", "muya-app.json"))

# ---- audit directory unwritable -----------------------------------------------------------------------------
m = Sidecar()
m.send("initialize", {"protocolVersion": "2025-11-25"})
os.chmod(AUDIT, 0o000)
try:
    r = json.loads(m.call("run_tool", {"id": "muya.list_sessions"}))
    time.sleep(0.5)
finally:
    os.chmod(AUDIT, 0o700)
check("error" not in r and r["result"] == direct["result"], "step 11 run_tool still succeeds with an unwritable audit directory", r)
m.close()

# ---- read_session on a Codex tab (5.0.18) ----------------------------------------------------------------------
# A terminal whose process is named `codex` is classified kind "codex" by muyad; its conversation is no Claude transcript, so
# read_session must hand back its screen (not the "terminal tab ... send_terminal" error). The fake codex is a tiny compiled
# program (a copied system binary would be killed by code-signing; a script shows up as its interpreter).
work = os.path.join(os.path.dirname(HOME), "fakecodex")
os.makedirs(work, exist_ok=True)
src = os.path.join(work, "codex.c")
with open(src, "w") as f:
    f.write('#include <stdio.h>\n#include <unistd.h>\nint main(void){puts("OpenAI Codex");puts("FAKE-CODEX-SCREEN-LINE");fflush(stdout);sleep(120);return 0;}\n')
built = subprocess.run(["cc", "-o", os.path.join(work, "codex"), src], capture_output=True).returncode == 0
check(built, "step 14 the fake codex program compiles", "cc failed")
if built:
    rs = Sidecar()
    rs.send("initialize", {"protocolVersion": "2025-11-25"})
    opened = json.loads(rs.call("open_terminal", {"name": "gwx codex tab", "cwd": CWD, "command": os.path.join(work, "codex")}))
    got, kind = "", ""
    for _ in range(40):
        time.sleep(0.5)
        r = json.loads(rs.call("read_session", {"target": "gwx codex tab"}))
        txt = r.get("result", {}).get("content", [{}])[0].get("text", "")
        kind = r.get("result", {}).get("structuredContent", {}).get("session", {}).get("kind", "")
        if "FAKE-CODEX-SCREEN-LINE" in txt and kind == "codex":   # muyad classifies the tab a moment after it starts
            got = txt
            break
    check("FAKE-CODEX-SCREEN-LINE" in got and kind == "codex",
          "step 14 read_session on a codex-kind tab returns its screen text", (opened, r))
    rs.call("close_session", {"target": "gwx codex tab"})
    rs.close()

# ---- steps 12 (latency) ---------------------------------------------------------------------------------------
if RELEASE_CHECK:
    print("SKIP step 12 run_tool overhead (release-check mode: compares timings with the BASE daemons)", flush=True)
else:
    b = Sidecar()
    b.send("initialize", {"protocolVersion": "2025-11-25"})
    via, dr = [], []
    for i in range(101):
        t = time.perf_counter(); b.call("run_tool", {"id": "muya.list_sessions"}); via.append((time.perf_counter() - t) * 1000)
        t = time.perf_counter(); b.call("list_sessions", {}); dr.append((time.perf_counter() - t) * 1000)
    b.close()
    mv, md = statistics.median(via[1:]), statistics.median(dr[1:])
    check(mv - md <= 5.0, f"step 12 run_tool median {mv:.2f} ms vs direct median {md:.2f} ms (limit +5 ms)", f"{mv:.2f} vs {md:.2f}")
    print(f"MEASURE run_tool_median_ms={mv:.3f} direct_median_ms={md:.3f}", flush=True)
sys.exit(1 if fails else 0)
