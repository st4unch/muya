#!/usr/bin/env bash
#
# e2e-self-update.sh — signed end-to-end runs of "an update keeps sessions" under REAL launchd, on the D17 e2e variant
# (PRD docs/prd-update-keeps-sessions.md, Phase 4: AC36, AC37, AC44, AC45, AC49, AC50, AC51, AC59, AC59b, M3).
#
#   native/scripts/e2e-self-update.sh [scenario ...]
#     happy             AC36 sessions kept, AC37 ptyd job untouched, AC44 isolation (a)-(e)
#     reregister-all    AC45 negative control (every e2e agent unregistered and registered -> another ptyd pid)
#     crash-after-exec  AC49 one handoff attempt under launchd, upgrade.status handoff_failed; a listener signed as e2e muyactl refused
#     keychain          AC50 scrollback key in a throwaway file keychain; MUYA_TEST_NO_SCROLLBACK_KEY -> unavailable
#     impostor          AC59b an ad-hoc, unlinked "ptyd" at the e2e ptyd socket is not linked; a muyad started against it stays up (O4)
#     caller-class      M3 the app identity is answered on sessions.registry / restore.status, e2e muyactl as App is not
#     from-1.3          AC51 + AC59 from a v5.0.12 e2e re-cut (E2E_OLD), Trash emptied before the sessions close
#   default: every scenario but from-1.3 (it needs E2E_OLD).
#
# Inputs (env):
#   MUYA_SIGN_IDENTITY  sha-1 of the Developer ID Application identity (pinned by hash: two identical names exist) [required]
#   E2E_PLAIN / E2E_HOOKS  unsigned e2e bundles from bundle.sh (MUYA_E2E_ID=com.staunch.muya.e2e [MUYA_E2E_HOOKS=1]),
#                       built with MUYA_E2E_HOME=<root>/home and MUYA_E2E_KEYCHAIN=<root>/kc/e2e.keychain-db
#                       [native/target-release-e2e/bundle/release{,-hooks}/Muya.app]
#   E2E_OLD             unsigned v5.0.12 e2e re-cut (from-1.3 only): `git archive v5.0.12 | tar -x` into a scratch dir,
#                       `patch -p1 < native/scripts/e2e/v5.0.12-e2e-backport.patch` (the D17 mechanisms, the helper
#                       guards, the cleanup flag and one compile-time-only split in SessionsRail.swift), then bundle.sh
#                       there with the same MUYA_E2E_* values. E2E_PLAIN must be built afterwards with
#                       MUYA_E2E_LEDGER=<file holding "5.0.12-e2e-recut <cdhash of the signed old muya-ptyd>"> (AC59).
#   E2E_KEEP            directory that receives each scenario's logs (default: a temp dir, printed)
#
# Where things live: <root> = ~/Library/Application Support/MuyaE2E. State root (HOME of every e2e process) <root>/home,
# sockets <root>/home/run, installed bundle <root>/install/Muya.app, the run's own trash <root>/trash, signed copies
# <root>/signed (test-hooks builds signed here only, never in target-release), daemon logs <root>/logs. Everything
# under <root> is removed at the end; only com.staunch.muya.e2e.* jobs and pids this run started are ever touched.
# Trash: NSFileManager trashes into the REAL ~/.Trash even with a redirected HOME (it ignores $HOME). This run never
# calls it: the update is replayed as the installer does it on one volume (the old bundle renamed into <root>/trash,
# the new one copied to the same path), so only bundles this run created are trashed, and the real Trash is not
# touched or emptied. The installer's download / minisign / Gatekeeper step is not part of this run (it needs a
# notarized bundle).
# Keychain: a throwaway file keychain at <root>/kc, created, unlocked and deleted here, never on the search list;
# `security list-keychains` is compared before and after. The real login keychain is never queried.
set -uo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
NATIVE=$(cd "$HERE/.." && pwd)
UIDN=$(id -u)
PH=$(perl -e 'print((getpwuid($<))[7])')
ROOT="$PH/Library/Application Support/MuyaE2E"
SR="$ROOT/home"; RUN="$SR/run"; INST="$ROOT/install"; APPP="$INST/Muya.app"; TRASH="$ROOT/trash"
KC="$ROOT/kc/e2e.keychain-db"; LOGS="$ROOT/logs"; SIGNED="$ROOT/signed"; TOOLS="$ROOT/tools"; IMP="$ROOT/imp"
L_MUYAD=com.staunch.muya.e2e.muyad; L_PTYD=com.staunch.muya.e2e.ptyd
SVC_SCROLL=com.staunch.muya.e2e.scrollback; SVC_VAULT=com.staunch.muya.e2e.vault
ID=${MUYA_SIGN_IDENTITY:-}
E2E_PLAIN=${E2E_PLAIN:-$NATIVE/target-release-e2e/bundle/release/Muya.app}
E2E_HOOKS=${E2E_HOOKS:-$NATIVE/target-release-e2e/bundle/release-hooks/Muya.app}
E2E_OLD=${E2E_OLD:-}
KEEP=${E2E_KEEP:-$(mktemp -d /tmp/muya-e2e-signed.XXXXXX)}
SCENARIOS=${*:-happy reregister-all crash-after-exec keychain impostor caller-class}
FAILS=0; SCEN=""
say() { printf '\n== [%s] %s\n' "$SCEN" "$*"; }
ok() { printf 'PASS %s\n' "$*"; }
bad() { printf 'FAIL %s\n' "$*"; FAILS=$((FAILS + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
die() { echo "e2e: $*" >&2; exit 2; }
# Every path below hangs off these two: an empty or relative one would point rm -rf at / or the working dir.
case "$PH" in /?*) [ -d "$PH" ] ;; *) false ;; esac || die "passwd home [$PH] is not an absolute directory"
case "$KEEP" in /?*) mkdir -p "$KEEP" ;; *) false ;; esac || die "log dir [$KEEP] is not an absolute path"

