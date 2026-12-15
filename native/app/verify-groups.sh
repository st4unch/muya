#!/usr/bin/env bash
# muya-verify: headless
# Terminal groups (PRD terminal-groups) against the real app: throwaway stack, fake HOME, own sockets; kills only what it started.
# Phase 1 steps: menu (AC-9) · create via tgroup-create (AC-8, AC-11 shape) · add / remove (AC-12) · rename / ungroup / scope (AC-13)
# · split-state untouched (AC-14) · order and collapse (AC-15) · no rebuild on select (AC-16) · restart (AC-17).
# Phase 2 steps: the Group sheet (AC-10, AC-11 through the sheet) · old-daemon and newer-schema controls (AC-18).
set -uo pipefail
SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"  # absolute, so the re-run below survives the cd
cd "$(dirname "$SELF")"
# `verify-groups.sh restore`: AC-17 daemon-side restore, on the stack of verify-update-keeps-sessions.sh (the verify-session-identity.sh
# crash path): ptyd is killed, the sessions come back with new ids and pids, and a restored member is still in its group, by uuid.
if [ "${1:-}" = restore ]; then
  HERE=$PWD
  UKS_SOURCE_ONLY=1 . "$HERE/verify-update-keeps-sessions.sh"
  wait_migrated() { for _ in $(seq 60); do case "$(dbg ui-migration)" in *"state=done"*) return 0 ;; esac; sleep 0.25; done; return 1; }
  wait_restored() { local n=$1 old=" $2 " p fresh; for _ in $(seq 300); do
      case "$(dbg restore-state)" in *"pending=0 "*"placeholders=0 "*)
        fresh=yes; for p in $(spids); do case "$old" in *" $p "*) fresh=no ;; esac; done
        [ "$fresh" = yes ] && [ "$(spids | wc -w | tr -d ' ')" = "$n" ] && return 0 ;; esac
      sleep 0.2; done; return 1; }
  uuid_of() { dbg ui-sessions | awk -F'\t' -v i="$1" '$1 == i {print $2}'; }
  echo "== AC-17 restore: a restored member keeps its group"
  stack tgrestore; launch_jobs; app_start 0
  wait_migrated || bad "not migrated: $(dbg ui-migration)"
  a=$(new_session "$W/home/w1"); b=$(new_session "$W/home/w1"); c=$(new_session "$W/home/w2"); sleep 1.5
  for s in $a $b $c; do typecmd "$s" "echo READY$s"; done; sleep 1
  ua=$(uuid_of "$a"); ub=$(uuid_of "$b")
  check "the group is made" "$(dbg "tgroup-create api $a $b")" "ok"; sleep 0.8
  old=$(spids)
  kill -9 "$(ptyd_pid)"
  wait_restored 3 "$old" || bad "the sessions did not come back: $(dbg restore-state)"
  sleep 2
  keys=$(dbg ui-file | tail -n +2 | python3 -I -c 'import json,sys; d=json.load(sys.stdin); print(",".join(sorted(k for g in d.get("tgroups", []) for k in g["keys"])))')
  check "ui-file: both members' uuids are still in the group's keys" "$keys" "$(printf '%s\n%s\n' "$ua" "$ub" | sort | tr '\n' ',' | sed 's/,$//')"
  ids=$(dbg tgroup-state | sed -n 's/^groups=\[[^|]*|[^|]*|\([^|]*\)|.*/\1/p')
  check "tgroup-state: the group has two live members (ids renumbered)" "$(echo "$ids" | tr ',' '\n' | grep -c .)" "2"
  check "...and they are the sessions with those uuids" "$(for i in $(echo "$ids" | tr ',' ' '); do uuid_of "$i"; done | sort | tr '\n' ',' | sed 's/,$//')" "$(printf '%s\n%s\n' "$ua" "$ub" | sort | tr '\n' ',' | sed 's/,$//')"
  down
  echo "$fails failure(s)"
  [ "$fails" = 0 ]; exit $?
