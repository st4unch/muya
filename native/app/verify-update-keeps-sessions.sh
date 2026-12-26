#!/usr/bin/env bash
# muya-verify: gui
# PRD update-keeps-sessions Phase 1 (P1.8): each scenario (see RUN) runs the real same-path update on its own throwaway stack.
# Needs the test-hooks daemons and the hooks app; MUYA_OLD_BIN_DIR = unsigned v5.0.12 muyad + muya-ptyd (unset: built from the
# tag v5.0.12 by scripts/build-daemons-at.sh into native/target/old-bin-v5.0.12, once); SCENARIOS="main pause" runs a subset.
# Negative controls: MUYAD_ENV="MUYA_TEST_NO_SELF_STALE=1 MUYA_TEST_BEGIN_SKIPS_SUPERVISE=1" (D26/D27) or APP_ENV=MUYA_TEST_NO_INSTANCE_GUARD=1 (D28) must make a scenario FAIL.
# IGNORE_OCCLUSION=0 (the app acts on AppKit's occlusion reports) must make main-hidden FAIL: a window off screen is detached (AC24).
# IGNORE_KEYS=0 (key events reach the test copy) must make main-hidden FAIL: keystrokes typed on this Mac would land in its sessions.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
APP=${MUYA_APP_BIN:-$PWD/build/MuyaNative.app/Contents/MacOS/MuyaNative}
OLD_BIN=${MUYA_OLD_BIN_DIR:-}   # unset: the from-5.0.12 scenario builds the tag's daemons itself (native/target/old-bin-v5.0.12)
RUN=${SCENARIOS:-main main-hidden main-late-app ptyd-only-swap updater-exit nopark nohandoff pause muyad-restart begin-wait-auto begin-wait-dialog rollback crash-after-exec from-5.0.12 idle-gate idle-timeout idle-abandon idle-both}
[ -x "$BIN/muyad" ] && [ -x "$BIN/muya-ptyd" ] && [ -x "$APP" ] || { echo "build first: (cd native && cargo build -p muyad -p muya-ptyd --features test-hooks) && native/app/build.sh"; exit 1; }
# The copy an update starts sizes nothing until every other copy with its bundle id has quit, or 20 s have passed.
other=$(pgrep -f 'MacOS/MuyaNative$' | tr '\n' ' '); [ -z "$other" ] || { echo "FAIL another development copy of Muya is open (pid $other): close it first"; exit 1; }
. "$PWD/lib-hooks-daemons.sh"; ensure_hooks_daemons "$BIN" "$NATIVE" || exit 1
fails=0; ALLW=""; ORIG_HOME=$HOME
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1: [$2] lacks [$3]" ;; esac; }
lacks() { case "$2" in *"$3"*) bad "$1: [$2] has [$3]" ;; *) ok "$1" ;; esac; }
yes() { if [ "$2" = yes ]; then ok "$1"; else bad "$1"; fi; }   # $2 = "yes" or anything else

TOOLS=$(mktemp -d /tmp/muya-uks-tools.XXXXXX); TOOLS=$(cd "$TOOLS" && pwd -P)
mkdir -p "$TOOLS/bin"
# The host's own opencode can hang on `session list`; muyad finds this stand-in first on PATH. It lives only in this script's temp dir.
printf '#!/bin/sh\ncase "$1" in --version) echo 0.0.0-test ;; session) echo "[]" ;; esac\nexit 0\n' > "$TOOLS/bin/opencode"; chmod +x "$TOOLS/bin/opencode"
cat > "$TOOLS/pidpath.py" <<'PY'
import ctypes, sys
lib = ctypes.CDLL("/usr/lib/libproc.dylib"); buf = ctypes.create_string_buffer(4096)
n = lib.proc_pidpath(int(sys.argv[1]), buf, 4096)
print(buf.value.decode() if n > 0 else "")
PY
cat > "$TOOLS/jget.py" <<'PY'
import json, sys
v = json.loads(sys.stdin.read() or "{}")
for k in sys.argv[1].split("."):
    v = v.get(k) if isinstance(v, dict) else None
print("null" if v is None else (str(v).lower() if isinstance(v, bool) else v))
PY
cat > "$TOOLS/counter.py" <<'PY'
# Reads a history tail on stdin; prints "ok <first> <last>" when every "CNT n" line is the previous plus one, else "gap <prev> <next>".
import re, sys
nums = [int(m.group(1)) for m in re.finditer(r"^CNT (\d+)\s*$", sys.stdin.read(), re.M)]
if not nums: print("none"); sys.exit()
for a, b in zip(nums, nums[1:]):
    if b != a + 1: print(f"gap {a} {b}"); sys.exit()
