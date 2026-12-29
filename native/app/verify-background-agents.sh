#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-background-agents.md AC8: the Agents page of the real dev app against a throwaway stack (own HOME, own sockets) with a stand-in `claude`
# that speaks the stream-json protocol. The app's real buttons are pressed through its debug socket. Screenshots in dark and light (BG_SHOTS).
# Stops only the pids it started. No kill-by-name.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
NATIVE=$PWD; HERE=$NATIVE/app; fails=0
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1
cargo build --locked -p muyad -p muya-ptyd -p muya-mcp --features muyad/test-hooks >/tmp/muya-bg-build.$$ 2>&1 || { tail -20 /tmp/muya-bg-build.$$; rm -f /tmp/muya-bg-build.$$; echo "FAIL building the daemons"; exit 1; }
rm -f /tmp/muya-bg-build.$$
APP="$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative"
[ -x "$APP" ] || bash app/build.sh >/dev/null || { echo "FAIL building the app"; exit 1; }
WORK=$(mktemp -d /tmp/muya-bgv.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() { for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done; for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM
H=$WORK/home; mkdir -p "$H/bin" "$H/project"
# The login shell puts the system's folders first: without this the real node, npm and open would be used.
echo 'PATH="$HOME/bin:$PATH"; export PATH' > "$H/.profile"
cat > "$H/bin/claude" <<'CLI'
#!/bin/sh
# The sign-in look may put --setting-sources in front of "auth".
[ "$1" = --setting-sources ] && shift 2
case "$1" in
  agents) cat "$HOME/registry" 2>/dev/null || echo '[]'; exit 0;;
  --help) echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0;;
  auth) if [ "$2" = login ]; then rm -f "$HOME/signed-out"; echo "Login successful"; exit 0; fi; if [ -f "$HOME/signed-out" ]; then echo '{"loggedIn":false,"authMethod":"none"}'; exit 1; fi; echo '{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"max","email":"someone@example.com"}'; exit 0;;
esac
printf '%s\n' "$@" > "$HOME/claude-args"
resumed=no
prior=
for a in "$@"; do
  [ "$a" = --resume ] && resumed=yes
  [ "$prior" = --mcp-config ] && mcp_config=$a
  prior=$a
done
result() { echo '{"type":"result","subtype":"success","is_error":'$2',"result":"'"$1"'","session_id":"s","usage":{"input_tokens":10,"cache_creation_input_tokens":2490,"cache_read_input_tokens":10000,"output_tokens":420}}'; }
ask() { printf '%s\n' '{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","description":"Run the tests","input":{"command":"'"$1"'"}}}'; }
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}';; esac
  case "$line" in
    *'"behavior":"allow"'*) result 'All 12 tests passed. Nothing is left.' false;;
    *'"behavior":"deny"'*) result 'I was not allowed to run the tests.' false;;
    *'"interrupt"'*) result 'Stopped.' false;;
    *'Your item: '*'(write)'*) cat "$HOME/crew-write";;
    *'Your item: '*'(count)'*'The answer to that: Apples'*) sleep 1; cat "$HOME/crew-done";;
    *'Your item: '*'(count)'*) cat "$HOME/crew-asks";;
    *'Your item: '*'(check)'*) cat "$HOME/crew-done";;
    *TASK-ASK*) ask 'npm test -- --run';;
    *TASK-LONG-ASK*) ask 'cd project \n npm ci \n npm test -- --run';;
    *TASK-STORE*|*TASK-TOOLS*) /usr/bin/python3 -I "$HOME/agent-mcp.py" "$mcp_config" "$line" "$resumed";;
    *'The tools schedules are attached now.'*) /usr/bin/python3 -I "$HOME/agent-mcp.py" "$mcp_config" RESUME "$resumed";;
    *TASK-WORK*) ;;
    *TASK-LONGREPLY*) cat "$HOME/long-result";;
    *TASK-OUT*) result 'Not logged in · Please run /login' true;;
    *) result "resumed=$resumed" false;;
  esac
done
CLI
# The stand-in sends real MCP calls as a child of the managed Claude process.
cat > "$H/agent-mcp.py" <<'PYMCP'
import concurrent.futures, json, os, subprocess, sys
server = json.loads(sys.argv[1])["mcpServers"]["muya"]
task, resumed = sys.argv[2:]
assert "--agent" in server["args"]