fi
WORK=$(mktemp -d /tmp/muya-tgrp.XXXXXX)
export TMPDIR=$WORK
STATE=$WORK/muya-native-dev.state
cleanup() { ./run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM
./run-dev.sh start >/dev/null || exit 1
. "$STATE"
dbg() { printf '%s\n' "$1" | nc -U -w 6 "$DEV/app-debug.sock"; }
waitapp() { for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done; }
waitapp
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1: [$2] lacks [$3]" ;; esac; }
rows() { dbg tgroup-rows; }
gid() { dbg tgroup-state | sed -n 's/^groups=\[\([^|]*\)|.*/\1/p'; }
gids() { dbg tgroup-state | sed -n 's/^groups=\[\(.*\)\] enabled=.*/\1/p' | tr ';' '\n' | cut -d'|' -f1; }
members() { dbg tgroup-state | sed -n 's/^groups=\[\(.*\)\] enabled=.*/\1/p' | tr ';' '\n' | grep "^$1|" | cut -d'|' -f3; }
cardids() { rows | awk '$1=="card"{print $2}' | tr '\n' ',' | sed 's/,$//'; }
order() { dbg agents-order; }
splitgc() { dbg split-state | tr ' ' '\n' | grep -E '^(groups|collapsed)=' | tr '\n' ' '; }
nsess() { dbg sessions | grep -c .; }
mkdir -p "$DEV/home/a" "$DEV/home/b" "$DEV/home/c" "$DEV/home/d" "$DEV/home/e"
newsess() { local r; for _ in $(seq 40); do r=$(dbg "new $DEV/home/$1"); case "$r" in ok*) break ;; esac; sleep 0.25; done; sleep 0.8; echo "$r" | awk '{print $2}'; }
A=$(newsess a); B=$(newsess b); C=$(newsess c); D=$(newsess d); E=$(newsess e)
sleep 1.5
dbg "select $A" >/dev/null; sleep 0.4
# the daemon must hand out uuids and the one-time migration must be done, or groups are disabled
for _ in $(seq 60); do case "$(dbg tgroup-state)" in *"enabled=1"*) break ;; esac; sleep 0.5; done
has "groups are enabled on a uuid daemon" "$(dbg tgroup-state)" "enabled=1"

echo "== AC-9 menu"
check "no group: Group… on, Add off, Remove absent" "$(dbg "tgroup-menu $A")" "Group…:on|Add to group:off[]|Remove from group:absent"
SM=$(dbg session-menu)
case "$SM" in "Pin|Rename…|Duplicate|Reveal in Finder|Schedule…|Group…|Add to group|"*) ok "session-menu keeps the old items in order" ;; *) bad "session-menu order: $SM" ;; esac
# Session header: a left click on the chevron only collapses / expands (it once opened the session menu through an invisible "…" button
# sitting over it while collapsed, 5.0.18); the "…" button exists only expanded, and the menu stays on right-click (the Agents rows, session-menu).
check "header expanded: the chevron takes the click, \"…\" shown" "$(dbg session-header-hit)" "collapsed=false chevronHit=CollapseToggle moreHidden=false"
dbg session-collapse >/dev/null; sleep 0.4
check "header collapsed: the chevron takes the click, \"…\" hidden" "$(dbg session-header-hit)" "collapsed=true chevronHit=CollapseToggle moreHidden=true"
dbg session-collapse >/dev/null; sleep 0.4
check "header expanded again: \"…\" is back" "$(dbg session-header-hit)" "collapsed=false chevronHit=CollapseToggle moreHidden=false"
check "no group section before any group" "$(rows | grep -c '^section GROUPS')" "0"

