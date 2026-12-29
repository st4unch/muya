"""Checks of verify-agent-configuration.sh: the Configuration page through the app's debug socket. It owns the processes it starts."""
import json
import os
import re
import signal
import socket
import subprocess
import sys
import time

NATIVE, WORK, SHOTS, NODEDIR = sys.argv[1:]
# Other binaries than those of the last build, as in the other checks.
BINS = os.environ.get("MUYA_BIN_DIR") or NATIVE + "/target/debug"
HOME = WORK + "/home"
STATE = HOME + "/Library/Application Support/Muya"
MODEL = "example-model"
KEY = "-".join(["dummy", "key", "sentinel", "4711"])
HEADER = "dummy-header-sentinel-4711"
MASTER = "dummy-master-sentinel-4711"
STORED = "dummy-store-sentinel-4711"
# Written literally into the made-up client files of the import: Muya must copy it nowhere.
IMPORTED = "dummy-import-sentinel-4711"
MAIN_HOME, MAIN_STATE = HOME, STATE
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


def checked(path="/v1"):
    """What a server that works answers to the check before a save or an approval."""
    return [dict(s, path=s["path"].replace("/v1", path)) for s in (listing(), said("ok"), called("report_ok", {"word": "ok"}), called("report_ok", {"word": "ok"}))]


def passing():
    return [listing(), said("ok"), called("report_ok", {"word": "ok"}), called("report_ok", {"word": "ok"}, 1024),
            called("bash", {"command": "printf ok > muya-test.txt"}), said("done")]


def stream_held():
    return step([chunk({"role": "assistant", "content": "working"})], then="hang")


class Fake:
    def __init__(self, name, steps):
        script, port, self.log = f"{WORK}/{name}.json", f"{WORK}/{name}.port", f"{WORK}/{name}.log"
        write(script, json.dumps(steps))
        procs.append(subprocess.Popen([BINS + "/model-provider-fixture", "--script", script, "--port-file", port, "--log", self.log]))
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
if [ "$1" = agents ]; then cat "$HOME/registry" 2>/dev/null || echo '[]'; exit 0; fi
settings=; prev=
for a in "$@"; do [ "$prev" = --settings ] && settings=$a; prev=$a; done
case "$*" in *"auth status"*)
  if [ -n "$settings" ] && grep -q apiKeyHelper "$settings"; then echo '{"loggedIn":true}'; exit 0; fi
  if [ -f "$HOME/signed-out" ]; then echo '{"loggedIn":false,"authMethod":"none"}'; exit 1; fi
  echo '{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max"}'; exit 0;;