print(f"ok {nums[0]} {nums[-1]}")
PY
cat > "$TOOLS/payload.py" <<'PY'
# payload.py <bytes> <file>: lines of 63 characters + newline from a fixed generator, so a corrupted or reordered paste cannot match.
import hashlib, sys
n, out = int(sys.argv[1]), sys.argv[2]
alpha = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
lines = []
for i in range(n // 64):
    d = hashlib.sha256(str(i).encode()).digest() * 2
    lines.append("".join(alpha[b % 62] for b in d[:63]))
open(out, "w").write("\n".join(lines) + "\n")
PY
# above <window number>: the window's own layer, then the on-screen windows above it below the menu bar layer (owner, layer, bounds).
cat > "$TOOLS/above.swift" <<'SW'
import CoreGraphics
let id = CGWindowID(CommandLine.arguments[1])!
let me = (CGWindowListCopyWindowInfo([.optionIncludingWindow], id) as? [[String: Any]])?.first
print("self layer=\(me?[kCGWindowLayer as String] ?? "?") onscreen=\(me?[kCGWindowIsOnscreen as String] ?? "?")")
let list = (CGWindowListCopyWindowInfo([.optionOnScreenAboveWindow], id) as? [[String: Any]] ?? []).filter { ($0[kCGWindowLayer as String] as? Int ?? 0) < 24 }
for w in list { let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
  print("\(w[kCGWindowOwnerName as String] ?? "?") layer=\(w[kCGWindowLayer as String] ?? "?") \(b["X"] ?? "") \(b["Y"] ?? "") \(b["Width"] ?? "")x\(b["Height"] ?? "")") }
SW
cat > "$TOOLS/lat.py" <<'PY'
# lat.py <socket> <command>: milliseconds until the app's debug socket answers (commands without "probe-" run on its main thread).
import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.settimeout(45); t = time.monotonic()
try:
    s.connect(sys.argv[1]); s.sendall((sys.argv[2] + "\n").encode()); got = s.recv(65536)
except OSError: got = b""
print(int((time.monotonic() - t) * 1000) if got else 99999)   # no answer is never "fast"
PY
pidpath() { python3 -I "$TOOLS/pidpath.py" "$1" 2>/dev/null; }
jget() { python3 -I "$TOOLS/jget.py" "$1"; }
export PATH="$TOOLS/bin:$PATH"

# stack <name> [old-daemon-dir]: the old bundle runs under job loops (<job>.exe, .delay, .env steer them); $W/newcopy is the update payload.
# Everything stays a child of this script, because ptyd refuses orphaned peers.
stack() {
  local olddir=${2:-$BIN}
  W=$(mktemp -d /tmp/muya-uks.XXXXXX); W=$(cd "$W" && pwd -P); ALLW="$ALLW $W"
  UPD=0; APPN=0; S_IDLE=""; S_CNT=""; S_FULL=""; S_SCROLL=""   # nothing carries over from the previous scenario
  MAC=Contents/MacOS; B1=$W/bundle/Muya.app/$MAC
  mkdir -p "$W/bundle/Muya.app/$MAC" "$W/newcopy/Muya.app/$MAC" "$W/trash" "$W/home/w1" "$W/home/w2" "$W/tmp"
  cp "$olddir/muyad" "$olddir/muya-ptyd" "$B1/"
  cp "$BIN/muyad" "$BIN/muya-ptyd" "$W/newcopy/Muya.app/$MAC/"
  [ -e "$BIN/muya-ssh-mcp" ] && cp "$BIN/muya-ssh-mcp" "$W/newcopy/Muya.app/$MAC/" && cp "$BIN/muya-ssh-mcp" "$B1/"
  printf "PROMPT='%%# '\nunsetopt BEEP PROMPT_SP\n" > "$W/home/.zshrc"
  echo "$B1/muya-ptyd" > "$W/ptyd.exe"; echo "$B1/muyad" > "$W/muyad.exe"
  cat > "$W/job.sh" <<EOS
#!/bin/sh
# job.sh <ptyd|muyad>
while :; do
  [ -f "$W/\$1.delay" ] && sleep "\$(cat "$W/\$1.delay")"
  exe=\$(cat "$W/\$1.exe"); echo "\$1 start \$(date +%s) \$exe" >> "$W/starts.log"; echo "=== \$1 job start"
  if [ "\$1" = ptyd ]; then
    env HOME="$W/home" HISTFILE=/dev/null TMPDIR="$W/tmp" \$(cat "$W/ptyd.env" 2>/dev/null) "\$exe" --socket "$W/ptyd.sock"
  else
    env HOME="$W/home" HISTFILE=/dev/null TMPDIR="$W/tmp" \$(cat "$W/muyad.env" 2>/dev/null) "\$exe" --socket "$W/muyad.sock" --ptyd "$W/ptyd.sock" --broker
  fi
  sleep 1
done
EOS
  chmod +x "$W/job.sh"
  # What re-registering a launchd agent does here: it is logged; with rereg-kills-muyad it also restarts the muyad job.
  cat > "$W/rereg.sh" <<EOS
#!/bin/sh
for p in \$MUYA_TEST_AGENTS; do echo "\$p \$(date +%s)" >> "$W/agents.log"; done
if [ -f "$W/rereg-kills-muyad" ]; then case "\$MUYA_TEST_AGENTS" in *muyad*) for p in \$(ps -axo pid=,command= | awk -v s="$W/muyad.sock" 'index(\$0, s) && \$0 !~ /job.sh/ && \$0 !~ /awk/ {print \$1}'); do kill -TERM "\$p"; done ;; esac; fi
exit 0
EOS
  chmod +x "$W/rereg.sh"
}
launch_jobs() {
  nohup "$W/job.sh" ptyd >>"$W/ptyd.log" 2>&1 & for _ in $(seq 100); do [ -S "$W/ptyd.sock" ] && break; sleep 0.1; done
  nohup "$W/job.sh" muyad >>"$W/muyad.log" 2>&1 & for _ in $(seq 100); do [ -S "$W/muyad.sock" ] && break; sleep 0.1; done
}
dbg() { printf '%s\n' "$1" | nc -U -w "${DBGW:-8}" "$W/app.sock"; }
# app_start [auto 0|1] [--switched-from=update]: this build's app, attached to the stack; EXPECT names the muyad/ptyd inside the bundle path.
app_start() {
  local auto=$1; shift; APPN=$((${APPN:-0} + 1))
  rm -f "$W/app.sock"
  env HOME="$W/home" TMPDIR="$W/tmp" MUYA_SOCKET="$W/muyad.sock" MUYA_DEBUG_SOCKET="$W/app.sock" \
    MUYA_TEST_EXPECT_MUYAD="$B1/muyad" MUYA_TEST_EXPECT_PTYD="$B1/muya-ptyd" MUYA_TEST_AUTOTAKEOVER="$auto" MUYA_TEST_EXPECT_PRODUCT="" \
    MUYA_TEST_REREGISTER="$W/rereg.sh" MUYA_TEST_IGNORE_OCCLUSION="${IGNORE_OCCLUSION:-1}" MUYA_TEST_IGNORE_KEYS="${IGNORE_KEYS:-1}" ${APP_ENV:-} nohup "$APP" "$@" >"$W/app$APPN.log" 2>&1 &
  for _ in $(seq 100); do [ -S "$W/app.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
}
app_stop() { for pid in $(ps -axEww -o pid=,command= | awk -v w="$W" 'index($0, w) && $2 ~ /MuyaNative$/ {print $1}'); do kill "$pid" 2>/dev/null; done
  for _ in $(seq 30); do [ -z "$(ps -axEww -o pid=,command= | awk -v w="$W" 'index($0, w) && $2 ~ /MuyaNative$/ {print $1}')" ] && break; sleep 0.1; done; }

# Extra KEY=VALUE words for the muyad job (it reads $W/muyad.env on every start); appends, never replaces.
muyad_env() { echo "$*" >> "$W/muyad.env"; }
# Scenarios that test the ptyd handoff / idle exchange itself let the OLD muyad run it (D26 would stop a stale one).
old_acts() { muyad_env MUYA_TEST_NO_SELF_STALE=1; }
sent_before_second_muyad() { awk '/^=== muyad job start/ {n++} n <= 1 && /sending Handoff/ {c++} END {print c + 0}' "$W/muyad.log"; }

leftovers() { [ -n "$ALLW" ] && ps -axEww -o pid=,command= | awk -v w="$ALLW" -v me="$$" 'BEGIN { n = split(w, a, " ") } $1 != me && $2 !~ /(^|\/)(ps|awk)$/ { for (i = 1; i <= n; i++) if (index($0, a[i])) { print $1; break } }'; }
down() {
  [ -n "${W:-}" ] || return 0
  app_stop
  for pid in $(ps -axo pid=,command= | awk -v w="$W/job.sh" 'index($0, w) {print $1}'); do kill "$pid" 2>/dev/null; done
  for round in $(seq 40); do
    left=$(leftovers | tr '\n' ' '); [ -z "${left// }" ] && break
    for pid in $left; do if [ "$round" -lt 20 ]; then kill "$pid" 2>/dev/null; else kill -9 "$pid" 2>/dev/null; fi; done
    sleep 0.2
  done
  # UKS_KEEP=<dir>: the stack's logs survive the cleanup (the dirs are removed either way), so a flaky run can be read afterwards.
  [ -n "${UKS_KEEP:-}" ] && { local k; k="$UKS_KEEP/$(basename "$W")"; mkdir -p "$k"; cp "$W"/*.log "$W"/*.json "$k/" 2>/dev/null; echo "   logs kept in $k (fails so far: $fails)"; }
  rm -rf "$W" 2>/dev/null; [ -e "$W" ] && { sleep 0.5; rm -rf "$W"; }
  W=""
}
trap 'down; rm -rf "$TOOLS"' EXIT
trap 'exit 130' INT TERM

# ---- observation -------------------------------------------------------------------------------------------------------------------
state() { dbg ac-state | tr ' ' '\n' | sed -n "s/^$1=//p"; }
tk() { dbg ac-takeover | tr ' ' '\n' | sed -n "s/^$1=//p"; }
muyad_pid() { ps -axo pid=,command= | awk -v w="$W" 'index($0, w "/muyad.sock") && $0 !~ /job.sh/ && $0 !~ /awk/ {print $1; exit}'; }
ptyd_pid() { ps -axo pid=,command= | awk -v w="$W" 'index($0, w) && $0 ~ /MacOS\/muya-ptyd( |$)/ && $0 !~ /job.sh/ && $0 !~ /exec-with-ctty/ && $0 !~ /awk/ {print $1; exit}'; }
spids() { dbg ac-sessions | awk -F'\t' '{print $2}' | sort | tr '\n' ' '; }
sids() { dbg sessions | awk -F'\t' '{print $1}' | sort | tr '\n' ' '; }
digest_of() { dbg ac-sessions | awk -F'\t' -v i="$1" '$1 == i {print $4}'; }
new_session() { local r; for _ in $(seq 40); do r=$(dbg "new ${1:-$W/home/w1}"); case "$r" in ok*) echo "${r#ok }"; return 0 ;; esac; sleep 0.25; done; return 1; }
typecmd() { # <session id> <command text>: select, type the line and Enter (the text is JSON-encoded here)
  dbg "select $1" >/dev/null; dbg "type $(python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1] + "\n"))' "$2")" >/dev/null
}
typeraw() { dbg "select $1" >/dev/null; dbg "type $(python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$2")" >/dev/null; }
wait_text() { for _ in $(seq "${3:-50}"); do case "$(dbg text)" in *"$2"*) return 0 ;; esac; sleep 0.2; done; return 1; }   # on the selected session
wait_for() { local i; for i in $(seq "${3:-100}"); do [ "$(state "$1")" = "$2" ] && return 0; sleep 0.2; done; return 1; }
wait_log() { for _ in $(seq "${3:-200}"); do grep -q -- "$2" "$1" 2>/dev/null && return 0; sleep 0.2; done; return 1; }   # <file> <fixed string>

# The sessions of a scenario. Output of each is waited for, so the checks below start from a settled state.
S_IDLE=""; S_CNT=""; S_FULL=""; S_SCROLL=""
open_idle()   { S_IDLE=$(new_session); typecmd "$S_IDLE" "echo IDLE-READY"; wait_text x "IDLE-READY" 2 >/dev/null; sleep 0.5; }
open_count()  { S_CNT=$(new_session); typecmd "$S_CNT" 'i=0; while :; do i=$((i+1)); echo CNT $i; sleep 0.05; done'; sleep 1; }
open_full()   { S_FULL=$(new_session)   # alternate screen, repaints its size on SIGWINCH (python: a signal interrupts its sleep at once)
  typecmd "$S_FULL" 'python3 -u -c "import os,signal,sys,time
sys.stdout.write(chr(27)+\"[?1049h\")
def show(*a):
    c,r=os.get_terminal_size(sys.stdout.fileno())
    sys.stdout.write(chr(27)+\"[2J\"+chr(27)+\"[H SIZE=%d %d \"%(r,c))
signal.signal(signal.SIGWINCH,show); show()
while True: time.sleep(0.2)"'; sleep 1.5; }
open_scroll() { S_SCROLL=$(new_session)
  # 20000 numbered rows, each 62 visible bytes plus 160 bytes of no-op SGR: 4.4 MB of output, and the ~6000 rows muyad keeps carry about
  # 1.4 MB of raw bytes, more than the 1 MiB ring. Plain lines would fit the ring and the park would prove nothing.
  typecmd "$S_SCROLL" 'awk '"'"'BEGIN { for (k = 0; k < 20; k++) e = e "\033[1m\033[0m"; for (i = 1; i <= 20000; i++) printf "line %07d %s%s\n", i, "padding-padding-padding-padding-padding-padding-p", e }'"'"
  for _ in $(seq 200); do case "$(dbg "history-hash $S_SCROLL tail 2")" in *"line 0020000"*) break ;; esac; sleep 0.4; done
  sleep 1; }
hist() { dbg "history-hash $1" | head -1; }   # "lines=<n> hash=<h>"

# The update, as the updater does it: the old bundle moves aside, the new one lands at the same path, the old app quits, the new one
# starts with --switched-from=update. Takeover decisions are the app's own (MUYA_TEST_EXPECT_* = the bundle path).
swap_in_new() { UPD=$((${UPD:-0} + 1)); mv "$W/bundle/Muya.app" "$W/trash/Muya.app.$UPD"; cp -R "$W/newcopy/Muya.app" "$W/bundle/Muya.app"
  touch "$B1/muyad" "$B1/muya-ptyd"; }
swap_back() { UPD=$((${UPD:-0} + 1)); mv "$W/bundle/Muya.app" "$W/trash/Muya.app.$UPD"; cp -R "$W/trash/Muya.app.1" "$W/bundle/Muya.app"; touch "$B1/muyad" "$B1/muya-ptyd"; }
update_app() { # <auto 0|1>
  app_stop; swap_in_new; app_start "$1" --switched-from=update; }
# Wait until the new muyad (not $1) is up and the app is connected with $2 sessions.
wait_steady() { local i; for i in $(seq 200); do
    local m; m=$(muyad_pid); [ -n "$m" ] && [ "$m" != "$1" ] && [ "$(state connected)" = true ] && [ "$(state sessions)" = "$2" ] && return 0; sleep 0.25; done; return 1; }
wait_img() { local i; for i in $(seq "${3:-120}"); do [ "$(pidpath "$1")" = "$2" ] && return 0; sleep 0.25; done; return 1; }   # <pid> <path>

# A watcher that samples the app every 100 ms from the relaunch: first non-empty list, then any empty list or shown dialog is recorded.
watch_start() { rm -f "$W/watch.log" "$W/watch.stop"
  ( seen=0; empty=0; dialog=0; samples=0
    while [ ! -f "$W/watch.stop" ]; do
      st=$(printf 'ac-state\n' | nc -U -w 2 "$W/app.sock" 2>/dev/null)
      if [ -n "$st" ]; then n=${st##*sessions=}; n=${n%% *}
        samples=$((samples + 1)); [ "$st" != "${prev:-}" ] && { echo "$samples $st" >> "$W/states.log"; prev=$st; }
        if [ "${n:-0}" -gt 0 ] 2>/dev/null; then seen=1; elif [ "$seen" = 1 ]; then empty=$((empty + 1)); fi
        case "$st" in *"restart=shown"*) dialog=$((dialog + 1)); [ -f "$W/dialog.txt" ] || { echo "$st" > "$W/dialog.txt"; printf 'ac-dialog\n' | nc -U -w 2 "$W/app.sock" >> "$W/dialog.txt" 2>/dev/null; } ;; esac
        echo "samples=$samples seen=$seen empty=$empty dialog=$dialog" > "$W/watch.log"
      fi
      sleep 0.1
    done ) &
  WATCH=$!; WATCH_T0=$(date +%s); }
watch_stop() { touch "$W/watch.stop"; wait "$WATCH" 2>/dev/null; local n; n=$(sed -n 's/.*samples=\([0-9]*\).*/\1/p' "$W/watch.log" 2>/dev/null)
  echo "   watcher: ${n:-0} samples in $(( $(date +%s) - WATCH_T0 )) s (a sample is one debug round trip, about 100 ms plus its own latency)" >&2; cat "$W/watch.log" 2>/dev/null; }
wval() { echo "$1" | tr ' ' '\n' | sed -n "s/^$2=//p"; }

# ---- scenario: main + nopark + nohandoff + rollback share this body -----------------------------------------------------------------
# CONTROL: "" | nopark | nohandoff. ROLLBACK=1 additionally swaps the old copy back.
run_update_scenario() {
  local name=$1 control=${2:-} sessions=${3:-idle count full scroll}
  echo "== $name"
  stack "$name"
  # Without a scrollback key nothing reaches the durable store (Phase 2), so only parking can keep deep history here.
  [ "$control" = nopark ] && { echo "MUYA_TEST_DISABLE_PARK=1 MUYA_TEST_NO_SCROLLBACK_KEY=1" > "$W/muyad.env"; echo "MUYA_TEST_DISABLE_PARK=1" > "$W/ptyd.env"; }
  [ "$control" = nohandoff ] && muyad_env MUYA_TEST_DISABLE_HANDOFF=1
  [ -n "${MUYAD_ENV:-}" ] && muyad_env "$MUYAD_ENV"
  [ -n "${PTYD_ENV:-}" ] && echo "$PTYD_ENV" >> "$W/ptyd.env"
  launch_jobs; app_start 0
  for s in $sessions; do "open_$s"; done
  CAN="CANARY$RANDOM$$"; A=${CAN:0:6}; Bp=${CAN:6}
  [ -n "$S_IDLE" ] && { typecmd "$S_IDLE" "A=$A; Bp=$Bp; echo \"\$A\$Bp\""; sleep 0.8; }
  local img_moved pids_before ptyd_before img_before muyad_before scroll_before dig_before txt_before cnt_last size_before sess_n
  pids_before=$(spids); ptyd_before=$(ptyd_pid); img_before=$(pidpath "$ptyd_before"); muyad_before=$(muyad_pid)
  sess_n=$(state sessions)
  [ -n "$S_IDLE" ] && { dig_before=$(digest_of "$S_IDLE"); dbg "select $S_IDLE" >/dev/null; txt_before=$(dbg text | tr -s ' \n' ' '); }
  [ -n "$S_SCROLL" ] && scroll_before=$(hist "$S_SCROLL")
  [ -n "${UKS_DUMP:-}" ] && [ -n "$S_SCROLL" ] && dbg "history-hash $S_SCROLL tail 20000" > "$UKS_DUMP/scroll-before.txt"
  [ -n "$S_FULL" ] && { dbg "select $S_FULL" >/dev/null; sleep 0.4; size_before=$(dbg text | sed -n 's/.*SIZE=\([0-9]* [0-9]*\).*/\1/p' | head -1)
    [ -z "$size_before" ] && echo "   full-screen size not on screen before the update: $(dbg visibility) text=[$(dbg text | tr -s ' \n' ' ' | cut -c1-160)]"; }
  [ -n "$S_CNT" ] && cnt_last=$(dbg "history-hash $S_CNT tail 3" | tail -1 | sed -n 's/^CNT \([0-9]*\).*/\1/p')
  echo "   before: sessions=$sess_n pids=[$pids_before] ptyd=$ptyd_before img=${img_before##*/..} muyad=$muyad_before"
  [ "$sess_n" = "$(echo $sessions | wc -w | tr -d ' ')" ] || bad "setup: $sess_n sessions open"
  [ "${UPDATER_EXIT:-0}" = 1 ] || app_stop
  swap_in_new; img_moved=$(pidpath "$ptyd_before")
  # D26: the old muyad is stale now and must neither hand off nor replace anything. LATE_APP=1 starts the new app only after
  # several supervisor passes (2 s each); the default starts it at once, as the updater does.
  if [ "${LATE_APP:-0}" = 1 ]; then
    sleep 7
    check "old muyad idle before the app arrives (no Handoff, ptyd image unchanged)" "$(sent_before_second_muyad):$([ "$(pidpath "$ptyd_before")" = "$img_moved" ] && echo same)" "0:same"
  fi
  if [ "${UPDATER_EXIT:-0}" = 1 ]; then   # no takeover: the installer's own muyad takes its planned exit 3 s after the swap (switchover_host RestartDaemon)
    watch_start; ( sleep 3; dbg "ac-rpc debug.updater_exit" >/dev/null ) &
  else watch_start; app_start 1 --switched-from=update; fi
  # HIDE=1: the new copy leaves the screen the moment it is shown, while it reconnects. Seen live as a switch to another app's
  # full-screen Space; minimizing is the deterministic way to get the same AppKit report (window not visible).
  if [ "${HIDE:-0}" = 1 ]; then
    for _ in $(seq 100); do [ "$(dbg takeover-state)" = "regular 1" ] && break; sleep 0.1; done
    dbg minimize >/dev/null; sleep 1
    check "the new copy's window left the screen" "$(dbg visibility | sed -n 's/.*minimized=\([a-z]*\).*/\1/p')" "true"
  fi
  wait_steady "$muyad_before" "$sess_n" || bad "the new muyad did not come up with $sess_n sessions: $(dbg ac-state)"
  local new_img="$B1/muya-ptyd"
  if [ "$control" = nohandoff ]; then sleep 8; else wait_img "$ptyd_before" "$new_img" 160; fi
  sleep 1.5
  local w; w=$(watch_stop)
  echo "   $(dbg ac-takeover)"
  local ptyd_after img_after
  ptyd_after=$(ptyd_pid); img_after=$(pidpath "$ptyd_before")
  if [ "$control" = nohandoff ]; then
    check "control: handoff off leaves ptyd on the old image (the image check cannot pass)" "$([ "$img_after" = "$new_img" ] && echo new || echo old)" "old"
    local st; st=$(dbg ac-upgrade-status)
    check "deferral reported" "$(echo "$st" | jget ptyd_deferred):$(echo "$st" | jget ptyd_deferred_reason)" "true:disabled"
    check "control: with the handoff off the sessions still keep their pids (nothing was restarted)" "$(spids)" "$pids_before"
    down; return
  fi
  if [ "$control" = nopark ]; then
    local rows_b rows_a; rows_b=${scroll_before#lines=}; rows_b=${rows_b%% *}; rows_a=$(hist "$S_SCROLL"); rows_a=${rows_a#lines=}; rows_a=${rows_a%% *}
    check "control: no park loses deep scrollback" "$([ "$(hist "$S_SCROLL")" = "$scroll_before" ] && echo kept || echo lost)" "lost"
    yes "...it lost rows ($rows_b before, $rows_a after: the ring alone came back)" "$([ "$rows_a" -lt "$rows_b" ] && echo yes)"
    check "control: ...the pids were still kept (only the history differs)" "$(spids)" "$pids_before"
    down; return
  fi
  check "same session pids" "$(spids)" "$pids_before"
  check "old muyad sent no Handoff (D26: it left the decision to its successor)" "$(sent_before_second_muyad)" "0"
  check "no attempt marked failed" "$(grep -c 'marked failed' "$W/muyad.log"):$(grep -c '"failed"' "$W/handoff-attempts.json" 2>/dev/null)" "0:0"
  check "ptyd same pid, new image" "$ptyd_after:$img_after" "$ptyd_before:$new_img"
  check "...it ran another file before (the old copy moved aside)" "$([ "$img_moved" != "$new_img" ] && echo yes)" "yes"
  check "same session ids" "$(sids)" "$(echo $(seq 1 $sess_n) | tr ' ' '\n' | sort | tr '\n' ' ')"
  check "list never empty" "$(wval "$w" empty)" "0"
  [ "$(wval "$w" seen)" = 1 ] && ok "...the list was seen non-empty ($(wval "$w" samples) samples)" || bad "the watcher never saw a session: $w"
  check "no dialog" "$(wval "$w" dialog)" "0"
  [ "$(wval "$w" dialog)" != 0 ] && { echo "   dialog text: $(cut -c1-400 "$W/dialog.txt" 2>/dev/null)"; cut -c1-330 "$W/states.log" | sed 's/^/   state: /' | head -14; grep -h 'muya:' "$W"/app2.log | tail -30 | cut -c1-220 | sed 's/^/   app2: /'; }
  # The takeover's activation can bring a minimized window back; hide it again right before the checks.
  [ "${HIDE:-0}" = 1 ] && { dbg minimize >/dev/null; sleep 1; check "...still off the screen when the checks start" "$(dbg visibility | sed -n 's/.*minimized=\([a-z]*\).*/\1/p')" "true"; }
  # The flag that gates streaming (AC24), not the raw occlusion bit: the replica checks below depend on that flag only.
  local vis=false; for _ in $(seq 50); do vis=$(dbg visibility | sed -n 's/^visible=\([a-z]*\).*/\1/p'); [ "$vis" = true ] && break; sleep 0.2; done
  check "the app streams its window within 10 s (a hidden window is detached by AC24, so its screen proves nothing)" "$vis" "true"
  case "$(dbg visibility)" in *"occlusion=true"*) ;; *) echo "   note: the window was hidden by the desktop during the checks ($(dbg visibility)); the test copy ignores AppKit occlusion" ;; esac
  [ "$vis" = true ] || { [ -x "$TOOLS/above" ] || swiftc -O "$TOOLS/above.swift" -o "$TOOLS/above" >/dev/null 2>&1; echo "   $(dbg visibility); windows above it: $("$TOOLS/above" "$(dbg windowid)" 2>&1 | head -6 | tr '\n' ';')"; }
  if [ -n "$S_IDLE" ]; then
    local dig_after; dig_after=$(digest_of "$S_IDLE"); check "screen hash unchanged" "$dig_after" "$dig_before"
    [ "$dig_after" != "$dig_before" ] && { dbg "select $S_IDLE" >/dev/null; echo "   before: [$(echo "$txt_before" | cut -c1-300)]"; echo "   after:  [$(dbg text | tr -s ' \n' ' ' | cut -c1-300)]"; }
  fi
  if [ -n "$S_CNT" ]; then
    local tailtxt c; tailtxt=$(dbg "history-hash $S_CNT tail 1500" | tail -n +2); c=$(printf '%s\n' "$tailtxt" | python3 -I "$TOOLS/counter.py")
    case "$c" in ok*) set -- $c; [ "$cnt_last" -ge "$2" ] && [ "$cnt_last" -lt "$3" ] && ok "no output lost (counter $2..$3 contiguous across the update, boundary $cnt_last inside)" || bad "no output lost: boundary $cnt_last outside $2..$3" ;; *) bad "no output lost: $c" ;; esac
  fi
  [ -n "${UKS_DUMP:-}" ] && [ -n "$S_SCROLL" ] && dbg "history-hash $S_SCROLL tail 20000" > "$UKS_DUMP/scroll-after.txt"
  if [ -n "$S_SCROLL" ]; then
    check "full scrollback kept" "$(hist "$S_SCROLL")" "$scroll_before"
    yes "...and it is deep ($scroll_before rows)" "$([ "$(echo "$scroll_before" | sed -n 's/^lines=\([0-9]*\).*/\1/p')" -gt 5000 ] && echo yes)"
  fi
  # typeable + resize
  local okt=yes id
  local typed="$S_IDLE $S_CNT $S_FULL $S_SCROLL"; [ "${ROLLBACK:-0}" = 1 ] && typed="$S_IDLE $S_CNT $S_FULL"   # rollback compares the scrollback hash later: typing would change it
  for id in $typed; do typeraw "$id" "MK$id"; wait_text x "MK$id" 25 || { okt=no; echo "   no echo in session $id"; }; done
  check "still typeable" "$okt" "yes"
  if [ -n "$S_FULL" ]; then
    dbg "select $S_FULL" >/dev/null; dbg "window 1200 800" >/dev/null; sleep 1.5
    local size_after; size_after=$(dbg text | sed -n 's/.*SIZE=\([0-9]* [0-9]*\).*/\1/p' | head -1)
    echo "   full-screen program size: [$size_before] -> [$size_after]"
    check "resize delivered" "$([ -n "$size_after" ] && [ "$size_after" != "$size_before" ] && echo yes)" "yes"
  fi
  # AC24 after the update, through the app's own path (setWindowVisible): hidden it detaches; shown, it re-attaches with what arrived.
  if [ "${HIDE:-0}" = 1 ] && [ -n "$S_IDLE" ]; then
    dbg "occlude on" >/dev/null; typeraw "$S_IDLE" "HIDDEN$S_IDLE"; sleep 1
    local hid seen=held; hid=$(dbg text); dbg "occlude off" >/dev/null
    case "$hid" in *"HIDDEN$S_IDLE"*) seen=shown ;; esac
    check "AC24: hidden after the update, the session is not streamed (the echo is not on the screen yet)" "$seen" "held"
    wait_text x "HIDDEN$S_IDLE" 25 && ok "AC24: shown again, the session shows the echo typed while hidden" || bad "AC24: shown again, the session did not show the echo typed while hidden"
    # A key event as the keyboard delivers it (window.sendEvent -> keyDown); the scripted `type` input above does not take this path.
    dbg "select $S_IDLE" >/dev/null; dbg 'nsevent "KBD"' >/dev/null; sleep 1.5
    local kb=kept; case "$(dbg text)" in *KBD*) kb=landed ;; esac
    check "a key event from this Mac's keyboard does not reach the test copy's session" "$kb" "kept"
  fi
  if [ -n "$S_IDLE" ]; then
    local hits; hits=$(grep -r -l -F -- "$CAN" "$W" 2>/dev/null | head -3 | tr '\n' ' ')
    check "handoff leaves no content on disk" "$hits" ""
    printf '%s\n' "$CAN-control" > "$W/tmp/canary-control.txt"
    has "...the grep itself works (it finds a planted copy)" "$(grep -r -l -F -- "$CAN" "$W" 2>/dev/null | tr '\n' ' ')" "canary-control.txt"
  fi
  [ -n "${UKS_DUMP:-}" ] && { cp "$W/app2.log" "$UKS_DUMP/$name-app2.log"; cp "$W/muyad.log" "$UKS_DUMP/$name-muyad.log"; cp "$W/ptyd.log" "$UKS_DUMP/$name-ptyd.log"; cp "$W/starts.log" "$UKS_DUMP/$name-starts.log"; }
  if [ "${ROLLBACK:-0}" = 1 ]; then
    local pids_mid="$(spids)" muyad_mid scroll_mid ptyd_mid
    muyad_mid=$(muyad_pid); scroll_mid=$([ -n "$S_SCROLL" ] && hist "$S_SCROLL")
    app_stop; swap_back
    app_start 1 --switched-from=update
    wait_steady "$muyad_mid" "$sess_n" || bad "rollback: the muyad of the old copy did not come up: $(dbg ac-state)"
    wait_img "$ptyd_before" "$B1/muya-ptyd" 160
    sleep 1.5
    echo "   rollback: $(dbg ac-takeover)"
    ptyd_mid=$(ptyd_pid)
    local pairs; pairs=$(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(len(set(r["pair"] for r in d["attempts"] if r.get("kind")=="handoff" and r.get("state")=="ok")))' "$W/handoff-attempts.json" 2>/dev/null)
    check "rollback keeps sessions" "$(spids):$ptyd_mid:$(pidpath "$ptyd_before")" "$pids_before:$ptyd_before:$B1/muya-ptyd"
    check "...and the scrollback hash of AC42 still matches" "$(hist "$S_SCROLL")" "$scroll_before"
    check "...the handoff ran again as its own image pair (2 pairs recorded ok)" "${pairs:-?}" "2"
  fi
  down
}