echo "== create (AC-8, AC-11 shape)"
n0=$(nsess); sg0=$(splitgc)
check "tgroup-create A B C" "$(dbg "tgroup-create api $A $B $C")" "ok"; sleep 0.6
G1=$(gid)
check "state lists the group, three members" "$(members "$G1")" "$A,$B,$C"
R=$(rows)
check "GROUPS is the first section" "$(echo "$R" | sed -n 1p)" "section GROUPS"
has "group line: count=3 expanded icon" "$(echo "$R" | sed -n 2p)" "group $G1 count=3 waiting=0 expanded"
check "every group line reports icon=terminalGroup" "$(echo "$R" | grep '^group ' | grep -vc 'icon=terminalGroup')" "0"
check "cards A B C at depth 1" "$(echo "$R" | grep '^card .* depth=1' | awk '{print $2}' | tr '\n' ',')" "$A,$B,$C,"
check "none of them at depth 0" "$(echo "$R" | grep -E "^card ($A|$B|$C) depth=0" | wc -l | tr -d ' ')" "0"
check "split-state unchanged by create (AC-14)" "$(splitgc)" "$sg0"
check "no session lost (AC-14)" "$(nsess)" "$n0"

echo "== AC-12 add / remove"
has "menu D lists the group" "$(dbg "tgroup-menu $D")" "Add to group:on[api]"
check "tgroup-add D" "$(dbg "tgroup-add $D $G1")" "ok"; sleep 0.5
check "members A B C D" "$(members "$G1")" "$A,$B,$C,$D"
has "menu D: Remove from group present" "$(dbg "tgroup-menu $D")" "Remove from group:present"
check "tgroup-remove D" "$(dbg "tgroup-remove $D")" "ok"; sleep 0.5
check "members back to A B C" "$(members "$G1")" "$A,$B,$C"
check "D is a depth-0 card again" "$(rows | grep -c "^card $D depth=0")" "1"
check "split-state unchanged by add/remove" "$(splitgc)" "$sg0"

echo "== AC-13 rename / ungroup / scope"
check "header menu" "$(dbg "tgroup-header-menu $G1")" "Rename group…|Ungroup"
check "rename" "$(dbg "tgroup-rename $G1 api 2")" "ok"; sleep 0.4
has "state shows the new name, nothing else changed" "$(dbg tgroup-state)" "$G1|c0|$A,$B,$C|api%202"
check "split-state unchanged by rename" "$(splitgc)" "$sg0"
dbg "ws-choose $DEV/home/a" >/dev/null; sleep 0.8
has "a member outside the scope: Ungroup (N terminals)" "$(dbg "tgroup-header-menu $G1")" "Ungroup (3 terminals)"
dbg "ws-select all" >/dev/null; sleep 0.8
before=$(dbg sessions | awk '{print $1}' | tr '\n' ',')
check "ungroup" "$(dbg "tgroup-ungroup $G1")" "ok"; sleep 0.5
check "group gone" "$(gids | grep -c .)" "0"
check "same sessions after ungroup" "$(dbg sessions | awk '{print $1}' | tr '\n' ',')" "$before"
check "split-state unchanged by ungroup" "$(splitgc)" "$sg0"
check "no session lost" "$(nsess)" "$n0"

echo "== AC-15 order and collapse"
dbg "tgroup-create api $A $B" >/dev/null; sleep 0.6
G1=$(gid)
check "agents-order equals the card lines" "$(order)" "$(cardids)"
check "each id once" "$(order | tr ',' '\n' | sort | uniq -d | wc -l | tr -d ' ')" "0"
dbg "tgroup-toggle $G1" >/dev/null; sleep 0.5
has "group collapsed" "$(rows | grep '^group ')" "collapsed"
case ",$(order)," in *",$A,"*|*",$B,"*) bad "a collapsed member is still in agents-order" ;; *) ok "no member id in agents-order" ;; esac
first=$(rows | awk '/^group /{f=1;next} f&&$1=="card"{print $2; exit}')
check "first agents-order id is the first card after the group line" "$(order | cut -d, -f1)" "$first"
dbg "tgroup-toggle $G1" >/dev/null; sleep 0.5

