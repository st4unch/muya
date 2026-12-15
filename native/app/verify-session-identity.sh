#!/usr/bin/env bash
# muya-verify: headless
# PRD update-keeps-sessions P3.6 (AC28-AC34) on the stacks of verify-update-keeps-sessions.sh; `crash` includes the AC34
# control (MUYA_TEST_DISABLE_UUID=1). SCENARIOS="update crash migrate gc early" picks scenarios; exit 1 on any FAIL.
set -uo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
UKS_SOURCE_ONLY=1 . "$HERE/verify-update-keeps-sessions.sh"
RUN=${SCENARIOS:-update crash migrate gc early}

MN() { echo "$W/home/Library/Application Support/MuyaNative"; }
UIF() { echo "$(MN)/session-ui.json"; }
LEG() { echo "$W/home/Library/Application Support/com.staunch.muya/native/ui-prefs.json"; }
REG() { echo "$W/session-registry.json"; }
uis() { dbg ui-sessions; }
uuid_of() { uis | awk -F'\t' -v i="$1" '$1 == i {print $2}'; }
migration() { if [ "$1" = status ]; then dbg ui-migration | sed -n 's/.* status=\(.*\) gc=.*/\1/p'; else dbg ui-migration | tr ' ' '\n' | sed -n "s/^$1=//p"; fi; }
wait_migrated() { for _ in $(seq "${1:-60}"); do [ "$(migration state)" = done ] && return 0; sleep 0.25; done; return 1; }
wait_conn() { for _ in $(seq 100); do [ "$(state connected)" = true ] && return 0; sleep 0.2; done; return 1; }
# Restore done: every session back (none left as a placeholder) and every pid new.
wait_restored() { local n=$1 old=" $2 " i p fresh; for i in $(seq 300); do
    case "$(dbg restore-state)" in *"pending=0 "*"placeholders=0 "*)
      fresh=yes; for p in $(spids); do case "$old" in *" $p "*) fresh=no ;; esac; done
      [ "$fresh" = yes ] && [ "$(spids | wc -w | tr -d ' ')" = "$n" ] && return 0 ;; esac
    sleep 0.2; done; return 1; }
