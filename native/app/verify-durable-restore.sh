#!/usr/bin/env bash
# muya-verify: headless
# PRD update-keeps-sessions Phase 2 (P2.7): durable restore, one scenario per AC group, each on its own throwaway stack.
# Needs the test-hooks daemons and the hooks app. SCENARIOS="ptyd-crash reboot" runs a subset; UKS_KEEP=<dir> keeps each stack's logs.
# Negative control: MUYAD_ENV="MUYA_TEST_DISABLE_DURABLE_RESTORE=1" must turn every restore check red (scenario control-durable-off asserts it in-script).
# AC43 keychain query (read-only, real HOME) runs only with UKS_KEYCHAIN_QUERY=1; otherwise it prints SKIP.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
APP=${MUYA_APP_BIN:-$PWD/build/MuyaNative.app/Contents/MacOS/MuyaNative}
RUN=${SCENARIOS:-unit annotate-facts agent-identity ptyd-crash opencode-restore singular at-rest app-closes-mid-restore second-app-completes control-durable-off reboot failed-handoff crash-after-exec shutdown-order no-key suspension reboot-optout muyad-dies-mid-restore}
[ -x "$BIN/muyad" ] && [ -x "$BIN/muya-ptyd" ] && [ -x "$APP" ] || { echo "build first: (cd native && cargo build -p muyad -p muya-ptyd --features test-hooks) && native/app/build.sh"; exit 1; }
. "$PWD/lib-hooks-daemons.sh"; ensure_hooks_daemons "$BIN" "$NATIVE" || exit 1
fails=0; skips=0; passes=0; ALLW=""; W=""; ORIG_HOME=$HOME
ok() { echo "PASS $1"; passes=$((passes + 1)); }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
skip() { echo "SKIP $1"; skips=$((skips + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
yes() { if [ "$2" = yes ]; then ok "$1"; else bad "$1${3:+: $3}"; fi; }

TOOLS=$(mktemp -d /tmp/muya-dr-tools.XXXXXX); TOOLS=$(cd "$TOOLS" && pwd -P)
mkdir -p "$TOOLS/snap"
# The daemons are copied once: a rebuild by someone else during a long run must not change what later stacks execute.
cp "$BIN/muyad" "$BIN/muya-ptyd" "$TOOLS/snap/"; [ -e "$BIN/muya-ssh-mcp" ] && cp "$BIN/muya-ssh-mcp" "$TOOLS/snap/"
SNAP_SHA=$(shasum "$TOOLS/snap/muyad" "$TOOLS/snap/muya-ptyd" | awk '{print substr($1,1,10)}' | tr '\n' ' ')
cat > "$TOOLS/jget.py" <<'PY'
import json, sys
try: v = json.loads(sys.stdin.read() or "{}")
except Exception: v = {}
for k in sys.argv[1].split("."):
    v = v.get(k) if isinstance(v, dict) else None
print("null" if v is None else (str(v).lower() if isinstance(v, bool) else v))
PY
cat > "$TOOLS/regsum.py" <<'PY'
# regsum.py [cwd]: "n= uniq= live= pending= exited= spawning= cwdlive=" from a sessions.registry answer on stdin.
import json, sys
try: s = json.loads(sys.stdin.read())["sessions"]
except Exception: print("n=-1 uniq=-1 live=-1 pending=-1 exited=-1 spawning=-1 cwdlive=-1"); sys.exit()
u = [x["uuid"] for x in s]; c = lambda st: sum(1 for x in s if x.get("state") == st)
cwd = sys.argv[1] if len(sys.argv) > 1 else None
print("n=%d uniq=%d live=%d pending=%d exited=%d spawning=%d cwdlive=%d" % (len(u), len(set(u)), c("live"), c("pending_restore"), c("exited"), c("spawning"),
      sum(1 for x in s if x.get("state") == "live" and x.get("cwd") == cwd)))
PY
cat > "$TOOLS/regget.py" <<'PY'
# regget.py <uuid> <field>: one field of one registry entry ("-" if absent).
import json, sys
s = json.loads(sys.stdin.read() or "{}").get("sessions", [])
e = next((x for x in s if x["uuid"] == sys.argv[1]), None)
print("-" if e is None or e.get(sys.argv[2]) is None else e[sys.argv[2]])
PY
cat > "$TOOLS/payload.awk" <<'AWK'
# ~4.4 MB of output for 20000 rows: more than the 1 MiB persisted base, so compaction must run.
BEGIN { for (k = 0; k < 20; k++) e = e "\033[1m\033[0m"; for (i = 1; i <= 20000; i++) printf "row %07d %s%s\n", i, "padding-padding-padding-padding-padding-padding-p", e }
AWK
jget() { python3 -I "$TOOLS/jget.py" "$1"; }
regsum() { dbg "ac-rpc sessions.registry" | python3 -I "$TOOLS/regsum.py" "${1:-}"; }
rval() { echo "$1" | tr ' ' '\n' | sed -n "s/^$2=//p"; }
export PATH="$TOOLS/bin:$PATH"; mkdir -p "$TOOLS/bin"

# stack <name>: sibling daemons in $W/m, a fake claude + opencode shim on the login shell PATH, job loops that act as the launchd agents.
stack() {
  W=$(mktemp -d /tmp/muya-dr.XXXXXX); W=$(cd "$W" && pwd -P); ALLW="$ALLW $W"; APPN=0; MARK=""; MARKU=""
  mkdir -p "$W/home/same" "$W/home/w1" "$W/home/w2" "$W/home/w3" "$W/tmp" "$W/bin" "$W/m"
  cp "$TOOLS/snap/"* "$W/m/"
  printf '#!/bin/sh\ncase "$1" in --version) echo 0.0.0-test ;; session) echo "[]" ;; esac\nexit 0\n' > "$W/bin/opencode"
  cat > "$W/bin/claude" <<EOS
#!/bin/sh
case "\$1" in --version) echo "9.9.9 (fake)"; exit 0 ;; agents) echo "[]"; exit 0 ;; --help) exit 0 ;; esac
echo "\$\$ \$*" >> "$W/claude-argv.log"
echo "FAKE CLAUDE \$*"
exec sleep 100000
EOS
  chmod +x "$W/bin/opencode" "$W/bin/claude"
  printf "PROMPT='%%# '\nunsetopt BEEP PROMPT_SP\nexport HISTFILE=/dev/null\nexport PATH=%s/bin:\$PATH\n" "$W" > "$W/home/.zshrc"
  echo "$W/m/muya-ptyd" > "$W/ptyd.exe"; echo "$W/m/muyad" > "$W/muyad.exe"
  cat > "$W/job.sh" <<EOS
#!/bin/sh
# job.sh <ptyd|muyad>: the launchd stand-in; <job>.exe, <job>.env, <job>.delay and <job>.stop steer it.
while :; do
  [ -f "$W/\$1.stop" ] && { sleep 0.2; continue; }
  [ -f "$W/\$1.delay" ] && sleep "\$(cat "$W/\$1.delay")"
  exe=\$(cat "$W/\$1.exe"); echo "\$1 start \$(date +%s) \$exe" >> "$W/starts.log"; echo "=== \$1 job start"
  if [ "\$1" = ptyd ]; then
    env HOME="$W/home" HISTFILE=/dev/null TMPDIR="$W/tmp" PATH="$W/bin:\$PATH" \$(cat "$W/ptyd.env" 2>/dev/null) "\$exe" --socket "$W/ptyd.sock"
  else
    env HOME="$W/home" HISTFILE=/dev/null TMPDIR="$W/tmp" PATH="$W/bin:\$PATH" \$(cat "$W/muyad.env" 2>/dev/null) "\$exe" --socket "$W/muyad.sock" --ptyd "$W/ptyd.sock" --broker
  fi
  sleep 1
done
EOS
  chmod +x "$W/job.sh"
  # Re-registering the ptyd agent is what points launchd at the sibling copy again, so the stand-in does the same.
  printf '#!/bin/sh\nfor p in $MUYA_TEST_AGENTS; do echo "$p $(date +%%s)" >> "%s/agents.log"; done\necho "%s/m/muya-ptyd" > "%s/ptyd.exe"\nexit 0\n' "$W" "$W" "$W" > "$W/rereg.sh"; chmod +x "$W/rereg.sh"
  [ -n "${MUYAD_ENV:-}" ] && muyad_env "$MUYAD_ENV"
}
muyad_env() { echo "$*" >> "$W/muyad.env"; }
launch_jobs() {
  nohup "$W/job.sh" ptyd >>"$W/ptyd.log" 2>&1 & for _ in $(seq 100); do [ -S "$W/ptyd.sock" ] && break; sleep 0.1; done
  nohup "$W/job.sh" muyad >>"$W/muyad.log" 2>&1 & for _ in $(seq 100); do [ -S "$W/muyad.sock" ] && break; sleep 0.1; done
}
dbg() { printf '%s\n' "$1" | nc -U -w "${DBGW:-8}" "$W/app.sock"; }
app_start() {
  APPN=$((APPN + 1)); rm -f "$W/app.sock"
  env HOME="$W/home" TMPDIR="$W/tmp" PATH="$W/bin:$PATH" MUYA_SOCKET="$W/muyad.sock" MUYA_DEBUG_SOCKET="$W/app.sock" MUYA_TEST_REREGISTER="$W/rereg.sh" \
    MUYA_TEST_IGNORE_OCCLUSION=1 MUYA_TEST_IGNORE_KEYS=1 ${APP_ENV:-} nohup "$APP" >"$W/app$APPN.log" 2>&1 &
  for _ in $(seq 100); do [ -S "$W/app.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
}
app_pids() { ps -axEww -o pid=,command= | awk -v w="$W" 'index($0, w) && $2 ~ /MuyaNative$/ {print $1}'; }
app_stop() { for pid in $(app_pids); do kill "$pid" 2>/dev/null; done; for _ in $(seq 30); do [ -z "$(app_pids)" ] && break; sleep 0.1; done; }
muyad_pid() { ps -axo pid=,command= | awk -v w="$W" 'index($0, w "/muyad.sock") && $0 ~ /muyad --socket/ && $0 !~ /job.sh/ && $0 !~ /awk/ {print $1; exit}'; }
# After a handoff the exec'd image shows its path only, so match the image path, not "--socket".
ptyd_pid() { ps -axo pid=,command= | awk -v w="$W" 'index($0, w) && $0 ~ /\/muya-ptyd( |$)/ && $0 !~ /job.sh/ && $0 !~ /exec-with-ctty/ && $0 !~ /awk/ {print $1; exit}'; }
leftovers() { [ -n "$ALLW" ] && ps -axEww -o pid=,command= | awk -v w="$ALLW" -v me="$$" 'BEGIN { n = split(w, a, " ") } $1 != me && $2 !~ /(^|\/)(ps|awk)$/ { for (i = 1; i <= n; i++) if (index($0, a[i])) { print $1; break } }'; }
down() {
  [ -n "${W:-}" ] || return 0
  samp_stop 2>/dev/null; app_stop
  for pid in $(ps -axo pid=,command= | awk -v w="$W/job.sh" 'index($0, w) {print $1}'); do kill "$pid" 2>/dev/null; done
  for round in $(seq 40); do
    left=$(leftovers | tr '\n' ' '); [ -z "${left// }" ] && break
    for pid in $left; do if [ "$round" -lt 20 ]; then kill "$pid" 2>/dev/null; else kill -9 "$pid" 2>/dev/null; fi; done
    sleep 0.2
  done
  [ -n "${UKS_KEEP:-}" ] && { local k; k="$UKS_KEEP/$(basename "$W")"; mkdir -p "$k"; cp "$W"/*.log "$W"/*.json "$k/" 2>/dev/null; cp "$TOOLS"/samp*.log "$k/" 2>/dev/null; echo "   logs kept in $k (fails so far: $fails)"; }
  rm -rf "$W" 2>/dev/null; [ -e "$W" ] && { sleep 0.5; rm -rf "$W"; }
  W=""
}
trap 'down; rm -rf "$TOOLS"' EXIT
trap 'exit 130' INT TERM

# ---- observation -------------------------------------------------------------------------------------------------------------------
new_session() { local r; for _ in $(seq 40); do r=$(dbg "new ${1:-$W/home/w1}"); case "$r" in ok*) echo "${r#ok }"; return 0 ;; esac; sleep 0.25; done; return 1; }
typecmd() { dbg "select $1" >/dev/null; dbg "type $(python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1] + "\n"))' "$2")" >/dev/null; }
wait_text() { for _ in $(seq "${3:-50}"); do case "$(dbg text)" in *"$2"*) return 0 ;; esac; sleep 0.2; done; return 1; }
wait_log() { for _ in $(seq "${3:-200}"); do grep -q -- "$2" "$1" 2>/dev/null && return 0; sleep 0.2; done; return 1; }
live_n() { dbg restore-list | sed -n 's/.* live=\([0-9]*\).*/\1/p'; }
rstat() { dbg "ac-rpc restore.status" | jget "$1"; }
rstate() { dbg restore-state | tr ' ' '\n' | sed -n "s/^$1=//p"; }
# The app fills a fresh session's UUID in on its next poll tick, so it can read "-" for a moment.
uuid_of() { local u i; for i in $(seq 60); do u=$(dbg restore-annotations | awk -F'\t' -v i="$1" '$1 == i {print $2}'); [ -n "$u" ] && [ "$u" != "-" ] && break; sleep 0.25; done; echo "$u"; }
id_of_uuid() { dbg restore-annotations | awk -F'\t' -v u="$1" '$2 == u {print $1}'; }
regfield() { dbg "ac-rpc sessions.registry" | python3 -I "$TOOLS/regget.py" "$1" "$2"; }
# wait_restored <n> [seconds]: n live sessions in the app, no state line, nothing pending in muyad.
# OLDP (pids before the kill) must be gone: right after a kill the app still shows the dead sessions.
wait_restored() { local i; for i in $(seq $((${2:-90} * 5))); do
    [ "$(live_n)" = "$1" ] && [ -z "$(dbg 'state restore')" ] && [ "$(rstat pending)" = 0 ] && [ -z "$(overlap)" ] && return 0; sleep 0.2; done; return 1; }
spids() { dbg ac-sessions | awk -F'\t' '{print $2}' | sort | tr '\n' ' '; }
overlap() { local p; for p in $(spids); do case " ${OLDP:-} " in *" $p "*) echo "$p" ;; esac; done; }
wait_conn() { for _ in $(seq "${1:-100}"); do case "$(dbg ac-state)" in *connected=true*) return 0 ;; esac; sleep 0.2; done; return 1; }

# One sampler per kill: every distinct state line, the list count and restore.status.total read together.
samp_start() { rm -f "$TOOLS/samp.log" "$TOOLS/samp.stop"
  ( while [ ! -f "$TOOLS/samp.stop" ]; do
      l=$(dbg "state restore" 2>/dev/null); c=$(dbg restore-list 2>/dev/null | sed -n 's/^count=\([0-9]*\).*/\1/p'); t=$(dbg restore-state 2>/dev/null | sed -n 's/.* total=\([-0-9]*\).*/\1/p')
      echo "$l|${c:-x}|${t:-x}" >> "$TOOLS/samp.log"; sleep 0.05
    done ) >/dev/null 2>&1 &
  SAMP=$!; }
samp_stop() { [ -n "${SAMP:-}" ] || return 0; touch "$TOOLS/samp.stop"; wait "$SAMP" 2>/dev/null; SAMP=""; }
samp_first() { awk -F'|' '$1 != "" {print $1; exit}' "$TOOLS/samp.log"; }
# Smallest list count once the first state line has been seen (a pending placeholder counts as a row).
samp_min() { awk -F'|' '$1 != "" {seen = 1} seen && $2 ~ /^[0-9]+$/ { if (m == "" || $2 + 0 < m) m = $2 + 0 } END {print (m == "" ? "none" : m)}' "$TOOLS/samp.log"; }
samp_mismatch() { awk -F'|' '$1 ~ /^Restoring [0-9]+ sessions?$/ { n++; split($1, a, " "); if (a[2] != $3) mm++ } END {print n + 0 ":" mm + 0}' "$TOOLS/samp.log"; }
samp_has() { grep -q -F -- "$1|" "$TOOLS/samp.log"; }

# ---- sessions ----------------------------------------------------------------------------------------------------------------------
# open_set <n_shells> [claude 0|1]: shells (two share home/same) plus up to two fake-Claude tabs with different modes.
open_set() {
  local n=$1 i; CL_A=conv-aaa-$RANDOM; CL_B=conv-bbb-$RANDOM; CLAUDE_N=0; [ "${2:-1}" = 1 ] && CLAUDE_N=2
  new_session "$W/home/same" >/dev/null; new_session "$W/home/same" >/dev/null
  for i in $(seq 3 "$n"); do case $((i % 3)) in 0) new_session "$W/home/w1" ;; 1) new_session "$W/home/w2" ;; *) new_session "$W/home/w3" ;; esac >/dev/null; done
  if [ "${2:-1}" = 1 ]; then
    dbg "restore-open $W/home/w3 claude --resume '$CL_A' --permission-mode plan" >/dev/null
    dbg "restore-open $W/home/w3 claude --resume '$CL_B' --dangerously-skip-permissions" >/dev/null
  fi
}
# The marker is assembled at run time, so the typed line never contains it; the output line does.
put_marker() { local id; id=$(dbg sessions | head -1 | cut -f1); local c="DRM$RANDOM$$"; MARK=$c
  typecmd "$id" "A=${c:0:5}; B=${c:5}; echo \"\$A\$B\""; MARKU=$(uuid_of "$id"); MARKT=$(date +%s); wait_text x "$MARK" 25 >/dev/null; }