[[ "$ID" =~ ^[0-9A-Fa-f]{40}$ ]] || die "MUYA_SIGN_IDENTITY must be the sha-1 of the signing identity"
[ -e "$ROOT" ] && die "$ROOT exists: a previous run did not clean up (inspect it, then remove it)"
for l in $L_MUYAD $L_PTYD; do launchctl print "gui/$UIDN/$l" >/dev/null 2>&1 && die "$l is loaded before the run"; done

# ---- guards: only e2e labels, only pids whose image lies under <root> or that this run recorded ----------------------
e2e_label() { case "$1" in com.staunch.muya.e2e.*) ;; *) die "refusing to touch launchd label $1" ;; esac; }
lctl() { local verb=$1 label=$2; shift 2; e2e_label "$label"; launchctl "$verb" "$@" "gui/$UIDN/$label"; }
jobpid() { e2e_label "$1"; launchctl print "gui/$UIDN/$1" 2>/dev/null | awk '$1 == "pid" && $2 == "=" {print $3; exit}'; }
loaded() { e2e_label "$1"; launchctl print "gui/$UIDN/$1" >/dev/null 2>&1 && echo yes || echo no; }

# Installed before the first file exists: a die in signing must not leave Developer-ID-signed copies behind.
trap 'declare -F app_quit >/dev/null && app_quit 2>/dev/null; [ -n "$SCEN" ] && [ "$SCEN" != setup ] && [ -e "$SR" ] && declare -F end >/dev/null && end; rm -rf "$SIGNED" "$TOOLS"; rmdir "$ROOT" 2>/dev/null' EXIT
mkdir -p "$TOOLS"
cat > "$TOOLS/procs.py" <<'PY'
# procs.py <root> in|out: pids whose image is under <root> (in), or Muya images outside it (out: production)
import ctypes, sys
lib = ctypes.CDLL("/usr/lib/libproc.dylib")
n = lib.proc_listallpids(None, 0); arr = (ctypes.c_int * (n * 2))()
n = lib.proc_listallpids(arr, ctypes.sizeof(arr)); buf = ctypes.create_string_buffer(4096)
root, mode = sys.argv[1], sys.argv[2]
for pid in sorted(arr[:n]):
    if pid <= 0 or lib.proc_pidpath(pid, buf, 4096) <= 0: continue
    p = buf.value.decode(errors="replace")
    if mode == "in" and p.startswith(root + "/"): print(pid, p)
    # other agents' dev stacks (worktrees, temp dirs, a checkout's build outputs) come and go; production copies live elsewhere
    if p.startswith(("/private/", "/tmp/", "/var/")) or "/.claude/worktrees/" in p or "/native/app/build" in p or "/native/target" in p: continue
    if mode == "out" and not p.startswith(root + "/") and "/Contents/" in p and ("/Muya" in p or "/muya" in p): print(pid, p)
PY
cat > "$TOOLS/pidpath.py" <<'PY'
import ctypes, sys
lib = ctypes.CDLL("/usr/lib/libproc.dylib"); buf = ctypes.create_string_buffer(4096)
print(buf.value.decode() if lib.proc_pidpath(int(sys.argv[1]), buf, 4096) > 0 else "")
PY
cat > "$TOOLS/jget.py" <<'PY'
import json, sys
try: v = json.loads(sys.stdin.read() or "{}")
except Exception: v = {}
for k in sys.argv[1].split("."):
    v = v.get(k) if isinstance(v, dict) else None
print("null" if v is None else (str(v).lower() if isinstance(v, bool) else json.dumps(v) if isinstance(v, (dict, list)) else v))
PY
pidpath() { python3 -I "$TOOLS/pidpath.py" "$1" 2>/dev/null; }
# A pid is killed only as "pid|start time" recorded when this run learnt it: never pid 0/1, never a reused pid.
pstart() { ps -o lstart= -p "$1" 2>/dev/null | tr -s ' ' '_'; }
ident() { local t; [[ "$1" =~ ^[0-9]+$ ]] && [ "$1" -gt 1 ] && t=$(pstart "$1") && [ -n "$t" ] && printf '%s|%s\n' "$1" "$t"; }
safe_kill() { # <signal> <pid|start>...
  local sig=$1 r p; shift
  for r in "$@"; do p=${r%%|*}; [[ "$p" =~ ^[0-9]+$ ]] && [ "$p" -gt 1 ] && [ "$p" != $$ ] && [ -n "${r#*|}" ] && [ "$(pstart "$p")" = "${r#*|}" ] && kill "-$sig" "$p" 2>/dev/null; done
  return 0
}
session_ids() { local p; for p in "$@"; do grep -m1 "^$p|" "$W/sessions.pids" 2>/dev/null; done; }
jget() { python3 -I "$TOOLS/jget.py" "$1"; }
inroot() { python3 -I "$TOOLS/procs.py" "$ROOT" in; }
app_pids() { inroot | awk '$0 ~ /\/MacOS\/MuyaNative$/ {print $1}'; }

# ---- production snapshot (AC44 b, c) ---------------------------------------------------------------------------------
AS="$PH/Library/Application Support"
prod_snapshot() {
  for l in com.staunch.muya.muyad com.staunch.muya.ptyd; do echo "$l pid=$(launchctl print "gui/$UIDN/$l" 2>/dev/null | awk '$1 == "pid" && $2 == "=" {print $3; exit}')"; done
  python3 -I "$TOOLS/procs.py" "$ROOT" out
  # Hashes only: the real settings must not land in the run's logs or its diff output.
  echo "statusLine $(jq -c .statusLine "$PH/.claude/settings.json" 2>&1 | shasum -a 256 | cut -c1-16)"
  echo "mcp $(jq -c '.mcpServers["muya-mcp"]' "$PH/.claude.json" 2>&1 | shasum -a 256 | cut -c1-16)"
  shasum "$AS/com.staunch.muya/bin/muya-ssh-mcp" 2>&1
  find "$AS/com.staunch.muya/statusline" -type f -exec shasum {} + 2>&1 | sort
  for s in muyad.sock ptyd.sock; do echo "$s $(stat -f '%d %i' "$AS/Muya/$s" 2>&1)"; done
  echo "socket dir: $(ls -1A "$AS/Muya" | tr '\n' ' ')"
}
kc_lists() { security list-keychains -d user; security list-keychains; }
# Foundation's home APIs ignore HOME, so the e2e app could write e2e-named state into the real ~/Library (names only).
real_e2e_paths() {
  find "$PH/Library" -maxdepth 2 \( -name Containers -o -name "Group Containers" \) -prune -o \
    \( -iname '*muya.e2e*' -o -iname '*MuyaE2E*' \) ! -path "$ROOT" ! -path "$ROOT/*" -print 2>/dev/null | sed "s|^$PH|~|" | sort
}