sha() { shasum -a 256 "$1" 2>/dev/null | awk '{print $1}'; }
# Hash of one key of a JSON object file (a pref inside a shared file), "absent" when missing.
keysha() { python3 -I -c 'import json,sys,hashlib
try: d=json.load(open(sys.argv[1]))
except Exception: d={}
v=d.get(sys.argv[2]); print("absent" if v is None else hashlib.sha256(json.dumps(v,sort_keys=True).encode()).hexdigest())' "$1" "$2"; }
# Writes the registry with another schema while muyad is down (kill -9 writes nothing); the job restarts it after the delay.
muyad_down_edit() { # <python expression on d (the registry dict)> ; muyad restarts with that file
  local m; m=$(muyad_pid); echo 3 > "$W/muyad.delay"; kill -9 "$m" 2>/dev/null
  for _ in $(seq 50); do kill -0 "$m" 2>/dev/null || break; sleep 0.1; done
  python3 -I -c 'import json,sys; p=sys.argv[1]; d=json.load(open(p)); exec(sys.argv[2]); open(p,"w").write(json.dumps(d))' "$(REG)" "$1"
  [ -n "${STOP_PTYD:-}" ] && kill -STOP "$STOP_PTYD"   # the next muyad then finds a ptyd that never answers the link
  for _ in $(seq 150); do local n; n=$(muyad_pid); [ -n "$n" ] && [ "$n" != "$m" ] && break; sleep 0.1; done
  rm -f "$W/muyad.delay"; for _ in $(seq 100); do [ -S "$W/muyad.sock" ] && break; sleep 0.1; done; sleep 1; }

# The seven read-backs of AC28, each keyed by uuid so a restore that renumbers sessions cannot fake or hide a change.
read_names() { uis | awk -F'\t' '{print $2 "=" $4}' | sort | tr '\n' ';'; }
read_order() { uis | awk -F'\t' '{print $2}' | tr '\n' ','; }
read_pins() { dbg pins | awk -F'\t' '{print $1}' | sort | tr '\n' ','; }
read_sel() { uis | awk -F'\t' '$8 == "*" {print $2}'; }
read_split() { dbg splits | tr '\t\n' '|;'; }
read_opener() { uis | awk -F'\t' '$6 != "-" {print $2 "=" $6}' | sort | tr '\n' ';'; }
read_scope() { dbg scope; }
snap() { SN_NAMES=$(read_names); SN_ORDER=$(read_order); SN_PINS=$(read_pins); SN_SEL=$(read_sel); SN_SPLIT=$(read_split); SN_OPEN=$(read_opener); SN_SCOPE=$(read_scope); }
compare() { local sfx=${1:+ $1}
  check "names$sfx" "$(read_names)" "$SN_NAMES"; check "order$sfx" "$(read_order)" "$SN_ORDER"; check "pins$sfx" "$(read_pins)" "$SN_PINS"
  check "selection$sfx" "$(read_sel)" "$SN_SEL"; check "split group$sfx" "$(read_split)" "$SN_SPLIT"; check "opener$sfx" "$(read_opener)" "$SN_OPEN"
  check "workspace scope$sfx" "$(read_scope)" "$SN_SCOPE"; }
# AC33: the two sessions named "twin": only TW1 is pinned.
pin_per_session() { local p v=no; p=$(read_pins)
  if [ "$(uis | awk -F'\t' '$4 == "twin"' | wc -l | tr -d ' ')" = 2 ] && [ "${p#*"$TW1"}" != "$p" ] && [ "${p#*"$TW2"}" = "$p" ]; then v=yes; fi
  yes "pin is per session${1:+ $1}" "$v"; [ "$v" = yes ] || echo "   pins [$p] twins $TW1 $TW2"; }

# Five sessions in two folders, each piece of state set through the app's own paths.
setup_state() {
  local a b c d e
  a=$(new_session "$W/home/w1"); b=$(new_session "$W/home/w1"); c=$(new_session "$W/home/w2"); d=$(new_session "$W/home/w1"); e=$(new_session "$W/home/w1")
  for s in $a $b $c $d $e; do typecmd "$s" "echo READY$s"; done; sleep 1
  dbg "ac-rename $a alpha one" >/dev/null; dbg "ac-rename $b beta two" >/dev/null; dbg "ac-rename $c gamma" >/dev/null
  dbg "ac-rename $d twin" >/dev/null; dbg "ac-rename $e twin" >/dev/null
  dbg "ac-pin $a" >/dev/null; dbg "ac-pin $d" >/dev/null
  dbg "split-group $b $c" >/dev/null
  dbg "uf-mark-opened $e boss session" >/dev/null
  dbg "ui-move $e $a" >/dev/null
  dbg "ws-choose $W/home/w1" >/dev/null
  dbg "select $b" >/dev/null; sleep 1
  TW1=$(uuid_of "$d"); TW2=$(uuid_of "$e"); NSESS=5
  echo "   set: names [$(read_names | cut -c1-200)] pins [$(read_pins)] split [$(read_split | cut -c1-160)] sel [$(read_sel)] scope [$(read_scope)]"
  [ -n "$(read_split)" ] && [ "$(read_sel)" != "" ] && [ -n "$(read_opener)" ] || bad "setup: a piece of state was not set: $(dbg ui-migration)"
  case "$(read_names)" in *"-="*) bad "setup: a session has no uuid" ;; esac
}

# ---- update (AC28, AC33): the Phase 1 update sequence ------------------------------------------------------------------------
scenario_update() {
  echo "== update: the state reads back identical after the real same-path update"
  stack idupdate; launch_jobs; app_start 0
  wait_migrated || bad "the UI state was not migrated on a fresh HOME: $(dbg ui-migration)"
  setup_state; pin_per_session "before the update"; snap
  local pids muyad_before; pids=$(spids); muyad_before=$(muyad_pid)
  app_stop; swap_in_new; app_start 1 --switched-from=update
  wait_steady "$muyad_before" "$NSESS" || bad "the new muyad did not come up: $(dbg ac-state)"
  wait_img "$(ptyd_pid)" "$B1/muya-ptyd" 160; sleep 3
  check "...the update kept every process (same pids)" "$(spids)" "$pids"
  compare; pin_per_session "after the update"
  down
}

