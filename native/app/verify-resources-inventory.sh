#!/usr/bin/env bash
# muya-verify: gui
# Live check of the unified Resources inventory (docs/prd-resources-inventory.md AC23-AC29, AC39, AC32 manifest):
# the REAL app against test-hooks daemons in a throwaway HOME (run-dev.sh), driven through the debug socket.
# Every step builds its own stack, one at a time, and stops exactly the PIDs it started.
#   native/app/verify-resources-inventory.sh [rows workspace legacy responsive secrets status fallback revalidate perf gateway]
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
NATIVE=$(cd .. && pwd)
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
. "$HERE/lib-hooks-daemons.sh"
eval "$(bash ../scripts/ghostty-env.sh)" || { echo "FAIL build environment"; exit 1; }
ensure_hooks_daemons "$BIN" "$NATIVE" || exit 1
[ -x build/MuyaNative.app/Contents/MacOS/MuyaNative ] || ./build.sh >/dev/null 2>&1 || { echo "FAIL could not build the app"; exit 1; }
OUTER_PATH=$PATH
FAILS=0
W=""
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
eq() { if [ "$2" = "$3" ]; then pass "$1"; else fail "$1: got [$2], wanted [$3]"; fi; }
has() { case "$2" in *"$3"*) pass "$1";; *) fail "$1: wanted [$3] in [$2]";; esac; }
lacks() { case "$2" in *"$3"*) fail "$1: found [$3]";; *) pass "$1";; esac; }

dbg() { printf '%s\n' "$1" | nc -U -w 20 "$DEV/app-debug.sock"; }
field() { printf '%s\n' "$2" | head -1 | tr ' ' '\n' | sed -n "s/^$1=//p" | head -1; }   # field <name> <inv-state text>
tf() { awk -F'\t' -v k="$1" '{ for (i = 1; i <= NF; i++) if (index($i, k "=") == 1) { print substr($i, length(k) + 2) } }'; }   # tf <name>: that field of tab-separated key=value lines
state_line() { dbg inv-state | head -1; }
gen() { field generation "$(state_line)"; }

stack_down() {
  [ -n "$W" ] || return 0
  [ -n "${DEV:-}" ] && TMPDIR=$W ./run-dev.sh stop >/dev/null 2>&1
  rm -rf "$W"; W=""; DEV=""
}
trap stack_down EXIT
trap 'exit 130' INT TERM

# stack_up <tag> <fixture flags...>: daemons (test-hooks, own env), fixture, app, two sessions that push R1 and R2.
stack_up() {
  local tag=$1; shift
  W=$(mktemp -d "/tmp/muya-inv-$tag.XXXXXX"); W=$(cd "$W" && pwd -P)
  mkdir -p "$W/tools" "$W/bin" "$W/managed"
  # The tab shell finds no tool for a `-c` lookup, so a tool installed on this machine is never picked up.
  printf '#!/bin/sh\ncase "$*" in *-c*) exit 1;; esac\nexec /bin/sh\n' > "$W/shell"; chmod +x "$W/shell"
  local nohooks=${NOINV:-}
  ( export TMPDIR=$W; export PATH="$W/bin:/usr/bin:/bin:/usr/sbin:/sbin" SHELL="$W/shell" MUYA_TEST_MANAGED_DIR="$W/managed" MUYA_TEST_TOOL_CANDIDATES="$W/tools" MUYA_BIN_DIR=$BIN
    [ -n "$nohooks" ] && export MUYA_TEST_NO_INVENTORY=1
    MUYA_DEV_NO_APP=1 ./run-dev.sh start >/dev/null ) || { fail "could not start the dev stack"; return 1; }
  export TMPDIR=$W
  . "$W/muya-native-dev.state"
  H=$DEV/home; R1=$H/ws/R1; R2=$R1/pkg
  python3 -I make-inventory-fixtures.py "$H" "$R1" "$W/tools" "$W/managed" "$W/sentinels" "$@" || { fail "fixture"; return 1; }
  [ -n "${PREFS_OFF:-}" ] && { mkdir -p "$H/Library/Application Support/MuyaNative"; printf '{"resourcesInventory": false}\n' > "$H/Library/Application Support/MuyaNative/prefs.json"; }
  ( export PATH="$W/bin:/usr/bin:/bin:/usr/sbin:/sbin" SHELL="$W/shell"; ./run-dev.sh app >/dev/null )
  . "$W/muya-native-dev.state"
  for _ in $(seq 60); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid)" ] && break; sleep 0.5; done
  dbg "window 1120 732" >/dev/null
  dbg "new $R1" >/dev/null; dbg "new $R2" >/dev/null
  dbg "resources-open skills" >/dev/null
  return 0
}

