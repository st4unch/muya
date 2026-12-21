#!/usr/bin/env bash
# muya-verify: gui
# Notes vault sync, end to end through the real panel: TWO dev stacks at once (own HOME, sockets, muyad, app each),
# paired over loopback, SYNTHETIC notes. Every sync action goes through the notes-sync-* panel commands; `rpc-json`
# is used for pairing only. Stops only the stacks it started. Needs a logged-in GUI session.
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
ROOT=$(mktemp -d /tmp/muya-vs.XXXXXX); ROOT=$(cd "$ROOT" && pwd -P)   # one tmp dir per run; each stack gets its own TMPDIR below
SHOTS=$ROOT/shots; mkdir -p "$SHOTS"
MINPATH=/usr/bin:/bin:/usr/sbin:/sbin
NC=/usr/bin/nc
FAILS=0; PASSES=0
row() { echo "--- row $1"; }
ok() { echo "PASS $1"; PASSES=$((PASSES + 1)); }
bad() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
# Failure text never carries addresses (the panel lists this Mac's real interfaces).
scrub() { sed -E 's/\[[0-9a-fA-F:]+\]:[0-9]+/<addr>/g; s/[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+:[0-9]+/<addr>/g'; }
expect_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got '$(echo "$2" | scrub)', wanted '$3'"; fi; }
expect() { if [[ "$2" == *"$3"* ]]; then ok "$1"; else bad "$1: got '$(echo "$2" | scrub)', wanted '$3'"; fi; }
wait_for() { local out="" end=$((SECONDS + ${4:-10})); while [ $SECONDS -lt $end ]; do out=$(eval "$2"); [[ "$out" == *"$3"* ]] && { ok "$1"; return; }; sleep 0.25; done; bad "$1: got '$(echo "$out" | scrub)', wanted '$3'"; }
# Holds for N seconds: the condition must stay true the whole time.
holds() { local end=$((SECONDS + $3)); while [ $SECONDS -lt $end ]; do eval "$2" || { bad "$1 (condition broke)"; return; }; sleep 0.25; done; ok "$1"; }
wait_eq() { local out="" end=$((SECONDS + ${4:-10})); while [ $SECONDS -lt $end ]; do out=$(eval "$2"); [ "$out" = "$3" ] && { ok "$1"; return; }; sleep 0.25; done; bad "$1: got '$(echo "$out" | scrub)', wanted '$3'"; }
wait_empty() { local out="x" end=$((SECONDS + ${3:-10})); while [ $SECONDS -lt $end ]; do out=$(eval "$2"); [ -z "$out" ] && { ok "$1"; return; }; sleep 0.25; done; bad "$1: got '$(echo "$out" | scrub)', wanted nothing"; }