# ---- signing (once per run) -----------------------------------------------------------------------------------------
plist_env() { /usr/libexec/PlistBuddy -c "Add :EnvironmentVariables:$2 string $3" "$1" >/dev/null; }
# variant <name> <unsigned bundle> [short version] [muyad|ptyd KEY=VAL]...
variant() {
  local name=$1 src=$2 ver=${3:-}; shift 3 2>/dev/null || shift $#
  [ -d "$src" ] || die "no bundle at $src"
  local home; home=$(/usr/libexec/PlistBuddy -c 'Print :EnvironmentVariables:HOME' "$src/Contents/Library/LaunchAgents/$L_PTYD.plist" 2>/dev/null)
  [ "$home" = "$SR" ] || die "$src was built for state root [$home], not [$SR] (set MUYA_E2E_HOME)"
  local d="$SIGNED/$name"; rm -rf "$d"; mkdir -p "$d"; ditto "$src" "$d/Muya.app"
  [ -n "$ver" ] && /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $ver" "$d/Muya.app/Contents/Info.plist"
  for kv in "$@"; do plist_env "$d/Muya.app/Contents/Library/LaunchAgents/com.staunch.muya.e2e.${kv%%:*}.plist" "$(echo "${kv#*:}" | cut -d= -f1)" "${kv#*=}"; done
  MUYA_SIGN_IDENTITY=$ID bash "$HERE/sign.sh" "$d/Muya.app" >"$d/sign.log" 2>&1 || { cat "$d/sign.log"; die "signing $name failed"; }
  codesign --verify --deep --strict "$d/Muya.app" || die "$name: seal broken"
}
sign_tool() { # <src.swift> <out> <identifier|-> : Developer ID unless "-" (ad-hoc)
  swiftc -O "$1" -o "$2" >/dev/null 2>&1 || die "swiftc $1 failed"
  if [ "$3" = adhoc ]; then codesign --force -s - --identifier "$4" "$2" >/dev/null 2>&1
  else codesign --force --options runtime --timestamp -s "$ID" --identifier "$3" "$2" >/dev/null 2>&1; fi || die "signing $2 failed"
}
say_t() { printf '   %s\n' "$*"; }
SCEN=setup
say "signing with identity ${ID:0:8}… (team from the signature below)"
sign_tool "$HERE/e2e/muyad_call.swift" "$TOOLS/call-app" com.staunch.muya.e2e
sign_tool "$HERE/e2e/muyad_call.swift" "$TOOLS/call-ctl" com.staunch.muya.e2e.muyactl
sign_tool "$HERE/e2e/impostor.swift" "$TOOLS/imp-adhoc" adhoc com.staunch.muya.e2e.ptyd
sign_tool "$HERE/e2e/impostor.swift" "$TOOLS/imp-ctl" com.staunch.muya.e2e.muyactl
codesign -dvv "$TOOLS/call-app" 2>&1 | grep -E "^(Identifier|TeamIdentifier)=" | sed 's/^/   /'
CALL="$TOOLS/call-app"
need() { for s in $SCENARIOS; do case " $* " in *" $s "*) return 0 ;; esac; done; return 1; }
need happy caller-class keychain impostor && { variant plain-old "$E2E_PLAIN" 5.0.11; variant plain-new "$E2E_PLAIN" ""; }
need reregister-all crash-after-exec keychain && variant hooks-new "$E2E_HOOKS" ""
need reregister-all && variant hooks-old "$E2E_HOOKS" 5.0.11
need crash-after-exec && variant hooks-crash "$E2E_HOOKS" 5.0.11 "ptyd:MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC=1"
need keychain && variant hooks-nokey "$E2E_HOOKS" "" "muyad:MUYA_TEST_NO_SCROLLBACK_KEY=1"
if need from-1.3; then [ -n "$E2E_OLD" ] || die "from-1.3 needs E2E_OLD (the v5.0.12 e2e re-cut)"; variant old-1.3 "$E2E_OLD" ""; variant plain-new "$E2E_PLAIN" ""; fi