# Everything the registry and the app must agree on before a kill: all annotated, marker aged, the fake's argv log cleared.
settle() { local want=$1 i
  for i in $(seq 100); do [ "$(regsum | sed -n 's/.*live=\([0-9]*\).*/\1/p')" = "$want" ] && break; sleep 0.2; done
  if [ "${CLAUDE_N:-2}" -gt 0 ]; then for i in $(seq 100); do
      [ "$(dbg "ac-rpc sessions.registry" | python3 -I -c 'import json,sys; print(sum(1 for x in json.load(sys.stdin)["sessions"] if x.get("agent_session_id")))')" -ge "${CLAUDE_N:-2}" ] && break; sleep 0.2; done; fi
  if [ -n "${MARKT:-}" ]; then local age=$(( $(date +%s) - MARKT )); [ "$age" -lt 12 ] && sleep $((12 - age)); fi
  : > "$W/claude-argv.log"; }
argv_count() { grep -c -- " --resume $1\( \|\$\)" "$W/claude-argv.log" 2>/dev/null; }
# Conversations only: the fake Claude does not log `--help`, with which Muya asks what this version can do.
argv_total() { grep -c . "$W/claude-argv.log" 2>/dev/null; }
reg_dups() { regsum | sed -n 's/^n=\([0-9-]*\) uniq=\([0-9-]*\).*/\1:\2/p'; }