# wait_state <seconds> <expr>: poll `inv-state` until all the words in <expr> (name=value) appear on its first line.
wait_state() {
  local end=$((SECONDS + $1)) line ok w; shift
  while [ $SECONDS -lt $end ]; do
    line=$(state_line); ok=1
    for w in $@; do case " $line " in *" $w "*) ;; *) ok=0;; esac; done
    [ $ok = 1 ] && return 0
    sleep 0.4
  done
  return 1
}

# The MCP Gateway card (docs/prd-mcp-gateway-card.md): wait_gw <seconds> <words> polls the first line of `gw-card`.
gw_line() { dbg gw-card | head -1; }
wait_gw() {
  local end=$((SECONDS + $1)) line ok w; shift
  while [ $SECONDS -lt $end ]; do
    line=$(gw_line); ok=1
    for w in $@; do case " $line " in *" $w "*) ;; *) ok=0;; esac; done
    [ $ok = 1 ] && return 0
    sleep 0.4
  done
  return 1
}
# seed_audit: three audit lines (newest search_tools, then two run_tool) a few seconds apart in today's file, written the way the daemon's writer does.
seed_audit() {
  mkdir -p "$H/.claude/muya-audit"
  python3 -I - "$H/.claude/muya-audit" <<'PY'
import datetime, json, sys
now = datetime.datetime.now(datetime.timezone.utc)
rows = [(30, "run_tool", "ssh_run", "ok"), (20, "run_tool", "usage", "tool_error"), (10, "search_tools", "", "ok")]
by_day = {}
for back, via, tool, outcome in rows:
    t = now - datetime.timedelta(seconds=back)
    rec = {"v": 1, "ts": t.strftime("%Y-%m-%dT%H:%M:%S.") + "%03dZ" % (t.microsecond // 1000), "session": "0123456789abcdef", "sessionVerified": True, "client": "claude", "server": "muya", "tool": tool, "via": via, "decision": "allow", "outcome": outcome, "durationMs": 5, "argsSummary": {}, "unknownArgCount": 0, "schemaMismatch": []}
    by_day.setdefault(t.strftime("%Y-%m-%d"), []).append(json.dumps(rec))
for day, lines in by_day.items():
    with open("%s/%s.jsonl" % (sys.argv[1], day), "a") as f:
        f.write("\n".join(lines) + "\n")
PY
}

count_of() { dbg "inv-rows $1" | head -1 | sed -n 's/^count=\([0-9]*\).*/\1/p'; }

# SHA-256 of every file the scanner could have touched; identical before and after a step (AC32).
manifest() {
  ( cd / && find "$H/.claude" "$H/.codex" "$H/.config/opencode" "$R1" "$H/.claude.json" \( -type f -o -type l \) 2>/dev/null | sort | while IFS= read -r f; do printf '%s  %s\n' "$(shasum -a 256 < "$f" 2>/dev/null | cut -d' ' -f1)" "$f"; done )
}
manifest_same() { # label before after [excluded file]
  local a=$2 b=$3
  if [ -n "${4:-}" ]; then a=$(printf '%s\n' "$a" | grep -vF "  $4"); b=$(printf '%s\n' "$b" | grep -vF "  $4"); fi
  eq "manifest unchanged after step $1" "$(printf '%s' "$b" | shasum -a 256)" "$(printf '%s' "$a" | shasum -a 256)"
}

wait_base() { # the base fixture: 38 items, 2 roots, state ready
  wait_state 60 state=ready roots=2 items=38 || { fail "the scan did not settle on 38 items and 2 roots: $(state_line)"; return 1; }
}

# ---------------------------------------------------------------- rows / workspace / legacy (base fixture, one stack)
step_base() {
  local steps=" $* "
  stack_up base || return
  wait_base || return
  local M0; M0=$(manifest)
  eq "mode is inventory" "$(field mode "$(state_line)")" inventory

  # PRD ui5016 AC13: the MCP page has not been shown since start; its first open is not empty (the shared model already holds the rows)
  dbg "resources-open skills" >/dev/null
  eq "inventory mode: the Resources tab bar has five tabs, none for MCPs" "$(dbg resources-state | tr ' ' '\n' | sed -n 's/^tabs=//p')" "Skills,Agents,Hooks,Plugins,Marketplace"
  has "resources-open mcps answers an error" "$(dbg 'resources-open mcps')" "error:"
  dbg mcp-open >/dev/null
  first=$(dbg "inv-rows mcps")
  eq "first open of the MCP page: inv-rows mcps has the base count" "$(printf '%s\n' "$first" | head -1 | sed -n 's/^count=\([0-9]*\).*/\1/p')" 10
  # AC15 (added): one seeded name filters to one row; the click shows that row's detail
  nm=$(printf '%s\n' "$first" | sed -n '2p' | tf name)
  dbg "resources-query $nm" >/dev/null
  eq "MCP page: a query for one seeded name leaves one row" "$(count_of mcps)" 1
  dbg "inv-click 0" >/dev/null
  has "MCP page: the detail shows that row's name" "$(dbg inv-detail)" "$nm"
  dbg "resources-query " >/dev/null
  dbg "resources-open skills" >/dev/null

  if [[ "$steps" == *" rows "* ]]; then
    echo "== rows (AC23)"
    dbg "inv-workspace all" >/dev/null
    for pair in skills:15 agents:5 hooks:5 mcps:10 plugins:3; do
      t=${pair%%:*}; n=${pair##*:}
      out=$(dbg "inv-rows $t")
      eq "rows: $t has $n rows in All" "$(printf '%s\n' "$out" | head -1 | sed -n 's/^count=\([0-9]*\).*/\1/p')" "$n"
      bad=$(printf '%s\n' "$out" | tail -n +2 | awk -F'\t' '{ for (i = 1; i <= 4; i++) { split($i, kv, "="); if (kv[2] == "" || kv[2] == "-") { print $0; break } } }' | wc -l | tr -d ' ')
      eq "rows: every $t row has tool, kind, origin label and state label" "$bad" 0
    done
    # The bar above the list is as high as its two rows in both views: it once took the whole page in Compare.
    dbg "resources-open agents" >/dev/null
    for view in list compare; do
      dbg "inv-view $view" >/dev/null; sleep 0.4
      h=$(dbg inv-heights); bar=$(printf '%s' "$h" | sed -n 's/^bar=\([0-9]*\).*/\1/p'); det=$(printf '%s' "$h" | sed -n 's/.*detail=\([0-9]*\).*/\1/p')
      if [ "${bar:-999}" -le 90 ] && [ "${det:-0}" -ge 300 ]; then pass "Resources, $view: the content fills the page ($h)"; else fail "Resources, $view: the content has no room ($h)"; fi
    done
    dbg "inv-view list" >/dev/null
    if [ -n "${INV_SHOTS:-}" ]; then   # visual check only: dark and light shots of the list, a file detail, a fields detail and Compare
      mkdir -p "$INV_SHOTS"
      for mode in dark light; do
        dbg "appearance $mode" >/dev/null
        dbg "resources-open skills" >/dev/null
        dbg "inv-rows skills" >/dev/null; sleep 0.6; dbg "snap $INV_SHOTS/inv-status-$mode.png" >/dev/null
        dbg "resources-select 0" >/dev/null; sleep 0.6; dbg "snap $INV_SHOTS/inv-skill-$mode.png" >/dev/null
        dbg "inv-rows hooks" >/dev/null; dbg "resources-select 0" >/dev/null; sleep 0.6; dbg "snap $INV_SHOTS/inv-hook-$mode.png" >/dev/null
        dbg mcp-open >/dev/null; dbg "inv-rows mcps" >/dev/null; dbg "inv-view compare" >/dev/null; sleep 0.6; dbg "snap $INV_SHOTS/inv-compare-$mode.png" >/dev/null
        dbg "inv-view list" >/dev/null
      done
    fi
  fi

  if [[ "$steps" == *" workspace "* ]]; then
    echo "== workspace (AC24)"
    for spec in "$R1:13 4 5 10 3" "$R2:13 4 5 7 3"; do
      root=${spec%%:*}; counts_want=(${spec#*:})
      dbg "inv-workspace $root" >/dev/null
      i=0
      for t in skills agents hooks mcps plugins; do eq "workspace $(basename "$root"): $t" "$(count_of $t)" "${counts_want[$i]}"; i=$((i + 1)); done
    done
    dbg "inv-workspace all" >/dev/null
    got=$(dbg "inv-compare mcps")
    python3 -I - "$got" <<'PY' && pass "compare matrix equals the matrix of section 3.1 (10 items x R1, pkg)" || fail "compare matrix differs from section 3.1: $got"
import sys
lines = sys.argv[1].strip().split("\n")
assert lines[0] == "roots R1 pkg", lines[0]
got = {}
for l in lines[1:]:
    name, *cells = [x.strip() for x in l.split("|")]
    nm, origin = name.rsplit(" (", 1)
    got[(nm, origin.rstrip(")") if nm == "shared" else "")] = cells
want = {("u1", ""): ["active", "active"], ("u2", ""): ["disabled", "active"], ("shared", "user"): ["overridden", "active"], ("shared", "local"): ["active", "-"],
        ("p1", ""): ["pending", "-"], ("p2", ""): ["active", "-"], ("m1", ""): ["active", "active"], ("plugin:plug:ps", ""): ["active", "active"], ("cx", ""): ["active", "active"], ("oc", ""): ["active", "active"]}
assert len(lines) == 11, len(lines)
assert got == want, (got, want)
PY
  fi

  if [[ "$steps" == *" legacy "* ]]; then
    echo "== legacy (AC39)"
    dbg "inv-workspace all" >/dev/null
    dbg "inv-raw list" >/dev/null; sleep 2
    raw=$(dbg "inv-raw-show list")
    counts=$(python3 -I -c 'import json,sys; d=json.loads(sys.argv[1]); print(len(d["skills"]), len(d["mcps"]), "readme-only" in [s["name"] for s in d["skills"]], "legacyfiles" in [m["name"] for m in d["mcps"]])' "$raw") || { fail "resources.list reply unreadable: ${raw:0:80}"; counts="x x x x"; }
    set -- $counts
    st=$(dbg resources-state)
    eq "resources-state skills= equals the resources.list count" "$(printf '%s' "$st" | sed -n 's/.* skills=\([0-9]*\) .*/\1/p')" "$1"
    eq "resources-state mcps= equals the resources.list count" "$(printf '%s' "$st" | sed -n 's/.* mcps=\([0-9]*\) .*/\1/p')" "$2"
    eq "the legacy list does hold the README-only folder" "$3" True
    eq "the legacy list does hold the ~/.claude/.mcp.json server" "$4" True
    lacks "inv-rows skills has no row for the README-only folder" "$(dbg 'inv-rows skills')" "name=readme-only"
    lacks "inv-rows mcps has no row for the ~/.claude/.mcp.json server" "$(dbg 'inv-rows mcps')" "name=legacyfiles"
    orphan=$(dbg 'inv-rows hooks' | grep "name=orphan.sh")
    has "inv-rows hooks has the orphan script" "$orphan" "name=orphan.sh"
    has "the orphan script reads: Not referenced by any scanned settings or plugin hook" "$orphan" "state=Not referenced by any scanned settings or plugin hook"
  fi
  manifest_same "rows/workspace/legacy" "$M0" "$(manifest)"
  stack_down
}

# ---------------------------------------------------------------- responsive (AC25)
step_responsive() {
  echo "== responsive (AC25)"
  stack_up responsive --bulk 170 --slow || return
  wait_state 90 state=ready roots=2 || { fail "no ready snapshot: $(state_line)"; return; }
  local M0 g0 n; M0=$(manifest); g0=$(gen)
  n=$(field items "$(state_line)")
  [ "${n:-0}" -ge 200 ] && pass "the fixture holds $n items (>= 200)" || fail "the fixture holds only $n items"
  dbg inv-refresh >/dev/null
  res=$(python3 -I - "$DEV/app-debug.sock" <<'PY'
import socket, sys, time
bad = 0; worst = 0.0
for i in range(20):
    t = time.monotonic()
    s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1]); s.sendall(b"ping\n")
    r = s.recv(64); s.close()
    ms = (time.monotonic() - t) * 1000; worst = max(worst, ms)
    if r.strip() != b"pong" or ms >= 200: bad += 1
    time.sleep(max(0, 0.1 - (time.monotonic() - t)))
print(bad, int(worst))
PY
)
  set -- $res
  eq "20 pings during the slow refresh all returned pong in under 200 ms (worst $2 ms)" "$1" 0
  eq "the generation was still the old one after the 20th ping (the pings overlapped the scan)" "$(gen)" "$g0"
  [ "$(count_of mcps)" -gt 0 ] && pass "inv-rows mcps is non-empty while the refresh runs" || fail "inv-rows mcps is empty mid-scan"
  end=$((SECONDS + 40)); g=$g0
  while [ $SECONDS -lt $end ]; do g=$(gen); [ "$g" != "$g0" ] && break; sleep 0.5; done
  [ "$g" != "$g0" ] && [ "$g" -gt "$g0" ] && pass "the new generation arrived ($g0 -> $g)" || fail "the generation did not move: $g0 -> $g"
  manifest_same responsive "$M0" "$(manifest)"
  stack_down
}

# ---------------------------------------------------------------- secrets / status (base + variant S)
step_secrets_status() {
  local steps=" $* "
  stack_up secrets --variant-s || return
  wait_state 90 state=ready roots=2 warnings=2 || { fail "no settled snapshot: $(state_line)"; return; }
  local M0; M0=$(manifest)
  sleep 1.5
  if [[ "$steps" == *" secrets "* ]]; then
    echo "== secrets (AC26)"
    while IFS= read -r s; do
      [ -n "$s" ] || continue
      grep -rqF -- "$s" "$H" "$W/outside" 2>/dev/null && pass "sentinel $s is planted in the fixture" || fail "sentinel $s is not in any fixture file (the scan below would pass vacuously)"
    done < "$W/sentinels"
    dbg "inv-raw inventory" >/dev/null; dbg "inv-raw list" >/dev/null; sleep 2
    dump=$(dbg inv-dump); rawinv=$(dbg "inv-raw-show inventory"); rawlist=$(dbg "inv-raw-show list")
    has "the raw inventory reply arrived" "${rawinv:0:12}" '{"enabled"'
    has "the raw resources.list reply arrived" "${rawlist:0:3}" '{"a'
    cache=$(find "$DEV" -name resources-inventory.json | head -1)
    [ -n "$cache" ] && pass "the cache file exists" || fail "no cache file"
    # Every row of every tab: select, read the detail.
    details=""
    for t in skills agents hooks mcps plugins; do
      n=$(count_of $t); i=0
      while [ $i -lt "$n" ]; do
        dbg "resources-select $i" >/dev/null
        d=$(dbg inv-detail); rs=$(dbg resources-state)
        key=$(printf '%s\n' "$d" | sed -n 's/^key=//p' | head -1)
        kind=$(printf '%s\n' "$d" | sed -n 's/^kind=//p' | head -1)
        path=$(printf '%s\n' "$d" | sed -n 's/^path=//p' | head -1)
        details="$details
$d"
        line=$(printf '%s\n' "$dump" | grep -F "id=$key"$'\t' | head -1)
        file=$(printf '%s' "$line" | tr '\t' '\n' | sed -n 's/^file=//p')
        k=$(printf '%s' "$line" | tr '\t' '\n' | sed -n 's/^kind=//p')
        if [ -n "$file" ]; then
          [ "$kind" = file ] && [ "$path" = "$file" ] || fail "row $key ($t): wanted kind=file path=$file, got kind=$kind path=$path"
        else
          [ "$kind" = fields ] || fail "row $key ($t): empty file but kind=$kind"
          case "$rs" in *" file=- "*) ;; *) fail "row $key ($t): resources-state does not print file=-: ${rs:0:200}";; esac
        fi
        case "$k" in hook|mcp|plugin) if [ -z "$file" ]; then [ "$kind" = fields ] || fail "$k row $key is not fields"; fi ;; esac
        i=$((i + 1))
      done
    done
    pass "every rendered row of every tab was selected and its detail checked"
    for kindname in esc env; do
      row=$(printf '%s\n' "$dump" | grep -F "name=$kindname"$'\t' | grep -F "kind=agent" | head -1)
      has "agent $kindname carries symlink-escape" "$row" "diag=symlink-escape"
      has "agent $kindname has an empty file" "$row" "file="$'\t'"desc="
      eq "agent $kindname: empty file" "$(printf '%s' "$row" | tr '\t' '\n' | sed -n 's/^file=//p')" ""
      eq "agent $kindname: empty description" "$(printf '%s' "$row" | tr '\t' '\n' | sed -n 's/^desc=//p')" ""
      key=$(printf '%s' "$row" | tr '\t' '\n' | sed -n 's/^id=//p')
      dbg "inv-rows agents" >/dev/null
      idx=$(dbg "inv-rows agents" | tail -n +2 | grep -nF "key=$key" | head -1 | cut -d: -f1)
      dbg "resources-select $((idx - 1))" >/dev/null
      has "agent $kindname reports kind=fields" "$(dbg inv-detail)" "kind=fields"
    done
    while IFS= read -r s; do
      [ -n "$s" ] || continue
      for what in dump rawinv rawlist details; do
        case "$what" in dump) txt=$dump;; rawinv) txt=$rawinv;; rawlist) txt=$rawlist;; details) txt=$details;; esac
        case "$txt" in *"$s"*) fail "sentinel $s found in $what";; esac
      done
      [ -n "$cache" ] && grep -qF -- "$s" "$cache" && fail "sentinel $s found in the cache file"
      grep -qF -- "$s" "$DEV/muyad.log" && fail "sentinel $s found in the muyad log"
      grep -qF -- "$s" "$DEV/app.log" && fail "sentinel $s found in the app log"
    done < "$W/sentinels"
    pass "0 sentinels in inv-dump, the raw replies, the details, the cache, the muyad log and the app log"
  fi

  if [[ "$steps" == *" status "* ]]; then
    echo "== status (AC29)"
    st=$(dbg inv-state)
    has "claude is installed" "$(printf '%s\n' "$st" | grep '^tool claude')" "installed=yes"
    has "codex is installed (its own folder in front of the child's PATH)" "$(printf '%s\n' "$st" | grep '^tool codex')" "installed=yes"
    has "opencode (--version exits 126) is not installed" "$(printf '%s\n' "$st" | grep '^tool opencode')" "installed=no"
    for t in claude codex; do
      v=$(printf '%s\n' "$st" | grep "^tool $t" | sed -n 's/.* version=\([^ ]*\).*/\1/p')
      [ -n "$v" ] && [ "$v" != "-" ] && pass "$t has a version ($v)" || fail "$t has no version"
    done
    wl=$(printf '%s\n' "$st" | grep '^warning ' | awk '{print $2}' | sort | paste -sd, -)
    eq "the warnings are exactly parse-error and wrong-type" "$wl" "parse-error,wrong-type"
    dump=$(dbg inv-dump)
    mg=$(printf '%s\n' "$dump" | grep -F "origin=managed" | tf name | sort | paste -sd, -)
    eq "the only managed rows are the fixture's marker server and skill" "$mg" "m1,ms"
    has "opencode:config:project for R1 reads: Not installed or no config found" "$(printf '%s\n' "$st" | grep "^source opencode:config:project root=$R1 ")" "label=Not installed or no config found"
  fi
  manifest_same "secrets/status" "$M0" "$(manifest)"
  stack_down
}

