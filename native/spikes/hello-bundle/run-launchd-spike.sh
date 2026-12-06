#!/usr/bin/env bash
# AC46 (docs/prd-update-keeps-sessions.md, Phase 0 / P0.1): signed in-place ptyd handoff under real
# launchd, following the update shape (old bundle trashed, new bundle at the same path).
#
#   bash native/spikes/hello-bundle/run-launchd-spike.sh
#
# Touches only the com.staunch.muya.spike.* jobs, the bundles it builds, an install/trash root under
# ~/Library/Application Support/MuyaSpikeHandoff and the spike socket dir (MuyaSpike). The "Trash"
# is a directory this script owns on the same volume (a rename, like NSFileManager.trashItem);
# the real ~/.Trash is not used, so Trash-specific behaviour is not exercised.
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
export PATH=/opt/homebrew/opt/rustup/bin:$PATH

TEAM=7PG95YYJ64
DOMAIN="gui/$(id -u)"
PTYD_LABEL=com.staunch.muya.spike.ptyd
MUYAD_LABEL=com.staunch.muya.spike.muyad
PROD_LABELS=(com.staunch.muya.muyad com.staunch.muya.ptyd)
ROOT="$HOME/Library/Application Support/MuyaSpikeHandoff"
STATE="$HOME/Library/Application Support/MuyaSpike"
BUILD="$HERE/build/handoff"
INSTALL="$ROOT/install/MuyaSpike.app"
TRASHED="$ROOT/trash/MuyaSpike.app"
NEW_PTYD="$INSTALL/Contents/MacOS/muya-ptyd"
NEW_MUYAD="$INSTALL/Contents/MacOS/muyad"
OLD_MUYAD="$TRASHED/Contents/MacOS/muyad"

FAILS=0
CHILD=""
EXEC=fail REREG=disturbs RELAUNCH=unknown
say() { printf '%s\n' "$*" | sed "s|$HOME|~|g"; }
check() { # check <name> <condition-result 0|1> [detail]; returns non-zero on failure
  if [ "$2" = 0 ]; then say "  ok   $1${3:+ ($3)}"; return 0; fi
  say "  FAIL $1${3:+ ($3)}"; FAILS=$((FAILS + 1)); return 1
}
guard_label() { [[ "$1" == com.staunch.muya.spike.* ]] || { say "refusing to touch non-spike label $1"; exit 3; }; }
job_pid() { launchctl print "$DOMAIN/$1" 2>/dev/null | awk '$1=="pid" && $2=="=" {print $3; exit}'; }
job_loaded() { launchctl print "$DOMAIN/$1" >/dev/null 2>&1; }
app() { "$INSTALL/Contents/MacOS/MuyaSpike" "$@"; }
pidpath() { app --pidpath "$1"; }
json() { grep -o "\"$2\":\"\{0,1\}[^\",}]*" <<<"$1" | head -1 | sed "s/^\"$2\":\"\{0,1\}//"; } # json <text> <key>, first match
wait_pid() { # wait_pid <label> <not-this-pid> <seconds>
  local i p
  for ((i = 0; i < $3 * 10; i++)); do
    p=$(job_pid "$1"); [ -n "$p" ] && [ "$p" != "$2" ] && { echo "$p"; return 0; }
    sleep 0.1
  done
  return 1
}
prod_pids() { local l; for l in "${PROD_LABELS[@]}"; do printf '%s=%s ' "$l" "$(job_pid "$l")"; done; }