kill_ptyd() { local p; p=$(ptyd_pid); [ -n "$p" ] && kill -9 "$p"; echo "$p"; }
kill_muyad() { local p; p=$(muyad_pid); [ -n "$p" ] && kill -9 "$p"; echo "$p"; }
stop_jobs() { touch "$W/ptyd.stop" "$W/muyad.stop"; }
start_jobs() { rm -f "$W/ptyd.stop" "$W/muyad.stop"; }
# Every file of the stack dir (state dir, home, daemon and app logs); only the sockets are skipped.
grep_plain() { grep -rl --binary-files=text --exclude='*.sock' -F -- "$1" "$W" 2>/dev/null | tr '\n' ' '; }

cat > "$TOOLS/regfile.py" <<'PY'
# regfile.py <registry file> [uuid]: counts from the file on disk; with a uuid also that entry's state and exited_at.
import json, sys
try: d = json.load(open(sys.argv[1]))
except Exception as e: print("unreadable"); sys.exit()
s = d.get("sessions", [])
c = lambda st: sum(1 for x in s if x.get("state") == st)
out = "n=%d live=%d pending=%d exited=%d exited_at=%d" % (len(s), c("live"), c("pending_restore"), c("exited"), sum(1 for x in s if x.get("exited_at")))
if len(sys.argv) > 2:
    e = next((x for x in s if x["uuid"] == sys.argv[2]), None)
    out += " entry=%s entry_exited_at=%s" % ("absent" if e is None else e.get("state"), "-" if e is None else e.get("exited_at"))
print(out)
PY
cat > "$TOOLS/deaths.py" <<'PY'
import json, sys
try: print(len(json.load(open(sys.argv[1])).get("deaths", [])))
except Exception: print(0)
PY
regfile() { python3 -I "$TOOLS/regfile.py" "$W/session-registry.json" "${1:-}"; }
deaths() { python3 -I "$TOOLS/deaths.py" "$W/handoff-attempts.json"; }
spawn_lines() { grep -c 'muyad: restore: spawning' "$W/muyad.log" 2>/dev/null; }
hist_has() { dbg "history-hash $1 tail ${3:-600}" | grep -qF -- "$2" && echo yes || echo no; }
# The plan is on disk with nothing running: used where the app is stopped and cannot be asked.
wait_pending_on_disk() { local i n; for i in $(seq 150); do n=$(regfile | sed -n 's/.*pending=\([0-9]*\).*/\1/p'); [ "${n:-0}" -ge "$1" ] && return 0; sleep 0.2; done; return 1; }
new_stack() { stack "$1"; launch_jobs; app_start; wait_conn 100 || bad "$2 setup: the app never connected"; }
# 12 sessions, as the PRD's wording: 10 shells (two in one folder) + 2 fake-Claude tabs with different modes.
twelve() { open_set 10 1; [ "${1:-marker}" = marker ] && put_marker; settle 12; OLDP=$(spids); }
sleepuntil() { local i; for i in $(seq $(($1 * 5))); do eval "$2" && return 0; sleep 0.2; done; return 1; }

# ---- unit: AC26 / AC56 / AC57 are cargo-test criteria ------------------------------------------------------------------------------
cargo_ac() { # <label> <args...>: passes only on exit 0, no FAILED line and more than 0 tests run (an empty filter exits 0)
  local label=$1; shift; local out="$TOOLS/cargo-$$.out" rc n
  ( cd "$NATIVE" && export PATH=/opt/homebrew/opt/zig@0.15/bin:/opt/homebrew/opt/rustup/bin:$PATH && eval "$(bash scripts/ghostty-env.sh)" && cargo test "$@" --no-fail-fast ) >"$out" 2>&1; rc=$?
  n=$(awk '/^test result: ok\./ {s += $4} END {print s + 0}' "$out")
  if [ "$rc" = 0 ] && ! grep -q 'FAILED' "$out" && [ "$n" -gt 0 ]; then ok "$label ($n tests passed)"
  else bad "$label: exit $rc, $n passed; $(grep -m3 -E 'FAILED|error(\[|:)' "$out" | tr '\n' ';' | cut -c1-300)"; fi
}
scenario_unit() {
  echo "== unit: cargo-test acceptance criteria (hooks feature, so target/debug/muyad keeps its hooks)"
  cargo_ac "AC26 cargo test -p muyad registry_" -p muyad --features test-hooks registry_
  cargo_ac "AC56 cargo test -p muyad registry_has_no_env" -p muyad --features test-hooks registry_has_no_env
  cargo_ac "AC57 cargo test -p muya-core scrollback_" -p muya-core scrollback_
}

# ---- ptyd-crash: AC15 AC16 AC17 AC22 --------------------------------------------------------------------------------------------------
scenario_ptyd_crash() {
  echo "== ptyd-crash: 12 sessions, kill -9 of the stack's ptyd, no click"
  stack ptyd-crash; muyad_env MUYA_TEST_RESTORE_SPAWN_PAUSE_MS=400; launch_jobs; app_start; wait_conn || bad "app not connected"
  twelve
  local t0 p; samp_start; t0=$(date +%s); p=$(kill_ptyd); echo "   killed ptyd $p; markers: ${MARK} in ${MARKU:0:8}"
  wait_restored 12 90 || echo "   not restored: live=$(live_n) line=[$(dbg 'state restore')] $(dbg restore-state)"
  samp_stop; echo "   restored in $(( $(date +%s) - t0 )) s; first line [$(samp_first)] min count $(samp_min)"
  check "AC15 12 of 12 restored" "$(live_n):$(reg_dups):nows=$(rstate nows)" "12:12:12:nows=0"
  samp_has "Restoring 12 sessions" && ok "AC16 restoring text" || bad "AC16 restoring text: first line [$(samp_first)]"
  check "AC16 restoring text matches restore.status.total at the same sample (n:mismatches)" "$(samp_mismatch | sed 's/^[1-9][0-9]*:/n>0:/')" "n>0:0"
  local m; m=$(samp_min); [ "$m" != none ] && [ "$m" -ge 1 ] && ok "AC16 list not empty during restore (min count $m)" || bad "AC16 list not empty during restore: min [$m]"
  check "AC17 same-folder shells both restored" "$(regsum "$W/home/same" | sed -n 's/.*cwdlive=\([0-9]*\).*/\1/p'):$(dbg ac-sessions | awk -F'\t' -v c="$W/home/same" '$3 == c' | wc -l | tr -d ' ')" "2:2"
  check "AC17 each conversation resumed once" "$(argv_count "$CL_A"):$(argv_count "$CL_B"):$(argv_total)" "1:1:2"
  local la lb; la=$(grep -- "--resume $CL_A " "$W/claude-argv.log" | sed 's/^[0-9]* //'); lb=$(grep -- "--resume $CL_B" "$W/claude-argv.log" | sed 's/^[0-9]* //')
  check "AC17 resume flags kept" "$la|$lb" "--resume $CL_A --permission-mode plan|--resume $CL_B --dangerously-skip-permissions"
  local nid; nid=$(id_of_uuid "$MARKU"); check "AC22 output restored (ptyd-crash)" "$(hist_has "$nid" "$MARK")" "yes"
  down
}