# ---------------------------------------------------------------- fallback (AC28), two stacks
step_fallback() {
  echo "== fallback (AC28)"
  for variant in noinv prefsoff; do
    if [ $variant = noinv ]; then NOINV=1 stack_up fbnoinv || return; else PREFS_OFF=1 stack_up fbprefs || return; fi
    wait_state 60 mode=fallback || { fail "$variant: not in fallback mode: $(state_line)"; stack_down; continue; }
    eq "$variant: inv-state reports mode=fallback" "$(field mode "$(state_line)")" fallback
    if [ $variant = prefsoff ]; then has "prefs.json keeps its key after the app started" "$(cat "$H/Library/Application Support/MuyaNative/prefs.json")" resourcesInventory; fi
    # The daemon asks every client for its list, which takes longer than a moment on a busy Mac.
    dbg "inv-raw list" >/dev/null; t0=$(python3 -c 'import time; print(int(time.time()*1000))')
    for _ in $(seq 150); do raw=$(dbg "inv-raw-show list"); [ "$raw" = pending ] || break; sleep 0.1; done
    echo "info $variant: resources.list answered after $(($(python3 -c 'import time; print(int(time.time()*1000))') - t0)) ms"
    for _ in $(seq 50); do [ "$(count_of mcps)" -gt 0 ] && break; sleep 0.1; done
    fb_want=$(python3 -I -c 'import json,sys; print(sorted(m["name"] for m in json.loads(sys.argv[1])["mcps"]))' "$raw") || fb_want=bad
    out=$(dbg "inv-rows mcps")
    got=$(printf '%s\n' "$out" | tail -n +2 | tf name | python3 -I -c 'import sys; print(sorted(l.rstrip("\n").split("  ")[0] for l in sys.stdin))')
    eq "$variant: inv-rows mcps returns the rows of resources.list" "$got" "$fb_want"
    [ "$(count_of mcps)" -gt 0 ] && pass "$variant: the list is not empty" || fail "$variant: no rows"
    has "$variant: the Plugins tab is hidden" "$(dbg 'inv-rows plugins')" "hidden=yes"
    dbg "resources-open skills" >/dev/null
    eq "$variant: the Resources tab bar has no MCPs and no Plugins" "$(dbg resources-state | tr ' ' '\n' | sed -n 's/^tabs=//p')" "Skills,Agents,Hooks,Marketplace"
    dbg "inv-rows mcps" >/dev/null
    has "$variant: the gateway mode and calls live on the MCP page's Gateway and Activity tabs" "$(gw_line)" "position=tabs"
    stack_down
  done
}

