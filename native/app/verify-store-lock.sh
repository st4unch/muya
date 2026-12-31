#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-store-stays-open.md AC2 + AC4: the locked Password Store at the bottom of the Control page, and the Touch ID unlock with a
# real Secure Enclave key. The key asks nobody here (MUYA_TEST_ENCLAVE_NO_GATE, test builds only): the prompt itself needs a finger.
# Own stack, throwaway HOME, no Keychain. Needs an unlocked screen: the enclave makes no key behind the lock screen.
set -uo pipefail
cd "$(dirname "$0")"
export TMPDIR=$(mktemp -d /tmp/muya-sl.XXXXXX) MUYA_TEST_ENCLAVE_NO_GATE=1
SHOTS=${SHOTS:-$PWD/screenshots/store-lock}; mkdir -p "$SHOTS"
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$TMPDIR"' EXIT
trap 'exit 130' INT TERM
FAILS=0
expect() { if [[ "$2" == *"$3"* ]]; then echo "PASS $1"; else echo "FAIL $1: got '$2', wanted '$3'"; FAILS=$((FAILS + 1)); fi; }
nexpect() { if [[ "$2" != *"$3"* ]]; then echo "PASS $1"; else echo "FAIL $1: found '$3'"; FAILS=$((FAILS + 1)); fi; }
# Binaries of its own: another script may leave a muyad with test-hooks in the shared folder, and that one has a stand-in for the enclave.
[[ "$(ioreg -n Root -d 1 -w 0)" == *'"IOConsoleLocked" = No'* ]] || { echo "FAIL the screen is locked: the enclave makes no key now"; exit 1; }
(cd .. && eval "$(bash scripts/ghostty-env.sh)" && cargo build --locked -q -p muya-ptyd -p muyad) || { echo "FAIL build"; exit 1; }
export MUYA_BIN_DIR=$TMPDIR/bin; mkdir -p "$MUYA_BIN_DIR"; cp ../target/debug/muyad ../target/debug/muya-ptyd "$MUYA_BIN_DIR/"
[ "$(strings -a "$MUYA_BIN_DIR/muyad" | grep -c MUYA_TEST_VAULT)" = 0 ] || { echo "FAIL this muyad has test-hooks"; exit 1; }
./run-dev.sh start >/dev/null || { echo "FAIL stack"; exit 1; }
. "$TMPDIR/muya-native-dev.state"
FILE=$DEV/home/.claude/muya-vault-touchid.json
dbg() { printf '%s\n' "$1" | nc -U -w 6 "$DEV/app-debug.sock"; }
rpc() { python3 -I - "$DEV/muyad.sock" "$1" "${2:-"{}"}" <<'PY'
import json, socket, struct, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(60); s.connect(sys.argv[1]); r = s.makefile("rb")
def send(v):
    f = b"\x01" + json.dumps(v).encode(); s.sendall(struct.pack(">I", len(f)) + f)
send({"type": "hello", "major": 1, "minor": 5, "role": "app", "build": "verify"})
send({"type": "rpc", "req": 1, "method": sys.argv[2], "params": sys.argv[3]})
while True:
    f = r.read(struct.unpack(">I", r.read(4))[0])
    v = json.loads(f[1:]) if f[0] == 1 else {}
    if v.get("type") == "rpc_reply":
        print(("ok " if v["ok"] else "refused ") + v["result"]); break
PY
}
until_has() { for _ in $(seq 60); do [[ "$($1)" == *"$2"* ]] && return 0; sleep 0.25; done; return 1; }
strip() { dbg "bg-store-strip"; }
state() { rpc vault.status; }
both() { for t in dark light; do dbg "appearance $t" >/dev/null; sleep 1; dbg "snap $SHOTS/$1-$t.png" >/dev/null; done; echo "shot $1"; }
for _ in $(seq 40); do [[ "$(dbg "rail Control")" == ok* ]] && break; sleep 0.5; done
dbg "window 1120 700" >/dev/null

echo "--- the strip"
expect "no store yet: no notice" "$(strip)" '"locked":false'
rpc vault.init '{"master":"first horse"}' >/dev/null
expect "an open store: no notice" "$(strip)" '"locked":false'
rpc vault.lock >/dev/null; until_has strip '"locked":true'
S=$(strip); expect "locked elsewhere: the strip says so" "$S" '"locked":true'
expect "with its button" "$S" '"button":true'; expect "inside the strip" "$S" '"inside":true'; expect "and it is drawn" "$S" '"shown":true'
both locked
dbg "window 760 480" >/dev/null; sleep 0.6; expect "also in the smallest window" "$(strip)" '"inside":true'; both locked-small; dbg "window 1120 700" >/dev/null
expect "Unlock is pressed" "$(dbg "bg-store-strip press")" ok
until_has "dbg bg-store-wait" '"unlockSheet":true'; expect "the sheet opens" "$(dbg bg-store-wait)" '"unlockSheet":true'
both sheet
dbg "bg-store-type first horse" >/dev/null; until_has state '"unlocked":true'
expect "the store is open" "$(state)" '"unlocked":true'
until_has strip '"locked":false'; S=$(strip); expect "the notice goes" "$S" '"locked":false'; expect "with its button" "$S" '"button":false'
rpc vault.lock >/dev/null; until_has strip '"locked":true'; rpc vault.unlock '{"master":"first horse"}' >/dev/null; until_has strip '"locked":false'
expect "unlocked elsewhere: the notice goes" "$(strip)" '"locked":false'

echo "--- Touch ID with a real enclave key"
dbg "rail SSH" >/dev/null; sleep 0.8; dbg "ssh-section vault" >/dev/null; sleep 0.8
expect "off at first" "$(state)" '"biometricAvailable":false'
dbg "ssh-secret touch" >/dev/null; until_has state '"biometricAvailable":true'
expect "turned on" "$(state)" '"biometricAvailable":true'
expect "the file is the user's only" "$(stat -f %Lp "$FILE" 2>&1)" 600
touch_opens() { rpc vault.lock >/dev/null; until_has state '"unlocked":false'; dbg "ssh-unlock" >/dev/null; until_has state '"unlocked":true'; expect "$1" "$(state)" '"unlocked":true'; }
touch_opens "it opens the store"
rpc vault.lock >/dev/null
R=$(rpc vault.unlock '{"biometric":true}'); expect "without the enclave's answer: refused" "$R" refused
E=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["ephemeral"])' "$FILE")
R=$(rpc vault.unlock "{\"biometric\":true,\"ephemeral\":\"$E\",\"shared\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\"}"); expect "with a wrong answer: refused" "$R" "refused The Touch ID key of this Mac cannot be used"
rpc vault.unlock '{"master":"first horse"}' >/dev/null
expect "the master password changes" "$(rpc vault.change_password '{"current":"first horse","new":"second horse"}')" '"touchId":{"enabled":true}'
touch_opens "and Touch ID opens the store after it"
dbg "ssh-secret touch" >/dev/null; until_has state '"biometricAvailable":false'
expect "turned off" "$(state)" '"biometricAvailable":false'; [ ! -e "$FILE" ] && echo "PASS its file is gone" || { echo "FAIL its file is still there"; FAILS=$((FAILS + 1)); }
nexpect "nothing was refused by macOS" "$(cat "$DEV"/*.log)" "34018"
[ $FAILS = 0 ] && echo "ALL PASS" || echo "FAILS=$FAILS"
exit $FAILS