# ---- opencode-restore: an opencode tab comes back with its conversation and its permission mode (PRD opencode-parity AC3.1-3.2) ----
scenario_opencode_restore() {
  echo "== opencode-restore: two opencode tabs (plan, ask) with known conversations, kill -9 of the stack's ptyd, no click"
  stack opencode-restore
  # A shim that proves what the restore typed: argv and the permission env, then it stays alive like a TUI.
  cat > "$W/bin/opencode" <<EOS
#!/bin/sh
case "\$1" in --version) echo 1.0.0-test; exit 0 ;; session) echo "[]"; exit 0 ;; esac
echo "\$\$ PERM=\${OPENCODE_PERMISSION:-} \$*" >> "$W/opencode-argv.log"
echo "\$* \$(pwd -P)" >> "$W/opencode-cwd.log"
exec sleep 100000
EOS
  chmod +x "$W/bin/opencode"
  # w1 is a git worktree, the way New agent > opencode > Branch leaves it: the tab's folder is the worktree.
  mkdir -p "$W/home/w1main"; git -C "$W/home/w1main" init -q -b main; git -C "$W/home/w1main" -c user.email=t@t -c user.name=t commit -q --allow-empty -m init
  git -C "$W/home/w1main" worktree add -q -b feature/oc "$W/home/w1" 
  muyad_env MUYA_TEST_RESTORE_SPAWN_PAUSE_MS=400; launch_jobs; app_start; wait_conn || bad "app not connected"
  local a b ua ub; CLAUDE_N=0
  a=$(dbg "restore-open-opencode $W/home/w1 plan ses_planA1" | awk '{print $2}'); b=$(dbg "restore-open-opencode $W/home/w2 ask ses_askB2" | awk '{print $2}')
  [ -n "$a" ] && [ -n "$b" ] || bad "opencode tabs did not open: [$a] [$b]"
  wait_log "$W/opencode-argv.log" "ses_askB2" 100 || bad "the shim never ran"
  ua=$(uuid_of "$a"); ub=$(uuid_of "$b")
  wait_ann "$a" "opencode/plan/ses_planA1|opencode/plan/ses_planA1" || true
  wait_ann "$b" "opencode/ask/ses_askB2|opencode/ask/ses_askB2" || true
  check "the app annotated the opencode launch (plan)" "$(ann "$a")" "opencode/plan/ses_planA1|opencode/plan/ses_planA1"
  check "registry kind:id (plan)" "$(regfield "$ua" kind):$(regfield "$ua" agent_session_id)" "opencode:ses_planA1"
  check "registry kind:id (ask)" "$(regfield "$ub" kind):$(regfield "$ub" agent_session_id)" "opencode:ses_askB2"
  settle 2; : > "$W/opencode-argv.log"
  samp_start; kill_ptyd >/dev/null
  wait_restored 2 90 || echo "   not restored: live=$(live_n) $(dbg restore-state)"
  samp_stop
  for _ in $(seq 60); do [ "$(grep -c . "$W/opencode-argv.log" 2>/dev/null)" -ge 2 ] && break; sleep 0.2; done
  local la lb; la=$(grep -- "ses_planA1" "$W/opencode-argv.log" | sed 's/^[0-9]* //'); lb=$(grep -- "ses_askB2" "$W/opencode-argv.log" | sed 's/^[0-9]* //')
  check "plan tab resumed with its conversation and agent" "$la" "PERM= --session ses_planA1 --agent plan"
  check "ask tab resumed with its conversation and permission override" "$lb" 'PERM={"edit":"ask","bash":"ask"} --session ses_askB2'
  check "each conversation resumed once" "$(grep -c ses_planA1 "$W/opencode-argv.log"):$(grep -c ses_askB2 "$W/opencode-argv.log")" "1:1"
  local wcwd; wcwd=$(grep -- "ses_planA1" "$W/opencode-cwd.log" | tail -1 | awk '{print $NF}')
  check "worktree tab reopened in the same worktree after the restart (and not in the main checkout)" "$(basename "$wcwd"):$(grep -c "ses_planA1.*w1$" "$W/opencode-cwd.log")" "w1:2"
  down
}

# ---- annotate-facts: what the app annotates is what it launched, and only while it runs (Phase 2 Swift security fixes) ----
ann() { dbg restore-annotations | awk -F'\t' -v i="$1" '$1 == i {print $3 "|" $4}'; }
wait_ann() { local i; for i in $(seq $((${3:-20} * 5))); do [ "$(ann "$1")" = "$2" ] && return 0; sleep 0.2; done; return 1; }
newest() { dbg restore-annotations | awk -F'\t' '{print $1}' | sort -n | tail -1; }
scenario_annotate_facts() {
  echo "== annotate-facts: a prompt or --name never names the mode or id; an agent that exits leaves a shell; ⌘⇧C over a running program is not a launch"
  new_stack annotate-facts annotate-facts
  # This stack's fake Claude stays until told to quit (exit 0), so the tab goes on as a login shell, as a real Claude's /exit does.
  cat > "$W/bin/claude" <<EOS
#!/bin/sh
case "\$1" in --version) echo "9.9.9 (fake)"; exit 0 ;; agents) echo "[]"; exit 0 ;; --help) exit 0 ;; esac
echo "\$\$ \$*" >> "$W/claude-argv.log"
while [ ! -f "$W/quit-\$\$" ]; do sleep 0.2; done
exit 0
EOS
  # A foreground rc command: what the liveness pass sees first in every new tab must not be taken for the agent's exit.
  echo '/bin/sleep 2' >> "$W/home/.zshrc"
  local a o p k u
  a=$(new_session "$W/home/w1")
  dbg "split-open anchor=$a {\"name\":\"--dangerously-skip-permissions\",\"initialMessage\":\"--resume 0abc-victim --dangerously-skip-permissions\",\"unattended\":false,\"cwd\":\"$W/home/w1\"}" >/dev/null
  sleep 1; o=$(newest)
  wait_ann "$o" "claude/auto/-|claude/auto/-" || true
  check "H1 open_session: name and message never set the mode or id (app)" "$(ann "$o")" "claude/auto/-|claude/auto/-"
  u=$(uuid_of "$o")
  # sessions.registry shows kind and id only; the mode and argv muyad accepted are the app's acked `annotated` column.
  check "H1 open_session: registry (kind:id)" "$(regfield "$u" kind):$(regfield "$u" agent_session_id)" "claude:-"
  dbg "restore-open $W/home/w2 claude --permission-mode plan 'see --resume 0abc-victim and --dangerously-skip-permissions'" >/dev/null
  sleep 1; p=$(newest)
  wait_ann "$p" "claude/plan/-|claude/plan/-" || true
  check "H1 parsed line: a quoted prompt is one word" "$(ann "$p")" "claude/plan/-|claude/plan/-"
  dbg "select $p" >/dev/null; dbg restore-keylaunch >/dev/null; sleep 1
  check "M1 ⌘⇧C over a running Claude is not a launch" "$(ann "$p")" "claude/plan/-|claude/plan/-"
  k=$(new_session "$W/home/w3"); sleep 4; dbg "select $k" >/dev/null; dbg restore-keylaunch >/dev/null
  wait_ann "$k" "claude/auto/-|claude/auto/-" || true
  check "M1 ⌘⇧C at a shell prompt is a launch" "$(ann "$k")" "claude/auto/-|claude/auto/-"
  # The fake that open_session started quits: the tab is a login shell again, so it must restore as one.
  local fp; fp=$(awk '/--name/ {print $1; exit}' "$W/claude-argv.log"); touch "$W/quit-$fp"
  wait_ann "$o" "shell/-/-|shell/-/-" 30 || true
  check "M1 the agent exited: the app re-annotates a shell" "$(ann "$o")" "shell/-/-|shell/-/-"
  check "M1 the agent exited: registry kind:id" "$(regfield "$u" kind):$(regfield "$u" agent_session_id)" "shell:-"
  check "M1 the tab lives on (not exited)" "$(dbg sessions | awk -F'\t' -v i="$o" '$1 == i {print ($4 ~ /xited/) ? "exited" : "live"}')" "live"
  check "M1 the other agent tab keeps its facts" "$(ann "$p")" "claude/plan/-|claude/plan/-"
  # M2: a fresh Codex whose tab also runs `codex resume <other id>` as a child (same tty session) is never given that id.
  printf '#include <stdio.h>\n#include <unistd.h>\nint main(int c, char **v) { if (c == 1 && fork() == 0) { execl(v[0], "codex", "resume", "55f00000-0000-4000-8000-0000000000aa", (char *)0); _exit(1); }\n for (int i = 0; i < 600; i++) { printf("OpenAI Codex fake %%d\\n", i); fflush(stdout); sleep(1); } return 0; }\n' > "$W/codex.c"
  cc -o "$W/bin/codex" "$W/codex.c" || bad "M2 setup: cc failed"
  dbg "restore-open-codex $W/home/w1 $W/bin/codex" >/dev/null; sleep 1; local x; x=$(newest)
  wait_ann "$x" "codex/default/-|codex/default/-" || true
  sleepuntil 20 'ps -axo command= | grep -q "^codex resume 55f00000-0000-4000-8000-0000000000aa"'
  check "M2 precondition: the other Codex runs in this tab" "$(ps -axo command= | grep -c "^codex resume 55f00000-0000-4000-8000-0000000000aa")" "1"
  sleep 4
  check "M2 muyad does not take the child's id for the tab's" "$(dbg restore-annotations | awk -F'\t' -v i="$x" '$1 == i {print $5}')" "-"
  check "M2 a Codex id seen in the tab is never annotated (app)" "$(ann "$x")" "codex/default/-|codex/default/-"
  check "M2 registry kind:id" "$(regfield "$(uuid_of "$x")" kind):$(regfield "$(uuid_of "$x")" agent_session_id)" "codex:-"
  down
}

# ---- agent-identity: every tab comes back with the conversation it was showing when the power went -----------------------------------------
# agents_json <pid:id:cwd>...: what the fake `claude agents --json` answers from now on.
agents_json() { python3 -I -c 'import json,sys; print(json.dumps([dict(zip(("pid","sessionId","cwd"), (int(a.split(":")[0]), *a.split(":")[1:])), status="idle", kind="interactive") for a in sys.argv[1:]]))' "$@" > "$W/agents.tmp"; mv "$W/agents.tmp" "$W/agents.json"; }
scenario_agent_identity() {
  echo "== agent-identity: a fresh Codex, a changed conversation, a Claude typed by hand, a tab without facts; then everything is killed -9 and 'boots' again"
  new_stack agent-identity agent-identity
  cat > "$W/bin/claude" <<EOS
#!/bin/sh
case "\$1" in --version) echo "9.9.9 (fake)"; exit 0 ;; agents) cat "$W/agents.json" 2>/dev/null || echo "[]"; exit 0 ;; --help) exit 0 ;; esac
echo "\$\$ \$(basename "\$PWD") \$*" >> "$W/claude-argv.log"
exec sleep 100000
EOS
  # The TUI under its real process name. A fresh one makes its conversation file with the first message, as Codex does.
  cat > "$W/codex.c" <<'EOS'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>
