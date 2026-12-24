"""Checks of verify-agent-configuration.sh: the Configuration page through the app's debug socket. It owns the processes it starts."""
import json
import os
import socket
import subprocess
import sys
import time

NATIVE, WORK, SHOTS, NODEDIR = sys.argv[1:]
HOME = WORK + "/home"
STATE = HOME + "/Library/Application Support/Muya"
MODEL = "example-model"
KEY = "dummy-key-sentinel-4711"
HEADER = "dummy-header-sentinel-4711"
MASTER = "dummy-master-sentinel-4711"
STORED = "dummy-store-sentinel-4711"
APP = WORK + "/app.sock"
RULES = "The project's rules cannot be combined with the sign-in from your Claude Code settings. Start without them, or sign in to Claude."
fails = 0
procs = []
seen = []   # every answer of the debug socket, searched for secrets at the end


def check(good, label, seen_=""):
    global fails
    print(("PASS " if good else f"FAIL [{seen_}] ") + label, flush=True)
    fails += not good


def write(path, text, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    os.chmod(path, mode)


def dbg(command):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(20)
        s.connect(APP)
        s.sendall((command + "\n").encode())
        s.shutdown(socket.SHUT_WR)
        out = s.makefile("r").read().strip()
    seen.append(out)
    return out


def cfg():
    return json.loads(dbg("cfg-state"))


def bg():
    return json.loads(dbg("bg-state"))


def form():
    return cfg().get("form", {})


def row(name):
    return next((r for r in cfg()["rows"] if r["name"] == name), {})


def card(name):
    return next((c for c in bg()["cards"] if c["name"] == name), {})


def texts():
    return dbg("cfg-texts")


def until(f, secs=15):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        try:
            if f():
                return True
        except (ValueError, KeyError, OSError):
            pass
        time.sleep(0.1)
    return False


def shots(name):
    for look in ("dark", "light"):
        dbg("appearance " + look)
        time.sleep(0.5)
        r = dbg(f"snap {SHOTS}/agent-config-{name}-{look}.png")
        if not r.startswith("ok"):
            check(False, "screenshot " + name, r)


def audits(where):
    a = dbg("cfg-audit")
    print(f"audit {where}: " + a.replace("\n", " / ")[:600], flush=True)
    check(" unlabelled=0 " in a, f"every control has a label: {where}", a)
    check("overlaps=0 clipped=0 cut=0" in a, f"no text overlaps or is cut: {where}", a)


# ---------- the fake model provider ----------

def chunk(delta, finish=None, usage=None):
    return json.dumps({"id": "x", "object": "chat.completion.chunk", "created": 0, "model": MODEL, "choices": [{"index": 0, "delta": delta, "finish_reason": finish}], "usage": usage})


def step(events, path="/v1/chat/completions", **more):
    return dict({"path": path, "events": events}, **more)


def said(text):
    return step([chunk({"role": "assistant", "content": text}), chunk({}, "stop"), "[DONE]"])


def called(name, arguments, cached=None):
    usage = {"prompt_tokens": 2000, "completion_tokens": 1, "total_tokens": 2001}
    if cached is not None:
        usage["prompt_tokens_details"] = {"cached_tokens": cached}
    return step([chunk({"tool_calls": [{"index": 0, "id": "c1", "type": "function", "function": {"name": name, "arguments": ""}}]}),
                 chunk({"tool_calls": [{"index": 0, "function": {"arguments": json.dumps(arguments)}}]}),
                 chunk({}, "tool_calls", usage), "[DONE]"])


def listing():
    return {"path": "/v1/models", "body": json.dumps({"data": [{"id": MODEL, "context_window": 128000}]})}


def passing():
    return [listing(), said("ok"), called("report_ok", {"word": "ok"}), called("report_ok", {"word": "ok"}, 1024),
            called("bash", {"command": "printf ok > muya-test.txt"}), said("done")]


def stream_held():
    return step([chunk({"role": "assistant", "content": "working"})], then="hang")


class Fake:
    def __init__(self, name, steps):
        script, port, self.log = f"{WORK}/{name}.json", f"{WORK}/{name}.port", f"{WORK}/{name}.log"
        write(script, json.dumps(steps))
        procs.append(subprocess.Popen([NATIVE + "/target/debug/model-provider-fixture", "--script", script, "--port-file", port, "--log", self.log]))
        assert until(lambda: os.path.exists(port)), "the fake provider did not start"
        self.port = open(port).read()

    def of(self, kind):
        try:
            with open(self.log) as f:
                return [e for e in map(json.loads, f) if e["kind"] == kind]
        except OSError:
            return []

    def url(self, host="127.0.0.1", path="/v1"):
        return f"http://{host}:{self.port}{path}"


# ---------- the throwaway home and the stack ----------

def prepare():
    write(HOME + "/.profile", 'PATH="$HOME/bin:$PATH"; export PATH\n')
    write(HOME + "/bin/claude", r'''#!/bin/sh
if [ "$1" = --help ]; then echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0; fi
if [ "$1" = agents ]; then echo '[]'; exit 0; fi
settings=; prev=
for a in "$@"; do [ "$prev" = --settings ] && settings=$a; prev=$a; done
case "$*" in *"auth status"*)
  if [ -n "$settings" ] && grep -q apiKeyHelper "$settings"; then echo '{"loggedIn":true}'; exit 0; fi
  if [ -f "$HOME/signed-out" ]; then echo '{"loggedIn":false,"authMethod":"none"}'; exit 1; fi
  echo '{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max"}'; exit 0;;
esac
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'; echo '{"type":"result","subtype":"success","is_error":false,"result":"from claude"}';; esac
done
''', 0o755)
    write(HOME + "/bin/codex", "#!/bin/sh\nexit 1\n", 0o755)
    for at in ("/bin/opencode", "/.opencode/bin/opencode"):
        write(HOME + at, "#!/bin/sh\necho '[]'\n", 0o755)
    write(HOME + "/bin/open", "#!/bin/sh\nexit 0\n", 0o755)
    bundle = STATE + "/pi/app-1.11.0/node_modules/@earendil-works/pi-coding-agent/dist/bundle"
    with open(NATIVE + "/crates/muyad/tests/fixtures/pi_standin.mjs") as f:
        write(bundle + "/cli.js", f.read())
    write(bundle + "/package.json", '{"type":"module"}')
    os.makedirs(HOME + "/project", exist_ok=True)


def spawn(name, argv, env):
    log = open(f"{WORK}/{name}.log", "ab")
    p = subprocess.Popen(argv, env=env, stdout=log, stderr=log)
    procs.append(p)
    return p


def stack(more=None):
    for n in ("m.sock", "p.sock", "b.sock", "app.sock"):
        if os.path.exists(f"{WORK}/{n}"):
            os.remove(f"{WORK}/{n}")
    base = {"HOME": HOME, "TMPDIR": WORK, "SHELL": "/bin/sh"}
    ptyd = spawn("ptyd", [NATIVE + "/target/debug/muya-ptyd", "--socket", WORK + "/p.sock"], dict(base, PATH="/usr/bin:/bin", MUYA_PTYD_EXIT_WITH_PARENT="1"))
    assert until(lambda: os.path.exists(WORK + "/p.sock")), "ptyd"
    env = dict(base, PATH=f"{HOME}/bin:/usr/bin:/bin:{NODEDIR}", MUYA_SSH_BROKER_SOCK=WORK + "/b.sock", MUYA_TEST_NO_SCROLLBACK_KEY="1", MUYA_TEST_NO_INVENTORY="1", **(more or {}))
    daemon = spawn("muyad", [NATIVE + "/target/debug/muyad", "--socket", WORK + "/m.sock", "--ptyd", WORK + "/p.sock", "--broker", "--state-dir", STATE], env)
    assert until(lambda: os.path.exists(WORK + "/m.sock")), "muyad"
    app = spawn("app", [NATIVE + "/app/build/MuyaNative.app/Contents/MacOS/MuyaNative"], {"HOME": HOME, "TMPDIR": WORK, "PATH": f"{HOME}/bin:/usr/bin:/bin", "MUYA_SOCKET": WORK + "/m.sock", "MUYA_DEBUG_SOCKET": APP})
    assert until(lambda: os.path.exists(APP)), "the app never bound its debug socket"
    assert until(lambda: dbg("rail Agents").startswith("ok")), "no Agents page"
    return [app, daemon, ptyd]


def stop(running):
    for p in running:
        p.terminate()
    for p in running:
        try:
            p.wait(5)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()


def unlock_with_master():
    assert until(lambda: "unlockSheet" in cfg()), "no unlock sheet"
    dbg("cfg-master " + MASTER)
    return until(lambda: "unlockSheet" not in cfg())


def fill(name, url, key=KEY, model=MODEL):
    dbg("cfg-add")
    for command in (f"name {name}", f"address {url}", f"key {key}", f"model 0 {model}"):
        dbg("cfg-form " + command)


# ---------- the checks ----------

def main_checks():
    first = Fake("first", [listing(), listing(), {"path": "/v1/chat/completions", "status": 400, "body": '{"error":{"message":"Unsupported parameter: \'max_tokens\'."}}'}]
                 + passing() + [said("FAKE-REPLY-1")])
    other = Fake("other", [dict(listing(), then="hang", body="{"), stream_held()])

    # Ready-made roles with built-in models, before there is any custom one.
    check(until(lambda: len(dbg("bg-roles").split("\n")) == 4), "the Agents view", dbg("bg-roles"))
    check(cfg()["view"] == "agents" and cfg()["hint"] == "", "no hint while what is needed is ready", cfg()["hint"])
    dbg("cfg-view config")
    check(until(lambda: cfg()["claude"].startswith("Signed in|")), "Configuration shows the moved connection rows", cfg()["claude"])
    check("Claude plans work through Claude Code. Pi can use Claude only with an API key." in texts(), "AC-35: the sentence of the Claude block", texts())
    check(cfg()["empty"].startswith("No model providers yet.") and cfg()["rows"] == [] and cfg()["defaults"] == ["ChatGPT default"], "the empty state", cfg())
    check(cfg()["waiting"] == [] and cfg()["endEnabled"], "nothing waits; End all model access is there", cfg())
    audits("empty page")
    shots("empty")
    dbg("cfg-scroll bottom")
    shots("empty-bottom")
    dbg("cfg-scroll top")

    # AC-33: only the user's Claude Code settings are signed in.
    write(HOME + "/.claude/settings.json", json.dumps({"apiKeyHelper": "echo dummy-helper", "env": {"ANTHROPIC_BASE_URL": "https://models.example.test"}}))
    write(HOME + "/signed-out", "")
    dbg("cfg-view agents")
    dbg("rail Control")
    dbg("rail Agents")
    dbg("cfg-view config")
    check(until(lambda: "Signed in through your Claude Code settings (models.example.test)" in texts()) and not cfg()["claudeSwitch"], "AC-33: the row says so, and the switch is offered", cfg()["claude"])
    check(cfg()["claude"].startswith("Not used yet|"), "and that it is not used yet", cfg()["claude"])
    shots("claude-settings")
    dbg("cfg-view agents")
    check(until(lambda: "Claude is not ready." in cfg()["hint"]), "the Agents view says in one line that an engine is not ready", cfg()["hint"])
    shots("hint")
    dbg("cfg-view config")
    check(dbg("cfg-claude on") == "ok" and until(lambda: cfg()["claudeSwitch"] and cfg()["claude"].startswith("Signed in|")), "AC-33: with the switch on it is used", cfg())
    dbg("cfg-view agents")
    check(until(lambda: cfg()["hint"] == ""), "the hint is gone", cfg()["hint"])
    dbg("bg-form open")
    dbg("bg-form engine claude")
    check(until(lambda: dbg("bg-form see-pi").split("|")[2] == RULES), "the start form says beside the project's rules why they cannot be combined", dbg("bg-form see-pi"))
    dbg("bg-form name Rules")
    dbg("bg-form task look")
    dbg("bg-form folder " + HOME + "/project")
    dbg("bg-form rules on")
    dbg("bg-form start")
    check(until(lambda: dbg("bg-form error") == RULES), "and a start with both is refused with that text", dbg("bg-form error"))
    shots("start-rules")
    dbg("bg-form cancel")
    dbg("cfg-view config")
    dbg("cfg-claude off")
    os.remove(HOME + "/signed-out")
    os.remove(HOME + "/.claude/settings.json")
    check(until(lambda: not cfg()["claudeSwitch"]), "the switch goes off again", cfg())

    # AC-67, first half: a role with a built-in model, saved before any custom model exists.
    dbg("cfg-view agents")
    dbg("bg-role Recheck edit")
    for command in ("pi openai/example-large", "engine 0", "save"):
        dbg("bg-role - " + command)
    check(until(lambda: "openai/example-large" in dbg("bg-roles") or "changed by you" in dbg("bg-roles")), "Recheck is saved with a built-in model and no engine", dbg("bg-roles"))

    # AC-28 and AC-25: add by hand.
    dbg("cfg-view config")
    check(dbg("cfg-add") == "ok" and until(lambda: form().get("title") == "Add provider"), "Add provider opens the form", cfg())
    f = form()
    check(f["key"] == "empty" and f["keyEnabled"] and not f["plainShown"] and f["errors"] == {}, "an empty form", f)
    dbg("cfg-form save")
    check(until(lambda: set(form()["errors"]) == {"name", "baseUrl", "models"}), "what is missing is said below each field", form().get("errors"))
    shots("form-errors")
    for command in ("name Example proxy", "address ftp://nowhere", "key " + KEY):
        dbg("cfg-form " + command)
    dbg("cfg-form address " + first.url())
    check(form()["plainShown"] and form()["key"] == "set", "plain HTTP shows its tick", form())
    check(first.of("request") == [], "AC-28: nothing was sent by opening the page, opening the form or typing", first.of("request"))
    dbg("cfg-form load")
    check(until(lambda: form()["loaded"] == [MODEL]), "Load models lists the server's models", form())
    check([r["path"] for r in first.of("request")] == ["/v1/models"], "AC-28: the click sent the one request", first.of("request"))
    check(dbg("cfg-form tick " + MODEL) == "ok" and form()["models"][0].startswith(MODEL), "a ticked model fills the row", form()["models"])
    dbg("cfg-form advanced")
    dbg("cfg-form scroll advanced")
    check(form()["advanced"], "Advanced unfolds", form())
    shots("form-advanced")
    dbg("cfg-form advanced")
    dbg("cfg-form header x-team " + HEADER)
    dbg("cfg-form scroll headers")
    shots("form-filled")
    audits("provider form")
    dbg("cfg-form test")
    check(until(lambda: "Use max_completion_tokens for maxTokensField and test again" in form()["test"]), "a failed check says why and offers the change", form().get("test"))
    check("Streamed answer: failed" in form()["test"] and "Model list: passed" in form()["test"], "check by check", form()["test"])
    dbg("cfg-form scroll test")
    shots("form-test-failed")
    dbg("cfg-form suggest")
    check(until(lambda: "Agent turn with Pi: passed" in form()["test"] and "Tool call: passed" in form()["test"], 40), "one click applies it and all checks pass", form().get("test"))
    check("1024 cached tokens" in form()["test"] and form()["compat"] == {"maxTokensField": "max_completion_tokens"}, "with the setting kept", form())
    dbg("cfg-form scroll test")
    shots("form-test-passed")
    requests = len(first.of("request"))

    # The Password Store does not exist yet.
    dbg("cfg-form save")
    check(until(lambda: "Password Store" in form()["summary"] + form()["errors"].get("key", "")), "saving a key needs the Password Store", form())
    check(form()["key"] == "set", "the typed key stays for the second try", form()["key"])
    shots("form-vault")
    dbg("cfg-form unlock")
    check(until(lambda: "unlockSheet" in cfg()), "the form offers to set it up", cfg())
    check(unlock_with_master(), "the Password Store is made", cfg())
    dbg("cfg-form save")
    check(until(lambda: "form" not in cfg()) and until(lambda: row("Example proxy").get("state") == "ready"), "saved: the form is gone and the row is Ready", cfg())
    check(len(first.of("request")) == requests, "AC-28: saving sends nothing", len(first.of("request")) - requests)
    r = row("Example proxy")
    check(f"127.0.0.1:{first.port}" in r["text"] and "1 model" in r["text"], "the row shows host, format and number of models", r["text"])

    # AC-67, the dialog.
    choice = f"Example proxy · {MODEL}"
    check(choice in cfg()["defaults"], "the custom model is in the default list", cfg()["defaults"])
    check(dbg("cfg-default " + choice) == "ok" and until(lambda: "ask" in cfg()), "choosing it asks first", cfg())
    ask = cfg()["ask"]
    want = "Agents on automatic then use Pi with this model, never Claude, except roles with their own custom model.\nThis also replaces the model saved in: Recheck."
    check(ask["message"] == want and ask["confirm"] == "Use this model", "AC-67: the two sentences", ask)
    check(cfg()["default"].startswith("ChatGPT default|"), "and nothing changed yet", cfg()["default"])
    shots("default-dialog")
    dbg("cfg-ask cancel")
    check("ask" not in cfg() and cfg()["default"].startswith("ChatGPT default|"), "Cancel leaves it", cfg()["default"])
    # A second role with a custom model of its own is not named.
    dbg("cfg-view agents")
    dbg("bg-role Worker edit")
    custom_id = f"{row('Example proxy')['id']}/{MODEL}"
    dbg("bg-role - pi " + custom_id)
    dbg("bg-role - save")
    check(until(lambda: f"Example proxy · {MODEL}" in dbg("bg-roles")), "a role row names the custom model by its provider", dbg("bg-roles"))
    dbg("cfg-view config")
    until(lambda: dbg("cfg-default " + choice) == "ok")
    check(until(lambda: cfg().get("ask", {}).get("message") == want), "AC-67: a role with its own custom model is not named", cfg().get("ask"))
    dbg("cfg-ask confirm")
    check(until(lambda: cfg()["default"].startswith(choice + "|")), "AC-25: it is the default", cfg()["default"])

    # AC-25: an agent with it.
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    check(until(lambda: f"Default model ({choice})" in dbg("bg-form pi-model x")), "the start form names the custom default", dbg("bg-form pi-model x"))
    dbg("bg-form pi-model " + choice)
    check("model of your own provider" in dbg("bg-form see-pi"), "a custom model needs no ChatGPT sign-in", dbg("bg-form see-pi"))
    shots("start-custom")
    for k, v in (("name", "Sums"), ("task", "hello"), ("folder", HOME + "/project")):
        dbg(f"bg-form {k} {v}")
    dbg("bg-form start")
    check(until(lambda: card("Sums").get("body") == "FAKE-REPLY-1", 40), "AC-25: the card shows the fake provider's answer", card("Sums") or dbg("bg-form error"))
    check(card("Sums")["engine"] == f"Pi · Example proxy · {MODEL}", "the card shows Pi, the provider and the model", card("Sums").get("engine"))
    check(first.of("request")[-1]["headers"].get("authorization") == "Bearer " + KEY, "the key reached the server")
    shots("card")

    # AC-31 and AC-32: editing.
    dbg("cfg-view config")
    check(dbg("cfg-press edit Example proxy") == "ok" and until(lambda: form().get("title") == "Edit provider"), "Edit opens", cfg())
    f = form()
    check(f["key"] == "empty" and f["keyHint"] == "Leave empty to keep the stored key" and f["headers"] == [{"name": "x-team", "value": "empty"}], "AC-32: the key and header fields are empty", f)
    shots("form-edit")
    dbg(f"cfg-form address {first.url('localhost')}")
    dbg("cfg-form save")
    check(until(lambda: "key" in form()["errors"]), "AC-31: another host without the key is refused below the key", form())
    shots("form-host-changed")
    dbg("cfg-form cancel")
    check(until(lambda: "form" not in cfg()) and f"127.0.0.1:{first.port}" in row("Example proxy")["text"], "and nothing changed", row("Example proxy"))

    # Another provider, without a key: it waits.
    fill("Second proxy", other.url(), key="")
    dbg("cfg-form save")
    check(until(lambda: row("Second proxy").get("state") == "needs_key"), "saved without a key", cfg())
    check(row("Second proxy")["text"].split("|")[1] == "Needs a key" and any(w.startswith("Second proxy|Needs a key.") for w in cfg()["waiting"]), "it waits for one", cfg()["waiting"])
    shots("providers")
    dbg("cfg-scroll bottom")
    shots("providers-bottom")
    dbg("cfg-scroll top")
    check(dbg("cfg-press waiting Second proxy") == "ok" and until(lambda: cfg().get("review", {}).get("approve")), "Review opens and looks the address up", cfg())
    r = cfg()["review"]
    check(r["address"] == other.url() and r["place"] == "Currently resolves to: this Mac" and r["warning"] and r["key"] == "empty" and r["reject"] == "Remove provider", "the address first, the place, the warning, an empty key", r)
    shots("review")
    audits("review")
    dbg("cfg-review approve")
    check(until(lambda: cfg().get("review", {}).get("error")), "approval without the key is refused", cfg().get("review"))
    dbg("cfg-review key " + KEY)
    dbg("cfg-review approve")
    check(until(lambda: "review" not in cfg()) and until(lambda: row("Second proxy").get("state") == "ready"), "with the key it is ready", cfg())

    # Test and cancel from the row.
    check(dbg("cfg-press test Second proxy") == "ok" and until(lambda: "Cancel test" in row("Second proxy")["text"]), "a test from the row can be cancelled", row("Second proxy"))
    shots("row-testing")
    dbg("cfg-press cancel-test Second proxy")
    check(until(lambda: "Model list: skipped" in row("Second proxy")["text"] and "Cancel test" not in row("Second proxy")["text"]), "cancelled", row("Second proxy"))

    # Locked.
    dbg("cfg-lock")
    check(until(lambda: cfg()["unlock"] and "locked" in cfg()["banner"]), "locked: one line with Unlock", cfg()["banner"])
    check(row("Second proxy")["state"] == "locked" and "Password Store locked" in row("Second proxy")["text"] and cfg()["endEnabled"], "the rows say so; End all model access still works", cfg())
    shots("locked")
    check(dbg("cfg-press edit Example proxy") == "ok" and until(lambda: "form" in cfg()), "a locked provider can still be edited", cfg())
    dbg("cfg-form name Renamed proxy")
    dbg("cfg-form save")
    check(until(lambda: "form" not in cfg()) and until(lambda: row("Renamed proxy").get("state") == "locked"), "AC-31: a new name needs no key and no unlock", cfg())
    check(dbg("cfg-unlock") == "ok" and unlock_with_master() and until(lambda: cfg()["banner"] == "" and row("Renamed proxy").get("state") == "ready"), "Unlock brings them back", cfg())

    # AC-31: a new path keeps the key.
    before = len(first.of("request"))
    dbg("cfg-press edit Renamed proxy")
    dbg(f"cfg-form address {first.url(path='/v2')}")
    dbg("cfg-form save")
    until(lambda: cfg().get("ask") or "form" not in cfg())
    if cfg().get("ask"):
        ask = cfg()["ask"]
        check(ask["confirm"] == "Close them and save" and "Sums" in ask["message"], "a change under a running agent names it and asks", ask)
        shots("in-use-save")
        dbg("cfg-ask confirm")
    else:
        check(False, "a change under a running agent names it and asks", cfg())
    check(until(lambda: "form" not in cfg()) and until(lambda: row("Renamed proxy").get("state") == "ready"), "AC-31: a new path needs no key", cfg())
    dbg("cfg-press test Renamed proxy")
    check(until(lambda: any(r["path"].startswith("/v2/") for r in first.of("request")[before:])), "the test asks the new path", first.of("request")[before:])
    check(first.of("request")[-1]["headers"].get("authorization") == "Bearer " + KEY, "AC-31: with the stored key")

    # AC-29: switch off cuts a running stream; removal in use names the agents.
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    until(lambda: f"Second proxy · {MODEL}" in dbg("bg-form pi-model x"))
    dbg(f"bg-form pi-model Second proxy · {MODEL}")
    for k, v in (("name", "Holder"), ("task", "hold on"), ("folder", HOME + "/project")):
        dbg(f"bg-form {k} {v}")
    dbg("bg-form start")
    check(until(lambda: other.of("event"), 30), "an agent is in the middle of a stream", card("Holder") or dbg("bg-form error"))
    dbg("cfg-view config")
    check(dbg("cfg-press remove Second proxy") == "ok" and until(lambda: "ask" in cfg()), "Remove asks", cfg())
    dbg("cfg-ask confirm")
    check(until(lambda: cfg().get("ask", {}).get("confirm") == "Close them and remove") and "Holder" in cfg()["ask"]["message"], "AC-29: in use, with the agent's name", cfg().get("ask"))
    check(row("Second proxy") != {} and card("Holder").get("state") != "Closed", "and nothing was removed", row("Second proxy"))
    shots("in-use-remove")
    dbg("cfg-ask cancel")
    closed = len(other.of("close"))
    started = time.monotonic()
    dbg("cfg-press toggle Second proxy")
    check(until(lambda: len(other.of("close")) > closed, 3) and time.monotonic() - started < 2, "AC-29: switching off needs no question and cuts the stream", other.of("close"))
    check("ask" not in cfg() and until(lambda: row("Second proxy")["state"] == "disabled"), "the row says switched off", row("Second proxy"))
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    check(until(lambda: f"Second proxy · {MODEL} (switched off)" in dbg("bg-form see-pi").split("|")[3]), "it stays in the model list with its reason, not to be chosen", dbg("bg-form see-pi"))
    dbg("bg-form cancel")
    dbg("cfg-view config")
    dbg("cfg-press remove Second proxy")
    dbg("cfg-ask confirm")
    check(until(lambda: cfg().get("ask", {}).get("confirm") == "Close them and remove"), "an open agent still counts after the switch", cfg().get("ask"))
    dbg("cfg-ask confirm")
    check(until(lambda: not row("Second proxy")) and until(lambda: card("Holder").get("state") == "Closed"), "AC-29: the agent is closed and the provider removed", card("Holder"))

    # Narrow window.
    size = dbg("window 760 600")
    dbg("cfg-scroll top")
    shots("narrow")
    audits("narrow page")
    dbg("cfg-scroll bottom")
    shots("narrow-bottom")
    dbg("cfg-scroll top")
    dbg("cfg-add")
    shots("narrow-form")
    dbg("cfg-form cancel")
    dbg("cfg-view agents")
    shots("narrow-agents")
    print("window", size, flush=True)

    # End all model access, asked once.
    dbg("cfg-view config")
    check(dbg("cfg-end") == "ok" and until(lambda: "ask" in cfg()), "End all model access asks once", cfg())
    check(cfg()["ask"]["message"] == "Agents that use a model provider lose access at once. Providers with a key need an unlock before they work again.", "with the sentence of §8", cfg()["ask"])
    shots("narrow-end-access")
    dbg("cfg-ask cancel")
    dbg("window 1200 800")
    return first.port


def outside_checks():
    """An edit of the settings file while the daemon is down."""
    dbg("cfg-view config")
    check(until(lambda: cfg()["unlock"]), "after a restart the Password Store is locked", cfg())
    dbg("cfg-unlock")
    unlock_with_master()
    check(until(lambda: row("Renamed proxy").get("state") == "changed_outside") and any("Changed outside Muya" in w for w in cfg()["waiting"]), "an address changed outside Muya waits for a review", cfg())
    shots("changed-outside")
    dbg("window 760 600")
    dbg("cfg-press review Renamed proxy")
    until(lambda: cfg().get("review", {}).get("approve"))
    r = cfg().get("review", {})
    check(r.get("address", "").startswith("http://127.0.0.1:9/") and r.get("key") == "empty" and r.get("reject") == "Remove provider", "the review shows the changed address first and no key", r)
    shots("narrow-review")
    dbg("cfg-review key " + KEY)
    dbg("cfg-review approve")
    check(until(lambda: "header values" in cfg().get("review", {}).get("error", "")), "the header values are asked for again", cfg().get("review"))
    dbg("cfg-review headers " + HEADER)
    dbg("cfg-review approve")
    check(until(lambda: row("Renamed proxy").get("state") == "ready"), "approved with key and header values, it is used again", cfg().get("review") or row("Renamed proxy"))
    dbg("window 1200 800")

    # Copy from Password Store: the daemon copies the value, the app never has it.
    stored = Fake("stored", [listing()])
    dbg("cfg-secret Team-key " + STORED)
    fill("Stored proxy", stored.url(), key="")
    until(lambda: dbg("cfg-form copy") == "ok" and until(lambda: "ask" in cfg(), 2))
    shots("copy-from-store")
    dbg("cfg-ask confirm")
    check(until(lambda: form().get("key") == "from-store" and not form()["keyEnabled"]), "an entry of the Password Store is chosen; the key field stays empty", form())
    dbg("cfg-form save")
    check(until(lambda: row("Stored proxy").get("state") == "ready"), "saved with the entry", cfg())
    dbg("cfg-press test Stored proxy")
    check(until(lambda: stored.of("request") and stored.of("request")[0]["headers"].get("authorization") == "Bearer " + STORED), "the stored value reaches the server", len(stored.of("request")))

    # Removing the default offers another one.
    dbg("cfg-press remove Renamed proxy")
    until(lambda: "ask" in cfg())
    offered = dbg("cfg-ask pick 2")
    check("default for Pi" in cfg()["ask"]["message"] and offered == f"Keep it, shown as model missing|Use ChatGPT default|Use Stored proxy · {MODEL}", "removing the default says so and offers another", offered)
    shots("remove-default")
    dbg("cfg-ask confirm")
    until(lambda: cfg().get("ask") or not row("Renamed proxy"), 5)
    if cfg().get("ask"):
        dbg("cfg-ask confirm")
    check(until(lambda: not row("Renamed proxy") and cfg()["default"].startswith(f"Stored proxy · {MODEL}|")), "and the chosen one is the default", cfg()["default"])


def newer_checks():
    """Settings made by a newer Muya are shown and not changed."""
    dbg("cfg-view config")
    check(until(lambda: cfg()["banner"] == "These settings were made by a newer Muya, so nothing can be changed here." and not cfg()["unlock"]), "a newer file says why it is read-only", cfg()["banner"])
    check(dbg("cfg-add").startswith("error") and not cfg()["claudeSwitchEnabled"] and all(r["buttons"] == [] for r in cfg()["rows"]), "and nothing can be changed", cfg())
    check(cfg()["empty"] == "" and cfg()["default"].endswith("|"), "and it claims neither an empty list nor a lost default", cfg())
    shots("newer-file")


def idle_checks():
    """AC-68: an idle lock while an agent is in the middle of a stream."""
    fake = Fake("idle", [stream_held(), said("unreached")])
    dbg("cfg-view config")
    check(until(lambda: cfg()["unlock"]), "after a restart the Password Store is locked", cfg())
    dbg("cfg-unlock")
    unlock_with_master()
    fill("Idle proxy", fake.url())
    dbg("cfg-form save")
    check(until(lambda: row("Idle proxy").get("state") == "ready"), "a provider with a key", cfg())
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    until(lambda: f"Idle proxy · {MODEL}" in dbg("bg-form pi-model x"))
    dbg(f"bg-form pi-model Idle proxy · {MODEL}")
    for k, v in (("name", "Waiter"), ("task", "wait here"), ("folder", HOME + "/project")):
        dbg(f"bg-form {k} {v}")
    dbg("bg-form start")
    check(until(lambda: fake.of("event"), 30), "the agent is in the middle of a stream", card("Waiter") or dbg("bg-form error"))
    dbg("cfg-view config")
    check(until(lambda: cfg()["unlock"], 40), "the idle lock comes while the stream runs", cfg()["banner"])
    check(fake.of("close") == [] and cfg()["endEnabled"], "AC-68: End all model access is enabled", fake.of("close"))
    dbg("cfg-end")
    until(lambda: "ask" in cfg())
    dbg("cfg-ask confirm")
    check(until(lambda: fake.of("close"), 5), "AC-68: one click and its confirmation close the stream", fake.of("close"))
    dbg("cfg-view agents")
    check(until(lambda: card("Waiter").get("state") != "Working"), "the turn ends", card("Waiter"))
    dbg("bg-type Waiter again")
    dbg("bg-press Waiter send")
    check(until(lambda: "The Password Store was locked, so this agent has no access to Idle proxy." in card("Waiter").get("body", "") + card("Waiter").get("problem", ""), 20), "AC-68: the card says the Password Store is locked", card("Waiter"))
    shots("idle-ended")


try:
    prepare()
    running = stack()
    renamed_port = main_checks()
    check(all(p.poll() is None for p in running), "the app and the daemons are still up")
    stop(running)
    path = STATE + "/agent-config.json"
    with open(path) as fh:
        stored = fh.read()
    assert "/v2" in stored
    write(path, stored.replace(f"127.0.0.1:{renamed_port}/v2", "127.0.0.1:9/v2"), 0o600)
    running = stack()
    outside_checks()
    stop(running)
    with open(path) as fh:
        kept = fh.read()
    newer = json.loads(kept)
    newer["schema"] = 999
    write(path, json.dumps(newer), 0o600)
    running = stack()
    newer_checks()
    stop(running)
    write(path, kept, 0o600)
    running = stack({"MUYA_VAULT_IDLE_SECS": "10", "MUYA_VAULT_IDLE_APP_ONLY": "1"})
    idle_checks()
    check(all(p.poll() is None for p in running), "the app and the daemons are still up")
    # No secret in anything the page reported or a process logged.
    logs = "".join(open(f"{WORK}/{n}.log", errors="replace").read() for n in ("app", "muyad", "ptyd"))
    told = ("".join(seen) + logs).encode()
    holding, files = [], 0
    for root, _, names in os.walk(HOME):
        for n in names:
            at = os.path.join(root, n)
            if os.path.isfile(at):
                files += 1
                with open(at, "rb") as fh:
                    data = fh.read()
                if any(s.encode() in data for s in (KEY, HEADER, MASTER, STORED)):
                    holding.append(os.path.relpath(at, HOME))
    check(not any(s.encode() in told for s in (KEY, HEADER, MASTER, STORED)), "no key, header value, store entry or password in the page's answers or the logs")
    check(files > 5 and holding == [], f"nor in any of the {files} files under the throwaway home", holding)
    user = HOME + "/.claude/settings.json"
    if os.path.exists(user):
        with open(user) as fh:
            print("DIAG settings.json:", json.dumps(json.load(fh))[:600])
except AssertionError as e:
    check(False, f"the run stopped: {e}")
finally:
    stop(procs)
print(f"verify-agent-configuration: {fails} failure(s)", flush=True)
sys.exit(1 if fails else 0)