echo "== AC-16 no rebuild on select"
dbg "select $A" >/dev/null; sleep 0.6
r0=$(dbg agents-rebuilds)
dbg "select $B" >/dev/null; sleep 0.6
check "select between two members adds no rebuild" "$(dbg agents-rebuilds)" "$r0"
dbg "tgroup-toggle $G1" >/dev/null; sleep 0.6
has "collapsed group holds the selection: sel=1" "$(rows | grep '^group ')" "sel=1"
r1=$(dbg agents-rebuilds)
dbg "select $C" >/dev/null; sleep 0.6
check "select out of a collapsed group adds no rebuild" "$(dbg agents-rebuilds)" "$r1"
has "group line reads sel=0 afterwards" "$(rows | grep '^group ')" "sel=0"
dbg "tgroup-toggle $G1" >/dev/null; sleep 0.4

echo "== AC-17 restart"
dbg "tgroup-create other $D $E" >/dev/null; sleep 0.5
G2=$(gids | sed -n 2p)
dbg "tgroup-toggle $G2" >/dev/null; dbg "tgroup-rename $G1 api_two" >/dev/null; sleep 0.5
sbefore=$(dbg tgroup-state)
has "ui-file has tgroups" "$(dbg ui-file)" '"tgroups"'
kill "$APP_PID" 2>/dev/null; sleep 1.5
./run-dev.sh app >/dev/null; . "$STATE"; waitapp
sleep 3
check "tgroup-state byte-identical after restart" "$(dbg tgroup-state)" "$sbefore"
has "ui-file still has tgroups" "$(dbg ui-file)" '"tgroups"'
echo "== AC-10 / AC-11 Group sheet"
for g in $(gids); do dbg "tgroup-ungroup $g" >/dev/null; done; sleep 0.5
check "no group left before the sheet steps" "$(dbg tgroup-state | sed 's/ enabled=.*//')" "groups=[]"
gs() { dbg "tgroup-sheet $1"; }
units=$(order | tr ',' '\n' | sort | tr '\n' ',' | sed 's/,$//')
check "sheet open A" "$(gs "open $A")" "ok"; sleep 0.4
st=$(gs state)
has "sheet reports open=1" "$st" "open=1"
has "sheet: default name Group 1, confirm on" "$st" "name=Group%201 "
has "sheet: confirm on" "$st" "confirm=on"
srows=$(echo "$st" | sed -n 's/.*rows=\[\(.*\)\] confirm.*/\1/p' | tr ';' '\n')
check "sheet: one row per unit of agents-order" "$(echo "$srows" | cut -d: -f1 | sort | tr '\n' ',' | sed 's/,$//')" "$units"
check "sheet: A ticked, every other row unticked" "$(echo "$srows" | awk -F: '$2==1{print $1}' | tr '\n' ',')" "$A,"
has "sheet: list does not scroll for five rows" "$st" "scroll=0"
gs "name " >/dev/null; has "sheet: empty name gives confirm=off" "$(gs state)" "confirm=off"
check "sheet: confirm refuses while off" "$(gs confirm | cut -c1-6)" "error:"
gs "name   " >/dev/null; has "sheet: blank name still confirm=off" "$(gs state)" "confirm=off"
gs "name Group 1" >/dev/null; gs "tick $A" >/dev/null; has "sheet: no row ticked gives confirm=off" "$(gs state)" "confirm=off"
gs "tick $A" >/dev/null; has "sheet: ticking again restores confirm=on" "$(gs state)" "confirm=on"
before=$(dbg tgroup-state)
check "sheet cancel" "$(gs cancel)" "ok"; check "sheet closed after cancel" "$(gs state)" "open=0"
check "cancel leaves tgroup-state unchanged" "$(dbg tgroup-state)" "$before"
gs "open $A" >/dev/null; sleep 0.3
gs "tick $B" >/dev/null; gs "tick $C" >/dev/null; gs "name api" >/dev/null
check "sheet confirm" "$(gs confirm)" "ok"; sleep 0.6
check "sheet closed after confirm" "$(gs state)" "open=0"
G1=$(gid)
check "one group" "$(gids | grep -c .)" "1"
check "members A,B,C" "$(members "$G1")" "$A,$B,$C"
has "group named api" "$(dbg tgroup-state)" "|api"
check "rows: GROUPS first, then the group (count=3 expanded)" "$(rows | sed -n 1,2p | sed "s/ waiting=[0-9]* / /;s/ sel=[0-9]* / /;s/ icon=.*//;s/$G1/GID/")" "section GROUPS
group GID count=3 expanded"
check "rows: cards A,B,C at depth 1 right after the header" "$(rows | sed -n 3,5p | tr '\n' ' ')" "card $A depth=1 card $B depth=1 card $C depth=1 "
check "rows: none of A,B,C at depth 0" "$(rows | grep -E "^card ($A|$B|$C) depth=0" | wc -l | tr -d ' ')" "0"
gs "open $D" >/dev/null; sleep 0.3
has "sheet: an already grouped unit carries its group" "$(gs state)" "$A:0:"
gs cancel >/dev/null
gs "open $D" >/dev/null; gs "name Group 7" >/dev/null; gs "open $A" >/dev/null; gs "name" >/dev/null
gs cancel >/dev/null
dbg "tgroup-ungroup $G1" >/dev/null; sleep 0.4
gs "open $A" >/dev/null; has "default name is Group 1 again after ungroup" "$(gs state)" "name=Group%201 "; gs cancel >/dev/null