# ---- one scenario's lifecycle ---------------------------------------------------------------------------------------
W=""
begin() { # <scenario> <signed variant to install>
  SCEN=$1; W="$KEEP/$1.$(date +%s)"; mkdir -p "$W"
  say "start ($2)"
  [ -e "$SR" ] && die "state root exists before $1"
  for l in $L_MUYAD $L_PTYD; do [ "$(loaded "$l")" = no ] || die "$l loaded before $1"; done
  prod_snapshot > "$W/prod.before"; kc_lists > "$W/kc.before"
  mkdir -p "$INST" "$TRASH" "$LOGS" "$IMP" "$(dirname "$KC")"; mkdir -m 700 -p "$SR" "$RUN"
  security create-keychain -p "$(openssl rand -hex 24)" "$KC" && security set-keychain-settings "$KC" || bad "throwaway keychain not created"
  check "throwaway keychain not on the search list" "$(kc_lists | cksum)" "$(cksum < "$W/kc.before")"
  ditto "$SIGNED/$2/Muya.app" "$APPP"; UPD=0
}
# app_open [extra open args...]: the app as Finder would start it, with the state root as HOME.
app_open() {
  local before; before=$(app_pids | tr '\n' ' ')
  open -n --env "HOME=$SR" --env MUYA_SWITCHOVER_PASS_ENV=1 "$APPP" "$@" || bad "open failed"
  for _ in $(seq 60); do APP_PID=$(app_pids | grep -vxF -f <(printf '%s\n' $before 0) | head -1); [ -n "$APP_PID" ] && break; sleep 0.5; done
  [ -n "${APP_PID:-}" ] || bad "the app did not start"
}
app_quit() { local p; for p in $(app_pids); do kill "$p" 2>/dev/null; done; for _ in $(seq 40); do [ -z "$(app_pids)" ] && return; sleep 0.25; done; for p in $(app_pids); do kill -9 "$p" 2>/dev/null; done; }
wait_jobs() { local i; for i in $(seq "${1:-120}"); do [ -n "$(jobpid $L_MUYAD)" ] && [ -n "$(jobpid $L_PTYD)" ] && [ -S "$RUN/muyad.sock" ] && rpc upgrade.status | grep -q '"ok":true' && return 0; sleep 0.5; done; return 1; }
rpc() { "${RPC_CALL:-$CALL}" "$RUN/muyad.sock" "$@" 2>&1; }
ustat() { rpc upgrade.status | python3 -I -c 'import json,sys; print(json.dumps(json.loads(sys.stdin.readline()).get("result") or {}))' 2>/dev/null; }
spawn() { local p; p=$(rpc spawn '{"argv":["/bin/sh","-c","while :; do sleep 2; done"],"cwd":"/"}' | jget pid); ident "$p" >> "$W/sessions.pids"; echo "$p"; }
ppid_of() { ps -o ppid= -p "$1" 2>/dev/null | tr -d ' '; }
alive_under() { local p n=0; for p in $1; do [ "$(ppid_of "$p")" = "$2" ] && n=$((n + 1)); done; echo $n; }   # <pids> <ptyd pid>
swap_in() { # <signed variant>: the installer's same-volume swap
  UPD=$((UPD + 1)); mv "$APPP" "$TRASH/Muya.app.$UPD"; ditto "$SIGNED/$1/Muya.app" "$APPP"; }
wait_new_muyad() { local i m; for i in $(seq "${2:-180}"); do m=$(jobpid $L_MUYAD); [ -n "$m" ] && [ "$m" != "$1" ] && [ "$(pidpath "$m")" = "$APPP/Contents/MacOS/muyad" ] && rpc upgrade.status | grep -q '"ok":true' && return 0; sleep 0.5; done; return 1; }
dlog() { cat "$LOGS/$1.log" 2>/dev/null; }