# ---- crash (AC29, AC33): ptyd killed, the sessions come back with new pids and ids from 1 ------------------------------------
crash_body() { # <label>
  stack "$1"; launch_jobs; app_start 0
  [ "${CONTROL:-0}" = 1 ] || { wait_migrated || bad "not migrated: $(dbg ui-migration)"; }
  setup_state; [ "${CONTROL:-0}" = 1 ] || pin_per_session "before the crash"; snap
  local old; old=$(spids); OLDN=$(state sessions)
  kill -9 "$(ptyd_pid)"
  wait_restored "$NSESS" "$old" || bad "the sessions did not come back: $(dbg restore-list) / $(dbg restore-state)"
  sleep 2
  check "...restored with new processes and ptyd ids from 1" "$(sids)" "$(seq 1 "$NSESS" | sort | tr '\n' ' ')"
}
scenario_crash() {
  echo "== crash: after the ptyd-crash restore the same seven read-backs hold"
  crash_body idcrash
  compare "after restore"; pin_per_session "after restore"
  down
}
# ---- control (AC34): id:pid keys again; names must be lost after the restore -------------------------------------------------
scenario_control() {
  echo "== control: MUYA_TEST_DISABLE_UUID=1 keys the state by id:pid, which a restore renumbers"
  APP_ENV="MUYA_TEST_DISABLE_UUID=1" CONTROL=1 crash_body idcontrol
  check "control: ...every session came back (only the keys differ)" "$(state sessions)" "$NSESS"
  local now; now=$(read_names)
  if [ "$now" = "$SN_NAMES" ]; then bad "control: id:pid keys lose names (names after restore still matched: $now)"
  else ok "control: id:pid keys lose names (names after restore: FAIL as designed)"; echo "   before [$(echo "$SN_NAMES" | cut -c1-160)] after [$(echo "$now" | cut -c1-160)]"; fi
  check "control: ...no session-ui.json was written" "$([ -e "$(UIF)" ] && echo written || echo none)" "none"
  down
}