# ---- scenario: ptyd-only-swap (D26 must not stop a muyad that is not stale) ------------------------------------------------------------
# Only muya-ptyd changes, replaced in place; muyad's file is untouched, so it is current and hands ptyd off by itself, never restarting.
scenario_ptyd_only_swap() {
  echo "== ptyd-only-swap: a current muyad hands ptyd off itself"
  stack ptydonly; launch_jobs; app_start 0
  open_idle; open_count
  local pids_before muyad_before ptyd_before
  pids_before=$(spids); muyad_before=$(muyad_pid); ptyd_before=$(ptyd_pid)
  cp "$W/newcopy/Muya.app/$MAC/muya-ptyd" "$B1/muya-ptyd.new"; mv "$B1/muya-ptyd.new" "$B1/muya-ptyd"
  wait_log "$W/muyad.log" "handoff done" 150 || bad "the current muyad did not hand ptyd off: $(tail -3 "$W/muyad.log" | tr '\n' '|')"
  wait_img "$ptyd_before" "$B1/muya-ptyd" 40
  sleep 1.5; echo "   $(dbg ac-takeover)"
  check "ptyd same pid, new image" "$(ptyd_pid):$(pidpath "$ptyd_before")" "$ptyd_before:$B1/muya-ptyd"
  check "muyad was not restarted" "$(muyad_pid)" "$muyad_before"
  check "same session pids" "$(spids)" "$pids_before"
  check "exactly one Handoff, sent by the first muyad" "$(sent_before_second_muyad):$(grep -c 'sending Handoff' "$W/muyad.log")" "1:1"
  check "no dialog" "$(state restart)" "hidden"
  local okt=yes id; for id in $S_IDLE $S_CNT; do typeraw "$id" "MK$id"; wait_text x "MK$id" 25 || okt=no; done
  check "still typeable" "$okt" "yes"
  down
}

