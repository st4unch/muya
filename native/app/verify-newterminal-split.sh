#!/usr/bin/env bash
# muya-verify: gui
# ⌘T opens a PLAIN terminal, never one inside a split.
#
# The bug: a split group was persisted by the daemon's session id alone ("1", "2"), and muya-ptyd hands out
# session ids from 1 again every time it starts (muya-ptyd/src/lib.rs next_id = 1). So a split made in an
# earlier run matched the terminals of the NEXT run: ⌘T opened straight into a split, next to a terminal the
# operator never asked for. `SplitModel.resolve(existing:)` was never called, so nothing cleaned it up either.
#
# Since the durable restore (PRD update-keeps-sessions) a restart brings the earlier sessions back, and with the
# uuid-keyed UI state (D9, AC29) they keep their split group; the app never rewrites the legacy `muya.splitGroups`
# pref. So the invariant is: a NEW terminal (⌘T) never joins a split, whatever came back or was left in the prefs.
#
# This is a live check against the real app with real daemons, in a throwaway HOME with its own sockets; it
# starts and kills only its own processes and never touches the installed Muya, its daemons or its prefs.
# The point of the two phases is that the stale prefs are written by the app ITSELF, not by hand:
#   phase 1  make a split, then stop the app and both daemons (the prefs keep the group)
#   phase 2  start fresh daemons on the SAME HOME (ids start at 1 again) and press ⌘T
#
#   native/app/verify-newterminal-split.sh      (build first: native/app/build.sh; cargo build -p muyad -p muya-ptyd)
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
APP_BIN=$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative
[ -x "$BIN/muya-ptyd" ] && [ -x "$BIN/muyad" ] || { echo "FAIL build the daemons first: (cd native && cargo build -p muya-ptyd -p muyad)"; exit 1; }
[ -x "$APP_BIN" ] || { echo "FAIL build the app first: native/app/build.sh"; exit 1; }

WORK=$(mktemp -d /tmp/muya-cmdt.XXXXXX)
WORK=$(cd "$WORK" && pwd -P)
export TMPDIR=$WORK
FAKE=$WORK/home
mkdir -p "$FAKE/work"
printf "PROMPT='%%~ %%# '\nunsetopt BEEP PROMPT_SP\n" > "$FAKE/.zshrc"
PREFS="$FAKE/Library/Application Support/com.staunch.muya/native/ui-prefs.json"
UIF="$FAKE/Library/Application Support/MuyaNative/session-ui.json"
PTYD= MUYAD= APP=
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }

kill_wait() { # pid
  [ -n "${1:-}" ] || return 0
  kill "$1" 2>/dev/null || true
  for _ in $(seq 25); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.2; done
  kill -9 "$1" 2>/dev/null || true
}
cleanup() { kill_wait "$APP"; kill_wait "$MUYAD"; kill_wait "$PTYD"; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

dbg() { printf '%s\n' "$1" | nc -U -w 6 "$WORK/app-debug.sock"; }
st() { dbg split-state | tr ' ' '\n' | sed -n "s/^$1=//p"; }
npanes() { dbg split-state | sed -n 's/.*panes=\[\([^]]*\)\].*/\1/p' | tr ';' '\n' | grep -c .; }
nsess() { dbg sessions | grep -c .; }
uuids() { dbg ui-sessions | awk -F'\t' '{print $2}' | sort | tr '\n' ' '; }
ngroups() { dbg splits | grep -c .; }
members() { dbg splits | awk -F'\t' '{print $2}' | tr ',' '\n' | sort | grep . | tr '\n' ' '; }
in_group() { case " $(members)" in *" $1 "*) echo yes ;; *) echo no ;; esac; }
selected_uuid() { dbg ui-sessions | awk -F'\t' '$8 == "*" {print $2}'; }
# `new` = the one uuid present now and not in the list $1 (empty when none or several).
new_uuid() { local old=" $1 " u out=; for u in $(uuids); do case "$old" in *" $u "*) ;; *) out="$out$u " ;; esac; done; echo "${out% }"; }
# After three ptyd deaths in 10 minutes the restore pauses and offers "Restore now" (AC60): press it.
wait_back() { local n=$1 i; for i in $(seq 200); do
    case "$(dbg restore-state)" in *"suspended=true"*) dbg restore-now >/dev/null ;; esac
    case "$(dbg restore-state)" in *"pending=0 "*"placeholders=0 "*) [ "$(nsess)" = "$n" ] && sleep 1 && return 0 ;; esac; sleep 0.25; done; return 1; }