int main(int c, char **v) {
  char p[2048], cwd[1024]; struct timeval t; gettimeofday(&t, 0); unsigned long long ms = t.tv_sec * 1000ULL + t.tv_usec / 1000;
  if (c > 1 && !strcmp(v[1], "--version")) { puts("codex-cli 9.9.9"); return 0; }
  // Muya picks the first codex that answers this; a refusal would make it run the machine's real one.
  if (c > 2 && !strcmp(v[1], "app-server") && !strcmp(v[2], "--help")) return 0;
  if (c > 1 && strcmp(v[1], "resume")) return 1;
  FILE *f = fopen(LOG, "a"); for (int i = 1; i < c; i++) fprintf(f, "%s ", v[i]); fprintf(f, "\n"); fclose(f);
  puts("OpenAI Codex fake"); fflush(stdout);
  if (c == 1) {
    sleep(3); getcwd(cwd, sizeof cwd);
    char id[64]; snprintf(id, sizeof id, "%08llx-%04llx-7000-8000-00000000c0de", ms >> 16, ms & 0xffff);
    strcpy(p, getenv("HOME")); const char *d[] = {"/.codex", "/sessions", "/2026", "/12", "/19"};
    for (int i = 0; i < 5; i++) { strcat(p, d[i]); mkdir(p, 0700); }
    sprintf(p + strlen(p), "/rollout-2026-12-19T00-00-00-%s.jsonl", id);
    f = fopen(p, "w"); fprintf(f, "{\"type\":\"session_meta\",\"payload\":{\"id\":\"%s\",\"cwd\":\"%s\",\"originator\":\"codex-tui\"}}\n", id, cwd); fclose(f);
  }
  for (;;) { printf("."); fflush(stdout); sleep(1); }
}
EOS
  cc -DLOG="\"$W/codex-argv.log\"" -o "$W/bin/codex" "$W/codex.c" || bad "setup: cc failed"
  mkdir -p "$W/home/w4" "$W/home/w5"
  local x b h k ux ub uh pb ph cid
  x=$(dbg "restore-open-codex $W/home/w1 codex" | awk '{print $2}')
  b=$(dbg "restore-open $W/home/w2 claude --resume conv-old --permission-mode plan" | awk '{print $2}')
  h=$(new_session "$W/home/w3"); k=$(new_session "$W/home/w4"); sleep 1
  typecmd "$h" claude; wait_log "$W/claude-argv.log" " w3 " 50; wait_log "$W/claude-argv.log" " w2 " 50
  pb=$(awk '$2 == "w2" {print $1}' "$W/claude-argv.log"); ph=$(awk '$2 == "w3" {print $1}' "$W/claude-argv.log")
  agents_json "$pb:conv-new:$W/home/w2" "$ph:conv-hand:$W/home/w3"
  ux=$(uuid_of "$x"); ub=$(uuid_of "$b"); uh=$(uuid_of "$h")
  for _ in $(seq 20); do dbg "ac-claude-titles" >/dev/null; sleep 2
    [ "$(regfield "$ub" agent_session_id)" = conv-new ] && [ "$(regfield "$uh" agent_session_id)" = conv-hand ] && [ "$(regfield "$ux" agent_session_id)" != - ] && break; done
  cid=$(ls "$W/home/.codex/sessions/2026/12/19" | sed 's/.*00-00-00-\(.*\)\.jsonl/\1/')
  check "a fresh Codex: its thread is recorded" "$(regfield "$ux" kind):$(regfield "$ux" agent_session_id)" "codex:$cid"
  check "the conversation changed in the tab: the new one is recorded, the mode stays" "$(ann "$b")" "claude/plan/conv-new|claude/plan/conv-new"
  check "a Claude typed by hand is recorded, without a mode" "$(ann "$h")" "claude/-/conv-hand|claude/-/conv-hand"
  check "a plain shell stays one" "$(ann "$k")" "-|-"
  settle 4; OLDP=$(spids)
  # The power goes: nothing gets to say goodbye. w4 lost its facts (an older build never had them); w5 has no tab here.
  stop_jobs; kill -9 $(app_pids) $(muyad_pid) $(ptyd_pid) 2>/dev/null; sleepuntil 20 '[ -z "$(app_pids)$(muyad_pid)$(ptyd_pid)" ]'
  python3 -I - "$W/session-registry.json" "$W/home/Library/Application Support/MuyaNative/prefs.json" "$W/home" <<'PY'
import json, sys
reg, prefs, home = sys.argv[1:]
d = json.load(open(reg)); d["boot_session"] = "00000000-ANOTHER-BOOT"; json.dump(d, open(reg, "w"))
try: p = json.load(open(prefs))
except Exception: p = {}
p["resumeOnLaunch"] = True
p["lastClaudeSessions"] = [{"sessionId": i, "cwd": home + c, "name": i} for i, c in (("conv-new", "/w2"), ("conv-hand", "/w3"), ("conv-blank", "/w4"), ("conv-elsewhere", "/w5"))]
json.dump(p, open(prefs, "w"))
PY
  : > "$W/claude-argv.log"; : > "$W/codex-argv.log"; echo "[]" > "$W/agents.json"
  start_jobs; for _ in $(seq 100); do [ -S "$W/muyad.sock" ] && [ -n "$(muyad_pid)" ] && break; sleep 0.1; done
  app_start; wait_conn 150 || bad "app not connected after the restart"
  wait_log "$W/claude-argv.log" "conv-blank" 150; wait_log "$W/codex-argv.log" resume 50; sleep 4
  check "Codex resumed its conversation" "$(sed 's/ *$//' "$W/codex-argv.log")" "resume $cid"
  check "the tab resumed the conversation it was showing" "$(awk '$2 == "w2" {$1 = ""; print}' "$W/claude-argv.log")" " w2 --resume conv-new --permission-mode plan"
  check "the hand-typed Claude resumed with Claude's own defaults" "$(awk '$2 == "w3" {$1 = ""; print}' "$W/claude-argv.log")" " w3 --resume conv-hand"
  check "the blank tab's conversation came from the remembered list, once" "$(grep -c -- '--resume .\{0,1\}conv-blank' "$W/claude-argv.log"):$(grep -c conv-elsewhere "$W/claude-argv.log"):$(argv_total)" "1:0:3"
  check "known as a reboot, not counted as a crash" "$(rstat cause):$(deaths)" "reboot:0"
  # A restored tab goes on being followed, in the mode it was started with.
  pb=$(awk '$2 == "w2" {print $1}' "$W/claude-argv.log"); agents_json "$pb:conv-third:$W/home/w2"
  for _ in $(seq 15); do dbg "ac-claude-titles" >/dev/null; sleep 2; [ "$(regfield "$ub" agent_session_id)" = conv-third ] && break; done
  check "a restored tab is followed too" "$(ann "$(id_of_uuid "$ub")")" "claude/plan/conv-third|claude/plan/conv-third"
  down
}

# ---- singular: AC16 -------------------------------------------------------------------------------------------------------------------
scenario_singular() {
  echo "== singular: one session"
  stack singular; muyad_env MUYA_TEST_RESTORE_SPAWN_PAUSE_MS=1500; launch_jobs; app_start; wait_conn || bad "app not connected"
  new_session "$W/home/w1" >/dev/null; sleep 2; OLDP=$(spids)
  samp_start; kill_ptyd >/dev/null
  wait_restored 1 60 || echo "   not restored: $(dbg restore-state)"
  samp_stop; echo "   first line [$(samp_first)]"
  samp_has "Restoring 1 session" && ok "AC16 singular text" || bad "AC16 singular text: first line [$(samp_first)]"
  check "AC16 singular: no plural form was ever shown" "$(grep -c -F 'Restoring 1 sessions|' "$TOOLS/samp.log")" "0"
  down
}