end() {
  say "cleanup"
  local f0=$FAILS
  app_quit
  local u=""; for b in "$APPP" "$TRASH"/Muya.app.*; do [ -x "$b/Contents/MacOS/MuyaNative" ] && { u=$(HOME="$SR" "$b/Contents/MacOS/MuyaNative" --e2e-unregister-agents 2>&1); break; }; done
  say_t "unregister: $(echo "$u" | tr '\n' ';')"
  # Session processes are children of the e2e ptyd (their image is /bin/sh or a shell, not under <root>).
  local kids="" pt k; pt=$(jobpid $L_PTYD); [ -n "$pt" ] && kids=$(for k in $(pgrep -P "$pt"); do ident "$k"; done)
  for l in $L_MUYAD $L_PTYD; do [ "$(loaded "$l")" = yes ] && lctl bootout "$l" 2>/dev/null; done
  local p left; for _ in $(seq 40); do left=$(inroot | awk '{print $1}'); [ -z "$left" ] && break; sleep 0.25; done
  # Only pids this run recorded (spawned leaders, ptyd's children, the listener) or whose image is under <root>.
  safe_kill 9 $(for p in $left; do ident "$p"; done) ${IMP_ID:-} $kids $(cat "$W/sessions.pids" 2>/dev/null); IMP_PID=""; IMP_ID=""
  cp "$LOGS"/*.log "$W/" 2>/dev/null
  if [ -e "$KC" ]; then
    local f s; for s in $SVC_SCROLL $SVC_VAULT; do security delete-generic-password -s "$s" "$KC" >/dev/null 2>&1; done
    f=$(for s in $SVC_SCROLL $SVC_VAULT; do security find-generic-password -s "$s" "$KC" >/dev/null 2>&1 && echo "$s"; done)
    check "no e2e item left in the throwaway keychain" "$f" ""
    security delete-keychain "$KC" || bad "delete-keychain"
  fi
  local LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
  for b in "$APPP" "$TRASH"/Muya.app.*; do [ -d "$b" ] && "$LSREG" -u "$b" >/dev/null 2>&1; done
  rm -rf "$SR" "$INST" "$TRASH" "$IMP" "$(dirname "$KC")" "$LOGS"
  # The app writes its legacy-migration flag to the real prefs dir; remove the exact e2e domain only.
  defaults delete com.staunch.muya.e2e >/dev/null 2>&1
  rm -f "$PH/Library/Preferences/com.staunch.muya.e2e.plist"
  check "e2e preferences domain removed" "$([ -e "$PH/Library/Preferences/com.staunch.muya.e2e.plist" ] && echo left || echo none)" "none"
  check "isolation: no e2e-named path left in the real ~/Library" "$(real_e2e_paths | tr '\n' ' ')" ""
  check "e2e cleaned up: jobs, processes, state root, keychain" \
    "$(loaded $L_MUYAD):$(loaded $L_PTYD):$(inroot | wc -l | tr -d ' '):$([ -e "$SR" ] && echo root || echo none):$([ -e "$KC" ] && echo kc || echo none)" "no:no:0:none:none"
  check "keychain search list identical before and after" "$(kc_lists | cksum)" "$(cksum < "$W/kc.before")"
  prod_snapshot > "$W/prod.after"
  if diff "$W/prod.before" "$W/prod.after" > "$W/prod.diff"; then ok "production untouched ($(head -2 "$W/prod.before" | tr '\n' ' '))"; else bad "production changed:"; sed 's/^/   /' "$W/prod.diff"; fi
  [ $FAILS = "$f0" ] && ok "e2e cleaned up"
  say_t "logs: $W"
}

# ---- AC44 (a) and (e) on every signed variant -------------------------------------------------------------------------
isolation_static() {
  local v b prodids hits list_b list_a rc bad78=""
  for v in "$SIGNED"/*/Muya.app; do
    hits=$({ for b in "$v"/Contents/MacOS/* "$v"/Contents/Helpers/*/Contents/MacOS/*; do strings -a "$b"; done; cat "$v"/Contents/Library/LaunchAgents/*.plist; } \
      | grep -oE "com\.staunch\.muya\.(muyad|ptyd|scrollback|vault|scheduler|mcp|muyactl)([^A-Za-z0-9_-]|$)" | sort -u | tr '\n' ' ')
    check "(a) $(basename "$(dirname "$v")"): no production id in any binary or LaunchAgent" "$hits" ""
  done
  list_b=$(ls -1A "$AS/Muya"; stat -f '%d %i' "$AS/Muya/muyad.sock" "$AS/Muya/ptyd.sock")
  for v in "$SIGNED"/*/Muya.app; do
    for b in "$v"/Contents/MacOS/* "$v"/Contents/Helpers/*/Contents/MacOS/*; do
      # perl's list form: the path has a space, and a one-word exec would go through a shell.
      ( cd /tmp && HOME="$PH" perl -e 'alarm 10; exec { $ARGV[0] } @ARGV or exit 127' "$b" >/dev/null 2>>"$W/guard.err" ); rc=$?
      [ $rc = 78 ] || bad78="$bad78 $(basename "$(dirname "$v")")/$(basename "$b")=$rc"
    done
  done
  list_a=$(ls -1A "$AS/Muya"; stat -f '%d %i' "$AS/Muya/muyad.sock" "$AS/Muya/ptyd.sock")
  check "(e) every e2e daemon and helper exits 78 with the real HOME" "$bad78" ""
  check "(e) ...and the production socket directory is unchanged" "$list_a" "$list_b"
  [ -z "$bad78" ] && [ "$list_a" = "$list_b" ] && ok "e2e refuses the real home"
}

# ---- scenarios --------------------------------------------------------------------------------------------------------
sc_happy() {
  begin happy plain-old
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2
  local s1 s2 ptyd0 muyad0 lp0
  s1=$(spawn); s2=$(spawn); ptyd0=$(jobpid $L_PTYD); muyad0=$(jobpid $L_MUYAD)
  lp0=$(launchctl print "gui/$UIDN/$L_PTYD" | grep -E '^\s+(pid|state|program|bundle id) ' | tr -s ' \t' ' ')
  say_t "before: sessions [$s1 $s2] ptyd=$ptyd0 muyad=$muyad0 ptyd image=$(pidpath "$ptyd0" | sed "s|$PH|~|")"
  check "setup: two sessions under the e2e ptyd" "$(alive_under "$s1 $s2" "$ptyd0")" "2"
  local key0; key0=$(rpc restore.status | jget result.output)
  app_quit; swap_in plain-new
  say_t "after the swap the old ptyd runs $(pidpath "$ptyd0" | sed "s|$PH|~|")"
  app_open --args --switched-from=update
  wait_new_muyad "$muyad0" || bad "no new muyad from the new bundle: $(ustat | cut -c1-300)"
  local i; for i in $(seq 120); do [ "$(pidpath "$ptyd0")" = "$APPP/Contents/MacOS/muya-ptyd" ] && break; sleep 0.5; done
  sleep 2
  local st; st=$(ustat); say_t "upgrade.status: $(echo "$st" | cut -c1-400)"
  check "the e2e ptyd runs the new image under the same pid" "$(jobpid $L_PTYD):$(pidpath "$ptyd0")" "$ptyd0:$APPP/Contents/MacOS/muya-ptyd"
  check "sessions kept: session-leader pids equal and still children of ptyd" "$(alive_under "$s1 $s2" "$ptyd0")" "2"
  [ "$(alive_under "$s1 $s2" "$ptyd0")" = 2 ] && ok "sessions kept"
  local lp1; lp1=$(launchctl print "gui/$UIDN/$L_PTYD" | grep -E '^\s+(pid|state|program|bundle id) ' | tr -s ' \t' ' ')
  say_t "launchctl ptyd before: [$lp0] after: [$lp1]"
  check "ptyd job still loaded with the same pid" "$(loaded $L_PTYD):$(jobpid $L_PTYD)" "yes:$ptyd0"
  [ "$(jobpid $L_PTYD)" = "$ptyd0" ] && ok "ptyd job untouched"
  check "no deferral after the update" "$(echo "$st" | jget ptyd_deferred)" "false"
  check "handoff recorded by the new muyad" "$(dlog muyad | grep -c 'handoff done')" "1"
  check "scrollback key held before and after the update (no prompt)" "$key0:$(rpc restore.status | jget result.output)" "restored:restored"
  isolation_static
  check "isolation: while running, the real ~/Library holds only the known e2e prefs file" \
    "$(real_e2e_paths | grep -vxF '~/Library/Preferences/com.staunch.muya.e2e.plist' | tr '\n' ' ')" ""
  end
}

sc_reregister_all() {
  begin reregister-all hooks-old
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2
  local s1 ptyd0; s1=$(spawn); ptyd0=$(jobpid $L_PTYD)
  app_quit; swap_in hooks-new
  say_t "pre-fix behaviour: every e2e agent unregistered and registered from the new bundle"
  say_t "$(HOME="$SR" "$APPP/Contents/MacOS/MuyaNative" --e2e-reregister-all 2>&1 | tr '\n' ';')"
  local p=""; for _ in $(seq 60); do p=$(jobpid $L_PTYD); [ -n "$p" ] && [ "$p" != "$ptyd0" ] && break; sleep 0.5; done
  say_t "ptyd pid $ptyd0 -> ${p:-none}; session $s1 $(r=$(session_ids "$s1"); [ -n "$r" ] && [ "$(pstart "$s1")" = "${r#*|}" ] && echo alive || echo gone)"
  if [ -n "$p" ] && [ "$p" != "$ptyd0" ]; then ok "control: reregister-all replaces ptyd"; else bad "control: reregister-all replaces ptyd (pid $ptyd0 -> ${p:-none})"; fi
  end
}

impostor_at_ptyd() { # <tool> <unlink yes|no>: real e2e ptyd stopped, the listener in its place
  app_quit
  # muyad exits when its ptyd link ends; launchd starts it again and, with no ptyd, it serves without one after 2 s.
  # The listener goes in after that; a muyad that meets it at start is covered by impostor_start_checks.
  local m0; m0=$(jobpid $L_MUYAD)
  lctl bootout $L_PTYD 2>/dev/null; for _ in $(seq 40); do [ "$(loaded $L_PTYD)" = no ] && break; sleep 0.25; done
  rm -f "$RUN/ptyd.sock"
  for _ in $(seq 60); do [ -n "$(jobpid $L_MUYAD)" ] && [ "$(jobpid $L_MUYAD)" != "$m0" ] && dlog muyad | grep -q "serving without it" && rpc upgrade.status | grep -q '"ok":true' && break; sleep 0.5; done
  say_t "muyad $m0 -> $(jobpid $L_MUYAD) serving without ptyd: $(ustat | jget ptyd_linked | sed 's/^false$/unlinked/')"
  cp "$TOOLS/$1" "$IMP/muya-ptyd"; : > "$W/impostor.log"
  nohup "$IMP/muya-ptyd" "$RUN/ptyd.sock" "$W/impostor.log" >/dev/null 2>&1 &
  IMP_PID=$!; IMP_ID=$(ident "$IMP_PID")
  for _ in $(seq 40); do grep -q listening "$W/impostor.log" && break; sleep 0.25; done
  [ "$2" = yes ] && rm -f "$IMP/muya-ptyd"
  say_t "listener pid $IMP_PID ($(codesign -dvv "$TOOLS/$1" 2>&1 | grep -E '^(Identifier|TeamIdentifier|Signature)=' | tr '\n' ' ')) file $([ -e "$IMP/muya-ptyd" ] && echo present || echo unlinked)"
  # The running muyad links on demand: a spawn asks for ptyd.
  IMP_MUYAD=$(jobpid $L_MUYAD)
  for _ in $(seq 30); do say_t "spawn while the listener holds the socket: $(rpc spawn '{"argv":["/bin/sh"],"cwd":"/"}' | cut -c1-120)"; [ "$(ustat | jget ptyd_unverified)" = true ] && break; sleep 1; done
}
impostor_checks() { # <label>
  local st; st=$(ustat); say_t "upgrade.status: $(echo "$st" | cut -c1-300)"
  say_t "listener log: $(tr '\n' ' ' < "$W/impostor.log")"; say_t "muyad: $(dlog muyad | grep 'not linking to ptyd' | tail -1 | cut -c1-240)"
  local frames; frames=$(grep -c '^frame' "$W/impostor.log")
  if [ "$(echo "$st" | jget ptyd_unverified)" = true ] && [ "$(echo "$st" | jget ptyd_linked)" != true ] && grep -q '^accept' "$W/impostor.log" && [ "$frames" = 0 ] && [ "$(jobpid $L_MUYAD)" = "$IMP_MUYAD" ]; then ok "$1"
  else bad "$1 (unverified=$(echo "$st" | jget ptyd_unverified) linked=$(echo "$st" | jget ptyd_linked) frames=$frames muyad $IMP_MUYAD -> $(jobpid $L_MUYAD))"; fi
}

sc_crash_after_exec() {
  begin crash-after-exec hooks-crash
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2
  local s1 s2 ptyd0 muyad0; s1=$(spawn); s2=$(spawn); ptyd0=$(jobpid $L_PTYD); muyad0=$(jobpid $L_MUYAD)
  app_quit; swap_in hooks-new
  app_open --args --switched-from=update
  wait_new_muyad "$muyad0" || bad "no new muyad from the new bundle"
  local p=""; for _ in $(seq 120); do p=$(jobpid $L_PTYD); [ -n "$p" ] && [ "$p" != "$ptyd0" ] && break; sleep 0.5; done
  say_t "ptyd $ptyd0 -> ${p:-none} (launchd restarted the job after the crash: $(dlog ptyd | grep -c MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC) crash line)"
  check "launchd restarted the crashed ptyd" "$([ -n "$p" ] && [ "$p" != "$ptyd0" ] && echo yes)" "yes"
  local rs; for _ in $(seq 60); do rs=$(rpc restore.status); [ "$(echo "$rs" | jget result.done)" -ge 2 ] 2>/dev/null && break; [ "$(echo "$rs" | jget result.offered)" = true ] && [ "$(echo "$rs" | jget result.running)" != true ] && rpc restore.begin >/dev/null; sleep 0.5; done
  say_t "restore.status: $(echo "$rs" | cut -c1-300)"
  local first_spawns; first_spawns=$(echo "$rs" | jget result.spawn_attempts)
  local m i
  for i in 1 2; do
    m=$(jobpid $L_MUYAD); lctl kickstart $L_MUYAD -k
    for _ in $(seq 60); do [ -n "$(jobpid $L_MUYAD)" ] && [ "$(jobpid $L_MUYAD)" != "$m" ] && rpc upgrade.status | grep -q '"ok":true' && break; sleep 0.5; done
    sleep 4
  done
  rs=$(rpc restore.status); local st; st=$(ustat)
  say_t "after two muyad restarts: upgrade.status $(echo "$st" | cut -c1-300)"
  say_t "restore.status $(echo "$rs" | cut -c1-300)"
  local att; att=$(find "$SR" -name handoff-attempts.json -exec cat {} + 2>/dev/null)
  say_t "latch: $(echo "$att" | tr -d '\n ' | cut -c1-400)"
  local nh; nh=$(echo "$att" | python3 -I -c 'import json,sys; d=json.loads(sys.stdin.read() or "{}"); print(sum(1 for r in d.get("attempts",[]) if r.get("kind")=="handoff"))' 2>/dev/null)
  check "exactly one handoff attempt for the image pair (latch, and Handoff sent once)" "${nh:-?}:$(dlog muyad | grep -c 'sending Handoff')" "1:1"
  # spawn_attempts counts this muyad's restore spawns: 2 in the muyad that restored, 0 in the two started after it.
  check "sessions restored once (done, spawns by the first muyad, spawns after two restarts)" "$(echo "$rs" | jget result.done):$first_spawns:$(echo "$rs" | jget result.spawn_attempts)" "2:2:0"
  say_t "upgrade.status handoff_failed=$(echo "$st" | jget handoff_failed) ptyd_deferred=$(echo "$st" | jget ptyd_deferred) ptyd_deferred_reason=$(echo "$st" | jget ptyd_deferred_reason); restore.status cause=$(echo "$rs" | jget result.cause)"
  check "restore.status cause after the failed handoff" "$(echo "$rs" | jget result.cause)" "handoff_failed"
  # launchd restarted the job from the bundle path (the new image), so nothing is deferred; the latch still reports it.
  if [ "$(echo "$st" | jget handoff_failed)" = true ] && [ "${nh:-}" = 1 ]; then ok "no handoff loop under launchd"
  else bad "no handoff loop under launchd (upgrade.status handoff_failed=$(echo "$st" | jget handoff_failed), handoff records ${nh:-?})"; fi
  impostor_at_ptyd imp-ctl no
  impostor_checks "wrong identifier refused"
  end
}

sc_keychain() {
  begin keychain plain-old; local k0=$FAILS
  app_open; wait_jobs || bad "e2e jobs did not come up"
  local out=""; for _ in $(seq 60); do out=$(rpc restore.status | jget result.output); [ "$out" = restored ] && break; sleep 0.5; done
  check "muyad holds a scrollback key (output restored)" "$out" "restored"
  local a0; a0=$(security find-generic-password -s $SVC_SCROLL -a scrollback-key "$KC" 2>&1 | grep -E '"cdat"|"svce"|keychain:' | sed "s|$PH|~|" | tr -s ' ' | tr '\n' ' ')
  check "the key item was created in the throwaway keychain by its explicit path" "$(security find-generic-password -s $SVC_SCROLL -a scrollback-key "$KC" >/dev/null 2>&1 && echo found)" "found"
  say_t "item: $a0"
  local s1; s1=$(spawn); sleep 1
  local m0 t0; m0=$(jobpid $L_MUYAD); t0=$SECONDS; lctl kickstart $L_MUYAD -k
  out=""; for _ in $(seq 60); do [ "$(jobpid $L_MUYAD)" != "$m0" ] && out=$(rpc restore.status | jget result.output) && [ "$out" = restored ] && break; sleep 0.5; done
  local took=$((SECONDS - t0))
  check "read back after a muyad restart within 30 s, no prompt (took ${took}s)" "$out:$([ $took -le 30 ] && echo intime)" "restored:intime"
  local a1; a1=$(security find-generic-password -s $SVC_SCROLL -a scrollback-key "$KC" 2>&1 | grep -E '"cdat"|"svce"|keychain:' | sed "s|$PH|~|" | tr -s ' ' | tr '\n' ' ')
  check "...the same item (not a new key)" "$a1" "$a0"
  check "no vault item was written" "$(security find-generic-password -s $SVC_VAULT "$KC" >/dev/null 2>&1 && echo found)" ""
  security delete-generic-password -s $SVC_SCROLL -a scrollback-key "$KC" >/dev/null 2>&1
  check "key item deleted at the end" "$(security find-generic-password -s $SVC_SCROLL "$KC" >/dev/null 2>&1 && echo found)" ""
  [ $FAILS = "$k0" ] && ok "scrollback key lifecycle"
  end
  begin keychain-unavailable hooks-nokey
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2
  local s2 s3 ptyd0; s2=$(spawn); s3=$(spawn); ptyd0=$(jobpid $L_PTYD)
  check "key unavailable with MUYA_TEST_NO_SCROLLBACK_KEY" "$(rpc restore.status | jget result.output)" "unavailable"
  lctl kill $L_PTYD SIGKILL
  local p; for _ in $(seq 60); do p=$(jobpid $L_PTYD); [ -n "$p" ] && [ "$p" != "$ptyd0" ] && break; sleep 0.5; done
  local rs; for _ in $(seq 60); do rs=$(rpc restore.status); [ "$(echo "$rs" | jget result.done)" -ge 2 ] 2>/dev/null && break; [ "$(echo "$rs" | jget result.offered)" = true ] && [ "$(echo "$rs" | jget result.running)" != true ] && rpc restore.begin >/dev/null; sleep 0.5; done
  say_t "restore.status: $(echo "$rs" | cut -c1-300)"
  check "sessions still restored without a key" "$(echo "$rs" | jget result.done):$(echo "$rs" | jget result.output)" "2:unavailable"
  end
}

sc_impostor() {
  begin impostor plain-old
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2
  impostor_at_ptyd imp-adhoc yes
  impostor_checks "unlinked impostor refused"
  impostor_start_checks
  end
}

jobruns() { e2e_label "$1"; launchctl print "gui/$UIDN/$1" 2>/dev/null | awk '$1 == "runs" && $2 == "=" {print $3; exit}'; }
impostor_start_checks() { # O4: a muyad started while the listener holds the socket stays up, refuses it, reports it
  local m0 r0 a0 m1 r1 a1 st stable=yes
  m0=$(jobpid $L_MUYAD); r0=$(jobruns $L_MUYAD); a0=$(grep -c '^accept' "$W/impostor.log")
  lctl kickstart $L_MUYAD -k
  for _ in $(seq 60); do m1=$(jobpid $L_MUYAD); [ -n "$m1" ] && [ "$m1" != "$m0" ] && break; sleep 0.25; done
  for _ in $(seq 40); do [ -S "$RUN/muyad.sock" ] && rpc upgrade.status | grep -q '"ok":true' && break; sleep 0.25; done
  for _ in $(seq 12); do [ "$(jobpid $L_MUYAD)" = "$m1" ] || stable=no; sleep 1; done
  st=$(ustat); r1=$(jobruns $L_MUYAD); a1=$(grep -c '^accept' "$W/impostor.log")
  say_t "muyad $m0 -> $m1 started against the listener; launchd runs $r0 -> $r1; listener accepts $a0 -> $a1; log: $(dlog muyad | grep 'serving unlinked' | tail -1 | cut -c1-200)"
  say_t "upgrade.status: $(echo "$st" | cut -c1-300)"
  check "muyad started against the impostor keeps its pid for 12 s (one launchd run: the kickstart)" "$stable:$(jobpid $L_MUYAD):$((r1 - r0))" "yes:$m1:1"
  check "...reports ptyd_unverified, not linked" "$(echo "$st" | jget ptyd_unverified):$(echo "$st" | jget ptyd_linked)" "true:false"
  check "...the listener received no frame" "$(grep -c '^frame' "$W/impostor.log")" "0"
  check "...link retries are backed off (accepts in 12 s <= 12)" "$([ $((a1 - a0)) -ge 1 ] && [ $((a1 - a0)) -le 12 ] && echo bounded)" "bounded"
}

sc_caller_class() {
  begin caller-class plain-old
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2; spawn >/dev/null
  local m; for m in sessions.registry restore.status; do
    check "app identity answered on $m" "$(rpc "$m" | jget ok)" "true"
    local r; r=$(RPC_CALL="$TOOLS/call-ctl" rpc "$m"); say_t "e2e muyactl as App on $m: $(echo "$r" | cut -c1-160)"
    case "$r" in *'"ok":false'*app-only*) ok "e2e muyactl claiming role App refused on $m" ;; *) bad "e2e muyactl claiming role App refused on $m" ;; esac
  done
  end
}

sc_from13() {
  begin from-1.3 old-1.3
  app_open; wait_jobs || bad "e2e jobs did not come up"
  sleep 2
  local s1 s2 ptyd0 muyad0; s1=$(spawn); s2=$(spawn); ptyd0=$(jobpid $L_PTYD); muyad0=$(jobpid $L_MUYAD)
  check "setup: two sessions under the 1.3 ptyd" "$(alive_under "$s1 $s2" "$ptyd0")" "2"
  app_quit; swap_in plain-new
  app_open --args --switched-from=update
  wait_new_muyad "$muyad0" || bad "no new muyad from the new bundle"
  sleep 4
  local st; st=$(ustat); say_t "upgrade.status: $(echo "$st" | cut -c1-400)"
  check "signed from-1.3 keeps sessions (pids equal, ptyd_deferred)" "$(alive_under "$s1 $s2" "$ptyd0"):$(jobpid $L_PTYD):$(echo "$st" | jget ptyd_deferred)" "2:$ptyd0:true"
  [ "$(alive_under "$s1 $s2" "$ptyd0"):$(echo "$st" | jget ptyd_deferred)" = 2:true ] && ok "signed from-1.3 keeps sessions"
  # AC59: the run's own trashed bundle deleted, then muyad restarted.
  local tb="$TRASH/Muya.app.1"
  [ -x "$tb/Contents/MacOS/muya-ptyd" ] && [ "$(pidpath "$ptyd0")" = "$tb/Contents/MacOS/muya-ptyd" ] || bad "the deferred ptyd does not run from the run's trashed copy"
  rm -rf "$tb"; say_t "deleted $(echo "$tb" | sed "s|$PH|~|"); ptyd image now [$(pidpath "$ptyd0")]"
  local m0; m0=$(jobpid $L_MUYAD); lctl kickstart $L_MUYAD -k
  for _ in $(seq 60); do [ -n "$(jobpid $L_MUYAD)" ] && [ "$(jobpid $L_MUYAD)" != "$m0" ] && rpc upgrade.status | grep -q '"ok":true' && break; sleep 0.5; done
  sleep 3; st=$(ustat); say_t "after the restart: $(echo "$st" | cut -c1-400)"
  if [ "$(echo "$st" | jget ptyd_linked)" = true ] && [ "$(echo "$st" | jget ptyd_unverified)" = false ] && [ "$(alive_under "$s1 $s2" "$ptyd0")" = 2 ]; then ok "deferred ptyd survives an emptied Trash"; else bad "deferred ptyd survives an emptied Trash"; fi
  safe_kill TERM $(session_ids "$s1" "$s2")   # the run's own session processes: the last session ends, the idle exchange may start
  local p="" t0=$SECONDS; for _ in $(seq 120); do p=$(jobpid $L_PTYD); [ -n "$p" ] && [ "$p" != "$ptyd0" ] && [ "$(pidpath "$p")" = "$APPP/Contents/MacOS/muya-ptyd" ] && break; sleep 0.5; done
  if [ -n "$p" ] && [ "$p" != "$ptyd0" ]; then ok "idle replacement (ptyd $ptyd0 -> $p in $((SECONDS - t0))s)"; else bad "idle replacement: $(ustat | cut -c1-300)"; fi
  end
}

for s in $SCENARIOS; do
  case "$s" in
    happy) sc_happy ;; reregister-all) sc_reregister_all ;; crash-after-exec) sc_crash_after_exec ;; keychain) sc_keychain ;;
    impostor) sc_impostor ;; caller-class) sc_caller_class ;; from-1.3) sc_from13 ;;
    *) bad "unknown scenario $s" ;;
  esac
done
SCEN=""
echo; echo "RESULT: $([ $FAILS = 0 ] && echo PASS || echo "FAIL ($FAILS)")   logs: $KEEP"
exit $([ $FAILS = 0 ] && echo 0 || echo 1)