# One key of a JSON file, as compact text ("absent" when missing).
jkey() { python3 -I -c 'import json,sys
try: v=json.load(open(sys.argv[1])).get(sys.argv[2])
except Exception: v=None
print("absent" if v is None else json.dumps(v,sort_keys=True))' "$1" "$2"; }
nonuuid_keys() { python3 -I -c 'import json,re,sys
try: g=json.load(open(sys.argv[1])).get("groups") or []
except Exception: g=[]
print(sum(1 for x in g for k in x.get("keys",[]) if not re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",k)))' "$UIF"; }
# Press ⌘T and report the new terminal; checks it is one terminal, selected, in no group, with no split panes.
cmd_t_plain() { # <label> <expected session count after>
  local before new; before=$(uuids)
  dbg "p3-key cmd+t" >/dev/null; sleep 2.5
  new=$(new_uuid "$before")
  check "$1: ⌘T opened exactly one new terminal" "$(echo "$new" | wc -w | tr -d ' ')/$(nsess)" "1/$2"
  check "$1: the new terminal is the selected one" "$(selected_uuid)" "$new"
  check "$1: the new terminal is in no split group" "$(in_group "$new")" "no"
  check "$1: the Control area holds one whole terminal, no split panes" "$(npanes)" "0"
  LASTNEW=$new
}


start_stack() {
  rm -f "$WORK/ptyd.sock" "$WORK/muyad.sock" "$WORK/app-debug.sock" "$WORK/app.pid"
  env HOME="$FAKE" "$BIN/muya-ptyd" --socket "$WORK/ptyd.sock" >>"$WORK/ptyd.log" 2>&1 &
  PTYD=$!
  for _ in $(seq 60); do [ -S "$WORK/ptyd.sock" ] && break; sleep 0.1; done
  env HOME="$FAKE" "$BIN/muyad" --socket "$WORK/muyad.sock" --ptyd "$WORK/ptyd.sock" --broker >>"$WORK/muyad.log" 2>&1 &
  MUYAD=$!
  for _ in $(seq 60); do [ -S "$WORK/muyad.sock" ] && break; sleep 0.1; done
  [ -S "$WORK/muyad.sock" ] || { bad "muyad did not come up"; tail -5 "$WORK/muyad.log"; exit 1; }
  # muyad refuses a peer with no living parent, so a subshell stays alive as the app's parent (as run-dev.sh does).
  HOME=$FAKE MUYA_SOCKET=$WORK/muyad.sock MUYA_DEBUG_SOCKET=$WORK/app-debug.sock APP_BIN=$APP_BIN D=$WORK \
    nohup bash -c '"$APP_BIN" >>"$D/app.log" 2>&1 & echo $! > "$D/app.pid"; wait' >/dev/null 2>&1 &
  for _ in $(seq 60); do [ -s "$WORK/app.pid" ] && break; sleep 0.1; done
  APP=$(cat "$WORK/app.pid" 2>/dev/null || true)
  for _ in $(seq 100); do [ -S "$WORK/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
  [ -n "$(dbg windowid 2>/dev/null)" ] || { bad "the app never answered on its debug socket"; tail -5 "$WORK/app.log"; exit 1; }
}

stop_stack() { kill_wait "$APP"; APP=; kill_wait "$MUYAD"; MUYAD=; kill_wait "$PTYD"; PTYD=; }

echo "== phase 1: a split made in this run"
start_stack
for _ in $(seq 40); do case "$(dbg "new $FAKE/work")" in ok*) break ;; esac; sleep 0.25; done
sleep 1.2
A=$(dbg sessions | head -1 | awk '{print $1}')
dbg "select $A" >/dev/null; sleep 0.4
dbg split-add >/dev/null; sleep 2
check "Split put the two terminals in one group" "$(ngroups)/$(dbg splits | awk -F'\t' '{print $2}' | tr ',' '\n' | grep -c .)" "1/2"
check "two panes side by side" "$(npanes)" "2"
sleep 2   # the state file is written with a debounce
GRP1=$(members); SES1=$(uuids)
case "$GRP1" in *-*-*-*-*) ok "the group's keys are session uuids: $GRP1" ;; *) bad "the group's keys are not uuids: [$GRP1]" ;; esac
UIGROUPS=$(jkey "$UIF" groups)
case "$UIGROUPS" in "absent"|"[]") bad "the group is not in session-ui.json: $UIGROUPS" ;; *) ok "the group is persisted in session-ui.json" ;; esac
check "...and every key in it is a uuid, no id:pid a later run's terminals could match" "$(nonuuid_keys)" "0"
check "the legacy muya.splitGroups pref is never written (D9: no dual-write)" "$(jkey "$PREFS" muya.splitGroups)" "absent"
stop_stack