# ---- scenario: pause (AC6, AC62 across the handoff, oversized input) ---------------------------------------------------------------
scenario_pause() {
  echo "== pause: exit during the handoff pause, a 64 KiB paste across the handoff, an oversized paste"
  stack pause; old_acts; echo "MUYA_TEST_HANDOFF_PAUSE_MS=9000" > "$W/ptyd.env"; launch_jobs; app_start 0
  open_idle
  local ex cat1 cat2 c0; ex=$(new_session); cat1=$(new_session); cat2=$(new_session); c0=$(new_session)
  python3 -I "$TOOLS/payload.py" 65536 "$W/p1.src"; python3 -I "$TOOLS/payload.py" 1572864 "$W/big.src"; python3 -I "$TOOLS/payload.py" 65536 "$W/p0.src"
  typecmd "$ex" "while [ ! -e \"$W/go\" ]; do sleep 0.05; done; exit 7"
  typecmd "$cat1" "cat > \"$W/p1.out\""; typecmd "$cat2" "cat > \"$W/big.out\""; typecmd "$c0" "cat > \"$W/p0.out\""
  for _ in $(seq 50); do [ -e "$W/p1.out" ] && [ -e "$W/big.out" ] && [ -e "$W/p0.out" ] && break; sleep 0.2; done
  # Baseline first (no handoff yet): the same paste arrives intact, so a mismatch below is attributable to the handoff.
  dbg "select $c0" >/dev/null; dbg "ac-paste-file $W/p0.src" >/dev/null; sleep 1.5; typeraw "$c0" $'\004'; sleep 0.8
  check "baseline: the same paste with no handoff is intact" "$(shasum "$W/p0.out" | cut -d' ' -f1)" "$(shasum "$W/p0.src" | cut -d' ' -f1)"
  local pids_before; pids_before=$(spids)
  swap_in_new                              # the old muyad notices within 2 s and hands ptyd off; the hook pauses the exec for 9 s
  if wait_log "$W/muyad.log" "sending Handoff" 150; then
    touch "$W/go"                          # the session's program exits inside the pause
    dbg "select $cat1" >/dev/null; local r1; r1=$(dbg "ac-paste-file $W/p1.src")
    dbg "select $cat2" >/dev/null; local r2; r2=$(DBGW=20 dbg "ac-paste-file $W/big.src")
    echo "   pasted during the pause: $r1 / $r2"
    check "the pastes landed inside the pause (the handoff was not done yet)" "$(grep -c "handoff done" "$W/muyad.log")" "0"
  else bad "muyad never sent a Handoff"; fi
  wait_log "$W/muyad.log" "handoff done" 150 || bad "the handoff did not finish: $(tail -3 "$W/muyad.log" | tr '\n' '|')"
  sleep 2; echo "   $(dbg ac-takeover)"
  check "exit during handoff reaped" "$(dbg sessions | awk -F'\t' -v i="$ex" '$1 == i {print $4}')" "Exited (7)"
  typeraw "$cat1" $'\004'; typeraw "$cat2" $'\004'; sleep 2
  check "input across handoff intact" "$(shasum "$W/p1.out" | cut -d' ' -f1)" "$(shasum "$W/p1.src" | cut -d' ' -f1)"
  check "oversized input refused, not cut" "$(stat -f %z "$W/big.out"):$([ "$(tk notDelivered)" -gt 0 ] && echo reported)" "0:reported"
  check "the session processes were not touched" "$(spids)" "$pids_before"
  down
}