cleanup() {
  local rc=$?
  set +e
  say "== cleanup"
  [ -x "$INSTALL/Contents/MacOS/MuyaSpike" ] && say "$(app --unregister)"
  local label i
  for label in "$PTYD_LABEL" "$MUYAD_LABEL"; do
    for ((i = 0; i < 100; i++)); do job_loaded "$label" || break; sleep 0.1; done
    if job_loaded "$label"; then
      guard_label "$label"
      [[ "$label" == *.spike.* ]] || exit 3
      say "  $label still loaded after unregister; booting it out"
      launchctl bootout "$DOMAIN/$label" 2>&1
      for ((i = 0; i < 50; i++)); do job_loaded "$label" || break; sleep 0.1; done
    fi
  done
  if [ -n "$CHILD" ] && kill -0 "$CHILD" 2>/dev/null && [[ "$(ps -o command= -p "$CHILD")" == /bin/cat* ]]; then
    sleep 1; kill -0 "$CHILD" 2>/dev/null && kill "$CHILD" 2>/dev/null
  fi
  if [ -d "$STATE" ]; then
    say "  daemon logs:"
    cat "$STATE"/*.log 2>/dev/null | sed 's/^/    /' | while IFS= read -r l; do say "$l"; done
  fi
  rm -rf "$ROOT" "$STATE" "$BUILD"
  local cfail=0
  job_loaded "$PTYD_LABEL" && { say "  FAIL $PTYD_LABEL still loaded"; cfail=1; }
  job_loaded "$MUYAD_LABEL" && { say "  FAIL $MUYAD_LABEL still loaded"; cfail=1; }
  for p in "$ROOT" "$STATE" "$BUILD"; do [ -e "$p" ] && { say "  FAIL $p remains"; cfail=1; }; done
  [ -n "$CHILD" ] && kill -0 "$CHILD" 2>/dev/null && { say "  FAIL held child $CHILD still alive"; cfail=1; }
  local after; after=$(prod_pids)
  if [ "$after" != "$PROD_BEFORE" ]; then say "  FAIL production jobs changed: before [$PROD_BEFORE] after [$after]"; cfail=1; fi
  say ""
  say "exec=$EXEC reregister=$REREG relaunch=$RELAUNCH"
  if [ "$FAILS" = 0 ] && [ "$rc" = 0 ] && [ "$EXEC" = ok ] && [ "$REREG" = isolated ]; then
    say "PASS spike handoff under launchd"
  else
    say "FAIL spike handoff under launchd ($FAILS failed checks, exit $rc)"
  fi
  if [ "$cfail" = 0 ]; then say "PASS spike cleaned up"; else say "FAIL spike cleaned up"; fi
  [ "$after" = "$PROD_BEFORE" ] && say "PASS production untouched"
  [ "$cfail" = 0 ] && [ "$FAILS" = 0 ] && [ "$rc" = 0 ] && [ "$EXEC" = ok ] && [ "$REREG" = isolated ] && exit 0
  exit 1
}

# --- preflight: never start on top of someone else's state
PROD_BEFORE=$(prod_pids)
say "== preflight (production jobs: $PROD_BEFORE)"
for label in "$PTYD_LABEL" "$MUYAD_LABEL"; do
  job_loaded "$label" && { say "FAIL preflight: $label is already loaded; unregister it first"; exit 1; }
done
for p in "$ROOT" "$STATE"; do [ -e "$p" ] && { say "FAIL preflight: $p exists"; exit 1; }; done
IDENTITY=$(security find-identity -v -p codesigning | awk -v t="($TEAM)" '/Developer ID Application/ && index($0, t) {print $2; exit}')
[ -n "$IDENTITY" ] || { say "FAIL preflight: no Developer ID Application identity for team $TEAM"; exit 1; }
say "  signing with Developer ID Application ($TEAM), identity ${IDENTITY:0:8}…"

trap cleanup EXIT
trap 'exit 130' INT TERM

# --- 1. build and sign two bundles that differ only by their build marker
say "== build old and new"
mkdir -p "$BUILD"
for m in old new; do
  SPIKE_BUILD_MARKER=$m SPIKE_SIGN_IDENTITY=$IDENTITY ./build.sh --out "$BUILD/$m" >"$BUILD/$m.log" 2>&1 \
    || { say "FAIL build $m:"; say "$(tail -20 "$BUILD/$m.log")"; exit 1; }
done
OLD_CD=$(awk '$1=="muya-ptyd"{print $2}' "$BUILD/old/cdhash.txt")
NEW_CD=$(awk '$1=="muya-ptyd"{print $2}' "$BUILD/new/cdhash.txt")
say "  muya-ptyd cdhash old=$OLD_CD new=$NEW_CD"
[ -n "$OLD_CD" ] && [ "$OLD_CD" != "$NEW_CD" ]; check "old and new bundles differ" $?
for m in old new; do
  sig=$(codesign -dvvv "$BUILD/$m/MuyaSpike.app/Contents/MacOS/muya-ptyd" 2>&1) # no grep -q in a pipe: pipefail + SIGPIPE
  grep -q "flags=0x10000(runtime)" <<<"$sig" && grep -q "TeamIdentifier=$TEAM" <<<"$sig"
  check "$m muya-ptyd: hardened runtime, team $TEAM" $?
done

# --- 2. install old, register, hold one child on a PTY
say "== install old and register"
mkdir -p "$ROOT/install" "$ROOT/trash"
ditto "$BUILD/old/MuyaSpike.app" "$INSTALL"
say "$(app --register)"
STATUS=$(app --status); say "$STATUS"
if grep -q requiresApproval <<<"$STATUS"; then
  say "FAIL SMAppService status requiresApproval: approve in System Settings > Login Items, then rerun"; exit 1
fi
P0=$(wait_pid "$PTYD_LABEL" "" 15) || { say "FAIL ptyd job has no pid"; exit 1; }
D0=$(wait_pid "$MUYAD_LABEL" "" 15) || { say "FAIL muyad job has no pid"; exit 1; }
for ((i = 0; i < 50; i++)); do [[ "$(app --ptyd hello)" == "{"* ]] && break; sleep 0.1; done
HOLD=$(app --ptyd hold); say "  $HOLD"
CHILD=$(sed -n 's/^held child=\([0-9]*\)$/\1/p' <<<"$HOLD")
[ -n "$CHILD" ] || { say "FAIL ptyd did not hold a child"; exit 1; }
SOCK0=$(stat -f '%d %i' "$STATE/ptyd.sock")
S0=$(app --ptyd state); say "  before: $S0"
say "  ptyd pid=$P0 path=$(pidpath "$P0"); muyad pid=$D0; child=$CHILD ppid=$(ps -o ppid= -p "$CHILD" | tr -d ' ')"
[ "$(json "$S0" marker)" = old ] && [ "$(json "$S0" pty_echo)" = ok ]; check "old ptyd runs and its PTY echoes" $?

# --- 3. the update: old bundle to the trash, new signed bundle at the same path
say "== trash old, install new at the same path"
mv "$INSTALL" "$TRASHED"
ditto "$BUILD/new/MuyaSpike.app" "$INSTALL"
say "  after the swap: ptyd path=$(pidpath "$P0"); muyad path=$(pidpath "$D0")"

# --- 4. step (i): in-place exec of the new ptyd image, listener + PTY master inherited
say "== step (i): ptyd handoff in place"
say "  reply: $(app --ptyd "handoff $NEW_PTYD")"
sleep 3
P1=$(job_pid "$PTYD_LABEL")
S1=$(app --ptyd state); say "  after: $S1"
PATH1=$(pidpath "$P0")
e=0
job_loaded "$PTYD_LABEL" && [ "$P1" = "$P0" ]; check "launchctl still shows the ptyd job with the same pid" $? "pid $P0 -> ${P1:-none}" || e=1
[ "$PATH1" = "$NEW_PTYD" ] && [ "$(json "$S1" marker)" = new ]; check "proc_pidpath is the new path and the new image runs" $? "marker=$(json "$S1" marker)" || e=1
[ "$(json "$S1" child)" = "$CHILD" ] && [ "$(json "$S1" child_ours)" = true ] && [ "$(ps -o ppid= -p "$CHILD" | tr -d ' ')" = "$P0" ]
check "held child pid unchanged and still ptyd's child" $? || e=1
[ "$(json "$S1" pty_echo)" = ok ]; check "PTY master inherited and usable" $? "$(json "$S1" pty_echo)" || e=1
[ "$(json "$S1" adopted)" = true ] && [ "$(stat -f '%d %i' "$STATE/ptyd.sock" 2>/dev/null)" = "$SOCK0" ]
check "listener inherited, socket not re-bound" $? || e=1
[ "$(json "$S1" peer_trust)" = Signed ]; check "signed client passes muya_peer::verify on the inherited listener" $? "trust=$(json "$S1" peer_trust)" || e=1
NEG=$(printf 'state\n' | nc -U -w 3 "$STATE/ptyd.sock" 2>&1 | head -1)
[[ "$NEG" == refused* ]]; check "negative control: an unsigned-by-team client is refused" $? "${NEG:0:80}" || e=1
say "  kernel cdhash of pid $P0: $(codesign -dvvv "$P0" 2>&1 | sed -n 's/^CDHash=//p') (new=$NEW_CD)"
[ "$e" = 0 ] && EXEC=ok

# --- 5a. relaunch: kill the spike muyad still running from the trashed copy; which copy comes back?
say "== relaunch of muyad after its old-copy process dies"
D0=$(job_pid "$MUYAD_LABEL")
say "  muyad pid=$D0 path=$(pidpath "$D0")"
[ -n "$D0" ] && kill -TERM "$D0"
if D1=$(wait_pid "$MUYAD_LABEL" "$D0" 15); then
  sleep 0.5
  DP1=$(pidpath "$D1"); DM1=$(json "$(app --hello --wait 5)" marker)
  say "  relaunched pid=$D1 path=$DP1 marker=$DM1"
  if [ "$DP1" = "$NEW_MUYAD" ] && [ "$DM1" = new ]; then RELAUNCH=new
  elif [ "$DP1" = "$OLD_MUYAD" ] || [ "$DM1" = old ]; then RELAUNCH=old; fi
else
  say "  muyad was not relaunched within 15 s"
fi

# --- 5b. step (ii): re-register only the muyad agent from the new copy; ptyd must not move
say "== step (ii): re-register the muyad agent only"
PB=$(job_pid "$PTYD_LABEL"); DB=$(job_pid "$MUYAD_LABEL")
say "$(app --reregister-muyad)"
D2=$(wait_pid "$MUYAD_LABEL" "$DB" 15) && say "  muyad pid $DB -> $D2 path=$(pidpath "$D2")" || say "  muyad pid did not change"
sleep 3
PA=$(job_pid "$PTYD_LABEL"); S2=$(app --ptyd state); say "  ptyd after: $S2"
r=0
[ -n "$PB" ] && [ "$PA" = "$PB" ] && [ "$PA" = "$P0" ]; check "ptyd pid unchanged by the muyad re-register" $? "$PB -> ${PA:-none}" || r=1
[ "$(json "$S2" child_ours)" = true ] && [ "$(json "$S2" pty_echo)" = ok ]; check "held session survives the re-register" $? || r=1
[ "$r" = 0 ] && REREG=isolated
exit 0