# ---- migrate (AC30, AC31) -------------------------------------------------------------------------------------------------------
scenario_migrate() {
  echo "== migrate: a 5.0.12 HOME (138 stale keys) is copied forward once, after the registry is ready, and never written"
  stack idmigrate; launch_jobs; app_start 0
  local a b c; a=$(new_session "$W/home/w1"); b=$(new_session "$W/home/w1"); c=$(new_session "$W/home/w2"); sleep 1
  local ka kb kc; ka="$a:$(dbg ac-sessions | awk -F'\t' -v i="$a" '$1 == i {print $2}')"; kb="$b:$(dbg ac-sessions | awk -F'\t' -v i="$b" '$1 == i {print $2}')"; kc="$c:$(dbg ac-sessions | awk -F'\t' -v i="$c" '$1 == i {print $2}')"
  app_stop; rm -f "$(UIF)"
  python3 -I - "$(MN)" "$(LEG)" "$ka" "$kb" "$kc" <<'PY'
import json, os, sys
mn, leg, ka, kb, kc = sys.argv[1:]
names = {ka: "alpha one", kb: "beta two", kc: "gamma"}
for i in range(138): names[f"{500 + i}:{99000 + i}"] = f"stale {i}"
order = [kc, "600:1", ka, kb] + [f"{700 + i}:{1}" for i in range(5)]
openers = {kb: "boss session", "650:99150": "gone"}
groups = [{"id": "split-group-a-b", "keys": [ka, kb]}, {"id": "stale-group", "keys": ["510:99010", "511:99011"]}]
pins = ["alpha one", "stale 3"]
for f, v in (("names.json", names), ("order.json", order), ("openers.json", openers)):
    open(os.path.join(mn, f), "w").write(json.dumps(v, sort_keys=True))
p = os.path.join(mn, "prefs.json"); d = json.load(open(p)) if os.path.exists(p) else {}
d["pinnedAgents"] = pins; open(p, "w").write(json.dumps(d))
os.makedirs(os.path.dirname(leg), exist_ok=True)
d = json.load(open(leg)) if os.path.exists(leg) else {}
d["muya.splitGroups"] = json.dumps(groups); d["muya.pinnedAgents"] = json.dumps(pins); open(leg, "w").write(json.dumps(d))
PY
  local before; before="$(sha "$(MN)/names.json") $(sha "$(MN)/order.json") $(sha "$(MN)/openers.json") $(keysha "$(MN)/prefs.json" pinnedAgents) $(keysha "$(LEG)" muya.splitGroups)"
  # 1. registry unreadable (schema 2): the migration waits and writes nothing
  cp "$(REG)" "$W/registry.saved"
  muyad_down_edit 'd["schema"] = 2'
  app_start 0; wait_conn; sleep 7
  local w1 w1s; w1=$([ -e "$(UIF)" ] && echo created || echo none); w1s=$(migration status)
  echo "   unreadable registry: session-ui.json $w1, status [$w1s]"
  # 2. ptyd stopped while a fresh muyad starts: it cannot link, so the migration waits again
  app_stop
  local p; p=$(ptyd_pid)
  STOP_PTYD=$p muyad_down_edit 'd.clear(); d.update(json.load(open(sys.argv[1].replace("session-registry.json", "registry.saved"))))'
  app_start 0; sleep 7
  local w2 w2s; w2=$([ -e "$(UIF)" ] && echo created || echo none); w2s=$(migration status)
  echo "   ptyd not linked: session-ui.json $w2, status [$w2s] app [$(dbg ac-state | cut -c1-60)] registry [$(DBGW=3 dbg "ac-rpc sessions.registry" | cut -c1-160)]"
  kill -CONT "$p"
  wait_conn; wait_migrated 120 || bad "no migration after ptyd came back: $(dbg ui-migration)"
  check "migration waits for registry" "$w1|$w2|$(migration state)" "none|none|done"
  has "...the first wait named the unreadable registry" "$w1s" "registry"
  # A muyad that cannot link ptyd cannot list sessions either, so the app is not connected and has no registry answer.
  has "...the second wait had no linked registry to read" "$w2s" "waiting: no registry answer"
  local ua ub uc; ua=$(uuid_of "$a"); ub=$(uuid_of "$b"); uc=$(uuid_of "$c")
  local body; body=$(dbg ui-file | tail -n +2)
  local got; got=$(printf '%s' "$body" | python3 -I -c 'import json,sys; d=json.load(sys.stdin)
print(d["schema"], json.dumps(d["names"], sort_keys=True), ",".join(d["pins"]), ";".join(g["id"] + "=" + ",".join(g["keys"]) for g in d["groups"]), json.dumps(d["openers"], sort_keys=True))')
  check "migrated live keys" "$got" "1 $(python3 -I -c 'import json,sys; print(json.dumps({sys.argv[1]: "alpha one", sys.argv[2]: "beta two", sys.argv[3]: "gamma"}, sort_keys=True))' "$ua" "$ub" "$uc") $ua split-group-a-b=$ua,$ub {\"$ub\": \"boss session\"}"
  check "no stale key" "$(printf '%s' "$body" | python3 -I -c 'import json,sys; d=json.load(sys.stdin); ks=list(d["names"])+list(d["openers"])+d["order"]+d["pins"]+[k for g in d["groups"] for k in g["keys"]]+[g["id"] for g in d["groups"]]
print(sum(":" in k for k in ks), len(d["names"]), "stale-group" in [g["id"] for g in d["groups"]])')" "0 3 False"
  check "...the names show in the app" "$(dbg sessions | awk -F'\t' '{print $2}' | sort | tr '\n' ',')" "alpha one,beta two,gamma,"
  check "...the pinned name pinned its session" "$(read_pins)" "$ua,"
  local after; after="$(sha "$(MN)/names.json") $(sha "$(MN)/order.json") $(sha "$(MN)/openers.json") $(keysha "$(MN)/prefs.json" pinnedAgents) $(keysha "$(LEG)" muya.splitGroups)"
  check "legacy untouched" "$after" "$before"
  local s1; s1=$(sha "$(UIF)"); app_stop; app_start 0; wait_conn; sleep 7
  check "migration idempotent" "$(sha "$(UIF)")" "$s1"
  check "...the second launch read the migrated file" "$(migration status)" "done (from file)"
  down
}

# ---- gc (AC32) -----------------------------------------------------------------------------------------------------------------
inject() { python3 -I -c 'import json,sys; p,u,k=sys.argv[1:]; d=json.load(open(p)); d["names"][u]="ghost"; d["pins"].append(u); d["order"].append(u); d["groups"].append({"id":"ghost-group","keys":[u,k]}); open(p,"w").write(json.dumps(d))' "$(UIF)" "$1" "$2"; }
scenario_gc() {
  echo "== gc: Close and a readable registry remove a uuid; an unreadable registry removes nothing"
  stack idgc; launch_jobs; app_start 0; wait_migrated || bad "not migrated: $(dbg ui-migration)"
  local a b c; a=$(new_session "$W/home/w1"); b=$(new_session "$W/home/w1"); c=$(new_session "$W/home/w2"); sleep 1
  dbg "ac-rename $c doomed" >/dev/null; dbg "ac-pin $c" >/dev/null; dbg "split-group $c $b" >/dev/null; sleep 0.5
  local uc ua; uc=$(uuid_of "$c"); ua=$(uuid_of "$a")
  has "setup: the closed session is named, pinned and grouped" "$(dbg ui-file)$(read_pins)$(read_split)" "$uc"
  dbg "close $c" >/dev/null; sleep 1
  lacks "gc on close" "$(dbg ui-file | tail -n +2)|$(read_pins)|$(read_split)" "$uc"
  local ghost=deadbeef-0000-4000-8000-00000000c0de
  app_stop; inject "$ghost" "$ua"; app_start 0; wait_conn
  local gone=no; for _ in $(seq 40); do case "$(cat "$(UIF)")" in *"$ghost"*) sleep 0.25 ;; *) gone=yes; break ;; esac; done
  yes "gc on connect" "$gone" "$(dbg ui-migration)"
  lacks "...its group with a live session dissolved" "$(read_split)" "ghost-group"
  app_stop; inject "$ghost" "$ua"; local s1; s1=$(sha "$(UIF)")
  muyad_down_edit 'd["schema"] = 2'
  app_start 0; wait_conn; sleep 7
  local r; r=$(dbg ui-gc)
  check "no gc on unreadable registry" "$(sha "$(UIF)")" "$s1"
  has "...the pass reports why it skipped" "$r" "registry unreadable"
  has "...the uuid is still in the file" "$(cat "$(UIF)")" "$ghost"
  down
}