scenario_muyad_restart() {
  echo "== muyad-restart: a 64 KiB paste spans the muyad restart"
  stack muyadrestart; muyad_env MUYA_TEST_BEGIN_EXIT_DELAY_MS=2500; launch_jobs; app_start 0   # the old muyad keeps answering for 2.7 s after upgrade.begin
  open_idle; local c; c=$(new_session)
  python3 -I "$TOOLS/payload.py" 65536 "$W/p2.src"
  typecmd "$c" "cat > \"$W/p2.out\""; for _ in $(seq 50); do [ -e "$W/p2.out" ] && break; sleep 0.2; done
  local pids_before muyad_before; pids_before=$(spids); muyad_before=$(muyad_pid)
  echo 6 > "$W/muyad.delay"            # the stand-in launchd takes 6 s to start the new muyad: the app holds input meanwhile
  app_stop; swap_in_new
  app_start 0 --switched-from=update
  wait_for restart shown 150 || bad "no restart dialog: $(dbg ac-state)"
  dbg 'ac-click restart' >/dev/null
  local held=no seen=""
  for _ in $(seq 100); do seen="$seen $(tk holding)"; [ "$(tk holding)" = true ] && { held=yes; break; }; sleep 0.1; done
  [ "$held" = no ] && echo "   holding samples:$seen" | cut -c1-300
  if [ "$held" = yes ]; then
    sleep 1.5   # the old muyad still answers (exit delay 2.7 s), the new one is 6 s away: nothing proves a new service yet
    check "the hold is kept while only the old muyad answers" "$(tk holding)" "true"
    dbg "select $c" >/dev/null; local r; r=$(dbg "ac-paste-file $W/p2.src"); echo "   pasted while the app holds input: $r"
    has "the paste landed in the hold (not sent to the old muyad)" "$r" "held=1 holding=true"
  else bad "the app never held input"; fi
  rm -f "$W/muyad.delay"
  wait_steady "$muyad_before" 2 || bad "the new muyad did not come up: $(dbg ac-state)"
  sleep 3; echo "   $(dbg ac-takeover)"
  typeraw "$c" $'\004'; sleep 1.5
  [ -n "${UKS_DUMP:-}" ] && { cp "$W"/app2.log "$UKS_DUMP/mr-app2.log"; cp "$W/muyad.log" "$UKS_DUMP/mr-muyad.log"; cp "$W/starts.log" "$UKS_DUMP/mr-starts.log"; }
  check "input across muyad restart intact" "$(shasum "$W/p2.out" | cut -d' ' -f1)" "$(shasum "$W/p2.src" | cut -d' ' -f1)"
  check "...and nothing was reported as not delivered" "$(tk notDelivered)" "0"
  check "...the session processes are the same" "$(spids)" "$pids_before"
  down
}

