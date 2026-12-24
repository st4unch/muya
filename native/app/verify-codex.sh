#!/usr/bin/env bash
# muya-verify: gui
# Drives the real New Agent, Settings, Sessions and Schedules views in an isolated desktop app.
# By default a CLI fixture records the exact argv and supplies deterministic app-server and exec JSON.
# --real uses an installed Codex CLI with no account data, and verifies the daemon detects its terminal.
set -euo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-codex.XXXXXX)
export TMPDIR=$WORK CODEX_HOME=$WORK/codex MUYAD_ARGS="--broker --scheduler"
mkdir -p "$CODEX_HOME"
cleanup() { ./run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

if [ "${1:-}" != "--real" ]; then
    mkdir "$WORK/bin"
    export PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin" SHELL=/bin/sh
    export MUYA_CODEX_TEST_LOG="$WORK/argv"
    cat > "$WORK/bin/codex" <<'PY'
#!/usr/bin/python3
import json
import os
from pathlib import Path
import sys

args = sys.argv[1:]
if args == ["--help"]:
    print("      --no-daemon")
    sys.exit()
if args[:2] == ["app-server", "--help"]:
    sys.exit()
if args and args[0] == "app-server":
    for line in sys.stdin:
        request = json.loads(line)
        if request.get("id") == 2:
            thread = {
                "id": "55f00000-0000-4000-8000-000000000001",
                "name": "Codex fixture thread",
                "cwd": os.path.expanduser("~/projects/api"),
                "createdAt": 1700000000,
            }
            print(json.dumps({"id": 2, "result": {"data": [thread]}}), flush=True)
            break
    sys.exit()

with (Path(__file__).resolve().parents[1] / "argv").open("a") as log:
    print(json.dumps(args), file=log)
if "exec" in args:
    print(json.dumps({"type": "item.completed", "item": {"type": "agent_message", "text": "Scheduled Codex output"}}))
    print(json.dumps({"type": "turn.completed", "usage": {"input_tokens": 1, "output_tokens": 1}}))
else:
    print("Codex terminal fixture is running", flush=True)
    for _ in sys.stdin:
        pass
PY
    chmod +x "$WORK/bin/codex"
fi

./run-dev.sh start >/dev/null
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 3 "$DEV/app-debug.sock"; }
contains() {
    local label=$1 actual=$2 expected=$3
    if [[ "$actual" != *"$expected"* ]]; then printf 'FAIL %s (expected %s, got %s)\n' "$label" "$expected" "$actual"; exit 1; fi
    printf 'PASS %s\n' "$label"
}
await_debug() {
    local label=$1 command=$2 expected=$3 actual=""
    for _ in $(seq 60); do
        actual=$(dbg "$command" 2>/dev/null || true)
        [[ "$actual" == *"$expected"* ]] && break
        sleep 0.3
    done
    contains "$label" "$actual" "$expected"
}
for _ in $(seq 70); do
    if [[ "$(dbg windowid 2>/dev/null || true)" =~ ^[0-9]+$ ]]; then break; fi
    sleep 0.15
done
contains "desktop app is connected" "$(dbg 'newagent-open')" "ok"
contains "Codex is selectable in New agent" "$(dbg 'newagent-set kind codex')" "ok"
dbg "newagent-set workspace $DEV/home/projects/api" >/dev/null
dbg 'newagent-set name Codex verification' >/dev/null
dbg 'newagent-set codex-mode Workspace write' >/dev/null
await_debug "daemon resolves the Codex executable" newagent-state "codex' --no-daemon --sandbox"
if [ "${MUYA_CODEX_UX:-0}" = 1 ]; then
    mkdir -p build/verification-images
    dbg 'newagent-set workspace /tmp' >/dev/null
    for appearance in dark light; do
        dbg "appearance $appearance" >/dev/null
        sleep 0.4
        shot=$(dbg "snap $PWD/build/verification-images/codex-new-agent-$appearance.png")
        contains "New Agent screenshot captured in $appearance appearance" "$shot" "ok"
        audit=$(dbg 'ax-audit')
        contains "Codex form controls are named in $appearance appearance" "$audit" 'unlabelled=0'
        layout=$(dbg 'text-audit')
        contains "Codex form has no overlapping or clipped text in $appearance appearance" "$layout" 'overlaps=0 clipped=0'
        tree=$(dbg 'ax-tree dump')
        contains "Codex provider and configuration are exposed to accessibility in $appearance appearance" "$tree" 'Codex'
        contains "Codex security option description is exposed to accessibility in $appearance appearance" "$tree" 'Allow edits inside the w'
    done
    dbg 'appearance dark' >/dev/null
    dbg "newagent-set workspace $DEV/home/projects/api" >/dev/null
    echo "UX screenshots: $PWD/build/verification-images/codex-new-agent-{dark,light}.png"