echo "== AC-19 a split inside a group (and the carried SPLITS / duplicate-id defect)"
dbg "select $A" >/dev/null; sleep 0.4
dbg "split-group $B $A" >/dev/null; sleep 1
SID=$(dbg split-state | sed -n 's/.*groups=\[\([^=]*\)=.*/\1/p')
[ -n "$SID" ] && ok "A and B form a split ($SID)" || bad "no split made"
dbg "select $A" >/dev/null; sleep 0.4
gs "open $A" >/dev/null; sleep 0.3
srows=$(gs state | sed -n 's/.*rows=\[\(.*\)\] confirm.*/\1/p' | tr ';' '\n' | cut -d: -f1-2 | cut -d: -f1,2 | tr '\n' ' ')
has "sheet: one row for the split (s:ID)" "$srows" "s:$SID"
case " $(gs state | sed -n 's/.*rows=\[\(.*\)\] confirm.*/\1/p' | tr ';' '\n' | cut -d: -f1 | tr '\n' ' ')" in *" $A "*|*" $B "*) bad "sheet: A or B listed separately" ;; *) ok "sheet: no separate rows for A and B" ;; esac
has "the split row is ticked by open (A is one of its panes)" "$(gs state)" "s:$SID:1"
gs "tick $C" >/dev/null; gs "name api" >/dev/null
check "confirm with the split row and C" "$(gs confirm)" "ok"; sleep 0.7
G1=$(gid)
R=$(rows)
has "group line reads count=2" "$(echo "$R" | grep '^group ')" "count=2"
check "rows: group, split depth 1, A and B depth 2, C depth 1" "$(echo "$R" | sed -n '/^group /,$p' | sed -n 2,5p | sed "s/$SID/SID/" | tr '\n' ' ')" "split SID depth=1 card $A depth=2 card $B depth=2 card $C depth=1 "
check "SPLITS has no section for the grouped split" "$(echo "$R" | grep -c '^section SPLITS')" "0"
check "the split appears once" "$(echo "$R" | grep -c "^split $SID ")" "1"
check "agents-order has each id once" "$(order | tr ',' '\n' | sort | uniq -d | wc -l | tr -d ' ')" "0"
check "agents-order equals the card lines" "$(order)" "$(cardids)"
has "split-state still lists the split with both panes" "$(dbg split-state)" "groups=[$SID=" 
check "two panes shown when A is selected" "$(dbg split-state | sed -n 's/.*panes=\[\([^]]*\)\].*/\1/p' | tr ';' '\n' | grep -c .)" "2"