# ---- scenario: begin-wait (D27 on the app side) -------------------------------------------------------------------------------------
# upgrade.begin answers 6 s late, as when it waits for a running handoff: the app's main thread must keep answering meanwhile.
# Negative control: the synchronous upgrade.begin (5.0.12's RestartDialog) must FAIL "main thread answers".
scenario_begin_wait() {   # <auto|dialog>
  local how=$1
  echo "== begin-wait-$how: upgrade.begin takes 6 s; the app stays responsive and the update completes"
  stack "bw$how"; muyad_env MUYA_TEST_UPGRADE_BEGIN_DELAY_MS=6000; launch_jobs; app_start 0
  open_idle; local c; c=$(new_session)
  local pids_before muyad_before; pids_before=$(spids); muyad_before=$(muyad_pid)
  app_stop; swap_in_new
  if [ "$how" = auto ]; then app_start 1 --switched-from=update
  else
    app_start 0 --switched-from=update
    wait_for restart shown 150 || bad "no restart dialog: $(dbg ac-state)"
    ( dbg 'ac-click restart' > "$W/click.out" ) &   # the old app blocks inside this click
  fi
  wait_log "$W/muyad.log" "upgrade.begin waits" 150 || bad "upgrade.begin never reached muyad: $(dbg ac-state)"
  local worst=0 n=0 inside=0 ms st t
  for _ in $(seq 16); do
    ms=$(python3 -I "$TOOLS/lat.py" "$W/app.sock" ac-state); n=$((n + 1)); [ "$ms" -gt "$worst" ] && worst=$ms
    grep -q "upgrade.begin: " "$W/muyad.log" || inside=$((inside + 1))
    sleep 0.25
  done
  st=$(dbg ac-state); t=$(dbg ac-takeover)
  echo "   $n samples ($inside inside the wait), slowest ${worst} ms; $(echo "$st" | cut -c1-160)"
  yes "the samples fell inside upgrade.begin's wait" "$([ "$inside" -ge 5 ] && echo yes)"
  yes "the main thread answers within 1 s while upgrade.begin waits (slowest ${worst} ms)" "$([ "$worst" -lt 1000 ] && echo yes)"
  if [ "$how" = dialog ]; then
    has "...the dialog shows the restart in progress" "$st" "phase=Restarting the service"
    dbg 'ac-click restart' >/dev/null   # pressed again while it waits: ignored
  fi
  wait_steady "$muyad_before" 2 || bad "the new muyad did not come up: $(dbg ac-state)"
  sleep 2; echo "   $(dbg ac-takeover | cut -c1-200)"
  check "one upgrade.begin reached muyad (a second press started nothing)" "$(grep -c "upgrade.begin waits" "$W/muyad.log")" "1"
  check "...the update finished" "$(state phase)" "Done."
  check "...the session processes are the same" "$(spids)" "$pids_before"
  check "...nothing was reported as not delivered" "$(tk notDelivered)" "0"
  [ -n "${UKS_DUMP:-}" ] && cp "$W"/app2.log "$UKS_DUMP/bw-$how-app2.log"
  down
}