# ---------------------------------------------------------------- revalidate (AC27), last, on its own copy
step_revalidate() {
  echo "== revalidate (AC27)"
  stack_up reval || return
  wait_base || return
  sleep 6
  local M0 g0 g1 end; M0=$(manifest); g0=$(gen)
  python3 -I - "$R1/.mcp.json" <<'PY'
import json, sys
p = sys.argv[1]; d = json.load(open(p)); d["mcpServers"]["p3"] = {"command": "/bin/echo"}; json.dump(d, open(p, "w"))
PY
  dbg inv-focus >/dev/null
  end=$((SECONDS + 10)); g1=$g0
  while [ $SECONDS -lt $end ]; do g1=$(gen); [ "$g1" != "$g0" ] && break; sleep 0.4; done
  [ "$g1" != "$g0" ] && [ "$g1" -gt "$g0" ] && pass "inv-focus after the edit: generation $g0 -> $g1 within 10 s" || fail "the generation did not move: $g0 -> $g1"
  has "the new row p3 is listed" "$(dbg 'inv-rows mcps')" "name=p3"
  sleep 1
  g1=$(gen)
  for _ in 1 2 3; do dbg inv-focus >/dev/null; sleep 6; done
  eq "3 inv-focus commands 6 s apart without a file change leave the generation unchanged" "$(gen)" "$g1"
  manifest_same revalidate "$M0" "$(manifest)" "$R1/.mcp.json"
  [ "$(manifest | grep -F "  $R1/.mcp.json")" != "$(printf '%s\n' "$M0" | grep -F "  $R1/.mcp.json")" ] && pass "the one edited file is the script's own R1/.mcp.json" || fail "the script's own edit is not visible in the manifest"
  # removal: take p3 out again; the row must go after the next focus
  g1=$(gen)
  python3 -I - "$R1/.mcp.json" <<'PY'
import json, sys
p = sys.argv[1]; d = json.load(open(p)); d["mcpServers"].pop("p3", None); json.dump(d, open(p, "w"))
PY
  dbg inv-focus >/dev/null
  end=$((SECONDS + 10)); g2=$g1
  while [ $SECONDS -lt $end ]; do g2=$(gen); [ "$g2" != "$g1" ] && break; sleep 0.4; done
  [ "$g2" -gt "$g1" ] 2>/dev/null && pass "inv-focus after the removal: generation $g1 -> $g2" || fail "the generation did not move after the removal: $g1 -> $g2"
  lacks "the removed row p3 is gone" "$(dbg 'inv-rows mcps')" "name=p3"
  stack_down
}