echo "== AC-20 split actions absorb (I1)"
dbg "select $C" >/dev/null; sleep 0.4
dbg split-add >/dev/null; sleep 1.8
X=$(dbg split-state | sed -n 's/.*selected=\([0-9]*\) .*/\1/p')
[ "$X" != "$C" ] && ok "split-add made a clone ($X)" || bad "no clone"
has "the clone joins C's group" "$(members "$G1")" "$X"
dbg "split-group $D $A" >/dev/null; sleep 1
has "split-group loose D onto member A: D joins A's group" "$(members "$G1")" "$D"
dbg "split-group $A $E" >/dev/null; sleep 1
has "split-group member A onto loose E: E joins A's group" "$(members "$G1")" "$E"
P1=$(newsess a); P2=$(newsess b)
dbg "tgroup-create one $P1" >/dev/null; dbg "tgroup-create two $P2" >/dev/null; sleep 0.5
GA=$(gids | sed -n 2p); GB=$(gids | sed -n 3p)
dbg "split-group $P1 $P2" >/dev/null; sleep 1
check "split-group P1 P2: both end in P2's group" "$(members "$GB")" "$P1,$P2"
check "P1's old group is gone" "$(gids | grep -c "^$GA$")" "0"
check "no duplicate id in agents-order after the splits" "$(order | tr ',' '\n' | sort | uniq -d | wc -l | tr -d ' ')" "0"
check "no SPLITS section" "$(rows | grep -c '^section SPLITS')" "0"

echo "== AC-21 membership is by session (I3)"
for g in $(gids); do dbg "tgroup-ungroup $g" >/dev/null; done; sleep 0.4
uuidof() { dbg ui-sessions | awk -F'\t' -v i="$1" '$1==i{print $2}'; }
N1=$(newsess a); N2=$(newsess b); N3=$(newsess c)
dbg "split-group $N2 $N1" >/dev/null; sleep 0.8; dbg "split-group $N3 $N1" >/dev/null; sleep 0.8
dbg "tgroup-create nest $N1" >/dev/null; sleep 0.6
GN=$(gid)
check "N1's whole split joined the group" "$(members "$GN")" "$N1,$N2,$N3"
check "the split is nested once (split depth 1, panes depth 2)" "$(rows | grep -cE "^(split .* depth=1|card ($N1|$N2|$N3) depth=2)")" "4"
dbg "split-close $N2" >/dev/null; sleep 0.8
case "$(dbg split-state | sed -n 's/.*groups=\[\([^]]*\)\].*/\1/p')" in *"$(uuidof "$N2")"*) bad "N2 is still in a split" ;; *) ok "N2 left the split" ;; esac
has "N2 is still a member" "$(members "$GN")" "$N2"
check "N2 is a depth-1 card" "$(rows | grep -c "^card $N2 depth=1")" "1"
sgA=$(dbg split-state | sed -n 's/.*groups=\[\([^]]*\)\].*/\1/p')
dbg "tgroup-remove $N1" >/dev/null; sleep 0.6
check "removing a pane removes every pane of the split (N2 stays)" "$(members "$GN")" "$N2"
check "split-state unchanged by the removal" "$(dbg split-state | sed -n 's/.*groups=\[\([^]]*\)\].*/\1/p')" "$sgA"

echo "== AC-22 lifecycle"
for g in $(gids); do dbg "tgroup-ungroup $g" >/dev/null; done; sleep 0.4
L1=$(newsess a); L2=$(newsess b)
dbg "tgroup-create life $L1 $L2" >/dev/null; sleep 0.6
GL=$(gid)
dbg "select $L2" >/dev/null; sleep 0.3
dbg "type \"exit\\n\"" >/dev/null; sleep 2
has "an exited member is still a member" "$(members "$GL")" "$L2"
check "...and still a card line" "$(rows | grep -c "^card $L2 ")" "1"
U1=$(dbg ui-sessions | awk -F'\t' -v i="$L1" '$1==i{print $2}')
dbg "close $L2" >/dev/null; sleep 1
check "close removes the member" "$(members "$GL")" "$L1"
dbg "close $L1" >/dev/null; sleep 1
check "close of the last member removes the group (state)" "$(gids | grep -c .)" "0"
check "...and from ui-file" "$(dbg ui-file | grep -c "$GL")" "0"
dbg "tgroup-create keep $A $C" >/dev/null; sleep 0.4
GK=$(gid)
dbg "tgroup-rename $GK keep2" >/dev/null; sleep 0.5
check "the closed uuid is not in ui-file after a rename" "$(dbg ui-file | grep -c "$U1")" "0"
dbg "tgroup-toggle $GK" >/dev/null; sleep 0.4