scenario_crash_after_exec() {
  echo "== crash-after-exec: one Handoff per image pair, deferred as handoff_failed"
  stack crash; old_acts; echo "MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC=1" > "$W/ptyd.env"; launch_jobs; app_start 0
  open_idle; local muyad_before; muyad_before=$(muyad_pid)
  swap_in_new
  echo "$W/trash/Muya.app.1/$MAC/muya-ptyd" > "$W/ptyd.exe"   # launchd restarts ptyd from the registered (old) copy
  wait_log "$W/muyad.log" "sending Handoff" 200 || bad "no Handoff was sent"
  wait_for connected true 200; sleep 4
  local i m
  for i in 1 2 3; do
    m=$(muyad_pid); kill -TERM "$m" 2>/dev/null
    for _ in $(seq 100); do [ -n "$(muyad_pid)" ] && [ "$(muyad_pid)" != "$m" ] && break; sleep 0.2; done
    wait_for connected true 150; sleep 3
  done
  check "one handoff attempt per pair" "$(grep -c "sending Handoff" "$W/muyad.log")" "1"
  local st; for _ in $(seq 200); do st=$(dbg ac-upgrade-status); [ "$(echo "$st" | jget ptyd_deferred_reason)" = handoff_failed ] && break; sleep 0.3; done
  echo "   status: $(echo "$st" | cut -c1-300)"
  check "deferred after failed handoff" "$(echo "$st" | jget ptyd_deferred):$(echo "$st" | jget ptyd_deferred_reason)" "true:handoff_failed"
  echo "   muyad starts: $(grep -c '^muyad start' "$W/starts.log"); $(grep -c "sending Handoff" "$W/muyad.log") Handoff sent"
  down
}

# ---- scenario: from-5.0.12 (AC11 + AC12) ---------------------------------------------------------------------------------------------
scenario_from_5012() {
  echo "== from-5.0.12: both daemons are protocol-1.3 builds of tag v5.0.12"
  if [ -z "$OLD_BIN" ]; then
    OLD_BIN=$NATIVE/target/old-bin-v5.0.12
    if [ ! -x "$OLD_BIN/muyad" ] || [ ! -x "$OLD_BIN/muya-ptyd" ]; then bash "$NATIVE/scripts/build-daemons-at.sh" v5.0.12 "$OLD_BIN" || { bad "the v5.0.12 daemons could not be built"; return; }; fi
  fi
  if [ -z "$OLD_BIN" ] || [ ! -x "$OLD_BIN/muyad" ] || [ ! -x "$OLD_BIN/muya-ptyd" ]; then bad "MUYA_OLD_BIN_DIR is not set to a directory with the v5.0.12 muyad + muya-ptyd (unsigned build from the tag)"; return; fi
  stack from5012 "$OLD_BIN"; launch_jobs; app_start 0
  open_idle; open_count; local ex; ex=$(new_session); typecmd "$ex" "exit 3"; sleep 1
  dbg "ac-rename $S_IDLE alpha one" >/dev/null; dbg "ac-rename $S_CNT beta two" >/dev/null; dbg "ac-pin $S_IDLE" >/dev/null; dbg "split-group $S_IDLE $S_CNT" >/dev/null; sleep 1
  local names_b pins_b split_b; names_b=$(dbg sessions | awk -F'\t' '$1 <= 3 {print $1 "=" $2}' | tr '\n' ';'); pins_b=$(dbg ac-pins); split_b=$(dbg split-state | sed -n 's/.*groups=\[\([^]]*\)\].*/\1/p')
  echo "   set before the update: names [$names_b] pins [$pins_b] split [$split_b]"
  [ -n "$pins_b" ] && [ -n "$split_b" ] || bad "setup: the pin or the split group was not set"
  local pids_before muyad_before ptyd_before img_before
  pids_before=$(spids); muyad_before=$(muyad_pid); ptyd_before=$(ptyd_pid); img_before=$(pidpath "$ptyd_before")
  app_stop; swap_in_new; img_before=$(pidpath "$ptyd_before"); app_start 1 --switched-from=update   # the image, at the place it was moved to
  wait_steady "$muyad_before" 3 || bad "the new muyad did not come up: $(dbg ac-state)"
  sleep 3; echo "   $(dbg ac-takeover)"
  has "the 1.3 plan was used (no Upgrade)" "$(dbg ac-takeover)" "plan=muyadOnlyNoUpgrade"
  check "same session pids (1.3)" "$(spids)" "$pids_before"
  check "legacy ptyd kept" "$(pidpath "$ptyd_before"):$(ptyd_pid)" "$img_before:$ptyd_before"
  check "old muyad replaced without Upgrade" "$(kill -0 "$muyad_before" 2>/dev/null && echo alive || echo gone):$([ "$(pidpath "$(muyad_pid)")" = "$B1/muyad" ] && echo new):$([ -e "$W/resume-plan.json" ] && echo plan || echo noplan)" "gone:new:noplan"
  local st; st=$(dbg ac-upgrade-status)
  check "deferred reported" "$(echo "$st" | jget ptyd_deferred):$(echo "$st" | jget ptyd_deferred_reason)" "true:legacy"
  local ns; ns=$(new_session); [ -n "$ns" ] && check "new session under deferred ptyd" "$(ps -o ppid= -p "$(dbg ac-sessions | awk -F'\t' -v i="$ns" '$1 == i {print $2}')" | tr -d ' ')" "$ptyd_before"
  check "no dialog" "$(state restart)" "hidden"
  # P3.5 + P3.3: muyad gives the 1.3 sessions a uuid, and the app copies the 5.0.12 names, pins and splits forward onto it.
  for _ in $(seq 60); do case "$(dbg ui-migration)" in state=done*) break ;; esac; sleep 0.25; done
  check "uuid for every 1.3 session, UI state migrated" "$(dbg ui-sessions | awk -F'\t' '$1 <= 3 && $2 ~ /^[0-9a-f-]{36}$/ && $3 == $2' | wc -l | tr -d ' '):$(dbg ui-migration | cut -d' ' -f1)" "3:state=done"
  check "names kept" "$(dbg sessions | awk -F'\t' '$1 <= 3 {print $1 "=" $2}' | tr '\n' ';')" "$names_b"
  check "pins kept" "$(dbg ac-pins)" "$pins_b"
  check "split kept" "$(dbg split-state | sed -n 's/.*groups=\[\([^]]*\)\].*/\1/p')" "$split_b"
  # AC12: close every live session; the exited one stays and must not block
  local mark_t; for id in $S_IDLE $S_CNT $ns; do dbg "close $id" >/dev/null; done; mark_t=$(date +%s)
  local t0=$SECONDS; local done_=no p
  for _ in $(seq 100); do p=$(ptyd_pid); [ -n "$p" ] && [ "$p" != "$ptyd_before" ] && [ "$(pidpath "$p")" = "$B1/muya-ptyd" ] && { done_=yes; break; }; sleep 0.2; done
  local took=$((SECONDS - t0)); sleep 2
  echo "   $(dbg ac-takeover)"
  yes "idle ptyd replaced (within 10 s: took ${took}s)" "$([ "$done_" = yes ] && [ "$took" -le 10 ] && echo yes)"
  check "...muyad sent Upgrade and the app got ptyd.replace_job exactly once" "$(tk replaceJobs):$(tk replaceAcks):$(grep -c 'replacing idle ptyd' "$W/muyad.log")" "1:1:1"
  check "...the app re-registered the ptyd agent only" "$(awk -v t="$mark_t" '$2 >= t {print $1}' "$W/agents.log" | sort -u | tr '\n' ' ')" "com.staunch.muya.ptyd.plist "
  check "...one ptyd restart and no muyad restart during the exchange" "$(awk -v t="$mark_t" '$3 >= t {print $1}' "$W/starts.log" | sort | uniq -c | tr -s ' ' | tr '\n' ';')" " 1 ptyd;"
  sleep 12
  check "once per pair" "$(tk replaceJobs):$(grep -c 'replacing idle ptyd' "$W/muyad.log")" "1:1"
  down
}