esac
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *PROVIDERCALLS*) SIDECAR --agent < "$HOME/calls" > "$HOME/agent-out" 2>/dev/null;; esac
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'; echo '{"type":"result","subtype":"success","is_error":false,"result":"from claude"}';; esac
done
'''.replace("SIDECAR", f"'{BINS}/muya-ssh-mcp'"), 0o755)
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
    ptyd = spawn("ptyd", [BINS + "/muya-ptyd", "--socket", WORK + "/p.sock"], dict(base, PATH="/usr/bin:/bin", MUYA_PTYD_EXIT_WITH_PARENT="1"))
    assert until(lambda: os.path.exists(WORK + "/p.sock")), "ptyd"
    env = dict(base, PATH=f"{HOME}/bin:/usr/bin:/bin:{NODEDIR}", MUYA_SSH_BROKER_SOCK=WORK + "/b.sock", MUYA_TEST_NO_SCROLLBACK_KEY="1", MUYA_TEST_NO_INVENTORY="1", **(more or {}))
    daemon = spawn("muyad", [BINS + "/muyad", "--socket", WORK + "/m.sock", "--ptyd", WORK + "/p.sock", "--broker", "--state-dir", STATE], env)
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
                 + passing() + checked() + checked() + [said("FAKE-REPLY-1")] + checked("/v2"))
    other = Fake("other", checked() + [dict(listing(), then="hang", body="{"), stream_held()])

    # Ready-made roles with built-in models, before there is any custom one.
    check(until(lambda: len(dbg("bg-roles").split("\n")) == 4), "the Agents view", dbg("bg-roles"))
    check(cfg()["view"] == "agents" and cfg()["hint"] == "", "no hint while what is needed is ready", cfg()["hint"])
    dbg("cfg-view config")
    check(until(lambda: cfg()["claude"].startswith("Signed in|")), "Configuration shows the moved connection rows", cfg()["claude"])
    check("Claude plans work through Claude Code. Pi can use Claude only with an API key." in texts(), "AC-35: the sentence of the Claude block", texts())
    check(until(lambda: cfg()["empty"].startswith("No model providers yet.")) and cfg()["rows"] == [] and cfg()["defaults"] == ["ChatGPT default"], "the empty state", cfg())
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
    check(len(first.of("request")) == requests + 8, "each Save asked the server first, with four requests", len(first.of("request")) - requests)
    r = row("Example proxy")
    check("Test passed, without a turn of Pi." in r["text"], "AC-21: what the check found is kept", r["text"])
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
    requests = len(first.of("request"))
    dbg("cfg-form save")
    check(until(lambda: "form" not in cfg()) and until(lambda: row("Renamed proxy").get("state") == "locked"), "AC-31: a new name needs no key and no unlock", cfg())
    check(len(first.of("request")) == requests, "AC-22: and asks the server nothing", len(first.of("request")) - requests)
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

    # AC-21: a server that does not pass the check.
    broken = Fake("broken", [{"path": "/v1/models", "status": 401, "body": "{}"}, {"path": "/v1/chat/completions", "status": 401, "body": "{}"}])
    fill("Broken proxy", broken.url())
    dbg("cfg-form save")
    check(until(lambda: form().get("off") and form()["summary"].startswith("The server did not pass the check, so nothing was saved. The server refused the sign-in.")), "AC-21: a failed check says why and offers to save it switched off", form())
    check(not row("Broken proxy") and form()["key"] == "set" and form()["save"] == "Save", "and nothing was stored", (row("Broken proxy"), form()))
    check(form()["offInView"], "the button for it is in view without scrolling", form())
    shots("form-check-failed")
    audits("a failed check")
    asked = len(broken.of("request"))
    check(dbg("cfg-form off") == "ok" and until(lambda: row("Broken proxy").get("state") == "disabled") and "form" not in cfg(), "AC-21: Save switched off stores it off", cfg())
    check(len(broken.of("request")) == asked, "without asking again", len(broken.of("request")) - asked)
    dbg("cfg-press remove Broken proxy")
    until(lambda: "ask" in cfg())
    dbg("cfg-ask confirm")
    check(until(lambda: not row("Broken proxy")), "it is removed again", cfg())

    # AC-29: switch off cuts a running stream; removal in use names the agents.
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    until(lambda: f"Second proxy · {MODEL}" in dbg("bg-form pi-model x"))
    dbg(f"bg-form pi-model Second proxy · {MODEL}")
    for k, v in (("name", "Holder"), ("task", "hold on"), ("folder", HOME + "/project")):
        dbg(f"bg-form {k} {v}")
    events = len(other.of("event"))   # those of the check at the approval
    dbg("bg-form start")
    check(until(lambda: len(other.of("event")) > events, 30), "an agent is in the middle of a stream", card("Holder") or dbg("bg-form error"))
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
    check(until(lambda: review().get("off")) and "nothing was saved" in review()["error"] and row("Renamed proxy")["state"] == "changed_outside", "AC-21: nothing listens there, so it is not approved", cfg().get("review"))
    check(review()["offInView"], "the button for it is in view in a small window", review())
    shots("narrow-review-check-failed")
    audits("narrow review, failed check")
    dbg("cfg-review off")
    check(until(lambda: row("Renamed proxy").get("state") == "disabled"), "it can be approved switched off", row("Renamed proxy"))
    dbg("cfg-press toggle Renamed proxy")
    check(until(lambda: row("Renamed proxy").get("state") == "ready"), "approved with key and header values, it is used again", cfg().get("review") or row("Renamed proxy"))
    dbg("window 1200 800")

    # Copy from Password Store: the daemon copies the value, the app never has it.
    stored = Fake("stored", checked() + [listing()])
    dbg("cfg-secret Team-key " + STORED)
    fill("Stored proxy", stored.url(), key="")
    # A locked store asks for the unlock and then shows the list, without a second click.
    dbg("cfg-lock")
    until(lambda: cfg()["unlock"])
    dbg("cfg-form copy")
    check(unlock_with_master() and until(lambda: "ask" in cfg()), "a locked store is unlocked first, then its entries are offered", form())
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
    fake = Fake("idle", checked() + [stream_held(), said("unreached")])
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
    events, closed = len(fake.of("event")), len(fake.of("close"))   # those of the check at the save
    dbg("bg-form start")
    check(until(lambda: len(fake.of("event")) > events, 30), "the agent is in the middle of a stream", card("Waiter") or dbg("bg-form error"))
    dbg("cfg-view config")
    check(until(lambda: cfg()["unlock"], 40), "the idle lock comes while the stream runs", cfg()["banner"])
    check(len(fake.of("close")) == closed and cfg()["endEnabled"], "AC-68: End all model access is enabled", fake.of("close"))
    dbg("cfg-end")
    until(lambda: "ask" in cfg())
    dbg("cfg-ask confirm")
    check(until(lambda: len(fake.of("close")) > closed, 5), "AC-68: one click and its confirmation close the stream", fake.of("close"))
    dbg("cfg-view agents")
    check(until(lambda: card("Waiter").get("state") != "Working"), "the turn ends", card("Waiter"))
    dbg("bg-press Waiter open")
    dbg("bg-type Waiter again")
    dbg("bg-press Waiter send")
    asked = len(fake.of("request"))
    check(until(lambda: "password store is locked" in card("Waiter").get("refusal", ""), 20), "AC-68: the card says the Password Store is locked", card("Waiter"))
    check(card("Waiter").get("draft") == "again" and len(fake.of("request")) == asked, "and keeps the text, and nothing was sent", card("Waiter"))
    shots("idle-ended")


# ---------- import and an agent's proposals ----------

HOST = "models.example.test"
NOTE = "Approve me: [here](https://evil.example.test/x) **now** <b>x</b>"
CHANGED = "This changed after it was shown. Review it again."
CLIENT_FILES = (".codex/config.toml", ".config/opencode/opencode.json", ".claude/settings.json")


def use_home(name):
    global HOME, STATE
    HOME = f"{WORK}/{name}"
    STATE = HOME + "/Library/Application Support/Muya"


def review():
    return cfg().get("review", {})


def imported():
    return cfg().get("import", {})


def open_import(sign):
    dbg("cfg-import open")
    check(until(lambda: any(sign in t for t in imported().get("texts", []))), "Import opens and lists what was found", cfg().get("import"))
    return imported()


def lookups():
    try:
        with open(WORK + "/dns.json.log") as f:
            return len(f.read().split())
    except OSError:
        return 0


def resolve(*addresses):
    write(WORK + "/dns.json", json.dumps({HOST: list(addresses)}))


def session_tab():
    """A shell in a tab of the app, listed by the stand-in claude as a session: a verified tab agent."""
    out = dbg("new " + HOME + "/project")
    assert out.startswith("ok "), out
    dbg("select " + out.split()[1])
    time.sleep(1.0)
    dbg("type " + json.dumps(f"echo $$ > {HOME}/tab.pid\n"))
    assert until(lambda: os.path.getsize(HOME + "/tab.pid") > 1), "the tab's shell never answered"
    pid = int(open(HOME + "/tab.pid").read())
    write(HOME + "/registry", json.dumps([{"sessionId": "sess-docs", "pid": pid, "kind": "interactive", "cwd": HOME + "/project", "name": "docs tab", "status": "idle"}]))
    # From here the shell runs what is put into its home, so nothing has to be typed while a sheet is open. The shell of a stack before
    # this one can still be there, and has another home.
    write(WORK + "/loop.sh", f'while [ -d {WORK} ]; do for f in {HOME}/run*.sh; do [ -f "$f" ] || continue; sh "$f"; rm -f "$f"; done; sleep 0.1; done\n')
    dbg("type " + json.dumps(f"sh {WORK}/loop.sh\n"))
    dbg("rail Agents")


def propose(n, arguments):
    return tool(n, "model_provider_propose", arguments)


def tool(n, name, arguments):
    """A tool through the real MCP sidecar, run inside the tab."""
    call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}
    write(f"{WORK}/call{n}", json.dumps(call) + "\n")
    command = f"HOME='{HOME}' MUYA_SSH_BROKER_SOCK='{WORK}/b.sock' '{BINS}/muya-ssh-mcp' < {WORK}/call{n} > {WORK}/said{n}.part 2>/dev/null; mv {WORK}/said{n}.part {WORK}/said{n}"
    write(f"{HOME}/run{n}.part", command + "\n")
    os.rename(f"{HOME}/run{n}.part", f"{HOME}/run{n}.sh")
    if not until(lambda: os.path.exists(f"{WORK}/said{n}"), 30):
        check(False, "the tool answered in the tab", n)
        return ""
    dbg("cfg-view config")
    return open(f"{WORK}/said{n}").read()


def proposal(name, url, **more):
    return dict({"name": name, "api": "openai-completions", "url": url, "models": [{"id": MODEL}]}, **more)


def open_review(name):
    check(dbg("cfg-press waiting " + name) == "ok" and until(lambda: review().get("approve")), f"Review opens for {name}", cfg())
    return review()


def accept_unreachable(name):
    """Nothing answers at the made-up address: the review offers to store it switched off, and the row's switch turns it on."""
    check(until(lambda: review().get("off"), 30) and "nothing was saved" in review()["error"] and row(name)["state"] != "ready", f"the check finds no server, so {name} is not approved", cfg().get("review"))
    dbg("cfg-review off")
    check(until(lambda: "review" not in cfg()) and until(lambda: row(name).get("state") == "disabled"), "Save switched off keeps it, off", cfg())
    dbg("cfg-press toggle " + name)
    check(until(lambda: row(name).get("state") == "ready"), "switched on it is ready", row(name))


def import_checks():
    dbg("cfg-view config")
    until(lambda: cfg()["empty"].startswith("No model providers yet."))
    got = open_import("Keys are not copied.")
    check([t for t in got["texts"] if ": " in t and t.endswith("Nothing found")] == ["Codex: Nothing found", "opencode: Nothing found", "Claude Code: Nothing found"] and got["uses"] == [], "AC-37: without client files nothing is found", got)
    shots("import-nothing")
    audits("import, nothing")
    dbg("cfg-import close")

    write(HOME + "/.codex/config.toml", '[model_providers.helper]\nbase_url = "https://helper.example.test/v1"\nauth = { command = "/bin/sh" }\n')
    write(HOME + "/.config/opencode/opencode.json", "{}")
    os.chmod(HOME + "/.config/opencode/opencode.json", 0)
    write(HOME + "/.claude/settings.json", "[1, 2")
    got = open_import("Keys are not copied.")
    said_ = "\n".join(got["texts"])
    check(got["uses"] == [] and "Left out: helper." in said_ and "It could not be read." in said_ and "Claude Code: Format not recognised" in said_, "only skipped entries, a file that cannot be read and one with unknown content are said", said_)
    shots("import-skipped")
    dbg("cfg-import close")
    os.chmod(HOME + "/.config/opencode/opencode.json", 0o644)

    write(HOME + "/.codex/config.toml", f"""model_provider = "proxy"
model = "example-model"
[model_providers.proxy]
name = "Codex proxy"
base_url = "https://{HOST}/v1"
experimental_bearer_token = "{IMPORTED}"
[model_providers.helper]
base_url = "https://helper.example.test/v1"
auth = {{ command = "/bin/sh" }}
""")
    write(HOME + "/.config/opencode/opencode.json", json.dumps({"provider": {
        "gateway": {"npm": "@ai-sdk/openai-compatible", "name": "Plain gateway", "options": {"baseURL": f"http://{HOST}/v1", "apiKey": IMPORTED, "headers": {"X-Org": IMPORTED + "-org"}}, "models": {MODEL: {}}},
        "bare": {"npm": "@ai-sdk/openai-compatible", "name": "No models", "options": {"baseURL": "https://bare.example.test/v1", "apiKey": "{env:BARE_KEY}"}}}}))
    write(HOME + "/.claude/settings.json", json.dumps({"env": {"ANTHROPIC_BASE_URL": "https://anthropic.example.test", "ANTHROPIC_AUTH_TOKEN": IMPORTED, "ANTHROPIC_MODEL": "claude-example"}}))
    before = {f: open(f"{HOME}/{f}", "rb").read() for f in CLIENT_FILES}
    got = open_import("Keys are not copied.")
    check(sorted(got["uses"]) == ["Claude Code gateway", "Codex proxy", "No models", "Plain gateway"] and got["links"] == 0, "AC-37: the drafts of the three clients", got)
    shots("import")
    dbg("cfg-import scroll")
    shots("import-bottom")
    audits("import")
    dbg("window 760 600")
    shots("narrow-import")
    audits("narrow import")
    dbg("window 1200 800")
    check(IMPORTED not in json.dumps(got), "AC-38: no key in what the sheet shows")

    # A draft with models and a header over plain http.
    check(dbg("cfg-import use Plain gateway") == "ok" and until(lambda: form().get("title") == "Add provider"), "a draft opens the provider form", cfg())
    f = form()
    check(f["name"] == "Plain gateway" and f["key"] == "empty" and f["headers"] == [{"name": "x-org", "value": "empty"}] and f["plainShown"] and f["models"][0].startswith(MODEL), "filled in, with an empty key field and header field", f)
    check("import" not in cfg() and f["keyLine"].startswith("Your opencode setup "), "the sheet is gone and the key hint stands under the field", f)
    shots("import-form")
    dbg("cfg-form save")
    check(until(lambda: "plainHttp" in form()["errors"]), "http to another machine needs the tick", form())
    shots("import-form-plain")
    dbg("cfg-form plain on")
    dbg("cfg-form save")
    check(until(lambda: "Password Store" in form()["summary"]), "there is no Password Store yet, and the form says so", form())
    dbg("cfg-form unlock")
    check(until(lambda: "unlockSheet" in cfg()) and unlock_with_master(), "it is set up from the form", cfg())
    dbg("cfg-form save")
    check(until(lambda: "form" not in cfg()) and until(lambda: row("Plain gateway").get("state") == "needs_key"), "saved without a key it waits", cfg())
    check(cfg()["imported"] == "Muya now has its own copy. Remove the old one if you no longer need it.", "with the sentence of §9", cfg()["imported"])
    shots("imported")
    # A draft that names no model.
    open_import("Keys are not copied.")
    dbg("cfg-import use No models")
    until(lambda: form().get("title") == "Add provider")
    check(form()["notPassed"] == "Not passed to Pi agents: BARE_KEY", "the variable's name is said", form())
    dbg("cfg-form save")
    check(until(lambda: form()["errors"].get("models") == "Add at least one model."), "a model must be added first", form())
    shots("import-form-no-model")
    dbg("cfg-form cancel")

    # A draft saved without a key: the review asks for it.
    open_import("Keys are not copied.")
    dbg("cfg-import use Codex proxy")
    until(lambda: form().get("title") == "Add provider")
    dbg("cfg-form save")
    check(until(lambda: row("Codex proxy").get("state") == "needs_key"), "AC-38: an imported draft saved without a key is needs_key", cfg())
    resolve("10.0.0.5")
    open_review("Codex proxy")
    dbg("cfg-review approve")
    check(until(lambda: review().get("error", "").startswith("Enter the key")) and row("Codex proxy")["state"] == "needs_key", "key guard: an imported draft is not approved without its key", cfg().get("review") or cfg())
    dbg("cfg-review key " + KEY)
    dbg("cfg-review approve")
    accept_unreachable("Codex proxy")
    check({f: open(f"{HOME}/{f}", "rb").read() for f in CLIENT_FILES} == before, "AC-40: the client files are byte-identical")
    for name in ("Codex proxy", "Plain gateway"):
        dbg("cfg-press remove " + name)
        until(lambda: "ask" in cfg())
        dbg("cfg-ask confirm")
        check(until(lambda: not row(name)), f"{name} is removed", cfg())


def proposal_checks():
    session_tab()
    resolve("10.0.0.5")
    start = lookups()
    name = "Proxy **bold** [x](http://evil.example.test)"
    said_ = propose(1, proposal(name, f"https://{HOST}/v1", note=NOTE, headerNames=["X-Team"]))
    check("pending" in said_ and '"isError":true' not in said_, "AC-41: the verified tab agent's proposal is taken", said_)
    check(until(lambda: any(w.startswith(name + "|") for w in cfg()["waiting"])), "it waits, under the name as it was written", cfg()["waiting"])
    time.sleep(10)
    p = row(name)
    check(p.get("state") == "pending" and lookups() == start, "AC-41: ten seconds with auto-allow on: still pending, no lookup", (p.get("state"), lookups() - start))
    notice = f"An agent proposed the model provider {name}. Review it under Agents › Configuration; it does nothing until you approve."
    check(notice in dbg("notify-state"), "the notification says it in the PRD's words", dbg("notify-state"))
    dbg("cfg-view agents")
    dbg("rail Control")
    check(dbg("cfg-notify-click") == "ok" and until(lambda: cfg()["view"] == "config" and cfg()["revealed"]), "a click on it opens Agents › Configuration at the proposal", cfg())
    time.sleep(1)
    check("review" not in cfg() and lookups() == start, "AC-41: the click opens no review and looks nothing up", (cfg().get("review"), lookups() - start))
    waiting = next(w for w in cfg()["waiting"] if w.startswith(name))
    check("Proposed by docs tab." in waiting and "Note from the agent: " + NOTE in waiting and cfg()["links"] == 0, "proposer and note as plain text, no link", (waiting, cfg()["links"]))
    shots("waiting-proposal")
    dbg("cfg-scroll bottom")
    shots("waiting-proposal-bottom")
    dbg("window 760 600")
    dbg("cfg-notify-click")
    shots("narrow-waiting-proposal")
    audits("narrow waiting")
    dbg("window 1200 800")

    # AC-42: it cannot start an agent.
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    check(until(lambda: f"{name} · {MODEL} (waits for approval)" in dbg("bg-form see-pi")), "AC-42: its model is listed as waiting and cannot be chosen", dbg("bg-form see-pi"))
    dbg("bg-form cancel")
    dbg("cfg-view config")

    r = open_review(name)
    check(lookups() > start and r["place"] == "Currently resolves to: internal network", "AC-41: the click on Review looks the host up", (r.get("place"), lookups() - start, open(WORK + "/dns.json").read(), [l for l in open(WORK + "/muyad.log").read().split("\n") if "model" in l.lower()][-5:]))
    check(r["address"] == f"https://{HOST}/v1" and r["reject"] == "Reject" and r["key"] == "empty" and r["links"] == 0 and r["headers"] == [{"name": "x-team", "value": "empty"}], "address first, an empty key and header, Reject", r)
    check(NOTE in r["texts"] and "An agent wrote the name, address, models and note. Muya has not checked them." in r["texts"], "the agent's words are literal and marked as the agent's", r["texts"])
    shots("review-proposal")
    audits("proposal review")
    dbg("window 760 600")
    shots("narrow-review-proposal")
    audits("narrow proposal review")
    dbg("window 1200 800")
    dbg("cfg-review approve")
    check(until(lambda: review().get("error", "").startswith("Enter the key")), "approval asks for the key", cfg().get("review"))

    # AC-43: the host moves while the sheet is open.
    resolve("93.184.216.34")
    dbg("cfg-review key " + KEY)
    dbg("cfg-review headers " + HEADER)
    dbg("cfg-review approve")
    check(until(lambda: CHANGED in review().get("texts", []) and review().get("place") == "Currently resolves to: internet" and review().get("approve")), "AC-43: a moved host answers CHANGED; the sheet is read again and says so", cfg().get("review"))
    check(review().get("key") == "empty" and row(name)["state"] == "pending", "nothing was approved and the typed key is gone", cfg().get("review"))
    shots("review-changed")

    # AC-43: the proposal changes while the sheet is open (the daemon takes a change once in 10 s).
    time.sleep(10)
    count = lookups()
    said_ = propose(2, proposal(name, f"https://{HOST}/v2", note=NOTE, headerNames=["X-Team"]))
    check("pending" in said_, "the agent changes its proposal", said_)
    time.sleep(1)
    check(review().get("address") == f"https://{HOST}/v1" and lookups() == count, "an agent cannot make Muya look up again by proposing again", (review().get("address"), lookups() - count))
    dbg("cfg-review key " + KEY)
    dbg("cfg-review headers " + HEADER)
    dbg("cfg-review approve")
    check(until(lambda: review().get("address") == f"https://{HOST}/v2" and CHANGED in review().get("texts", []) and review().get("approve")), "AC-43: an older rev answers CHANGED; the new address is shown", cfg().get("review"))
    check(row(name)["state"] == "pending", "and it stays pending", row(name))
    check(dbg("cfg-review reject") == "ok" and until(lambda: "review" not in cfg() and not row(name)), "Reject removes the proposal", cfg())
    check(cfg()["waiting"] == [], "nothing waits any more", cfg()["waiting"])
    shots("rejected")

    # http on another machine: the tick is in the review.
    propose(3, proposal("Plain proxy", f"http://{HOST}:4000/v1"))
    resolve("10.0.0.5")
    until(lambda: row("Plain proxy").get("state") == "pending")
    r = open_review("Plain proxy")
    check(r["plainShown"], "an http proposal for another machine shows the tick", r)
    dbg("cfg-review key " + KEY)
    dbg("cfg-review approve")
    check(until(lambda: "without encryption" in review().get("error", "") or "plainHttp" in review().get("error", "")), "without it the approval is refused", cfg().get("review"))
    shots("review-plain")
    dbg("cfg-review plain")
    dbg("cfg-review approve")
    accept_unreachable("Plain proxy")

    # AC-43: with current values and a key, a run works; it is kept usable while locked.
    fake = Fake("proposed", checked() + [said("FAKE-REPLY-2")])
    resolve("127.0.0.1")
    propose(4, proposal("Local proxy", fake.url()))
    until(lambda: row("Local proxy").get("state") == "pending")
    open_review("Local proxy")
    dbg("cfg-review key " + KEY)
    dbg("cfg-review approve")
    check(until(lambda: row("Local proxy").get("state") == "ready"), "AC-43: with current values and a key it is approved", cfg())
    dbg("cfg-view agents")
    dbg("bg-form open")
    dbg("bg-form engine pi")
    until(lambda: f"Local proxy · {MODEL}" in dbg("bg-form pi-model x"))
    dbg(f"bg-form pi-model Local proxy · {MODEL}")
    for k, v in (("name", "Proposed"), ("task", "hello"), ("folder", HOME + "/project")):
        dbg(f"bg-form {k} {v}")
    dbg("bg-form start")
    check(until(lambda: card("Proposed").get("body") == "FAKE-REPLY-2", 40), "AC-43: and a run with it works", card("Proposed") or dbg("bg-form error"))
    dbg("cfg-view config")


def notices():
    return dbg("notify-state")


def adding_checks():
    """docs/prd-autonomous-model-providers.md: an agent in a tab, one in the background and a crew add providers with an entry they name."""
    dbg("cfg-secret gateway-key " + KEY)
    dbg("cfg-scroll top")
    check(cfg()["mode"] == "Ask me each time" and cfg()["modeEnabled"], "AC-23: agents ask first until the operator says otherwise", cfg())
    # Ask me: the entry is chosen in advance, but not for this Mac.
    resolve("10.0.0.5")
    said_ = propose(10, proposal("Named proxy", f"https://{HOST}/v1", secret="gateway-key"))
    check("pending" in said_ or "waits" in said_, "with the choice off it is a proposal", said_)
    until(lambda: row("Named proxy").get("state") == "pending")
    open_review("Named proxy")
    check(until(lambda: review().get("key") == "from-store") and review()["suggested"] == "Key: entry “gateway-key”, chosen by the agent", "the review names the entry the agent chose, and it is chosen", review())
    shots("review-suggested")
    audits("review with the agent's entry")
    dbg("cfg-review cancel")
    local = Fake("local", checked())
    propose(11, proposal("Near proxy", local.url(), secret="gateway-key"))
    until(lambda: row("Near proxy").get("state") == "pending")
    r = open_review("Near proxy")
    check(r["key"] == "empty" and "gateway-key" in r["suggested"], "for this Mac it is named but not chosen", r)
    check(local.of("request") == [], "nothing was sent before the approval", local.of("request"))
    dbg("cfg-review cancel")
    for name in ("Named proxy", "Near proxy"):
        dbg("cfg-press remove " + name)
        if until(lambda: "ask" in cfg(), 3):
            dbg("cfg-ask confirm")
        check(until(lambda: not row(name)), f"{name} is gone", cfg())

    # On their own.
    check(dbg("cfg-mode 1") == "ok" and until(lambda: cfg()["mode"] == "On their own"), "AC-23: the operator lets them", cfg())
    dbg("cfg-view agents")
    dbg("rail Control")
    fake = Fake("added", checked() + [said("FAKE-REPLY-3")])
    said_ = propose(12, proposal("Added proxy", fake.url(), secret="gateway-key"))
    check("Ready" in said_ and '"isError":true' not in said_ and KEY not in said_, "AC-24: the call from the tab answers ready", said_)
    dbg("rail Agents")
    dbg("cfg-view config")
    check(until(lambda: row("Added proxy").get("state") == "ready"), "it is in the list", cfg())
    r = row("Added proxy")
    check("Added by docs tab, only for that session" in r["text"] and "share" in r["buttons"], "AC-23: the row says by whom, and offers it to all", r)
    check("docs tab added the model provider Added proxy (http://127.0.0.1:" in notices(), "the operator is told", notices())
    check(until(lambda: cfg()["news"] == "Added by agents since you last looked: Added proxy."), "and the page says what is new", cfg()["news"])
    shots("added")
    audits("a provider an agent added")
    dbg("window 760 600")
    dbg("cfg-notify-click")
    check(until(lambda: "Added proxy" in cfg()["rowsInView"]), "a click on the notice shows the row", cfg()["rowsInView"])
    shots("narrow-added")
    audits("narrow, a provider an agent added")
    dbg("window 1200 800")

    model = f"{r['id']}/{MODEL}"
    said_ = tool(13, "start_background_agent", {"name": "Fourth", "task": "hello", "cwd": HOME + "/project", "engine": "pi", "model": model})
    check('"isError":true' not in said_, "the session starts an agent with it", said_)
    dbg("cfg-view agents")
    check(until(lambda: card("Fourth").get("body") == "FAKE-REPLY-3", 40), "AC-24: and it ends with the server's text", card("Fourth"))
    check(fake.of("request")[-1]["headers"].get("authorization") == "Bearer " + KEY, "with the entry's value, which nobody was shown", len(fake.of("request")))

    # A failed attempt stores nothing and is told.
    bad = Fake("bad", [{"path": "/v1/models", "status": 401, "body": "{}"}, {"path": "/v1/chat/completions", "status": 401, "body": "{}"}])
    said_ = propose(15, proposal("Refused proxy", bad.url(), secret="gateway-key"))
    check("Not added." in said_ and "refused the sign-in" in said_ and not row("Refused proxy"), "a server that refuses: not added, with the reason", said_)
    check("docs tab tried to add the model provider Refused proxy" in notices(), "the operator is told of that too", notices())

    # The operator's own words: "here is a key, add this".
    pasted = Fake("pasted", checked())
    said_ = tool(16, "add_secret", {"name": "pasted-key", "kind": "api_key", "value": KEY})
    check('"isError":true' not in said_ and KEY not in said_, "AC-25: the session stores a key it was given", said_)
    said_ = propose(17, proposal("Pasted proxy", pasted.url(), secret="pasted-key"))
    check("Ready" in said_ and until(lambda: row("Pasted proxy").get("state") == "ready"), "AC-25: and adds a provider with it", said_)

    # A crew: the member that may change something adds one with the entry the run was given.
    crew = {"name": "Adders", "description": "Adds a provider", "members": [
        {"id": "hand", "does": "Add it", "files": "change", "engine": "claude"}, {"id": "look", "does": "Look", "files": "read", "engine": "claude"}],
        "steps": [{"id": "do", "title": "Do", "member": "hand", "task": "PROVIDERCALLS", "done": ["It is done"]}, {"id": "see", "title": "See", "member": "look", "task": "Look", "done": ["It was seen"], "after": ["do"]}]}
    worked = Fake("worked", checked())
    calls = [("model_provider_propose", proposal("Crew proxy", worked.url(), secret="gateway-key")), ("model_provider_propose", proposal("Other proxy", worked.url(), secret="pasted-key"))]
    write(HOME + "/calls", "".join(json.dumps({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": name, "arguments": a}}) + "\n" for i, (name, a) in enumerate(calls)))
    said_ = tool(18, "save_crew", {"crew": crew})
    check('"isError":true' not in said_, "a crew is saved", said_)
    said_ = tool(19, "run_crew", {"name": "Adders", "goal": "add it", "cwd": HOME + "/project", "secrets": ["gateway-key"]})
    check('"isError":true' not in said_, "and started with one entry", said_)
    check(until(lambda: row("Crew proxy").get("state") == "ready", 60), "AC-25: its worker adds a provider", cfg())
    with open(HOME + "/agent-out") as fh:
        got = fh.read()
    check("FORBIDDEN" in got and KEY not in got and not row("Other proxy"), "and cannot use an entry it was not given", got[:600])
    dbg("cfg-view agents")
    shots("crew-entries")
    runs = json.loads(dbg("bg-crews"))["runs"]
    check(any("gateway-key" in r["facts"].get("May use", "") for r in runs) or all(r["state"] in ("Done", "Stopped") for r in runs), "the run names the entries it was given while it works", runs)
    # Its stand-in agents never give the answer a crew asks for, so the run waits for the user. Stop ends it.
    at = next(i for i, r in enumerate(runs) if r["crew"] == "Adders")
    check(until(lambda: json.loads(dbg("bg-crews"))["runs"][at]["state"] == "Needs you", 60) and dbg(f"bg-crew run {at} stop") == "ok", "the run is stopped", json.loads(dbg("bg-crews"))["runs"])
    ended = lambda: next((r for r in json.loads(dbg("bg-crews"))["runs"] if r["crew"] == "Adders" and r["state"] in ("Done", "Stopped")), {})
    check(until(lambda: ended().get("whyNot"), 60) and not ended()["again"], "a run limited to single entries has no Run again, and says why", ended() or json.loads(dbg("bg-crews"))["runs"])
    dbg("cfg-view config")

    # Released to all, then the permission is taken back.
    check(dbg("cfg-press share Added proxy") == "ok" and until(lambda: "only for that session" not in row("Added proxy")["text"] and "share" not in row("Added proxy")["buttons"]), "AC-23: Use for all agents", row("Added proxy"))
    dbg("cfg-scroll top")
    check(dbg("cfg-mode 0") == "ok" and until(lambda: "ask" in cfg()), "taking it back offers to switch off what was added", cfg())
    ask = cfg()["ask"]
    check(ask["confirm"] == "Switch them off" and all(n in ask["message"] for n in ("Added proxy", "Pasted proxy", "Crew proxy")), "by name", ask)
    shots("mode-off")
    dbg("cfg-ask confirm")
    check(until(lambda: all(row(n).get("state") == "disabled" for n in ("Added proxy", "Pasted proxy", "Crew proxy"))) and cfg()["mode"] == "Ask me each time", "and they are off", cfg())
    dbg("cfg-mode 1")
    check(until(lambda: cfg()["mode"] == "On their own"), "on again, for the restart", cfg())


def keep_checks():
    """Keep usable while locked: the idle lock keeps that key (Lock drops it, so it is not used here)."""
    dbg("cfg-view config")
    check(until(lambda: cfg()["unlock"]), "after a restart the Password Store is locked", cfg())
    dbg("cfg-unlock")
    unlock_with_master()
    until(lambda: row("Local proxy").get("state") == "ready")
    check(until(lambda: cfg()["mode"] == "On their own"), "AC-23: the choice survives a restart", cfg())
    dbg("cfg-press edit Local proxy")
    until(lambda: form().get("title") == "Edit provider")
    check(form()["keepEnabled"] and not form()["keep"], "the option is off", form())
    dbg("cfg-form keep on")
    dbg("cfg-form save")
    until(lambda: cfg().get("ask") or "form" not in cfg())
    if cfg().get("ask"):
        dbg("cfg-ask confirm")
    check(until(lambda: "form" not in cfg()), "saved with it on", cfg())
    check(until(lambda: cfg()["unlock"] and row("Plain proxy").get("state") == "locked", 40), "after the idle lock the other provider is locked", cfg())
    check(row("Local proxy")["state"] == "ready", "this one stays usable while locked", row("Local proxy"))
    dbg("cfg-scroll bottom")
    shots("kept-while-locked")
    dbg("cfg-scroll top")
    dbg("cfg-press edit Local proxy")
    until(lambda: form().get("title") == "Edit provider")
    check(not form()["keepEnabled"], "while locked the form does not claim to know the option", form())
    dbg("cfg-form scroll key")
    shots("form-keep-locked")
    dbg("cfg-form unlock")
    unlock_with_master()
    check(until(lambda: form()["keepEnabled"] and form()["keep"]), "unlocked, it shows that it is on", form())
    dbg("cfg-form cancel")


def lost_checks():
    """An older Muya rewrote the Password Store: the record stays, its key is gone."""
    dbg("cfg-view config")
    check(until(lambda: row("Local proxy") != {}), "the providers are still listed", cfg())
    dbg("cfg-add")
    dbg("cfg-form unlock")
    check(until(lambda: "unlockSheet" in cfg()) and unlock_with_master(), "a new Password Store is made", cfg())
    dbg("cfg-form cancel")
    want = "The key is no longer in the Password Store. An older Muya may have removed it."
    check(until(lambda: row("Local proxy").get("state") == "needs_key" and any(w.startswith("Local proxy|" + want) for w in cfg()["waiting"])), "the row says the key is no longer in the Password Store", cfg())
    shots("key-lost")
    dbg("cfg-scroll bottom")
    shots("key-lost-waiting")
    dbg("cfg-scroll top")
    check(dbg("cfg-press review Local proxy") == "ok" and until(lambda: review().get("approve")) and want in review()["texts"], "and opens the review", cfg())
    shots("key-lost-review")
    dbg("cfg-review cancel")


def answer_checks():
    """What the two tools tell an agent on a Mac whose Pi has no sign-in: how to propose where the operator approves, and that Pi works with a ready provider."""
    use_home("home3")
    prepare()
    # The stand-in Pi, asked for its own models: none.
    cli = STATE + "/pi/app-1.11.0/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js"
    with open(cli) as fh:
        text = fh.read()
    old = '} else if (got.type === "abort") {'
    assert text.count(old) == 1
    write(cli, text.replace(old, '} else if (got.type === "get_available_models") {\n\t\t\tout({ type: "response", command: got.type, success: true, data: { models: [] } });\n\t\t' + old))
    running = stack({"MUYA_TEST_MODEL_LIMITS": "list_failed_ms=300"})
    dbg("cfg-view config")
    made = dbg("rpc-json vault.init " + json.dumps({"master": MASTER}))
    check(not made.startswith("error"), "a new Password Store is made", made)
    dbg("cfg-secret gateway-key " + KEY)
    session_tab()
    dbg("cfg-view config")
    # The answer is one line of text for the model; the Pi part is told by the words in it.
    models = lambda n: tool(n, "background_agent_models", {"engine": "pi"})
    nothing, note = "Pi has no sign-in or key yet.", "Pi has no sign-in of its own."
    server = Fake("answers", checked() + [said("FAKE-REPLY-PI")])

    check(until(lambda: cfg()["mode"] == "Ask me each time"), "agents ask first", cfg())
    asked = {k: v for k, v in proposal("Answer proxy", server.url(), secret="gateway-key").items() if k != "models"}
    said_ = propose(30, asked)
    check('"isError":true' in said_ and "BAD_FIELD" in said_ and "The operator approves model providers here" in said_ and "name the ids to use in `models`" in said_, "ask mode without models: the refusal says what to do", said_)
    check(not row("Answer proxy") and server.of("request") == [] and "gateway-key" not in said_, "nothing is stored and the server is not contacted", (cfg(), server.of("request")))
    said_ = propose(31, proposal("Keyless proxy", server.url()))
    check("(pending)" in said_ and "enter the key there" in said_, "pending without an entry: the operator enters the key", said_)
    said_ = propose(32, proposal("Answer proxy", server.url(), secret="gateway-key"))
    check("(pending)" in said_ and "confirm the Password Store entry you named there" in said_ and "enter the key" not in said_ and KEY not in said_, "pending with an entry: the operator confirms it", said_)
    said_ = models(33)
    check(nothing in said_ and note not in said_ and server.of("request") == [], "no provider is ready: Pi's own error stays", said_)
    for name in ("Keyless proxy", "Answer proxy"):
        dbg("cfg-press remove " + name)
        if until(lambda: "ask" in cfg(), 3):
            dbg("cfg-ask confirm")
        check(until(lambda: not row(name)), f"{name} is gone", cfg())

    check(dbg("cfg-mode 1") == "ok" and until(lambda: cfg()["mode"] == "On their own"), "the operator lets agents add providers", cfg())
    chooser = Fake("chooser", [listing()])
    said_ = propose(34, dict(asked, url=chooser.url()))
    check(MODEL in said_ and '"isError":true' not in said_ and not row("Answer proxy"), "on their own without models: the server's list comes back", said_)
    said_ = propose(35, proposal("Answer proxy", server.url(), secret="gateway-key"))
    check("Ready" in said_ and until(lambda: row("Answer proxy").get("state") == "ready"), "and the provider becomes ready", said_)
    said_ = models(36)
    named = re.search(r"[A-Za-z0-9_-]+/" + re.escape(MODEL), said_)
    check(note in said_ and nothing not in said_ and named is not None, "a ready provider: Pi is no error, the note says how to use it", said_)
    said_ = tool(37, "start_background_agent", {"name": "pi-live", "task": "say hello", "cwd": HOME + "/project", "engine": "pi", "model": named.group(0) if named else ""})
    check('"isError":true' not in said_, "an agent starts with exactly that model", said_)
    count = iter(range(100, 1000))
    check(until(lambda: "FAKE-REPLY-PI" in tool(next(count), "read_background_agents", {"target": "pi-live"}), 30), "and answers through it", dbg("bg-state"))
    dbg("cfg-view config")
    dbg("cfg-scroll top")
    dbg("cfg-mode 0")
    if until(lambda: "ask" in cfg()):
        dbg("cfg-ask confirm")
    check(until(lambda: row("Answer proxy").get("state") == "disabled"), "the operator switches it off", cfg())
    said_ = models(38)
    check(nothing in said_ and note not in said_, "switched off: the error is back at once", said_)
    check(all(p.poll() is None for p in running), "the app and the daemons are still up")
    stop(running)
    use_home("home")


def agent_checks():
    use_home("home2")
    prepare()
    write(HOME + "/Library/Application Support/MuyaNative/prefs.json", '{"autoApprove":true}')
    resolve("10.0.0.5")
    # Nothing answers at the made-up addresses: a check there ends after seconds.
    env = {"MUYA_TEST_MODEL_DNS": WORK + "/dns.json", "MUYA_TEST_MODEL_LIMITS": "check_ms=4000"}
    running = stack(env)
    import_checks()
    proposal_checks()
    adding_checks()
    check(all(p.poll() is None for p in running), "the app and the daemons are still up")
    stop(running)
    running = stack(dict(env, MUYA_VAULT_IDLE_SECS="10", MUYA_VAULT_IDLE_APP_ONLY="1"))
    keep_checks()
    stop(running)
    os.remove(HOME + "/.claude/muya-ssh-vault.enc")
    running = stack(env)
    lost_checks()
    stop(running)
    use_home("home")


def page_checks():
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


QUESTION = "Give new agents the connected MCP servers and skills?"


def saved_tools():
    try:
        with open(STATE + "/agent-config.json") as fh:
            return json.load(fh).get("defaultTools")
    except OSError:
        return None


def configuration_read():
    """Without this, "no question is shown" would also be true before the answer is in."""
    dbg("cfg-view config")
    ok = until(lambda: cfg()["toolDefaults"]["enabled"])
    dbg("cfg-view agents")
    return ok


def ticks():
    return dbg("bg-form see-ticks").split(",")


def started(name, untick=()):
    dbg("bg-form open")
    dbg("bg-form engine claude")
    until(lambda: "+MCP servers (default)" in ticks())
    if untick:
        dbg("bg-form tools " + ",".join(untick))
    shown = ticks()
    for command in (f"name {name}", "task look", "folder " + HOME + "/project", "start"):
        dbg("bg-form " + command)
    check(until(lambda: card(name) != {}, 30), f"tools: the agent {name} is started", dbg("bg-form error"))
    return shown


def tool_default_checks():
    """docs/prd-agent-reach.md 5.1: the setting, the one question, the form's ticks and the `tools` it sends."""
    use_home("home4")
    prepare()
    running = stack()
    check(until(lambda: cfg()["toolQuestion"] == QUESTION, 30), "tools: the question is on the Agents page while it is not answered", cfg().get("toolQuestion"))
    check(cfg()["toolQuestionFocused"] is False and cfg()["errors"] == "", "tools: it takes no focus and is no error")
    shots("tools-question")
    dbg("bg-form open")
    check(ticks() != [""] and not any(t.startswith("+") or "(default)" in t for t in ticks()), "tools: nothing is ticked or marked before an answer", ticks())
    dbg("bg-form cancel")
    check(dbg("cfg-tool-question choose") == "ok" and until(lambda: cfg()["view"] == "config" and cfg()["toolDefaults"]["visible"]), "tools: Choose opens the setting", cfg())
    d = cfg()["toolDefaults"]
    check(not d["mcp"] and not d["skills"] and saved_tools() is None, "tools: both are off and nothing is saved", d)
    check("Import on the MCP page moves them into Muya." in texts() and "never given by default" in texts(), "tools: the two notes", texts())
    audits("tools for new agents")
    shots("tools-setting")
    dbg("cfg-view agents")
    check(cfg()["toolQuestion"] == QUESTION, "tools: looking at the setting is no answer")
    check(dbg("cfg-tool-question on") == "ok" and until(lambda: saved_tools() == ["mcp", "skills"] and cfg()["toolQuestion"] == ""), "tools: Turn on saves both and the row goes", saved_tools())
    stop(running)
    running = stack()
    check(configuration_read() and cfg()["toolQuestion"] == "", "tools: not asked again after a restart")
    shown = started("Defaulted")
    check("+MCP servers (default)" in shown and "+Skills (default)" in shown and sum(t.startswith("+") for t in shown) == 2, "tools: the defaults are ticked and marked", shown)
    check(until(lambda: dbg("bg-form sent") == "[mcp,skills]"), "tools: the form sends what it shows", dbg("bg-form sent"))
    check(until(lambda: card("Defaulted").get("facts", {}).get("Tools") == "MCP, Skills"), "tools: the details name the groups", card("Defaulted").get("facts"))
    check(any(r["labels"] == ["MCP", "Skills"] for r in bg()["runs"]["rows"]), "tools: the list row has the labels", bg()["runs"]["rows"])
    shots("tools-labels")
    shown = started("Bare", ("MCP servers", "Skills"))
    check(not any(t.startswith("+") for t in shown), "tools: both unticked", shown)
    check(until(lambda: dbg("bg-form sent") == "[]"), "tools: an empty list is sent", dbg("bg-form sent"))
    check(until(lambda: card("Bare").get("facts", {}).get("Tools") == "No Muya tools"), "tools: the details say No Muya tools", card("Bare").get("facts"))
    dbg("cfg-view config")
    check(until(lambda: cfg()["toolDefaults"]["skills"]) and dbg("cfg-tool-default skills off") == "ok" and until(lambda: saved_tools() == ["mcp"]), "tools: a switch saves at once", saved_tools())
    stop(running)

    use_home("home5")
    prepare()
    running = stack()
    check(until(lambda: cfg()["toolQuestion"] == QUESTION, 30), "tools: another Mac is asked too")
    check(dbg("cfg-tool-question off") == "ok" and until(lambda: saved_tools() == [] and cfg()["toolQuestion"] == ""), "tools: Keep off saves an empty list", saved_tools())
    stop(running)
    running = stack()
    check(configuration_read() and cfg()["toolQuestion"] == "", "tools: not asked again after Keep off and a restart")
    stop(running)
    use_home("home")


try:
    if os.environ.get("CFG_ONLY") in (None, "", "tools"):
        tool_default_checks()
    if os.environ.get("CFG_ONLY") != "tools":
        answer_checks()
    if os.environ.get("CFG_ONLY") not in ("answers", "tools"):
        agent_checks()
    if not os.environ.get("CFG_ONLY"):
        page_checks()
    # No secret in anything the page reported or a process logged.
    logs = "".join(open(f"{WORK}/{n}.log", errors="replace").read() for n in ("app", "muyad", "ptyd"))
    told = ("".join(seen) + logs).encode()
    holding, files = [], 0
    secrets = [s.encode() for s in (KEY, HEADER, MASTER, STORED, IMPORTED)]
    for top in (WORK + "/home", WORK + "/home2", WORK + "/home3", WORK + "/home4", WORK + "/home5"):
        for root, _, names in os.walk(top):
            for n in names:
                at = os.path.join(root, n)
                # The made-up client files hold the import's sentinel: that is their part.
                # So does Muya's own backup of Claude's settings, made before it adds its status line.
                if os.path.isfile(at) and os.path.relpath(at, WORK + "/home2") not in CLIENT_FILES and n != "settings.before-muya.json":
                    files += 1
                    with open(at, "rb") as fh:
                        data = fh.read()
                    if any(s in data for s in secrets):
                        holding.append(os.path.relpath(at, WORK))
    check(not any(s in told for s in secrets), "no key, header value, store entry or password in the page's answers or the logs")
    check(files > 5 and holding == [], f"nor in any of the {files} files under the throwaway homes", holding)
    user = HOME + "/.claude/settings.json"
    if os.path.exists(user):
        with open(user) as fh:
            print("DIAG settings.json:", json.dumps(json.load(fh))[:600])
except (AssertionError, OSError) as e:
    check(False, f"the run stopped: {e!r}")
    for p in procs:
        if p.poll() is not None and p.returncode != -signal.SIGTERM:
            print(f"DIAG {os.path.basename(p.args[0])} ended with {p.returncode}")
    for n in ("app", "muyad"):
        with open(f"{WORK}/{n}.log", errors="replace") as fh:
            print(f"DIAG {n}.log:", "".join(fh.readlines()[-15:]))
finally:
    stop(procs)
print(f"verify-agent-configuration: {fails} failure(s)", flush=True)
sys.exit(1 if fails else 0)
