#!/usr/bin/env bash
# muya-verify: gui
# Drives the real New Agent, Settings, Schedules and terminal views in an isolated desktop app (PRD opencode-parity).
# Default: a compiled fixture named `opencode` (the daemon finds the TUI by process name, so a script would not do) records its
# argv and permission env, answers `session list`, `run --format json`, and acts as a TUI whose footer follows the real one
# (busy = "esc interrupt", dialog = "Permission required", agent = "Build ·" / "Plan ·"; Tab toggles Plan).
# --real: the installed opencode with a throwaway HOME and a free model: the daemon must recognise the real TUI and its mode.
# MUYA_OPENCODE_UX=1 also writes light and dark screenshots of the New agent sheet and the Settings opencode row.
set -euo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-opencode.XXXXXX)
export TMPDIR=$WORK MUYAD_ARGS="--broker --scheduler"
cleanup() { [ -z "${OC_PORT:-}" ] || HOME="${DEV:-/nonexistent}/home" opencode service stop </dev/null >/dev/null 2>&1 || true; [ -z "${OC_PORT:-}" ] || { . "$PWD/lib-ports.sh"; release_port "$OC_PORT"; }; ./run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM
REAL=0; [ "${1:-}" = "--real" ] && REAL=1

mkdir "$WORK/bin"
export SHELL=/bin/sh MUYA_OPENCODE_TEST_LOG="$WORK/argv"
if [ "$REAL" = 1 ]; then
    command -v opencode >/dev/null || { echo "SKIP: opencode is not installed"; exit 0; }
    export PATH="$(dirname "$(command -v opencode)"):/usr/bin:/bin:/usr/sbin:/sbin" OPENCODE_DISABLE_AUTOUPDATE=1
    export OPENCODE_CONFIG_CONTENT='{"model":"opencode/big-pickle"}'
else
    export PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    cat > "$WORK/opencode.c" <<'C'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

static void logline(int argc, char **argv) {
    FILE *f = fopen(LOG, "a");
    if (!f) return;
    const char *perm = getenv("OPENCODE_PERMISSION");
    fprintf(f, "PERM=%s |", perm ? perm : "");
    for (int i = 1; i < argc; i++) fprintf(f, " %s", argv[i]);
    fprintf(f, "\n");
    fclose(f);
    char cwd[1024];
    if (getcwd(cwd, sizeof cwd) && (f = fopen(LOG ".cwd", "a"))) { fprintf(f, "%s |", cwd); for (int i = 1; i < argc; i++) fprintf(f, " %s", argv[i]); fprintf(f, "\n"); fclose(f); }
}

static int busy = 0, perm = 0, plan = 0;
static void draw(void) {
    printf("\033[2J\033[H  opencode fixture is running\r\n");
    if (perm) printf("  ┃  △ Permission required\r\n  ┃    # Shell command\r\n  ┃  $ echo hello\r\n  ┃   Allow once   Allow always   Reject\r\n");
    printf("  ┃  %s · Fixture Model OpenCode\r\n  ╹▀▀▀\r\n", plan ? "Plan" : "Build");
    if (busy) printf("   ⬝⬝■■■  esc interrupt        tab agents  ctrl+p commands\r\n");
    else printf("   /work        8.2K (4%%)  ctrl+p commands\r\n");
    fflush(stdout);
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "--version")) { puts("1.18.32"); return 0; }
    // opencode 2.x lists --standalone in its help; the daemon asks the binary, so the fixture answers like 2.x.
    if (argc > 1 && !strcmp(argv[1], "--help")) { puts("  --standalone  Run with a private server instead of the background service\n  --session  id\n  --auto"); return 0; }
    if (argc > 2 && !strcmp(argv[1], "session")) {
        FILE *f = fopen(SESS, "r");
        if (!f) { puts("[]"); return 0; }
        char b[4096]; size_t n;
        while ((n = fread(b, 1, sizeof b, f)) > 0) fwrite(b, 1, n, stdout);
        fclose(f); return 0;
    }
    logline(argc, argv);
    if (argc > 1 && !strcmp(argv[1], "run")) {
        puts("{\"type\":\"step_start\",\"part\":{\"type\":\"step-start\"}}");
        puts("{\"type\":\"text\",\"part\":{\"type\":\"text\",\"text\":\"Scheduled opencode output\"}}");
        puts("{\"type\":\"step_finish\",\"part\":{\"reason\":\"stop\",\"type\":\"step-finish\",\"cost\":0}}");
        return 0;
    }
    for (int i = 1; i + 1 < argc; i++) if (!strcmp(argv[i], "--agent") && !strcmp(argv[i + 1], "plan")) plan = 1;
    struct termios t; tcgetattr(0, &t); t.c_lflag &= ~(ICANON | ECHO); tcsetattr(0, TCSANOW, &t);
    draw();
    char word[64]; int w = 0, c;
    while (read(0, &c, 0) >= 0 && (c = getchar()) != EOF) {
        if (c == '\t') plan = !plan;
        else if (c == '\r' || c == '\n') {
            word[w] = 0;
            if (!strcmp(word, "busy")) busy = 1; else if (!strcmp(word, "idle")) busy = 0;
            else if (!strcmp(word, "perm")) perm = 1; else if (!strcmp(word, "ok")) perm = 0;
            w = 0;
        } else if (w < 63) word[w++] = (char)c;
        draw();
    }
    return 0;
}
C
    cc -DLOG="\"$WORK/argv\"" -DSESS="\"$WORK/sessions.json\"" -o "$WORK/bin/opencode" "$WORK/opencode.c"
