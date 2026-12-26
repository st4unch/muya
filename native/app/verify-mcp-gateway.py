"""Steps 1-12 (and 14, read_session on a Codex tab) of native/app/verify-mcp-gateway.sh (docs/prd-mcp-gateway.md section 16.7), driven through the real sidecar
over stdio against the throwaway stack the shell wrapper started. Prints one PASS/FAIL/SKIP line per step; exit 1 on a FAIL."""
import concurrent.futures, json, math, os, re, socket, statistics, subprocess, sys, time
from pathlib import Path
from runpy import run_path

payload = run_path(str(Path(__file__).with_name("mcp_tool_text.py")))["payload"]

SIDECAR, HOME, SOCK, GOLDEN, RELEASE_CHECK = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5] == "1"
CWD = os.path.join(os.path.dirname(HOME), "cwd")
AUDIT = os.path.join(HOME, ".claude", "muya-audit")
SENTINEL = "SENTINEL-7f3a9c"
HEADLESS = os.environ.get("MUYA_GW_HEADLESS") == "1"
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


def same_best_hit(old, new):
    """A tool description that changed since the last release moves the marginal hits (the term weights change), so a reply that differs
    from the reference still has to keep its best hit among the first three and at least three of its hits. The table of expected hits
    is held by the catalog's own test (muya-tool-catalog/tests/search.rs)."""
    before = [h["id"] for h in old.get("hits", [])]
    after = [h["id"] for h in new.get("hits", [])]
    return old == new or (bool(before) and bool(after) and before[0] in after[:3] and len(set(before) & set(after)) >= min(3, len(before), len(after)))


def check(cond, good, why):
    ok(good) if cond else bad(f"{good}: {why}")


class Sidecar:
    def __init__(self, binary=SIDECAR, broker=SOCK, legacy=False):
        os.makedirs(CWD, exist_ok=True)
        env = {"PATH": "/usr/bin:/bin", "HOME": HOME, "MUYA_SSH_BROKER_SOCK": broker}
        if legacy:
            env["MUYA_MCP_TEXT_FORMAT"] = "json"
        self.p = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=CWD, env=env)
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
NATIVE_TOOLS = """mcp_add_server mcp_update_server mcp_list_servers mcp_remove_server list_terminals start_background_agent read_background_agents
send_to_background_agent stop_background_agent list_crews save_crew run_crew read_crew_run continue_crew_run stop_crew_run search_resources
read_resource load_resources muya_agent search_history read_history model_provider_propose background_agent_models""".split()
GATEWAY_TOOLS = ["search_tools", "describe_tool", "run_tool", "set_reply_format"]
later = [t["name"] for t in tools][45:]
check(later == NATIVE_TOOLS + GATEWAY_TOOLS and tools_line.startswith(prefix), f"step 1 tools/list holds 45 classic tools, byte-identical to 5.0.14, then the {len(NATIVE_TOOLS)} native and 4 gateway tools",
      f"after the first 45: {later}, prefix match {tools_line.startswith(prefix)}")
ver = subprocess.run([SIDECAR, "--version"], capture_output=True, text=True, env={"PATH": "/usr/bin:/bin", "HOME": HOME}).stdout.strip()
check(ver == "muya-mcp " + init["result"]["serverInfo"]["version"], "step 2 --version equals serverInfo.version", f"{ver!r} vs {init['result']['serverInfo']['version']!r}")

search = json.loads(s.call("search_tools", {"query": "run a command on a server"}))["result"]
hits = payload(search)["hits"]
check("muya.ssh_run" in [h["id"] for h in hits[:3]], "step 3 search finds muya.ssh_run among the first three", [h["id"] for h in hits])

description = json.loads(s.call("describe_tool", {"id": "muya.ssh_run"}))["result"]
desc = payload(description)["tool"]
want = next(t for t in tools if t["name"] == "ssh_run")["inputSchema"]
check("structuredContent" not in description and desc["inputSchema"] == want, "step 4 describe_tool returns the schema of tools/list", "schema differs")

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
check(names == ["search_tools", "describe_tool", "run_tool", "muya_agent", "list_sessions", "list_terminals", "send_to_session", "usage", "set_reply_format"],
      "step 9 compact mode lists exactly the 9 tools", names)