def call(name, arguments=None):
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments or {}}}
    result = subprocess.run([server["command"], *server["args"]], env={**os.environ, **server["env"]},
                            input=json.dumps(request) + "\n", capture_output=True, text=True, timeout=90)
    return json.loads(result.stdout.splitlines()[0]).get("result", {})


def succeeded(reply):
    return bool(reply) and not reply.get("isError")


if task == "RESUME":
    ok = resumed == "yes" and succeeded(call("schedules_list"))
    text = "Resumed and listed schedules." if ok else "Could not use schedules after restarting."
elif "TASK-TOOLS" in task:
    long = "TASK-TOOLS-LONG" in task
    reply = call("request_tools", {"group": "skills" if long else "schedules",
                                  "reason": "Read the handover first. " * 8 if long else "To see what runs tonight."})
    said = " ".join(p.get("text", "") for p in reply.get("content", []))
    ok = True
    text = "Group already refused." if "already refused" in said else "Group refused." if "operator refused" in said else "Request answered." if succeeded(reply) else "Unexpected tool request failure."
else:
    with concurrent.futures.ThreadPoolExecutor() as pool:
        ok = all(pool.map(lambda _: succeeded(call("list_secrets")), range(2 if "TASK-STORE-TWO" in task else 1)))
    text = "Password Store calls returned." if ok else "Password Store calls did not return."
print(json.dumps({"type": "result", "subtype": "success", "is_error": not ok, "result": text, "session_id": "s"}))
PYMCP
# What the members of a crew answer.
python3 -I - "$H" <<'PY'
import json, sys
def reply(name, answer):
    text = "Done.\n```json\n" + json.dumps(answer) + "\n```"
    open(sys.argv[1] + "/crew-" + name, "w").write(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": text, "session_id": "s", "usage": {"input_tokens": 1000, "output_tokens": 50}}) + "\n")
crew = {"name": "Counters", "description": "Counts what you name and checks the number.",
        "members": [{"id": "counter", "does": "Count", "files": "change", "tools": ["misc"]}, {"id": "judge", "does": "Judge", "files": "check"}],
        "steps": [{"id": "count", "title": "Count them", "member": "counter", "task": "Count", "done": ["The number is in total.txt"]},
                  {"id": "check", "title": "Check the number", "kind": "check", "member": "judge", "task": "Look", "after": ["count"]}]}
reply("write", {"status": "done", "summary": "A crew of two: one counts, one checks.", "crew": crew})
reply("asks", {"status": "blocked", "question": "Apples or pears?"})
reply("done", {"status": "done", "summary": "There are 42.", "proof": ["total.txt says 42"], "passed": True, "failed": []})
PY
# Pi without a download: `node` runs shell scripts, `npm ci` checks Muya's lock file and writes a stand-in Pi, `open` records the page.
cat > "$H/bin/node" <<'CLI'
#!/bin/sh
[ "$1" = --version ] && { echo v22.19.0; exit 0; }
exec /bin/sh "$@"
CLI
cat > "$H/bin/npm" <<'CLI'
#!/bin/sh
echo "$@" > "$HOME/npm-args"
[ -f "$HOME/npm-fails" ] && { echo 'npm error network is down' >&2; exit 1; }
grep -q '"integrity": "sha512-' package-lock.json || exit 1
sleep 1
d=node_modules/@earendil-works/pi-coding-agent/dist/bundle; mkdir -p "$d"; cp "$HOME/pi-cli" "$d/cli.js"
CLI
printf '#!/bin/sh\necho "$1" >> "$HOME/opened"\n' > "$H/bin/open"
cat > "$H/pi-cli" <<'CLI'
auth=$PI_CODING_AGENT_DIR/auth.json
case "$1 $2" in
  "--version ") echo 1.11.0; exit 0;;
  "auth login")
    [ -t 0 ] && [ -t 1 ] || { echo 'requires an interactive terminal' >&2; exit 1; }
    echo 'Open this URL to sign in:'; echo '  https://auth.example.com/authorize?x=1'; "$HOME/bin/open" 'https://auth.example.com/authorize?x=1'
    while [ ! -f "$HOME/browser-done" ]; do sleep 0.1; done
    rm "$HOME/browser-done"; echo '{"openai":{"type":"oauth","access":"stand-in"}}' > "$auth"; echo 'Signed in with ChatGPT'; exit 0;;
  "auth logout") echo '{}' > "$auth"; exit 0;;