stop_all() {
  for X in A B; do [ -f "$ROOT/$X/muya-native-dev.state" ] && TMPDIR=$ROOT/$X "$HERE/run-dev.sh" stop >/dev/null 2>&1; done
  [ -z "${VS_SHOTS_OUT:-}" ] || { mkdir -p "$VS_SHOTS_OUT" && cp "$SHOTS"/*.png "$VS_SHOTS_OUT"/ 2>/dev/null; }
  rm -rf "$ROOT"
}
trap stop_all EXIT
trap 'exit 130' INT TERM   # Ctrl-C / kill leave through the EXIT trap, which stops both stacks

# ---- two stacks -----------------------------------------------------------------------------------------------------
# A stack's state file lives in $TMPDIR, so each one gets its own; the bridge socket is per stack too (a default one
# would be shared through nothing but the HOME, but an explicit path keeps it short and ours).
STACKS_READY=1
for X in A B; do
  mkdir -p "$ROOT/$X" "$ROOT/seed-$X/.claude" "$ROOT/seed-$X/.opencode/bin" "$ROOT/vault-$X/.obsidian"
  echo "{\"vault_path\":\"$ROOT/vault-$X\"}" > "$ROOT/seed-$X/.claude/muya-vault-config.json"
  # A stand-in opencode: the real one can take 20 s to fail under a throwaway HOME.
  printf '#!/bin/sh\necho "[]"\n' > "$ROOT/seed-$X/.opencode/bin/opencode"; chmod 755 "$ROOT/seed-$X/.opencode/bin/opencode"
  TMPDIR=$ROOT/$X MUYA_DEV_HOME_SEED=$ROOT/seed-$X MUYA_BRIDGE_SOCK=$ROOT/$X/bridge.sock PATH=$MINPATH MUYA_DEV_NO_APP=1 ./run-dev.sh start >/dev/null || STACKS_READY=0
  TMPDIR=$ROOT/$X PATH=$MINPATH MUYA_TEST_NO_ACTIVATE=1 ./run-dev.sh app >/dev/null || STACKS_READY=0
  . "$ROOT/$X/muya-native-dev.state"
  eval "DEV_$X=\$DEV; HOME_$X=\$DEV/home; VAULT_$X=\$ROOT/vault-$X; T0_$X=\$SECONDS"
done
[ $STACKS_READY = 1 ] || { echo "verify-vault-sync: could not start both stacks"; exit 1; }
sleep 2.5
dbgA() { printf '%s\n' "$1" | $NC -U -w 20 "$DEV_A/app-debug.sock"; }
dbgB() { printf '%s\n' "$1" | $NC -U -w 20 "$DEV_B/app-debug.sock"; }
# The throwaway HOMEs are separate directories under one parent, and the two apps share nothing else.
echo "stacks: A and B up, no shared state file or socket"

json() { python3 -I -c 'import sys,json;print(json.load(sys.stdin)[sys.argv[1]])' "$1"; }
free_port_pair() { python3 -I - <<'E'
import socket
while True:
    a = socket.socket(); a.bind(("127.0.0.1", 0)); p = a.getsockname()[1]
    b = socket.socket()
    try:
        b.bind(("127.0.0.1", p + 1))
    except OSError:
        a.close(); continue
    if p < 65000:
        print(p); break
E
}

# ---- pairing (rpc-json: the panel has no pairing UI) ---------------------------------------------------------------
P=$(free_port_pair)
B_SPKI=$(dbgB 'rpc-json bridge.pair_invite {}' | json our_spki)   # B's own key, taken before it dials (the listener must confirm it)
dbgA "rpc-json bridge.remote_listen {\"enable\":true,\"iface\":\"127.0.0.1:$P\"}" >/dev/null
INV=$(dbgA 'rpc-json bridge.pair_invite {}'); A_SPKI=$(echo "$INV" | json our_spki); PIN=$(echo "$INV" | json pin)
dbgA "rpc-json bridge.pair_start_listener {\"pairingIface\":\"127.0.0.1:$((P + 1))\"}" >/dev/null
SAS=$(dbgB "rpc-json bridge.pair_connect {\"addr\":\"127.0.0.1:$((P + 1))\",\"pin\":\"$PIN\",\"label\":\"mac-b\"}" | json sas)
dbgA "rpc-json bridge.pair_confirm_sas {\"peerSpki\":\"$B_SPKI\",\"sasOk\":true,\"label\":\"mac-b\",\"theirSas\":\"$SAS\"}" >/dev/null
dbgB "rpc-json bridge.pair_confirm_sas {\"peerSpki\":\"$A_SPKI\",\"sasOk\":true,\"label\":\"mac-a\"}" >/dev/null
# An empty key would make every later grep and panel command match anything.
[ ${#A_SPKI} -ge 8 ] && [ ${#B_SPKI} -ge 8 ] || { echo "verify-vault-sync: pairing returned no key"; exit 1; }
expect_eq "paired: A lists B and B lists A" "$(dbgA 'rpc-json bridge.list_peers {}' | grep -c "${B_SPKI:0:8}")$(dbgB 'rpc-json bridge.list_peers {}' | grep -c "${A_SPKI:0:8}")" "11"
HA=${A_SPKI:0:8}; HB=${B_SPKI:0:8}   # the panel commands take a hash prefix

# ---- helpers on the panel snapshots ----------------------------------------------------------------------------------
snapA() { dbgA notes-sync-snap; }
snapB() { dbgB notes-sync-snap; }
fieldA() { snapA | sed -n "s/^$1: //p" | head -1; }
fieldB() { snapB | sed -n "s/^$1: //p" | head -1; }
rowA() { snapA | grep "^device $HB" | sed -E 's/^device [0-9a-f]+: //'; }   # A's row for B
rowB() { snapB | grep "^device $HA" | sed -E 's/^device [0-9a-f]+: //'; }   # B's row for A
rowline() { sed -n 's/.*line=\([^;]*\);.*/\1/p'; }
pendline() { sed -n 's/.*pending_line=\(.*\)$/\1/p'; }
# The sync endpoint's port is the first listed address's port; loopback is an operator-typed address the daemon accepts.
portA() { fieldA addresses | sed 's/,.*//; s/.*:\([0-9]*\)$/\1/'; }
portB() { fieldB addresses | sed 's/,.*//; s/.*:\([0-9]*\)$/\1/'; }
typeAddrs() { dbgA "notes-sync-device $HB addrs 127.0.0.1:$(portB)" >/dev/null; dbgB "notes-sync-device $HA addrs 127.0.0.1:$(portA)" >/dev/null; }
same() { cmp -s "$1" "$2"; }   # same bytes
shot() { screencapture -x -o -l "$1" "$SHOTS/$2.png" && echo "shot $SHOTS/$2.png"; }
settle() { sleep "${1:-1}"; }

# ============================ row 1: nothing set =============================================================================
row 1
dbgA notes-sync-open >/dev/null; dbgB notes-sync-open >/dev/null
wait_for "A panel loaded" "fieldA status" "Choose a network first" 10
S=$(snapA)
expect "1 enabled off" "$(echo "$S" | grep '^enabled:')" "enabled: off"
expect "1 switch disabled" "$(echo "$S" | grep '^enabled_editable:')" "enabled_editable: no"
expect "1 helper" "$(echo "$S" | grep '^status:')" "status: Choose a network first"
wait_for "B panel loaded" "fieldB status" "Choose a network first" 10
dbgA "notes-sync-set device_label mac-a" >/dev/null; dbgB "notes-sync-set device_label mac-b" >/dev/null   # default labels are host names

# ============================ row 2: network Local, enabled on ================================================================
row 2
dbgA "notes-sync-set network local" >/dev/null; dbgB "notes-sync-set network local" >/dev/null
wait_for "A network is Local" "fieldA network" "Local" 10; wait_for "B network is Local" "fieldB network" "Local" 10
dbgA "notes-sync-set enabled on" >/dev/null; dbgB "notes-sync-set enabled on" >/dev/null
wait_for "2 A status leaves Off" "fieldA status" "Up to date" 20
wait_for "2 B status leaves Off" "fieldB status" "Up to date" 20
expect "2 A has local addresses" "$(fieldA addresses)" ":"
expect "2 B has local addresses" "$(fieldB addresses)" ":"
[[ "$(fieldA addresses)" != *"No address"* && "$(fieldB addresses)" != *"No address"* ]] && ok "2 addresses are not empty" || bad "2 addresses are empty"

# ============================ row 3: devices connect =====================================================================
row 3
wait_eq "3 A shows B's row" "snapA | grep -c '^device $HB'" "1" 10
wait_eq "3 B shows A's row" "snapB | grep -c '^device $HA'" "1" 10
expect "3 A: device sync on" "$(dbgA "notes-sync-device $HB sync on")" "ok"; expect "3 B: device sync on" "$(dbgB "notes-sync-device $HA sync on")" "ok"
typeAddrs
wait_for "3 A row: connected (direct)" "rowA | rowline" "connected (direct)" 40
wait_for "3 B row: connected (direct)" "rowB | rowline" "connected (direct)" 40

# ============================ row 4: a note travels ====================================================================
row 4
printf '# note\nline one\n' > "$VAULT_A/note.md"
wait_for "4 note.md on B with the same bytes (10 s)" "same '$VAULT_A/note.md' '$VAULT_B/note.md' && echo same" "same" 10

# ============================ row 5: active Mac ===========================================================================
row 5
# Becoming active is throttled to once per 20 s per app: wait it out, then A, then B. The activation notice is posted,
# not a real activation: bringing a test app to the front would take the keyboard from whoever is at this Mac.
while [ $((SECONDS - T0_A)) -lt 22 ] || [ $((SECONDS - T0_B)) -lt 22 ]; do sleep 0.5; done
# A is the active Mac after its edit in row 4. Nothing is edited on B here: only its activation may move the claim.
wait_for "5 A is active before B comes forward" "fieldA status" "active: this Mac" 15
dbgB notes-sync-activated >/dev/null
wait_for "5 B status: active this Mac" "fieldB status" "active: this Mac" 15
wait_for "5 A status names B" "fieldA status" "active: mac-b" 15
printf 'from b\n' > "$VAULT_B/b-edit.md"
wait_for "5 b-edit.md reached A" "same '$VAULT_B/b-edit.md' '$VAULT_A/b-edit.md' && echo same" "same" 15

# ============================ row 6: manual mode =========================================================================
row 6
# A stays Realtime so it still tells B about its edit: the hold below is B's Manual mode ignoring that notice.
dbgB "notes-sync-set mode manual" >/dev/null
wait_for "6 B mode Manual" "fieldB mode" "Manual" 10
settle 2
printf 'manual\n' > "$VAULT_A/manual.md"
holds "6 manual.md stays off B for 6 s" "[ ! -e '$VAULT_B/manual.md' ]" 6
# Rounds pull: Sync now on A pulls from B, so the note on A is fetched by B's own Sync now (plan row said A; A cannot pull its own note to B).
dbgA notes-sync-now >/dev/null; sleep 3
[ ! -e "$VAULT_B/manual.md" ] && echo "info: Sync now on A alone did not hand the note to B (pull-based rounds)" || echo "info: Sync now on A also delivered it to B"
dbgB notes-sync-now >/dev/null
wait_for "6 after Sync now on B it appears on B" "same '$VAULT_A/manual.md' '$VAULT_B/manual.md' && echo same" "same" 20

# ============================ row 7: conflict ==============================================================================
row 7
dbgB "notes-sync-set mode realtime" >/dev/null
wait_for "7 B mode Realtime" "fieldB mode" "Realtime" 10
wait_for "7 both sides have note.md before the split" "same '$VAULT_A/note.md' '$VAULT_B/note.md' && echo same" "same" 10
dbgB "notes-sync-set enabled off" >/dev/null
wait_for "7 B status Off" "fieldB status" "Off" 15
wait_for "7 A row for B leaves connected" "rowA | rowline" "offline" 30
printf '# note\nline one, edited on A\n' > "$VAULT_A/note.md"; printf '# note\nline one, edited on B\n' > "$VAULT_B/note.md"
dbgB "notes-sync-set enabled on" >/dev/null
wait_for "7 B back up" "fieldB status" "Up to date" 20
typeAddrs   # B's endpoint has a new port after the restart
wait_for "7 A row connected again" "rowA | rowline" "connected (direct)" 40
one_conflict() { [ "$(fieldA conflicts_text)" = "1 files kept as copies" ] || [ "$(fieldB conflicts_text)" = "1 files kept as copies" ] && echo yes; }
wait_for "7 conflict kept as copies on A or B" "one_conflict" "yes" 40
expect "7 conflicts row is shown on that side" "$(fieldA conflicts_row)$(fieldB conflicts_row)" "yes"
# The conflicting copy exists on disk on both sides once the round settled.
wait_eq "7 a conflict copy exists in A's vault" "ls '$VAULT_A' | grep -c ' (conflict '" "1" 20

# ============================ row 8: mass delete waits for review ========================================================
row 8
for i in 0 1 2 3 4 5 6 7 8 9; do printf 'note %s\n' "$i" > "$VAULT_A/m$i.md"; done
ten_same() { for i in 0 1 2 3 4 5 6 7 8 9; do same "$VAULT_A/m$i.md" "$VAULT_B/m$i.md" || return 1; done; echo all; }
wait_for "8 ten notes reached B" "ten_same" "all" 30
sleep 3
dbgB "notes-sync-set enabled off" >/dev/null
wait_for "8 B sync stopped" "fieldB status" "Off" 15
# Everything but one note goes: far past half of the base, the engine's mass-delete rule.
KEEP=m0.md; DEL=0
for f in "$VAULT_A"/*.md; do [ "$(basename "$f")" = "$KEEP" ] || { rm -f "$f"; DEL=$((DEL + 1)); }; done
SNAP_BEFORE=$(ls "$VAULT_B" | grep -c '\.md$')
dbgB "notes-sync-set enabled on" >/dev/null
wait_for "8 B back up" "fieldB status" "Up to date" 20
typeAddrs
wait_for "8 B row for A: Waiting: $DEL deletions" "rowB | pendline" "Waiting: $DEL deletions" 40
expect_eq "8 files still on B" "$(ls "$VAULT_B" | grep -c '\.md$')" "$SNAP_BEFORE"
dbgB "notes-sync-review $HA" >/dev/null
wait_for "8 review dialog is open" "dbgB 'dialog state'" "open=true" 5
dbgB "dialog press" >/dev/null
mds() { (cd "$1" && ls *.md 2>/dev/null | tr '\n' ' '); }
wait_eq "8 deleted files are gone on B (B holds exactly the notes A holds)" "mds '$VAULT_B'" "$(mds "$VAULT_A")" 30
ALLIN=yes
for i in 1 2 3 4 5 6 7 8 9; do
  found=no
  for v in "$HOME_B"/.claude/muya-vault-sync/versions/*/m$i.md; do [ -f "$v" ] && [ "$(cat "$v")" = "note $i" ] && found=yes; done
  [ $found = yes ] || ALLIN=no
done
expect "8 each deleted note is in B's version history" "$ALLIN" "yes"
wait_empty "8 the Waiting line is gone" "rowB | pendline" 10

# ============================ row 9: per-device sync off ===================================================================
row 9
dbgA "notes-sync-device $HB sync off" >/dev/null
wait_for "9 B's row for A is no longer connected" "rowB | rowline" "offline" 40
printf 'after device off\n' > "$VAULT_A/dev-off.md"
holds "9 dev-off.md does not reach B" "[ ! -e '$VAULT_B/dev-off.md' ]" 6

# ============================ row 10: sync off on A ======================================================================
row 10
# Row 9 already cut the pair; turn it on again and prove a file flows, so the "off" below is what stops the next one.
dbgA "notes-sync-device $HB sync on" >/dev/null
typeAddrs
wait_for "10 A row connected again" "rowA | rowline" "connected (direct)" 40
wait_for "10 dev-off.md arrives once sync is on again" "same '$VAULT_A/dev-off.md' '$VAULT_B/dev-off.md' && echo same" "same" 20
dbgA "notes-sync-set enabled off" >/dev/null
wait_for "10 A status Off" "fieldA status" "Off" 15
printf 'after off\n' > "$VAULT_A/after-off.md"
holds "10 after-off.md does not reach B" "[ ! -e '$VAULT_B/after-off.md' ]" 6
expect "10 A status still Off" "$(fieldA status)" "Off"
dbgA "notes-sync-set enabled on" >/dev/null   # for the screenshots: a live panel

# ============================ row 11: screenshots =========================================================================
row 11
wait_for "11 A is up again" "fieldA status" "Up to date" 20
WIN=$(dbgA settings-open)
dbgA "appearance dark" >/dev/null; sleep 1; shot "$WIN" vault-sync-dark
dbgA "appearance light" >/dev/null; sleep 1; shot "$WIN" vault-sync-light
[ -s "$SHOTS/vault-sync-dark.png" ] && [ -s "$SHOTS/vault-sync-light.png" ] && ok "11 dark and light screenshots written" || bad "11 screenshots missing"

echo "verify-vault-sync: $PASSES passed, $FAILS failed"
[ "$FAILS" -eq 0 ]