# ---- scenarios: idle replacement variants (new-build daemons, no sessions) ----------------------------------------------------------
idle_base() { stack "$1"; old_acts; }   # the old copy runs idle, the update arrives, the new muyad decides
scenario_idle_gate() {
  echo "== idle-gate: a spawn requested during the exchange waits for the ack and the re-link"
  idle_base idlegate; launch_jobs; app_start 0
  swap_in_new
  echo 5 > "$W/ptyd.delay"            # the new ptyd is started ~6 s after it exits: the gate stays closed meanwhile
  for _ in $(seq 200); do [ "$(tk replaceAcks)" = 1 ] && break; sleep 0.2; done
  check "the app acked the replace_job" "$(tk replaceAcks)" "1"
  local t0=$SECONDS r; DBGW=25 r=$(dbg "new $W/home/w1"); local took=$((SECONDS - t0)); rm -f "$W/ptyd.delay"
  echo "   spawn answered after ${took}s: $r"
  has "spawn waits for the gate" "$r" "ok"
  yes "...it waited (answered ${took}s after the ack, behind the ptyd restart)" "$([ "$took" -ge 3 ] && echo yes)"
  local p; p=$(ptyd_pid); check "...and the session runs under the new ptyd image" "$(pidpath "$p")" "$B1/muya-ptyd"
  down
}
scenario_idle_timeout() {
  echo "== idle-timeout: the ack withheld, the waiting spawn gets PtydUnavailable after 10 s"
  idle_base idletimeout; launch_jobs; APP_ENV="MUYA_TEST_WITHHOLD_REPLACE_ACK=1" app_start 0
  swap_in_new
  for _ in $(seq 200); do [ "$(tk replaceJobs)" = 1 ] && break; sleep 0.2; done
  check "ptyd.replace_job arrived and was not answered" "$(tk replaceJobs):$(tk replaceAcks)" "1:0"
  local t0=$SECONDS r; DBGW=25 r=$(dbg "new $W/home/w1"); local took=$((SECONDS - t0))
  echo "   spawn answered after ${took}s: $r"
  local refused=no; [ "${r#error}" != "$r" ] && [ "$took" -ge 7 ] && [ "$took" -le 13 ] && refused=yes
  yes "gate times out (spawn refused after ${took}s, 7..13 s)" "$refused"
  wait_log "$W/muyad.log" "did not finish within 10 s" 100 && ok "...muyad reports the exchange did not finish" || bad "no timeout line in the muyad log"
  down
}
scenario_idle_abandon() {
  echo "== idle-abandon: a session opened between the decision and the gate abandons the exchange"
  idle_base idleabandon; muyad_env MUYA_TEST_IDLE_GATE_PAUSE_MS=9000; launch_jobs; app_start 0
  swap_in_new
  if wait_log "$W/muyad.log" "idle gate pause" 150; then
    local r; r=$(new_session); echo "   session opened inside the window: id=$r"
    wait_log "$W/muyad.log" "idle replacement abandoned" 100 && ok "exchange abandoned on new session" || bad "exchange abandoned on new session: $(grep muyad: "$W/muyad.log" | tail -3 | tr '\n' '|')"
    sleep 2; check "...no ptyd.replace_job was sent and the session still runs" "$(tk replaceJobs):$([ -n "$r" ] && echo up)" "0:up"
  else bad "the idle decision never happened (no pause line): $(tail -3 "$W/muyad.log" | tr '\n' '|')"; fi
  down
}
scenario_idle_both() {
  echo "== idle-both: no agent is re-registered while a session exists; one ptyd and one muyad restart follow the last close"
  stack idleboth; touch "$W/rereg-kills-muyad"
  muyad_env MUYA_TEST_DISABLE_HANDOFF=1   # ptyd stays the old image, deferred, until the idle exchange replaces it
  launch_jobs; APP_ENV="MUYA_TEST_NO_REREGISTER_WITH_SESSIONS=1" app_start 0
  local s; s=$(new_session); sleep 0.5
  local muyad_before; muyad_before=$(muyad_pid)
  app_stop; swap_in_new; APP_ENV="MUYA_TEST_NO_REREGISTER_WITH_SESSIONS=1" app_start 1 --switched-from=update
  wait_steady "$muyad_before" 1 || bad "no steady state after the update: $(dbg ac-state)"
  sleep 3; echo "   agents re-registered at the update: [$(cat "$W/agents.log" 2>/dev/null | tr '\n' ' ')]"
  check "the update re-registered no agent while a session existed" "$(cat "$W/agents.log" 2>/dev/null | wc -l | tr -d ' ')" "0"
  local mark; mark=$(date +%s); sleep 1.2; dbg "close $s" >/dev/null
  sleep 15; echo "   $(dbg ac-takeover)"
  echo "   starts after the last close: $(awk -v t="$mark" '$3 >= t {print $1}' "$W/starts.log" | sort | uniq -c | tr -s ' ' | tr '\n' ';')"
  check "idle-both: one ptyd and one muyad restart" "$(awk -v t="$mark" '$3 >= t {print $1}' "$W/starts.log" | sort | uniq -c | tr -s ' ' | tr '\n' ';')" " 1 muyad; 1 ptyd;"
  check "...the agents re-registered after the close are ptyd, then muyad" "$(awk -v t="$mark" '$2 >= t {print $1}' "$W/agents.log" | tr '\n' ' ')" "com.staunch.muya.ptyd.plist com.staunch.muya.muyad.plist "
  down
}

[ -n "${UKS_SOURCE_ONLY:-}" ] && return 0   # lets a debugging shell load the helpers
for sc in $RUN; do
  case "$sc" in
    main) run_update_scenario main "" ;;
    main-hidden) HIDE=1 run_update_scenario main-hidden "" ;;
    main-late-app) LATE_APP=1 run_update_scenario main-late-app "" ;;
    ptyd-only-swap) scenario_ptyd_only_swap ;;
    updater-exit) UPDATER_EXIT=1 run_update_scenario updater-exit "" ;;
    nopark) LATE_APP=1 run_update_scenario nopark nopark "idle scroll" ;;
    nohandoff) run_update_scenario nohandoff nohandoff "idle count" ;;
    rollback) LATE_APP=1 ROLLBACK=1 run_update_scenario rollback "" "idle scroll" ;;
    pause) scenario_pause ;;
    muyad-restart) scenario_muyad_restart ;;
    begin-wait-auto) scenario_begin_wait auto ;;
    begin-wait-dialog) scenario_begin_wait dialog ;;
    crash-after-exec) scenario_crash_after_exec ;;
    from-5.0.12) scenario_from_5012 ;;
    idle-gate) scenario_idle_gate ;;
    idle-timeout) scenario_idle_timeout ;;
    idle-abandon) scenario_idle_abandon ;;
    idle-both) scenario_idle_both ;;
    *) bad "unknown scenario $sc" ;;
  esac
done

echo "== end: nothing of the throwaway HOMEs may be left running"
down; sleep 1.2
check "no process of any throwaway HOME remains" "$(leftovers | tr '\n' ' ')" ""
check "every throwaway dir is removed" "$(for w in $ALLW; do [ -e "$w" ] && echo "$w"; done | tr '\n' ' ')" ""
echo "RESULT: $([ $fails = 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" = 0 ]