elif [ "${MUYA_CODEX_TEST_SCREENSHOTS:-0}" = 1 ]; then
    for appearance in dark light; do
        dbg "appearance $appearance" >/dev/null
        dbg "snap $PWD/build/codex-new-agent-$appearance.png" >/dev/null
    done
fi

if [ "${1:-}" = "--real" ]; then
    dbg newagent-launch >/dev/null
    await_debug "real Codex TUI reaches its welcome screen" text 'Welcome to Codex'
    await_debug "daemon recognizes the real Codex CLI in the terminal" codex-terminal-state 'daemonKind=codex'
    echo 'RESULT: PASS'
    exit
fi

dbg 'newagent-set prompt a prompt with quote chars' >/dev/null
contains "Codex has its own sandbox and approval flags" "$(dbg newagent-state)" '--sandbox workspace-write --ask-for-approval on-request'
dbg 'newagent-set codex-mode Automatic review' >/dev/null
contains "automatic review uses the Codex approval reviewer" "$(dbg newagent-state)" '--approve-for-me'
dbg 'newagent-set codex-mode Workspace write' >/dev/null
dbg 'newagent-set codex-worktree on' >/dev/null
contains "Codex worktree mode is wired" "$(dbg newagent-state)" '--worktree'
dbg 'newagent-set manager on' >/dev/null
contains "the command center uses codex agents" "$(dbg newagent-state)" "codex' agents"
dbg 'newagent-set manager off' >/dev/null
dbg 'newagent-set codex-worktree off' >/dev/null
dbg newagent-launch >/dev/null
await_debug "the Codex command really ran in the desktop terminal" text 'Codex terminal fixture is running'
contains "the Codex tab is labeled as an agent" "$(dbg codex-terminal-state)" 'kind=codex'
contains "the CLI received the prompt as one argument" "$(cat "$MUYA_CODEX_TEST_LOG")" '"--", "a prompt with quote chars"'
dbg 'page sessions' >/dev/null
await_debug "Sessions receives Codex thread metadata" sessions-view 'Codex fixture thread'
contains "the Codex session is selectable" "$(dbg 'sessions-select 55f00000-0000-4000-8000-000000000001')" "ok"
dbg 'sessions-resume 55f00000-0000-4000-8000-000000000001' >/dev/null
await_debug "Sessions starts Codex with the selected thread id" sessions 'Codex fixture thread'
for _ in $(seq 30); do
    grep -Fq '"resume", "--no-daemon", "55f00000-0000-4000-8000-000000000001"' "$MUYA_CODEX_TEST_LOG" && break
    sleep 0.2
done
contains "Resume uses Codex and the exact thread id" "$(cat "$MUYA_CODEX_TEST_LOG")" '"resume", "--no-daemon", "55f00000-0000-4000-8000-000000000001"'
dbg 'page schedules' >/dev/null
await_debug "Schedules is connected to its runner" sched-view 'runner=service'
dbg sched-new >/dev/null
dbg 'sched-set name Codex verification' >/dev/null
dbg 'sched-set prompt run the fixture' >/dev/null
dbg "sched-set folder $DEV/home/projects/api" >/dev/null
dbg 'sched-set provider codex' >/dev/null
dbg 'sched-set effort max' >/dev/null
contains "Codex schedules do not inherit unchecked Claude permissions" "$(dbg sched-editor)" 'provider=codex bypass=false'
dbg sched-save >/dev/null
await_debug "the Codex schedule was saved" sched-view 'Codex verification'
dbg 'sched-run Codex verification' >/dev/null
for _ in $(seq 30); do
    dbg 'sched-history Codex verification' >/dev/null
    actual=$(dbg sched-history-view)
    [[ "$actual" == *$'Success\tRun now'* ]] && break
    dbg sched-history-close >/dev/null
    sleep 0.4
done
contains "the history shows a successful Codex run" "$actual" $'Success\tRun now'
history=$(find "$DEV/home/.claude/muya-schedule-runs" -type f -name '*.jsonl' -print -quit)
contains "Run now captured the Codex exec output" "$(cat "$history")" 'Scheduled Codex output'
contains "the process ran the Codex exec flags" "$(cat "$MUYA_CODEX_TEST_LOG")" '"exec", "--json", "--skip-git-repo-check", "--sandbox", "workspace-write"'
contains "Codex receives the selected reasoning effort" "$(cat "$MUYA_CODEX_TEST_LOG")" 'model_reasoning_effort=\"max\"'
echo 'RESULT: PASS'