# ---------------------------------------------------------------- perf: no full rebuild on click/focus; the detail pane scrolls
step_perf() {
  echo "== perf (list rebuilds, detail scroll)"
  stack_up perf --bulk 300 || return
  wait_state 90 state=ready roots=2 || { fail "no ready snapshot: $(state_line)"; return; }
  dbg "inv-rows skills" >/dev/null; sleep 0.5
  local b0 b1 click ms sc doc vis off
  b0=$(dbg inv-perf); [ -n "$(field listBuilds "$b0")" ] || { fail "inv-perf answered: $b0"; stack_down; return; }
  echo "info list build at $(field items "$(state_line)") items: $b0"
  click=$(dbg "inv-click 3"); ms=$(printf '%s' "$click" | sed -n 's/.*ms=\([0-9.]*\).*/\1/p'); echo "info click: $click"
  b1=$(dbg inv-perf)
  eq "a row click does not rebuild the list" "$(field listBuilds "$b1")" "$(field listBuilds "$b0")"
  awk -v m="${ms:-9999}" 'BEGIN { exit !(m < 50) }' && pass "a row click takes ${ms} ms (< 50)" || fail "a row click takes ${ms} ms (>= 50)"
  b0=$(dbg inv-perf)
  for _ in 1 2 3; do dbg inv-focus >/dev/null; sleep 1; done
  sleep 6
  eq "3 window focus events without a change do not rebuild the list" "$(field listBuilds "$(dbg inv-perf)")" "$(field listBuilds "$b0")"
  # the status panel (nothing selected) in a window too short for it must scroll
  dbg "inv-workspace all" >/dev/null; dbg "window 1120 300" >/dev/null; sleep 0.5
  sc=$(dbg inv-detail-scroll); echo "info detail: $sc"
  doc=$(field docH "$sc"); vis=$(field visH "$sc"); off=$(field offset "$sc")
  [ "${doc:-0}" -gt "${vis:-0}" ] 2>/dev/null && [ "${off:-0}" -gt 0 ] && pass "the status panel scrolls ($doc > $vis, offset $off)" || fail "the status panel does not scroll: $sc"
  dbg "window 1120 732" >/dev/null
  # the gateway card must not touch the render-skip: selecting the MCPs tab rebuilds once, a card update after that rebuilds nothing
  dbg mcp-open >/dev/null; dbg "inv-rows mcps" >/dev/null; sleep 1
  eq "both pages read one model" "$(field sameModel "$(dbg inv-perf)")" yes
  l0=$(field loads "$(dbg inv-perf)")
  for _ in 1 2 3; do dbg inv-focus >/dev/null; done
  eq "3 inv-focus calls with the MCP page shown raise loads by exactly 3" "$(field loads "$(dbg inv-perf)")" "$((l0 + 3))"
  b0=$(dbg inv-perf)
  dbg "gw-mode compact" >/dev/null
  seed_audit; dbg inv-refresh >/dev/null
  wait_gw 20 rows=3 mode=compact && pass "the card shows the seeded rows after Refresh" || fail "the card did not show the seeded rows: $(gw_line)"
  eq "a card update does not rebuild the list" "$(field listBuilds "$(dbg inv-perf)")" "$(field listBuilds "$b0")"
  dbg "inv-rows skills" >/dev/null; sleep 0.5
  click=$(dbg "inv-click 3"); ms=$(printf '%s' "$click" | sed -n 's/.*ms=\([0-9.]*\).*/\1/p'); echo "info click after the card: $click"
  awk -v m="${ms:-9999}" 'BEGIN { exit !(m < 50) }' && pass "a row click after the card update takes ${ms} ms (< 50)" || fail "a row click after the card update takes ${ms} ms (>= 50)"
  dbg "inv-rows mcps" >/dev/null; sleep 0.5
  click=$(dbg "inv-click 3"); ms=$(printf '%s' "$click" | sed -n 's/.*ms=\([0-9.]*\).*/\1/p'); echo "info click on the MCP page: $click"
  awk -v m="${ms:-9999}" 'BEGIN { exit !(m < 50) }' && pass "a row click on the MCP page takes ${ms} ms (< 50)" || fail "a row click on the MCP page takes ${ms} ms (>= 50)"
  stack_down
}