echo "== phase 2: fresh daemons on the same HOME (restore brings the two sessions back; ids start at 1 again), then ⌘T"
start_stack
wait_back 2 || bad "the two sessions did not come back: $(dbg restore-state)"
check "the restored sessions are the same two (by uuid)" "$(uuids)" "$SES1"
check "they keep their split group (AC29)" "$(members)" "$GRP1"
check "...as one group of two" "$(ngroups)" "1"
check "control: the group probe sees a restored member" "$(in_group "${GRP1%% *}")" "yes"
cmd_t_plain "first" 3
N1=$LASTNEW
# A second ⌘T must not pair the new terminals either (the stale group named ids 1 and 2).
cmd_t_plain "second" 4
check "the restored group is unchanged by both ⌘T" "$(members)" "$GRP1"
check "...and the first new terminal is still in no group" "$(in_group "$N1")" "no"
# And splitting by hand still works in this run.
dbg split-add >/dev/null; sleep 2
check "Split still groups two terminals on purpose (two groups now)" "$(ngroups)" "2"
check "two panes after a deliberate split" "$(npanes)" "2"
sleep 2
N2=$(nsess)
stop_stack

echo "== phase 3: prefs carried over from Muya 4 (keys of a kind no terminal here has), no session-ui.json yet, then ⌘T"
# What an upgraded Mac really has: groups written by Muya 4 under ITS session keys ("aopen:<ms>:<rand>",
# "resume:<uuid>") next to groups written by an early Muya 5 under bare session ids. No key can name a terminal of
# this run, so none of them may group anything; the app also leaves that legacy pref exactly as it found it (D9).
rm -f "$UIF"
cat > "$PREFS" <<'JSON'
{"muya.splitGroups":"[{\"id\":\"split-group-aopen:1793046523158:aaaaa\",\"keys\":[\"aopen:1793046523158:aaaaa\",\"aopen:1793046523315:bbbbb\",\"aopen:1793047888236:ccccc\",\"aopen:1793047979835:ddddd\"]},{\"id\":\"split-group-aopen:1794421634165:eeeee\",\"keys\":[\"resume:00000000-0000-4000-8000-000000000000\",\"aopen:1794421634165:eeeee\"]},{\"id\":\"split-group-7-9\",\"keys\":[\"7\",\"19\"]},{\"id\":\"split-group-12-1794746093\",\"keys\":[\"2\",\"12\",\"3\",\"4\",\"6\"]}]","muya.splitGroupsCollapsed":"[\"split-group-aopen:1793046523158:aaaaa\"]"}
JSON
SEED=$(jkey "$PREFS" muya.splitGroups)
start_stack
wait_back "$N2" || bad "the sessions did not come back: $(dbg restore-state)"
check "no stale legacy key grouped a restored session" "$(ngroups)" "0"
cmd_t_plain "carried-over prefs" $((N2 + 1))
check "still no group at all" "$(ngroups)" "0"
sleep 2
check "the legacy pref is byte-identical: the app never rewrites it (D9)" "$(jkey "$PREFS" muya.splitGroups)" "$SEED"
check "session-ui.json holds no stale key (every group key is a uuid)" "$(nonuuid_keys)" "0"
stop_stack

echo "== phase 4: a stale group of bare ids and id:pid keys planted in session-ui.json, then ⌘T"
# The original bug: ptyd hands out ids from 1 again, so a group named by id alone matched the next run's terminals.
python3 -I -c 'import json,sys
p=sys.argv[1]; d=json.load(open(p)); d["groups"]=d.get("groups",[])+[{"id":"split-group-stale","keys":["1","2","3:99999"]}]
open(p,"w").write(json.dumps(d))' "$UIF" 2>/dev/null || { rm -f "$UIF"; echo '{"schema":1,"migrated":"x","groups":[{"id":"split-group-stale","keys":["1","2","3:99999"]}]}' > "$UIF"; }
start_stack
wait_back $((N2 + 1)) || bad "the sessions did not come back: $(dbg restore-state)"
NS=$(nsess)
cmd_t_plain "stale ids" $((NS + 1))
check "no session of this run is a member of the stale group" "$(dbg splits | awk -F'\t' '$1=="split-group-stale"{print $3}' | tr ',' '\n' | grep -vc '^-$')" "0"

echo "RESULT: $([ $fails = 0 ] && echo PASS || echo "FAIL ($fails)")"
exit $fails