fi

./run-dev.sh start >/dev/null
. "$TMPDIR/muya-native-dev.state"
WS="$DEV/home/projects/api"
dbg() { printf '%s\n' "$1" | nc -U -w 3 "$DEV/app-debug.sock"; }
contains() {
    local label=$1 actual=$2 expected=$3
    if [[ "$actual" != *"$expected"* ]]; then
        printf 'FAIL %s (expected %s, got %s)\n' "$label" "$expected" "$actual"
        [ -z "${OC_DEBUG:-}" ] || { dbg newagent-state; dbg sessions; dbg text | tail -8; cat "$MUYA_OPENCODE_TEST_LOG" 2>/dev/null; ps -axo pid,ppid,sess,comm,command | grep -i "[o]pencode"; } >&2
        exit 1
    fi
    printf 'PASS %s\n' "$label"
}
lacks() {
    local label=$1 actual=$2 unexpected=$3
    if [[ "$actual" == *"$unexpected"* ]]; then printf 'FAIL %s (found %s in %s)\n' "$label" "$unexpected" "$actual"; exit 1; fi
    printf 'PASS %s\n' "$label"
}
await_debug() {
    local label=$1 command=$2 expected=$3 tries=${4:-60} actual=""
    for _ in $(seq "$tries"); do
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

# ---- COLD New agent: open the sheet and press Launch for opencode at once, before its own agents.bins answer can be in -----------
# The launch must wait for the answer, so the real process argv still has --standalone. (Fixture only: the real TUI is checked below.)
if [ "$REAL" != 1 ]; then
    dbg 'newagent-open' >/dev/null; dbg 'newagent-set kind opencode' >/dev/null; dbg "newagent-set workspace $WORK" >/dev/null
    dbg 'newagent-set name cold-sheet' >/dev/null; dbg 'newagent-set prompt cold sheet run' >/dev/null
    dbg newagent-launch >/dev/null
    coldprocs() { ps -axww -o command= | grep -F "$WORK/bin/opencode" | grep -F -- '--prompt cold sheet run' | grep -v 'grep -F' || true; }
    for _ in $(seq 100); do [ -n "$(coldprocs)" ] && break; sleep 0.3; done
    contains "STANDALONE cold New agent launch: the real process argv has --standalone" "$(coldprocs)" '--standalone'
    # Close the cold tab so the later checks (one opencode tab, "first launch" order) see the same stack as before.
    coldid=$(dbg sessions | awk -F'\t' '$2=="cold-sheet"{print $1}' | head -1); [ -z "$coldid" ] || dbg "close $coldid" >/dev/null
    sleep 3   # the daemon caches its process snapshot for 2 s; a tab started inside that window is not re-parsed (no further output)
    for _ in $(seq 30); do [[ "$(dbg newagent-state 2>/dev/null || true)" == *"kind="* ]] || break; sleep 0.2; done
fi

# ---- AC1.1 Settings: the default mode row lists exactly opencode's five modes, and New agent starts from it -------------------
contains "desktop app is connected" "$(dbg 'newagent-open')" "ok"
contains "opencode is selectable in New agent" "$(dbg 'newagent-set kind opencode')" "ok"
dbg "newagent-set workspace $WS" >/dev/null
if [ "$REAL" = 1 ]; then
    # opencode 2.x keeps one managed background service per machine on a fixed port, and `session list` / the TUI start or reach
    # it. The throwaway HOME must not meet the operator's own service on that port: give it a port of its own, and stop only it.
    . "$PWD/lib-ports.sh"; OC_PORT=$(claim_port 49000 900)
    HOME="$DEV/home" opencode service set port "$OC_PORT" </dev/null >/dev/null 2>&1 || true
    await_debug "daemon resolves the installed opencode (a fresh HOME has no sessions: empty answer)" newagent-state "opencode'"
else
    await_debug "daemon resolves the opencode executable to an absolute path" newagent-state "command='$WORK/bin/opencode'"
fi
state=$(dbg newagent-state)
contains "AC1.2 New agent offers exactly the five real modes" "$state" 'ocModes=opencode defaults,Ask first,Accept edits,Plan,Bypass permissions'
contains "AC2.1 the opencode tab shows the Branch field" "$state" 'branchVisible=true'
contains "AC2.4 a folder that is not a git repository disables it, with the reason" "$state" 'branchEnabled=false branchHelp=[Branch needs a git repository. This folder is not one.]'
contains "AC1.5 a fresh install starts opencode with --auto, as before" "$state" "--auto"
dbg 'newagent-close' >/dev/null
contains "AC1.1 Settings stores the default mode" "$(dbg 'settings-set opencodePermissionMode Plan')" "ok"
contains "AC1.1 Settings reads it back" "$(dbg 'settings-get opencodePermissionMode')" "Plan"
contains "Settings rows include the opencode row" "$(dbg settings-rows)" 'opencodePermissionMode='
dbg 'newagent-open' >/dev/null; dbg 'newagent-set kind opencode' >/dev/null; dbg "newagent-set workspace $WS" >/dev/null
await_debug "New agent starts from the Settings default" newagent-state "opencode' --standalone --agent plan"
if [ "${MUYA_OPENCODE_UX:-0}" = 1 ]; then
    mkdir -p build/verification-images
    dbg 'newagent-set workspace /tmp' >/dev/null
    for appearance in dark light; do
        dbg "appearance $appearance" >/dev/null; sleep 0.4
        contains "New agent screenshot ($appearance)" "$(dbg "snap $PWD/build/verification-images/opencode-new-agent-$appearance.png")" "ok"
        contains "opencode form controls are named ($appearance)" "$(dbg 'ax-audit')" 'unlabelled=0'
        contains "opencode form has no overlapping or clipped text ($appearance)" "$(dbg 'text-audit')" 'overlaps=0 clipped=0'
    done
    dbg 'newagent-close' >/dev/null
    dbg 'settings-open' >/dev/null
    for appearance in dark light; do
        dbg "appearance $appearance" >/dev/null; sleep 0.4
        dbg 'settings-scroll-end' >/dev/null; sleep 0.3
        contains "Settings screenshot ($appearance)" "$(dbg "settings-snap $PWD/build/verification-images/opencode-settings-$appearance.png")" "ok"
    done
    dbg 'settings-close' >/dev/null; dbg 'appearance dark' >/dev/null
    dbg 'newagent-open' >/dev/null; dbg 'newagent-set kind opencode' >/dev/null; dbg "newagent-set workspace $WS" >/dev/null
fi

# ---- AC1.2 every mode types the matching flag or env; Claude and Codex commands are untouched ------------------------------------
dbg 'newagent-set opencode-mode opencode defaults' >/dev/null
lacks "default adds no flag and no env" "$(dbg newagent-state)" 'OPENCODE_PERMISSION'
dbg 'newagent-set opencode-mode Ask first' >/dev/null
contains "Ask first sets edit and bash to ask" "$(dbg newagent-state)" 'OPENCODE_PERMISSION='"'"'{"edit":"ask","bash":"ask"}'"'"
contains "Ask first also sets the inline config opencode 2.x reads" "$(dbg newagent-state)" 'OPENCODE_CONFIG_CONTENT='"'"'{"permission":{"edit":"ask","bash":"ask"}}'"'"
dbg 'newagent-set opencode-mode Accept edits' >/dev/null
contains "Accept edits allows edits and asks for bash" "$(dbg newagent-state)" 'OPENCODE_PERMISSION='"'"'{"edit":"allow","bash":"ask"}'"'"
dbg 'newagent-set opencode-mode Bypass permissions' >/dev/null
contains "Bypass uses opencode's own --auto" "$(dbg newagent-state)" "opencode' --standalone --auto"
dbg 'newagent-set kind claude' >/dev/null
contains "AC1.4 a Claude command keeps its own mode flag" "$(dbg newagent-state)" '--permission-mode'
lacks "AC1.4 and nothing of opencode" "$(dbg newagent-state)" 'OPENCODE_PERMISSION'
dbg 'newagent-set kind opencode' >/dev/null
dbg 'newagent-set opencode-mode Ask first' >/dev/null
dbg 'newagent-set name opencode verification' >/dev/null
dbg 'newagent-set prompt check the build' >/dev/null
dbg newagent-launch >/dev/null
if [ "$REAL" = 1 ]; then
    await_debug "real opencode TUI is on screen" text 'OpenCode' 100
    await_debug "AC6 daemon recognises the real opencode TUI" codex-terminal-state 'daemonKind=opencode' 60
    # The prompt starts a turn: the real footer shows `esc interrupt` while it runs, and the rail says Working.
    await_debug "AC6.1 the real busy footer is read as Working" codex-terminal-state 'busy=true' 100
    await_debug "AC6.1 and it goes idle when the reply is done" codex-terminal-state 'busy=false' 200
    contains "AC1.2 the real TUI runs the Ask first permission override (agent footer says Build)" "$(dbg codex-terminal-state)" 'mode=build'
    echo 'RESULT: PASS (real)'
    exit
fi
await_debug "the opencode command really ran in the desktop terminal" text 'opencode fixture is running'
contains "the tab is labeled as an agent" "$(dbg codex-terminal-state)" 'kind=opencode'
log=$(cat "$MUYA_OPENCODE_TEST_LOG")
contains "AC1.2 the CLI got the permission override" "$log" 'PERM={"edit":"ask","bash":"ask"} |'
contains "the CLI got the prompt as one argument" "$log" '--prompt check the build'
# The process's own argv (what ps reports), not what Muya intended to type. This is the first opencode launch after the stack started.
procs() { ps -axww -o command= | grep -F "$WORK/bin/opencode" | grep -v 'grep -F' || true; }
contains "STANDALONE new opencode tab: the real process argv has --standalone (first launch after start)" "$(procs | grep -F -- '--prompt check the build')" '--standalone'

# ---- AC6 live status ----------------------------------------------------------------------------------------------------------
await_debug "AC6 the daemon recognises the opencode terminal" codex-terminal-state 'daemonKind=opencode' 200
contains "idle opencode is not Working" "$(dbg codex-terminal-state)" 'busy=false'
dbg 'type "busy\n"' >/dev/null
await_debug "AC6.1 a busy footer reports Working" codex-terminal-state 'busy=true'
contains "AC6.1 the rail state says Working" "$(dbg codex-terminal-state)" 'state=Working'
dbg 'type "idle\n"' >/dev/null
await_debug "AC6.1 an idle footer stops Working" codex-terminal-state 'busy=false'
dbg 'type "perm\n"' >/dev/null
await_debug "AC6.2 the permission dialog is detected" codex-terminal-state 'permission=true'
contains "AC6.2 the rail state says Needs permission" "$(dbg codex-terminal-state)" 'state=Needs permission'
dbg 'type "ok\n"' >/dev/null
await_debug "AC6.2 the dialog clears" codex-terminal-state 'permission=false'

# ---- AC1.3 the agent can be switched while running (Tab), nothing else can -----------------------------------------------------
contains "the footer's agent is read (Build)" "$(dbg codex-terminal-state)" 'mode=build'
contains "AC1.3 switching to Plan presses Tab until the footer says Plan" "$(dbg 'opencode-agent plan')" "ok"
await_debug "AC1.3 the daemon sees Plan" codex-terminal-state 'mode=plan'
dbg 'opencode-agent build' >/dev/null
await_debug "AC1.3 and back to Build" codex-terminal-state 'mode=build'

# ---- AC3.3 / AC3.1 the conversation id of a fresh TUI, and what the app annotates ------------------------------------------------
now_ms=$(python3 -c 'import time; print(int(time.time()*1000)+500)')
printf '[{"id":"ses_fixture01","title":"fixture","updated":%s,"created":%s,"projectId":"global","directory":"%s"}]\n' "$now_ms" "$now_ms" "$WS" > "$WORK/sessions.json"
# The TUI redraws while it works; the fixture redraws on any input, so poke it until the (20 s cached) list is read again.
for _ in $(seq 80); do
    dbg 'type "idle\n"' >/dev/null
    [[ "$(dbg codex-terminal-state)" == *'daemonSessionId=ses_fixture01'* ]] && break
    sleep 0.5
done
contains "AC3.3 the one new session of the folder becomes the tab's conversation" "$(dbg codex-terminal-state)" 'daemonSessionId=ses_fixture01'
await_debug "AC3.1 the app annotates kind, mode and conversation" restore-annotations 'opencode/ask/ses_fixture01' 60

# ---- an agent opens an opencode tab through MCP open_session (the broker's payload reaches the app's open_session handler) ------
contains "open_session for opencode is accepted" "$(dbg 'split-open {"name":"oc-mcp","agent":"opencode","initialMessage":"mcp-made","cwd":"'"$WS"'","unattended":false}')" "ok"
for _ in $(seq 40); do [[ "$(procs)" == *'--prompt mcp-made'* ]] && break; sleep 0.3; done
contains "STANDALONE open_session opencode tab: the real process argv has --standalone" "$(procs | grep -F -- '--prompt mcp-made')" '--standalone'

# ---- AC2 worktree: Muya makes it, opencode starts inside it --------------------------------------------------------------------
REPO="$WORK/repo"; mkdir "$REPO"
git -C "$REPO" init -q -b main; printf '.env\n' > "$REPO/.gitignore"; printf 'a\n' > "$REPO/a.txt"; printf 'TOKEN=fixture\n' > "$REPO/.env"
git -C "$REPO" add .gitignore a.txt; git -C "$REPO" -c user.email=t@t -c user.name=t commit -q -m init
dbg 'newagent-open' >/dev/null; dbg 'newagent-set kind opencode' >/dev/null; dbg "newagent-set workspace $REPO" >/dev/null
contains "AC2.1 a git folder enables the Branch field" "$(dbg newagent-state)" 'branchEnabled=true branchHelp=[Muya creates an isolated git worktree and starts opencode in it]'
if [ "${MUYA_OPENCODE_UX:-0}" = 1 ]; then
    dbg 'newagent-set branch feature/oc-wt' >/dev/null
    for appearance in dark light; do
        dbg "appearance $appearance" >/dev/null; sleep 0.4
        contains "opencode Branch field screenshot ($appearance)" "$(dbg "snap $PWD/build/verification-images/opencode-branch-$appearance.png")" "ok"
        contains "Branch field has no overlapping or clipped text ($appearance)" "$(dbg 'text-audit')" 'overlaps=0 clipped=0'
    done
    dbg 'appearance dark' >/dev/null
fi
dbg 'newagent-set branch main' >/dev/null; dbg newagent-launch >/dev/null
await_debug "AC2.3 a branch that is checked out is refused with a clear message" newagent-state 'error=[Branch main is already checked out in another worktree. Pick a different branch name.]'
[ ! -e "$WORK/repo-worktrees/main" ] && echo 'PASS AC2.3 nothing was created for the refused branch' || { echo 'FAIL worktree dir left behind'; exit 1; }
before=$(wc -l < "$MUYA_OPENCODE_TEST_LOG.cwd")
dbg 'newagent-set branch feature/oc-wt' >/dev/null; dbg 'newagent-set opencode-mode Ask first' >/dev/null; dbg newagent-launch >/dev/null
WT="$WORK/repo-worktrees/feature-oc-wt"
for _ in $(seq 60); do [ "$(wc -l < "$MUYA_OPENCODE_TEST_LOG.cwd")" -gt "$before" ] && break; sleep 0.3; done
contains "AC2.2 git has the new worktree on the new branch" "$(git -C "$REPO" worktree list)" 'feature/oc-wt'
contains "AC2.2 the gitignored .env was copied like Claude's flow does" "$(cat "$WT/.env")" 'TOKEN=fixture'
contains "AC2.2 opencode started with its working directory in the worktree" "$(tail -1 "$MUYA_OPENCODE_TEST_LOG.cwd")" 'repo-worktrees/feature-oc-wt |'
contains "AC2.2 and with the chosen permission mode" "$(tail -3 "$MUYA_OPENCODE_TEST_LOG")" 'PERM={"edit":"ask","bash":"ask"} |'
dbg 'newagent-open' >/dev/null; dbg 'newagent-set kind opencode' >/dev/null; dbg "newagent-set workspace $REPO" >/dev/null
dbg 'newagent-set branch feature/oc-wt' >/dev/null; dbg newagent-launch >/dev/null
await_debug "AC2.3 reusing the same worktree is refused with a clear message" newagent-state 'error=[A worktree for feature/oc-wt already exists. Pick a different branch name.]'
dbg 'newagent-close' >/dev/null

# ---- AC4 schedules ---------------------------------------------------------------------------------------------------------------
dbg 'page schedules' >/dev/null
await_debug "Schedules is connected to its runner" sched-view 'runner=service'
dbg sched-new >/dev/null
dbg 'sched-set name opencode verification' >/dev/null
dbg 'sched-set prompt run the fixture' >/dev/null
dbg "sched-set folder $WS" >/dev/null
dbg 'sched-set provider opencode' >/dev/null
contains "AC4.3 opencode schedules do not inherit unchecked Claude permissions" "$(dbg sched-editor)" 'provider=opencode bypass=false'
dbg sched-save >/dev/null
await_debug "the opencode schedule was saved" sched-view 'opencode verification'
dbg 'sched-run opencode verification' >/dev/null
for _ in $(seq 30); do
    dbg 'sched-history opencode verification' >/dev/null
    actual=$(dbg sched-history-view)
    [[ "$actual" == *$'Success\tRun now'* ]] && break
    dbg sched-history-close >/dev/null
    sleep 0.4
done
contains "AC4.1 the history shows a successful opencode run" "$actual" $'Success\tRun now'
history=$(find "$DEV/home/.claude/muya-schedule-runs" -type f -name '*.jsonl' -print -quit)
contains "AC4.1 Run now captured the reply text of the last step" "$(cat "$history")" 'Scheduled opencode output'
log=$(cat "$MUYA_OPENCODE_TEST_LOG")
contains "AC4.1 the process ran opencode run --format json with the prompt after --" "$log" '| run --format json -- run the fixture'
contains "AC4.1 a non-bypass run is acceptEdits: edits allowed, the rest asks" "$log" 'PERM={"edit":"allow","bash":"ask"} | run --format json'
dbg sched-history-close >/dev/null
dbg sched-new >/dev/null
dbg 'sched-set name opencode bypass' >/dev/null
dbg 'sched-set prompt run it unattended' >/dev/null
dbg "sched-set folder $WS" >/dev/null
dbg 'sched-set provider opencode' >/dev/null
dbg 'sched-set bypass on' >/dev/null
dbg sched-save >/dev/null
await_debug "the bypass schedule was saved" sched-view 'opencode bypass'
dbg 'sched-run opencode bypass' >/dev/null
for _ in $(seq 40); do grep -Fq -- '--auto -- run it unattended' "$MUYA_OPENCODE_TEST_LOG" && break; sleep 0.3; done
contains "AC4.1 a bypass run passes --auto and no permission override" "$(cat "$MUYA_OPENCODE_TEST_LOG")" 'PERM= | run --format json --auto -- run it unattended'

# ---- AC5.1 resources: an MCP server lands in opencode's own config, nothing else is touched ---------------------------------------
mkdir -p "$DEV/home/.config/opencode"
printf '{"theme":"x","mcp":{"keep":{"type":"local","command":["a"],"enabled":true}}}\n' > "$DEV/home/.config/opencode/opencode.json"
res=$(dbg 'rpc-json resources.install_mcp {"name":"files","command":"npx","args":["-y","srv"],"agent":"opencode"}')
lacks "AC5.1 installing an MCP server for opencode succeeds" "$res" 'error'
cfg=$(cat "$DEV/home/.config/opencode/opencode.json")
contains "AC5.1 the server is in opencode's one-array shape" "$cfg" '"npx"'
contains "AC5.1 other keys of opencode.json survive" "$cfg" '"theme": "x"'
contains "AC5.1 the existing server survives" "$cfg" '"keep"'
[ ! -e "$DEV/home/.claude.json" ] && echo 'PASS AC5.1 Claude'"'"'s config was not touched' || { echo 'FAIL Claude config written'; exit 1; }

# ---- a restored opencode tab: a fresh stack (cold muyad, no terminals) and an app that resumes the saved conversation ------------
./run-dev.sh stop >/dev/null 2>&1
MUYA_DEV_NO_APP=1 ./run-dev.sh start >/dev/null
. "$TMPDIR/muya-native-dev.state"
WS="$DEV/home/projects/api"; mkdir -p "$WS"
PREFS="$DEV/home/Library/Application Support/MuyaNative"; mkdir -p "$PREFS"
python3 -I - "$PREFS/prefs.json" "$WS" <<'PY'
import json, sys
json.dump({"resumeOnLaunch": True, "lastOpencodeSessions": [{"sessionId": "ses_restore01", "cwd": sys.argv[2], "name": "restored oc"}]}, open(sys.argv[1], "w"))
PY
./run-dev.sh app >/dev/null
for _ in $(seq 100); do [[ "$(procs)" == *'--session ses_restore01'* ]] && break; sleep 0.3; done
contains "STANDALONE restored opencode tab: the real process argv has --session and --standalone (cold daemon, first launch)" "$(procs | grep -F -- '--session ses_restore01')" '--standalone'
echo 'RESULT: PASS'