# ---- early (the early-rename gap): state set before a new session's uuid arrives lands on the uuid ---------------------------------
# MUYA_TEST_UUID_DELAY_MS holds the learned uuid back, so the session sits under its `id:pid` key while the operator acts.
EARLY_WANT="name=early one pin=True grp=True open=boss session ord=True sel=True stale=0 pend=0"
# <uuid of the early session> <uuid of the base session>, the state file on stdin.
early_summary() { python3 -I -c 'import json,sys
d=json.load(sys.stdin); u,b=sys.argv[1:]; o=d["order"]
ks=list(d["names"])+list(d["openers"])+o+d["pins"]+[k for g in d["groups"] for k in g["keys"]]
print("name=%s pin=%s grp=%s open=%s ord=%s sel=%s stale=%d pend=%d" % (d["names"].get(u), u in d["pins"], any(u in g["keys"] and b in g["keys"] for g in d["groups"]), d["openers"].get(u), (o.index(u) < o.index(b)) if u in o and b in o else "missing", d.get("selected") == u, sum(":" in k for k in ks), len(d.get("pending", {}))))' "$1" "$2"; }
base_state() { python3 -I -c 'import json,sys; d=json.load(sys.stdin); print(d["names"].get(sys.argv[1]), sys.argv[1] in d["pins"])' "$1"; }
wait_uuid() { for _ in $(seq "${2:-120}"); do local u; u=$(uuid_of "$1"); [ -n "$u" ] && [ "$u" != "-" ] && return 0; sleep 0.25; done; return 1; }
# early_gap <stack> <delay ms>: sets BASE, EID; every piece of state of EID is set while its uuid is still unknown.
early_gap() {
  stack "$1"; launch_jobs; app_start 0
  wait_migrated || bad "not migrated: $(dbg ui-migration)"
  BASE=$(new_session "$W/home/w1"); typecmd "$BASE" "echo READY$BASE"; sleep 1
  dbg "ac-rename $BASE base" >/dev/null; sleep 1; app_stop
  APP_ENV="MUYA_TEST_UUID_DELAY_MS=$2" app_start 0; wait_conn; wait_migrated || bad "not migrated again: $(dbg ui-migration)"
  wait_uuid "$BASE" || bad "the base session has no uuid after the restart"
  EID=$(new_session "$W/home/w1"); typecmd "$EID" "echo READY$EID"
  dbg "select $BASE" >/dev/null
  dbg "ac-rename $EID early one" >/dev/null; dbg "ac-pin $EID" >/dev/null; dbg "split-group $EID $BASE" >/dev/null
  dbg "uf-mark-opened $EID boss session" >/dev/null; dbg "ui-move $EID $BASE" >/dev/null; dbg "select $EID" >/dev/null
  local row; row=$(uis | awk -F'\t' -v i="$EID" '$1 == i')
  check "early: still in the gap after the last operation (uuid unknown, key id:pid)" "$(echo "$row" | awk -F'\t' '{print $2 " " ($3 ~ /^[0-9]+:[0-9]+$/ ? "runtime" : "other")}')" "- runtime"
  UB=$(uuid_of "$BASE")
}
early_arrive() {
  wait_uuid "$EID" || bad "early: the uuid never arrived: $(uis)"; sleep 1
  UE=$(uuid_of "$EID")
  check "early: state lands on the uuid" "$(dbg ui-file | tail -n +2 | early_summary "$UE" "$UB")" "$EARLY_WANT"
  check "early: the other session kept its own state" "$(dbg ui-file | tail -n +2 | base_state "$UB")" "base False"
}
early_after() { # <label>: the state of the early session, by uuid, from the live app
  check "early: the same uuid after $1" "$(uis | awk -F'\t' '$4 == "early one" {print $2}')" "$UE"
  check "early: state intact after $1" "$(dbg ui-file | tail -n +2 | early_summary "$UE" "$UB")" "$EARLY_WANT"
}
scenario_early() {
  echo "== early: name, pin, split, order, opener and selection set before the uuid arrives survive the uuid, an update and a ptyd crash"
  early_gap idearly 8000; early_arrive
  local pids muyad_before; pids=$(spids); muyad_before=$(muyad_pid)
  app_stop; swap_in_new; app_start 1 --switched-from=update
  wait_steady "$muyad_before" 2 || bad "the new muyad did not come up: $(dbg ac-state)"
  wait_img "$(ptyd_pid)" "$B1/muya-ptyd" 160; sleep 3
  check "early: ...the update kept every process" "$(spids)" "$pids"
  early_after "the update"
  down
  early_gap idearlycrash 8000; early_arrive
  local old; old=$(spids)
  kill -9 "$(ptyd_pid)"
  wait_restored 2 "$old" || bad "early: the sessions did not come back: $(dbg restore-state)"
  sleep 2; early_after "the ptyd crash"
  down
  echo "-- early: the app quits inside the gap"
  early_gap idearlyquit 600000
  local pid0; pid0=$(spids)
  app_stop
  check "early: the quit wrote the buffered runtime key" "$(python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); k=list(d.get("pending",{})); print(len(k), all(x in d["names"] for x in k), d["names"].get(k[0]) if k else None)' "$(UIF)")" "1 True early one"
  app_start 0; wait_conn; wait_migrated || bad "early: not migrated after the relaunch: $(dbg ui-migration)"
  wait_uuid "$EID" || bad "early: no uuid after the relaunch: $(uis)"; sleep 2
  UE=$(uuid_of "$EID")
  check "early: the relaunch found the same session (same pids)" "$(spids)" "$pid0"
  check "early: the buffered state moved onto that session's uuid" "$(dbg ui-file | tail -n +2 | early_summary "$UE" "$UB")" "$EARLY_WANT"
  check "early: the base session is untouched" "$(dbg ui-file | tail -n +2 | base_state "$UB")" "base False"
  down
}

for sc in $RUN; do
  case "$sc" in
    update) scenario_update ;; crash) scenario_crash; scenario_control ;; control) scenario_control ;; migrate) scenario_migrate ;; gc) scenario_gc ;; early) scenario_early ;;
    *) bad "unknown scenario $sc" ;;
  esac
done
echo "== end: nothing of the throwaway HOMEs may be left running"
down; sleep 1.2
check "no process of any throwaway HOME remains" "$(leftovers | tr '\n' ' ')" ""
check "every throwaway dir is removed" "$(for w in $ALLW; do [ -e "$w" ] && echo "$w"; done | tr '\n' ' ')" ""
echo "RESULT: $([ $fails = 0 ] && echo PASS || echo "FAIL ($fails)")"
[ "$fails" = 0 ]