# ---- at-rest: AC23 AC24 AC43 -----------------------------------------------------------------------------------------------------------
scenario_at_rest() {
  echo "== at-rest: ciphertext only, modes, bounds, Close and exit"
  new_stack at-rest AC23; CLAUDE_N=2
  open_set 5 1
  local big; big=$(new_session "$W/home/w1"); typecmd "$big" "awk -f $TOOLS/payload.awk"
  for _ in $(seq 150); do [ "$(hist_has "$big" 'row 0020000' 3)" = yes ] && break; sleep 0.4; done
  put_marker; settle 8
  local cnt=0 empty=0 f u
  for u in $(dbg "ac-rpc sessions.registry" | python3 -I -c 'import json,sys; print(" ".join(x["uuid"] for x in json.load(sys.stdin)["sessions"]))'); do
    f="$W/scrollback/$u.bin"; cnt=$((cnt + 1)); [ -s "$f" ] || { empty=$((empty + 1)); echo "   no stored output for $u"; }; done
  check "AC23 precondition: every session has a non-empty scrollback file ($cnt sessions)" "$empty:$([ $cnt -ge 8 ] && echo enough)" "0:enough"
  [ "$(hist_has "$(dbg sessions | head -1 | cut -f1)" "$MARK")" = yes ] && ok "AC23 precondition: the marker is on screen" || bad "AC23 precondition: the marker is not on screen"
  echo "$MARK" > "$W/plant.txt"; [ -n "$(grep_plain "$MARK")" ] && ok "AC23 precondition: the grep finds a planted plaintext marker" || bad "AC23 precondition: the grep cannot see a planted marker"; rm -f "$W/plant.txt"
  check "AC23 no plaintext at rest" "$(grep_plain "$MARK")" ""
  local fm dm bigf; fm=$(stat -f %Lp "$W"/scrollback/*.bin | sort -u | tr '\n' ' '); dm=$(stat -f %Lp "$W/scrollback")
  check "AC23 modes (files / directory)" "$fm/$dm" "600 /700"
  local mx; mx=$(stat -f %z "$W"/scrollback/*.bin | sort -n | tail -1)
  yes "AC23 bounded (largest $mx bytes, limit 2228224)" "$([ "$mx" -le 2228224 ] && echo yes)" "$mx bytes"
  yes "AC23 bounded is not vacuous: the large session stored more than 256 KiB" "$([ "$mx" -gt 262144 ] && echo yes)" "largest file only $mx bytes"
  local k; k=$(stat -f %Lp "$W/scrollback.key" 2>/dev/null)
  check "AC43 dev stack keeps its key in a 0600 file inside the throwaway state dir" "$k:$([ -f "$W/scrollback.key" ] && echo file)" "600:file"
  # AC24
  local cid cuuid xid xuuid; cid=$(dbg sessions | sed -n 3p | cut -f1); cuuid=$(uuid_of "$cid")
  dbg "close $cid" >/dev/null
  sleepuntil 10 '[ ! -e "$W/scrollback/$cuuid.bin" ] && ! grep -q "$cuuid" "$W/session-registry.json"' && ok "AC24 closed session leaves nothing" || bad "AC24 closed session leaves nothing: file=$([ -e "$W/scrollback/$cuuid.bin" ] && echo present || echo gone) entry=$(grep -c "$cuuid" "$W/session-registry.json")"
  xid=$(dbg sessions | sed -n 3p | cut -f1); xuuid=$(uuid_of "$xid"); typecmd "$xid" "exit"
  sleepuntil 10 'regfile "$xuuid" | grep -q "entry=exited"'
  local r; r=$(regfile "$xuuid"); echo "   after exit: $r"
  check "AC24 exit keeps entry (state, exited_at)" "$(rval "$r" entry):$([ "$(rval "$r" entry_exited_at)" != "-" ] && [ "$(rval "$r" entry_exited_at)" != None ] && echo stamped)" "exited:stamped"
  down
}

# ---- second-app-completes: AC19, and the AC25 control with the same body ---------------------------------------------------------------
plan_left_pending() { # <name> <control 0|1>
  local name=$1 control=$2 t0
  stack "$name"; [ "$control" = 1 ] && muyad_env MUYA_TEST_DISABLE_DURABLE_RESTORE=1
  launch_jobs; app_start; wait_conn || bad "app not connected"
  twelve nomarker
  app_stop; kill_ptyd >/dev/null
  if [ "$control" = 0 ]; then wait_pending_on_disk 12 && ok "AC19 precondition: 12 entries pending on disk with no app connected" || bad "AC19 precondition: registry [$(regfile)]"
  else sleep 8; fi
  local sp0; sp0=$(spawn_lines); sleep 4
  check "$([ $control = 0 ] && echo AC19 || echo AC25) nothing spawns while no app is connected" "$(spawn_lines)" "$sp0"
  : > "$W/claude-argv.log"; OLDP=$(spids 2>/dev/null)
  app_start; wait_conn || bad "second app not connected"; OLDP=""
  t0=$(date +%s)
  if [ "$control" = 0 ]; then
    wait_restored 12 60 && ok "AC19 any app completes the plan (in $(( $(date +%s) - t0 )) s)" || bad "AC19 any app completes the plan: live=$(live_n) $(dbg restore-state)"
    check "AC19 each conversation resumed once" "$(argv_count "$CL_A"):$(argv_count "$CL_B")" "1:1"
  else
    sleep 30
    check "AC25 control: durable off restores nothing (live sessions / registry live / disabled / claude starts)" "$(live_n):$(regsum | sed -n 's/.*live=\([0-9]*\).*/\1/p'):$(rstat disabled):$(argv_total)" "0:0:true:0"
  fi
  down
}
scenario_second_app() { echo "== second-app-completes: the plan is left pending, a fresh app completes it"; plan_left_pending second-app 0; }
scenario_control_off() { echo "== control-durable-off: MUYA_TEST_DISABLE_DURABLE_RESTORE=1, same flow"; plan_left_pending control-off 1; }

# ---- app-closes-mid-restore: AC18 -------------------------------------------------------------------------------------------------------
scenario_app_closes() {
  echo "== app-closes-mid-restore"
  stack app-closes; muyad_env MUYA_TEST_RESTORE_SPAWN_PAUSE_MS=1500; launch_jobs; app_start; wait_conn || bad "app not connected"
  twelve nomarker; kill_ptyd >/dev/null
  local d t hit=""; for _ in $(seq 400); do d=$(rstate done); t=$(rstate total)
    if [ "${d:--1}" -ge 1 ] 2>/dev/null && [ "${d:--1}" -lt "${t:-0}" ] 2>/dev/null; then hit="done=$d/$t"; break; fi; sleep 0.05; done
  app_stop; echo "   app killed at ${hit:-never in the window}"; [ -n "$hit" ] || bad "AC18 the app was never killed inside the window"
  app_start; wait_conn || bad "relaunched app not connected"
  wait_restored 12 90 && ok "AC18 restore survives app close" || bad "AC18 restore survives app close: live=$(live_n) $(dbg restore-state)"
  check "AC18 no duplicate (registry entries:unique, argv A:B:total)" "$(reg_dups):$(argv_count "$CL_A"):$(argv_count "$CL_B"):$(argv_total)" "12:12:1:1:2"
  down
}

# ---- reboot: AC20 + AC22 (own stop of every daemon, no cause hook) ----------------------------------------------------------------------
scenario_reboot() {
  echo "== reboot: stop the app, muyad and ptyd, start all three"
  stack reboot; launch_jobs; app_start; wait_conn || bad "app not connected"
  twelve
  stop_jobs; app_stop
  local p; for p in $(muyad_pid); do kill -TERM "$p"; done; sleepuntil 20 '[ -z "$(muyad_pid)" ]'
  for p in $(ptyd_pid); do kill -TERM "$p"; done; sleepuntil 20 '[ -z "$(ptyd_pid)" ]'
  echo "   everything stopped; registry on disk: $(regfile)"
  : > "$W/claude-argv.log"; start_jobs; for _ in $(seq 100); do [ -S "$W/muyad.sock" ] && [ -n "$(muyad_pid)" ] && break; sleep 0.1; done
  app_start; wait_conn 150 || bad "app not connected after the restart"
  wait_restored 12 120 && ok "AC20 restored after full stop" || bad "AC20 restored after full stop: live=$(live_n) $(dbg restore-state)"
  check "AC20 restore.status cause is ptyd_lost and failed is empty" "$(rstat cause):$(rstat failed)" "ptyd_lost:[]"
  check "AC20 no duplicate (registry entries:unique, claude starts)" "$(reg_dups):$(argv_total)" "12:12:2"
  local nid; nid=$(id_of_uuid "$MARKU"); check "AC22 output restored (reboot)" "$(hist_has "$nid" "$MARK")" "yes"
  down
}

# ---- failed-handoff (AC21) and crash-after-exec (AC48b): the new ptyd image exits right after execve ------------------------------------
failed_handoff_stack() { # <name> <pause ms|0>
  stack "$1"; echo "MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC=1" > "$W/ptyd.env"; [ "$2" != 0 ] && muyad_env MUYA_TEST_RESTORE_SPAWN_PAUSE_MS="$2"
  launch_jobs; app_start; wait_conn || bad "app not connected"
}
swap_sibling_ptyd() { rm -f "$W/m/muya-ptyd"; cp "$TOOLS/snap/muya-ptyd" "$W/m/muya-ptyd"; touch "$W/m/muya-ptyd"; }
scenario_failed_handoff() {
  echo "== failed-handoff: a replaced sibling ptyd whose image dies after execve"
  failed_handoff_stack failed-handoff 400; twelve nomarker
  local m0; m0=$(muyad_pid); samp_start; swap_sibling_ptyd
  wait_restored 12 120 || echo "   not restored: live=$(live_n) $(dbg restore-state)"
  samp_stop; echo "   first line [$(samp_first)]; muyad $m0 -> $(muyad_pid); $(grep -c 'sending Handoff' "$W/muyad.log") Handoff sent"
  samp_has "Restoring 12 sessions" && [ "$(live_n)" = 12 ] && [ "$(rstat cause)" = handoff_failed ] && ok "AC21 failed handoff falls back to restore" || bad "AC21 failed handoff falls back to restore: line [$(samp_first)] live=$(live_n) cause=$(rstat cause)"
  check "AC21 each conversation resumed once" "$(argv_count "$CL_A"):$(argv_count "$CL_B")" "1:1"
  down
}
scenario_crash_after_exec() {
  echo "== crash-after-exec: restored once, then three muyad restarts"
  failed_handoff_stack crash-after-exec 0; open_set 3 1; settle 5; OLDP=$(spids)
  swap_sibling_ptyd
  wait_restored 5 120 || echo "   not restored: live=$(live_n) $(dbg restore-state)"
  local c1; c1=$(rstat cause)
  check "AC48b restored once after failed handoff (cause:argv A:B:total)" "$c1:$(argv_count "$CL_A"):$(argv_count "$CL_B"):$(argv_total)" "handoff_failed:1:1:2"
  local i m; for i in 1 2 3; do m=$(muyad_pid); kill -TERM "$m" 2>/dev/null
    sleepuntil 30 '[ -n "$(muyad_pid)" ] && [ "$(muyad_pid)" != "$m" ]'; wait_conn 150; sleep 3; done
  wait_restored 5 60 >/dev/null
  echo "   cause after the three restarts: $(rstat cause); $(grep -c 'restore: spawning' "$W/muyad.log") spawn lines"
  check "AC48b no restore loop (argv A:B:total, spawn lines, registry)" "$(argv_count "$CL_A"):$(argv_count "$CL_B"):$(argv_total):$(spawn_lines):$(reg_dups)" "1:1:2:5:5:5"
  down
}

# ---- shutdown-order: AC47 ----------------------------------------------------------------------------------------------------------------
scenario_shutdown_order() {
  echo "== shutdown-order: session leaders get SIGTERM, then ptyd and muyad within 1 s"
  stack shutdown-order; launch_jobs; app_start; wait_conn || bad "app not connected"
  twelve
  local ex euuid; ex=$(new_session "$W/home/w2"); euuid=$(uuid_of "$ex"); typecmd "$ex" "exit"
  sleepuntil 15 'regfile "$euuid" | grep -q "entry=exited"'; echo "   13th session exited: $(regfile "$euuid")"
  sleep 32
  local leaders; leaders=$(dbg "ac-rpc sessions.registry" | python3 -I -c 'import json,sys; print(" ".join(str(x["pid"]) for x in json.load(sys.stdin)["sessions"] if x["state"]=="live"))')
  echo "   leaders: $(echo $leaders | wc -w | tr -d ' ')"
  stop_jobs; : > "$W/claude-argv.log"
  # An interactive zsh ignores SIGTERM, so survivors get the SIGKILL a logout follows with; it is the leaders' exit that D18's grace window judges.
  local p alive=0; for p in $leaders; do kill -TERM "$p" 2>/dev/null; done; sleep 0.3
  for p in $leaders; do kill -0 "$p" 2>/dev/null && { alive=$((alive + 1)); kill -KILL "$p" 2>/dev/null; }; done
  sleep 0.3; for p in $(ptyd_pid); do kill -TERM "$p"; done; for p in $(muyad_pid); do kill -TERM "$p"; done
  echo "   $alive of 12 leaders survived SIGTERM and were SIGKILLed 0.3 s later; daemons TERMed 0.6 s after the first signal"
  app_stop; sleepuntil 20 '[ -z "$(muyad_pid)" ] && [ -z "$(ptyd_pid)" ]'
  local r; r=$(regfile "$euuid"); echo "   registry after the teardown: $r"
  echo "   shape tested: $(rval "$r" exited) of 13 entries recorded exited (with exited_at: $(rval "$r" exited_at)) before the daemons were gone, $(rval "$r" live) still live"
  start_jobs; for _ in $(seq 100); do [ -S "$W/muyad.sock" ] && [ -n "$(muyad_pid)" ] && break; sleep 0.1; done
  app_start; wait_conn 150 || bad "app not connected after the restart"
  OLDP=$(echo $leaders)
  wait_restored 12 120 && ok "AC47 shutdown order restores all" || bad "AC47 shutdown order restores all: live=$(live_n) $(dbg restore-state) registry $(regfile)"
  # The restore pass drops an exited entry it does not restore, so "absent" is as closed as "exited"; live / pending / spawning is not.
  local es; es=$(rval "$(regfile "$euuid")" entry)
  check "AC47 typed exit stays closed (entry neither live nor pending, spawn lines naming it, live sessions)" "$([ "$es" = exited ] || [ "$es" = absent ] && echo closed:$es):$(grep -c "spawning $euuid" "$W/muyad.log"):$(live_n)" "closed:$es:0:12"
  down
}

# ---- no-key: AC27 ------------------------------------------------------------------------------------------------------------------------
scenario_no_key() {
  echo "== no-key: MUYA_TEST_NO_SCROLLBACK_KEY=1"
  stack no-key; muyad_env MUYA_TEST_NO_SCROLLBACK_KEY=1; launch_jobs; app_start; wait_conn || bad "app not connected"
  open_set 6 1; put_marker; settle 8
  local before; before=$(ls "$W/scrollback" 2>/dev/null | wc -l | tr -d ' ')
  local t0 t1; t0=$(date +%s); kill_ptyd >/dev/null
  wait_restored 8 60 || echo "   not restored: live=$(live_n) $(dbg restore-state)"
  t1=$(( $(date +%s) - t0 ))
  local after; after=$(ls "$W/scrollback" 2>/dev/null | wc -l | tr -d ' ')
  echo "   restored in $t1 s; output=$(rstat output)"
  check "AC27 never plaintext when key missing (files before:after, key file, output, live)" "$before:$after:$([ -e "$W/scrollback.key" ] && echo key || echo nokey):$(rstat output):$(live_n)" "0:0:nokey:unavailable:8"
  yes "AC27 restored without waiting longer than KEY_WAIT (5 s) plus restart overhead (8 s): ${t1} s" "$([ "$t1" -le 13 ] && echo yes)" "${t1} s"
  check "AC27 marker is nowhere in plaintext" "$(grep_plain "$MARK" | sed 's/.*claude-argv.*//')" ""
  down
}

# ---- suspension: AC60 --------------------------------------------------------------------------------------------------------------------
scenario_suspension() {
  echo "== suspension: three ptyd deaths in 10 minutes"
  stack suspension; mkdir -p "$W/other"; cp "$TOOLS/snap/muya-ptyd" "$W/other/muya-ptyd"; echo "$W/other/muya-ptyd" > "$W/ptyd.exe"
  muyad_env MUYA_TEST_DISABLE_HANDOFF=1; launch_jobs; app_start; wait_conn || bad "app not connected"
  # Handoff off: the stand-in ptyd (not muyad's sibling, no session) is replaced through the app's ack, the idle replacement of D7.
  local idle=no; sleepuntil 60 '[ "$(dbg ac-takeover | tr " " "\n" | sed -n "s/^replaceAcks=//p")" -ge 1 ] 2>/dev/null' && idle=yes
  sleepuntil 20 '[ "$(ps -o command= -p "$(ptyd_pid)" 2>/dev/null | grep -c "$W/m/muya-ptyd")" = 1 ]'
  [ "$idle" = yes ] && echo "   idle replacement: $(dbg ac-takeover | cut -c1-110); ptyd now $(ps -o command= -p "$(ptyd_pid)" | cut -c1-80)" || skip "AC60 idle half of 'planned replacement not counted': no idle replacement was observed live ($(dbg ac-takeover | cut -c1-110))"
  twelve nomarker
  local m0 p0; m0=$(muyad_pid); p0=$(spids)
  # Handoff on again (muyad restarts planned, the sessions stay in ptyd), then a replaced sibling ptyd file makes a planned handoff with 12 live sessions.
  : > "$W/muyad.env"; kill -TERM "$m0"; sleepuntil 30 '[ -n "$(muyad_pid)" ] && [ "$(muyad_pid)" != "$m0" ]'; wait_conn 150; sleepuntil 30 '[ "$(live_n)" = 12 ]'
  swap_sibling_ptyd
  sleepuntil 60 '[ "$(grep -c "handoff done" "$W/muyad.log")" -ge 1 ]' && echo "   planned handoff done: $(grep 'handoff done' "$W/muyad.log" | tail -1 | cut -c1-120)" || echo "   no planned handoff seen"
  sleep 3
  echo "   after: deaths=$(deaths); sessions=$(live_n); pids kept: $([ "$(spids)" = "$p0" ] && echo yes || echo no)"
  check "AC60 planned replacement not counted (deaths, sessions, pids unchanged)" "$(deaths):$(live_n):$([ "$(spids)" = "$p0" ] && echo kept)" "0:12:kept"
  local k
  for k in 1 2; do OLDP=$(spids); kill_ptyd >/dev/null; wait_restored 12 90 || echo "   kill $k not restored: $(dbg restore-state)"; sleep 1; done
  check "AC60 two deaths do not suspend (deaths:suspended)" "$(deaths):$(rstat suspended)" "2:false"
  OLDP=$(spids); local sp0; kill_ptyd >/dev/null
  sleepuntil 40 '[ "$(rstat suspended)" = true ] && [ "$(rstat offered)" = true ]' ; sleep 2
  local line; line=$(dbg "state restore"); sp0=$(spawn_lines); local at0; at0=$(rstat spawn_attempts)
  echo "   after the third death: suspended=$(rstat suspended) offered=$(rstat offered) deaths=$(deaths) line=[$line]"
  check "AC60 suspended after three deaths (suspended:offered:line)" "$(rstat suspended):$(rstat offered):$line" "true:true:Restore paused — 12 sessions"
  sleep 15
  check "AC60 nothing spawns while paused for 15 s (spawn lines, attempts, live sessions)" "$(spawn_lines):$(rstat spawn_attempts):$(live_n)" "$sp0:$at0:0"
  [ "$(dbg restore-now)" = ok ] || echo "   restore-now: $(dbg restore-now)"
  wait_restored 12 90 && ok "AC60 restore now restores" || bad "AC60 restore now restores: live=$(live_n) $(dbg restore-state)"
  down
}

# ---- reboot-optout: AC61 -----------------------------------------------------------------------------------------------------------------
prefs_set() { # <false|absent>: with the app stopped
  mkdir -p "$W/home/Library/Application Support/MuyaNative"
  python3 -I - "$W/home/Library/Application Support/MuyaNative/prefs.json" "$1" <<'PY'
import json, sys
p, mode = sys.argv[1], sys.argv[2]
try: d = json.load(open(p))
except Exception: d = {}
if mode == "false": d["resumeOnLaunch"] = False
else: d.pop("resumeOnLaunch", None)
json.dump(d, open(p, "w"))
PY
}
prefs_get() { python3 -I -c 'import json,sys; v = json.load(open(sys.argv[1])).get("resumeOnLaunch", "absent"); print(str(v).lower())' "$W/home/Library/Application Support/MuyaNative/prefs.json" 2>/dev/null; }
optout_case() { # <name> <cause hook or ""> <prefs false|absent> <n shells>
  stack "$1"; launch_jobs; app_start; wait_conn || bad "app not connected"
  local n=$4; open_set "$n" 1; settle $((n + 2)); OLDP=$(spids); local total=$((n + 2))
  app_stop; prefs_set "$3"; [ -n "$2" ] && muyad_env "$2"; kill_ptyd >/dev/null
  wait_pending_on_disk "$total" || echo "   registry on disk: $(regfile)"
  : > "$W/claude-argv.log"
  local pv; pv=$(prefs_get); app_start; wait_conn || bad "app not connected"; TOTAL=$total; PREF_SEEN=$pv
}
scenario_reboot_optout() {
  echo "== reboot-optout: cause hook + prefs.json"
  optout_case optout-a MUYA_TEST_RESTORE_CAUSE=reboot false 10
  sleepuntil 30 '[ "$(rstat offered)" = true ]'; sleep 6
  check "AC61 reboot opt-out offers (prefs key:cause:offered:live:pending entries:claude starts)" "$PREF_SEEN:$(rstat cause):$(rstat offered):$(live_n):$(regsum | sed -n 's/.*pending=\([0-9]*\).*/\1/p'):$(argv_total)" "false:reboot:true:0:12:0"
  check "AC61 reboot opt-out state line" "$(dbg 'state restore')" "Restore paused — 12 sessions"
  [ "$(dbg restore-now)" = ok ] && wait_restored 12 90 && ok "AC61 Restore now restores the offered sessions" || bad "AC61 Restore now restores the offered sessions: $(dbg restore-state)"
  down
  optout_case optout-b MUYA_TEST_RESTORE_CAUSE=reboot absent 4
  wait_restored $TOTAL 90 && ok "AC61 reboot default restores (prefs key $PREF_SEEN, cause $(rstat cause), nows $(rstate nows))" || bad "AC61 reboot default restores: live=$(live_n) $(dbg restore-state)"
  check "AC61 reboot default: cause and no click" "$(rstat cause):$(rstate nows)" "reboot:0"
  down
  optout_case optout-c "" false 4
  wait_restored $TOTAL 90 && ok "AC61 opt-out is reboot only (prefs key $PREF_SEEN, cause $(rstat cause))" || bad "AC61 opt-out is reboot only: live=$(live_n) $(dbg restore-state)"
  check "AC61 opt-out is reboot only: cause and no click" "$(rstat cause):$(rstate nows)" "ptyd_lost:0"
  down
}

# ---- muyad-dies-mid-restore: AC63 --------------------------------------------------------------------------------------------------------
scenario_muyad_dies() {
  echo "== muyad-dies-mid-restore"
  stack muyad-dies; muyad_env MUYA_TEST_RESTORE_SPAWN_PAUSE_MS=1500; launch_jobs; app_start; wait_conn || bad "app not connected"
  twelve nomarker; kill_ptyd >/dev/null
  local d t hit="" mp; for _ in $(seq 400); do d=$(rstate done); t=$(rstate total)
    if [ "${d:--1}" -ge 1 ] 2>/dev/null && [ "${d:--1}" -lt "${t:-0}" ] 2>/dev/null; then mp=$(kill_muyad); hit="muyad $mp at done=$d/$t"; break; fi; sleep 0.05; done
  echo "   killed ${hit:-nothing: the window was never seen}"
  wait_restored 12 120 && [ -n "$hit" ] && ok "AC63 restore survives muyad death" || bad "AC63 restore survives muyad death: killed=[$hit] live=$(live_n) $(dbg restore-state)"
  check "AC63 no duplicate (registry entries:unique, argv A:B:total)" "$(reg_dups):$(argv_count "$CL_A"):$(argv_count "$CL_B"):$(argv_total)" "12:12:1:1:2"
  local mx n; mx=$(sed -n 's/.*restore: spawning .* (\([0-9]*\) in flight).*/\1/p' "$W/muyad.log" | sort -n | tail -1); n=$(spawn_lines)
  echo "   spawn lines: $n; max in flight: ${mx:-none}"
  yes "AC63 parallelism bounded (max in flight ${mx:-none}, exactly 4 expected under the pause, $n spawn lines)" "$([ "${mx:-0}" = 4 ] && echo yes)" "max ${mx:-none}"
  down
}

# ---- run ---------------------------------------------------------------------------------------------------------------------------------
[ -n "${DR_SOURCE_ONLY:-}" ] && return 0
kc() { HOME=$ORIG_HOME security find-generic-password -s com.staunch.muya.scrollback >/dev/null 2>&1; echo $?; }
echo "daemons under test: $SNAP_SHA"
[ "$(strings -a "$TOOLS/snap/muyad" | grep -c MUYA_TEST_DISABLE_DURABLE_RESTORE)" -ge 1 ] && ok "preflight: the muyad under test carries the hooks" || { bad "preflight: this muyad has no test hooks (build with --features test-hooks)"; echo "RESULT: FAIL ($fails)"; exit "$fails"; }
for sc in $RUN; do
  fn=""; case "$sc" in
    unit) fn=scenario_unit ;; ptyd-crash) fn=scenario_ptyd_crash ;; opencode-restore) fn=scenario_opencode_restore ;; singular) fn=scenario_singular ;; at-rest) fn=scenario_at_rest ;;
    app-closes-mid-restore) fn=scenario_app_closes ;; second-app-completes) fn=scenario_second_app ;; control-durable-off) fn=scenario_control_off ;;
    reboot) fn=scenario_reboot ;; failed-handoff) fn=scenario_failed_handoff ;; crash-after-exec) fn=scenario_crash_after_exec ;;
    shutdown-order) fn=scenario_shutdown_order ;; no-key) fn=scenario_no_key ;; suspension) fn=scenario_suspension ;;
    reboot-optout) fn=scenario_reboot_optout ;; muyad-dies-mid-restore) fn=scenario_muyad_dies ;; annotate-facts) fn=scenario_annotate_facts ;; agent-identity) fn=scenario_agent_identity ;;
    *) bad "unknown scenario $sc"; continue ;;
  esac
  [ "${UKS_KEYCHAIN_QUERY:-0}" = 1 ] && kc0=$(kc)
  t0=$(date +%s); "$fn"; echo "   ($sc took $(( $(date +%s) - t0 )) s)"
  if [ "${UKS_KEYCHAIN_QUERY:-0}" = 1 ]; then check "AC43 dev stack leaves the Keychain alone ($sc)" "$(kc)" "$kc0"; fi
done
[ "${UKS_KEYCHAIN_QUERY:-0}" = 1 ] || skip "AC43 keychain half (read-only security find-generic-password against the real login Keychain, same exit status before/after): not run, the Keychain is off limits here; set UKS_KEYCHAIN_QUERY=1 to run it"
echo "== end: nothing of the throwaway stacks may be left running"
down; sleep 1.2
check "no process of any throwaway stack remains" "$(leftovers | tr '\n' ' ')" ""
check "every throwaway dir is removed" "$(for w in $ALLW; do [ -e "$w" ] && echo "$w"; done | tr '\n' ' ')" ""
echo "SUMMARY: $passes PASS, $fails FAIL, $skips SKIP"
echo "RESULT: $([ $fails = 0 ] && echo PASS || echo "FAIL ($fails)")"
exit "$fails"