# ---------------------------------------------------------------- gateway: the MCP Gateway card (AC-9)
step_gateway() {
  echo "== gateway (MCP Gateway card)"
  stack_up gateway || return
  wait_state 90 state=ready || { fail "no ready snapshot: $(state_line)"; stack_down; return; }
  dbg mcp-open >/dev/null; dbg "inv-rows mcps" >/dev/null
  wait_gw 20 position=tabs mode=full helper=visible rows=0 switch=enabled && pass "Gateway tab: Full, the permission warning already visible, no call rows" || fail "the card is not as expected: $(gw_line)"
  has "the empty state says the calls are not recorded" "$(dbg gw-card | sed -n 's/^note //p')" "not recorded"
  [ ! -e "$H/.claude/muya-app.json" ] && pass "no pref file before the first change" || fail "a pref file exists before the first change"
  dbg "gw-mode compact" >/dev/null
  wait_gw 20 mode=compact helper=visible switch=enabled && pass "the switch moved to Compact" || fail "the switch did not move: $(gw_line)"
  got=$(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); base = {"keepRunningInBackground": True, "claudeStatusInFooter": True, "mcpToolMode": "compact"}; extra = {k: v for k, v in d.items() if k not in base}; print(all(d.get(k) == v for k, v in base.items()) and extra in ({}, {"mcpReplyFormat": "toon"}))' "$H/.claude/muya-app.json" 2>&1)
  eq "muya-app.json holds mcpToolMode compact and the other keys at their defaults (mcpReplyFormat may be written as toon)" "$got" "True"
  helper=$(dbg gw-card | sed -n 's/^helper //p')
  has "the helper text names the 9 tools" "$helper" "9 tools"
  has "the helper text names run_tool" "$helper" "run_tool"
  seed_audit; dbg inv-refresh >/dev/null
  wait_gw 20 rows=3 && pass "inv-refresh reloads the card: 3 rows" || fail "no 3 rows after inv-refresh: $(gw_line)"
  rows=$(dbg gw-card | grep '^row')
  eq "the rows are newest first (search_tools, run_tool, run_tool)" "$(printf '%s\n' "$rows" | tf via | tr '\n' ' ')" "search_tools run_tool run_tool "
  eq "the times descend" "$(printf '%s\n' "$rows" | tf time | sort -r | tr '\n' ' ')" "$(printf '%s\n' "$rows" | tf time | tr '\n' ' ')"
  for f in time session via tool outcome; do
    empty=$(printf '%s\n' "$rows" | tf $f | grep -c '^$')
    eq "every row prints a non-empty $f" "$empty" "0"
  done
  [ -n "${INV_SHOTS:-}" ] && { mkdir -p "$INV_SHOTS"; sleep 0.6; dbg "snap $INV_SHOTS/gateway-card-compact.png" >/dev/null; }
  dbg "gw-mode full" >/dev/null
  wait_gw 20 mode=full helper=visible && pass "the switch returns to Full (the warning stays visible)" || fail "the switch did not return: $(gw_line)"
  stack_down
}

selected=" ${*:-rows workspace legacy responsive secrets status fallback revalidate perf gateway} "
base=""; for s in rows workspace legacy; do [[ "$selected" == *" $s "* ]] && base="$base $s"; done
[ -n "$base" ] && step_base $base
[[ "$selected" == *" responsive "* ]] && step_responsive
ss=""; for s in secrets status; do [[ "$selected" == *" $s "* ]] && ss="$ss $s"; done
[ -n "$ss" ] && step_secrets_status $ss
[[ "$selected" == *" fallback "* ]] && step_fallback
[[ "$selected" == *" revalidate "* ]] && step_revalidate
[[ "$selected" == *" perf "* ]] && step_perf
[[ "$selected" == *" gateway "* ]] && step_gateway
echo "fails=$FAILS"; exit $FAILS