esac
echo "$@" >> "$HOME/pi-args"
grep -q muya-ask "$(printf '%s\n' "$@" | grep 'gate.js$')" 2>/dev/null && echo '{"type":"extension_ui_request","id":"g","method":"setStatus","statusKey":"muya-gate","statusText":"ready"}'
say() { echo '{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"'"$1"'"}],"stopReason":"stop"}}'; echo '{"type":"agent_settled","aborted":false}'; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"prompt"'*) echo '{"id":"'$id'","type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}';; esac
  case "$line" in
    *get_available_models*) echo '{"type":"response","command":"get_available_models","success":true,"data":{"models":[{"id":"gpt-one","name":"One","provider":"openai"},{"id":"gpt-two","name":"Two","provider":"openai"}]}}';;
    *PI-ASK*) printf '%s\n' '{"type":"extension_ui_request","id":"q1","method":"confirm","title":"muya-ask","message":"{\"tool\":\"edit\",\"input\":{\"path\":\"total.txt\",\"edits\":[{\"oldText\":\"41\",\"newText\":\"42\"}]}}"}';;
    *'"confirmed":true'*) say 'The total is 42 now.';;
    *'"type":"prompt"'*) say 'done';;
  esac
done
CLI
# `codex app-server` that only knows its limits.
cat > "$H/bin/codex" <<'CLI'
#!/bin/sh
[ "$1" = app-server ] || exit 1
[ "$2" = --help ] && exit 0
while IFS= read -r line; do
  case "$line" in *rateLimits/read*) echo asked >> "$HOME/codex-asked"; n=$(date +%s); echo '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":97,"windowDurationMins":300,"resetsAt":'$((n + 3000))'},"secondary":{"usedPercent":60,"windowDurationMins":10080,"resetsAt":'$((n + 300000))'}}}}';; esac
done
CLI
printf '#!/bin/sh\necho "[]"\n' > "$H/bin/opencode"; chmod +x "$H/bin/"*
env -i HOME="$H" TMPDIR="$WORK" PATH=/usr/bin:/bin MUYA_PTYD_EXIT_WITH_PARENT=1 target/debug/muya-ptyd --socket "$WORK/p.sock" >"$WORK/ptyd.log" 2>&1 & PIDS+=($!)
for _ in $(seq 100); do [ -S "$WORK/p.sock" ] && break; sleep 0.1; done
mkdir -m 700 "$WORK/state"
env -i HOME="$H" TMPDIR="$WORK" PATH="$H/bin:/usr/bin:/bin" SHELL=/bin/sh MUYA_SSH_BROKER_SOCK="$WORK/b.sock" \
  target/debug/muyad --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker --state-dir "$WORK/state" >"$WORK/muyad.log" 2>&1 & PIDS+=($!); DAEMON=$!
for _ in $(seq 150); do [ -S "$WORK/m.sock" ] && break; sleep 0.1; done
env HOME="$H" TMPDIR="$WORK" PATH="$H/bin:/usr/bin:/bin" MUYA_SOCKET="$WORK/m.sock" MUYA_DEBUG_SOCKET="$WORK/app.sock" "$APP" >"$WORK/app.log" 2>&1 & PIDS+=($!); APPPID=$!
for _ in $(seq 100); do [ -S "$WORK/app.sock" ] && break; sleep 0.1; done
[ -S "$WORK/app.sock" ] || { echo "FAIL the app never bound its debug socket"; tail -5 "$WORK/muyad.log" "$WORK/app.log"; exit 1; }
SHOTS=${BG_SHOTS:-$HERE/screenshots}; mkdir -p "$SHOTS"
python3 -I "$HERE/verify-background-agents.py" "$H" "$WORK/app.sock" "$SHOTS" || fails=$((fails + 1))
kill -0 "$DAEMON" 2>/dev/null || bad "muyad died during the run"
kill -0 "$APPPID" 2>/dev/null || bad "the app died during the run"
echo "verify-background-agents: $fails failure(s)"
[ "$fails" = 0 ]