echo "== AC-23 filters and attention"
has "group collapsed" "$(rows | grep '^group ')" "collapsed"
has "header reports waiting=0 with no waiting member" "$(rows | grep '^group ')" "waiting=0"
dbg "tgroup-filter 1" >/dev/null; sleep 0.6
check "Waiting tab: no group line" "$(rows | grep -c '^group ')" "0"
dbg "tgroup-filter 0" >/dev/null; sleep 0.6
check "All tab: the group is back" "$(rows | grep -c '^group ')" "1"

echo "== AC-24 accessibility"
dbg "tgroup-toggle $GK" >/dev/null; sleep 0.4
AX=$(dbg "tgroup-ax $GK")
has "ax: button role" "$AX" "role=AXButton"
has "ax: label has the name" "$AX" "keep2"
has "ax: label has 2 members" "$AX" "2 members"
has "ax: label says expanded" "$AX" "2 members, expanded"
has "ax: expanded=1" "$AX" "expanded=1"
axb=$(dbg "ax-tree")
gs "open $A" >/dev/null; sleep 0.4
axs=$(dbg "ax-tree dump")
gs cancel >/dev/null
check "ax-tree: nothing unlabelled with the GROUPS section shown" "$(echo "$axb" | sed -n 's/.*unlabelled=\([0-9]*\).*/\1/p')" "0"
echo "$axs" | grep -iv "^windows=" | grep -i "unlabel\|AXTextField\|AXScroll" | head -5 | cut -c1-200 | sed "s/^/   ax: /"
check "ax-tree: nothing unlabelled with the sheet open" "$(echo "$axs" | sed -n 's/.*unlabelled=\([0-9]*\).*/\1/p')" "0"
dbg "tgroup-toggle $GK" >/dev/null; sleep 0.4
AX=$(dbg "tgroup-ax $GK")
has "ax collapsed: label" "$AX" "collapsed"
has "ax collapsed: expanded=0" "$AX" "expanded=0"
for g in $(gids); do dbg "tgroup-ungroup $g" >/dev/null; done; sleep 0.4

echo "== AC-18 old-daemon control"
kill "$APP_PID" 2>/dev/null; sleep 1.5
MUYA_TEST_DISABLE_UUID=1 ./run-dev.sh app >/dev/null; . "$STATE"; waitapp; sleep 2
has "disabled uuid: tgroup-state enabled=0" "$(dbg tgroup-state)" "enabled=0"
check "disabled uuid: menu items off" "$(dbg "tgroup-menu $A")" "Group…:off|Add to group:off[]|Remove from group:absent"
check "disabled uuid: sheet open answers error" "$(gs "open $A" | cut -c1-6)" "error:"
check "disabled uuid: nothing opened" "$(gs state)" "open=0"
check "disabled uuid: tgroup-create answers error" "$(dbg "tgroup-create x $A" | cut -c1-6)" "error:"
kill "$APP_PID" 2>/dev/null; sleep 1.5
printf '{"schema":2}' > "$DEV/home/Library/Application Support/MuyaNative/session-ui.json"
./run-dev.sh app >/dev/null; . "$STATE"; waitapp; sleep 3
has "session-ui.json of schema 2: tgroup-state enabled=0" "$(dbg tgroup-state)" "enabled=0"
check "schema 2: sheet open answers error" "$(gs "open $A" | cut -c1-6)" "error:"
cleanup; trap - EXIT
echo "== AC-17 restore (separate stack)"
bash "$SELF" restore || fails=$((fails + 1))
echo "$fails failure(s)"
exit $((fails > 0))