hidden = json.loads(c.call("ssh_list_servers", {}))
check("error" not in hidden and hidden["result"].get("isError") is not True and "structuredContent" not in hidden["result"] and "servers" in payload(hidden["result"]),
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
        reply = r.get("result", {})
        kind = payload(reply).get("session", {}).get("kind", "") if reply and not reply.get("isError") else ""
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

# ---- P2 (model search) ----------------------------------------------------------------------------------------
if not RELEASE_CHECK:
    base, app_socket, screenshots, daemon_pid = sys.argv[6:10]
    prefs = Path(HOME, ".claude", "muya-app.json")
    capture = Path(HOME, "model-calls.jsonl")
    selection = {"cli": "claude", "model": "haiku", "effort": "low", "mode": "weak"}

    def query(sidecar, text, **extra):
        return json.loads(sidecar.call("search_tools", {"query": text, **extra}))["result"]

    def calls():
        return [json.loads(line) for line in capture.read_text().splitlines()] if capture.exists() else []

    def set_model(mode):
        prefs.write_text(json.dumps({"mcpSearchModel": {**selection, "mode": mode}}))

    def debug(command):
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(4)
            sock.connect(app_socket)
            sock.sendall((command + "\n").encode())
            sock.shutdown(socket.SHUT_WR)
            with sock.makefile("r") as reply:
                return reply.read().strip()

    def until_debug(command, fragment):
        end = time.monotonic() + 12
        answer = ""
        while time.monotonic() < end:
            try:
                answer = debug(command)
            except OSError:
                pass
            if fragment in answer:
                break
            time.sleep(0.1)
        return answer

    current = Sidecar()
    # The reference measures keyword output even if it supports model reranking itself.
    legacy = Sidecar(binary=base, broker=SOCK + ".missing", legacy=True)
    compat = Sidecar(legacy=True)
    source = Path(GOLDEN).parents[1]
    table = re.findall(r'^\s*\("([^"]+)", "muya\.[^"]+"\)', (source / "search.rs").read_text(), re.MULTILINE)
    holdout = [case["query"] for case in json.loads((source / "holdout.json").read_text())]
    texts = table + holdout + ["zxqv", "rsync"]
    timings = [[], []]
    for text in texts:
        replies = []
        for sidecar, samples in zip((legacy, compat), timings):
            start = time.perf_counter_ns()
            replies.append(sidecar.call("search_tools", {"query": text}))
            samples.append((time.perf_counter_ns() - start) / 1e6)
        if replies[0] != replies[1] and not same_best_hit(*(payload(json.loads(r)["result"]) for r in replies)):
            bad(f"AC2.2 changed keyword output for {text}")
    check(len(table) >= 24 and len(holdout) == 16 and not calls(), f"AC2.2 {len(texts)} keyword replies compared with the reference sidecar; 0 CLI calls",
          f"table={len(table)}, holdout={len(holdout)}, CLI calls={len(calls())}")
    p95 = lambda samples: sorted(samples)[math.ceil(len(samples) * .95) - 1]
    print(f"MEASURE keyword_stdio_p95_ms base={p95(timings[0]):.3f} current={p95(timings[1]):.3f}")
    set_model("weak")
    check(all(payload(query(current, text))["searchMode"] == "keyword" for text in table + holdout) and not calls(),
          "AC2.3 all 40 successful keyword cases stay on the keyword path", "a real query reached the model")

    if HEADLESS:
        set_model("always")
        print("SKIP AC2.11 model-search UI (headless MCP checks)", flush=True)
    else:
        until_debug("mcp-open", "ok")
        card = until_debug("gw-search-card", "loaded=true")
        check("loaded=true" in card, "AC2.11 real MCP page loads model choices", card)
        check(debug("gw-search-pick claude haiku always") == "ok", "AC2.11 picker chooses Claude/haiku/always", "picker failed")
        card = until_debug("gw-search-card", "model=haiku mode=always")
        check("model=haiku mode=always" in card, "AC2.11 picker saves through the daemon", card)
        debug("gw-search-test")
        card = until_debug("gw-search-card", "Test passed")
        check("Test passed" in card, "AC2.11 Test runs the selected CLI and shows elapsed time", card)
        for theme in ("light", "dark"):
            debug("appearance " + theme)
            debug("window 1120 800")
            debug("gw-search-show")
            shot = Path(screenshots, f"gateway-model-search-{theme}.png")
            debug("snap " + str(shot))
            check(shot.is_file() and shot.stat().st_size > 1024, f"AC2.11 {theme} screenshot", "screenshot missing")

    start_calls = len(calls())
    n_audit = len(audit_lines())
    audit_query = "QUERY-SENTINEL-8102 run a command on a server"
    ranked = query(current, audit_query, ignored="ARGUMENT-SENTINEL-9821")
    shape = payload(ranked)
    ranked_calls = calls()
    if len(ranked_calls) > start_calls:
        ranked_candidates = json.loads(ranked_calls[-1]["prompt"].splitlines()[-1])["candidates"]
        wanted = [candidate["id"] for candidate in reversed(ranked_candidates[:2])]
    else:
        wanted = []
    check(shape["searchMode"] == "model" and len(wanted) == 2 and [h["id"] for h in shape["hits"]] == wanted,
          "AC2.4 actual model rank, unknown id and duplicate discarded", shape["searchMode"])
    same = query(current, audit_query.lower().replace(" a ", "  a "))
    check(same == ranked and len(calls()) == start_calls + 1, "AC2.6 normalized cache hit makes 1 CLI call; always mode reranks strong matches", len(calls()))
    if calls():
        call = calls()[-1]
        prompt = json.loads(call["prompt"].splitlines()[-1])
        bad_tokens = ["CLAUDE-CREDENTIAL-SENTINEL", "CODEX-CREDENTIAL-SENTINEL", "OPENCODE-CREDENTIAL-SENTINEL", "VAULT-SENTINEL-3821", "ARGUMENT-SENTINEL-9821"]  # gitleaks:allow (fixture markers)
        child_env = Path(HOME, "model-child-env").read_text()
        serialized = capture.read_text() + child_env
        env_names = {line.split("=", 1)[0] for line in child_env.splitlines()}
        check(all(token not in serialized for token in bad_tokens) and env_names <= {"PATH", "HOME", "LANG", "USER", "PWD", "SHLVL", "_", "__CF_USER_TEXT_ENCODING", "LC_CTYPE"},
              "AC2.8/2.9 CLI environment, argv and stdin omit credentials, vault values and arguments", "unexpected child data")
        check(set(prompt) == {"query", "candidates"} and all(set(candidate) == {"id", "name", "description"}
              and all(len(value) <= 200 for value in candidate.values()) for candidate in prompt["candidates"]),
              "AC2.9 exact prompt fields and candidate limits", "unexpected prompt shape")
        lines = wait_lines(n_audit + 2)
        model_audit = [line["search"] for line in lines if "search" in line]
        check(any(set(log) == {"cli", "mode", "model", "ms"} and log["mode"] == "model" for log in model_audit)
              and audit_query.split()[0].lower() not in json.dumps(lines).lower() and all(token not in json.dumps(lines) for token in bad_tokens),
              "AC2.12 audit has model metadata and omits query and secrets", "missing metadata or unexpected data")
        daemon_log = (Path(HOME).parent / "muyad.log").read_text()
        check(all(token not in daemon_log and token not in json.dumps(ranked) for token in bad_tokens),
              "AC2.8 daemon log and model reply omit sentinels", "sentinel found")
    else:
        bad("AC2.8/2.9/2.12 no fixture model call to inspect")

    if not HEADLESS:
        until_debug("inv-state", "state=ready")
    baseline_calls = len(calls())
    other = Sidecar()
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        running = pool.submit(query, current, "parallel first")
        deadline = time.monotonic() + 3
        while len(calls()) == baseline_calls and time.monotonic() < deadline:
            time.sleep(0.02)
        child = calls()[-1]["pid"] if calls() else -1
        active = subprocess.run(["pgrep", "-P", daemon_pid], capture_output=True, text=True).stdout.split()
        busy = query(other, "parallel second")
        primary = running.result(9)
    other.close()
    remaining = subprocess.run(["pgrep", "-P", daemon_pid], capture_output=True, text=True).stdout.split()
    check(str(child) in active and len(active) == 1 and not remaining
          and payload(busy)["searchMode"] == "keyword_fallback"
          and payload(primary)["searchMode"] == "model",
          f"section 7 rerank processes while busy={len(active)} and idle={len(remaining)}", "concurrency or child cleanup")

    before = len(calls())
    fallback = [query(current, "fixture failure " + str(i)) for i in range(3)]
    check(len(calls()) == before + 2 and all(payload(reply)["searchMode"] == "keyword_fallback"
          and not reply.get("isError") for reply in fallback), "AC2.5/2.6 CLI garbage falls back, 2 failures pause the third call", "failed to pause")
    for issue, choice in [
        ("exit", {"model": "sonnet"}),
        ("garbage", {"model": "opus"}),
        ("outside", {"model": "fable"}),
        ("hang", {"model": "haiku"}),
        ("missing", {"cli": "codex", "model": "fixture-missing"}),
    ]:
        prefs.write_text(json.dumps({"mcpSearchModel": {**selection, **choice, "mode": "always"}}))
        text = f"run a command on a server fixture failure {issue}"
        expected = query(legacy, text)
        expected_data = payload(expected)
        expected_data.pop("searchMode", None)
        t0 = time.perf_counter()
        actual = query(current, text)
        elapsed = time.perf_counter() - t0
        actual_data = payload(actual)
        mode = actual_data.pop("searchMode", None)
        alive = issue == "hang" and subprocess.run(["pgrep", "-P", daemon_pid], capture_output=True, text=True).returncode == 0
        check(mode == "keyword_fallback" and same_best_hit(expected_data, actual_data)
              and "structuredContent" not in actual and elapsed <= 5.3 and not alive,
              f"AC2.5 {issue} preserves keyword reply ({elapsed*1000:.0f} ms)", f"mode={mode}, child alive={alive}")
    legacy.close()
    compat.close()

    # The saved model remains visible when its CLI disappears, and the operator can turn it off.
    if not HEADLESS:
        set_model("always")
        Path(HOME).parent.joinpath("bin", "claude").unlink()
        debug("gw-search-refresh")
        card = until_debug("gw-search-card", "selection=Claude unavailable")
        check("selection=Claude unavailable" in card and "cli=claude model=haiku" in card,
              "AC2.11 unavailable CLI shows the actual saved setting", card)
        debug("gw-search-off")
        card = until_debug("gw-search-card", "Model search is off.")
        check("Model search is off." in card and "mcpSearchModel" not in json.loads(prefs.read_text()),
              "AC2.11 unavailable saved model can be switched off", card)
    set_model("always")
    gone = Sidecar(broker=SOCK + ".missing")
    result = query(gone, "run a command on a server")
    gone.close()
    check(payload(result)["searchMode"] == "keyword" and payload(result)["hits"]
          and not result.get("isError"), "AC2.15 missing socket preserves keyword results", "no results")
    current.close()
    audit_bytes = sum(p.stat().st_size for p in Path(AUDIT).glob("*.jsonl"))
    print(f"MEASURE gateway_prefs_bytes={prefs.stat().st_size} p2_catalogue_bytes=0 audit_bytes={audit_bytes}", flush=True)

sys.exit(1 if fails else 0)
