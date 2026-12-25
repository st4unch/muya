#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-vault-change-password.md AC23: the operator changes the master password in the real app, on a vault that classic Muya's
# original code wrote, against a dev stack under a throwaway HOME. muyad is built with test-hooks, so it can be stopped inside a
# change, has a fake Keychain and refuses the account's real home. TEST values only. Needs a logged-in GUI session.
set -uo pipefail
cd "$(dirname "$0")"
REAL_HOME=$HOME
export TMPDIR=$(mktemp -d /tmp/muya-pw.XXXXXX)
SHOTS=${SHOTS:-$PWD/screenshots/vault-change-password}; mkdir -p "$SHOTS"
STATE=$TMPDIR/muya-native-dev.state
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$TMPDIR"' EXIT
trap 'exit 130' INT TERM
FAILS=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
expect() { if [[ "$2" == *"$3"* ]]; then pass "$1"; else fail "$1: got '$2', wanted '$3'"; fi; }
nexpect() { if [[ "$2" != *"$3"* ]]; then pass "$1"; else fail "$1: found '$3'"; fi; }

# --- the stack: binaries of its own, so that another build cannot swap them
(cd .. && eval "$(bash scripts/ghostty-env.sh)" && cargo build --locked -q -p muya-ptyd && cargo build --locked -q -p muyad --features test-hooks --bin muyad) || { echo "FAIL build"; exit 1; }
bash ../scripts/build-classic-vault.sh >/dev/null 2>&1 || { echo "FAIL classic helper missing"; exit 1; }
CLASSIC=$PWD/../tools/classic-vault/target/debug/classic-vault
export MUYA_BIN_DIR=$TMPDIR/bin; mkdir -p "$MUYA_BIN_DIR"
cp ../target/debug/muyad ../target/debug/muya-ptyd "$MUYA_BIN_DIR/"
[ "$(strings -a "$MUYA_BIN_DIR/muyad" | grep -c MUYA_TEST_VAULT)" -gt 0 ] || { echo "FAIL this muyad has no test-hooks: it could reach the real Keychain"; exit 1; }
./run-dev.sh start >/dev/null || { echo "FAIL stack"; exit 1; }
. "$STATE"
case "$DEV/home" in "$REAL_HOME"*) echo "FAIL the stack runs under the real home"; exit 1 ;; esac
VAULT=$DEV/home/.claude/muya-ssh-vault.enc HOOKS=$DEV/home/.claude/MUYA_TEST_VAULT

TALK=$TMPDIR/talk.log; : > "$TALK"   # everything the app said, for the search at the end
dbg() { printf '%s\n' "$1" | nc -U -w 6 "$DEV/app-debug.sock" | tee -a "$TALK"; }
waitfor() { for _ in $(seq "${2:-60}"); do [[ "$(dbg ssh-state)" == *"$1"* ]] && return 0; sleep 0.5; done; return 1; }
shot() { sleep 0.4; local r; r=$(dbg "snap $SHOTS/$1.png"); [[ "$r" == ok* ]] && echo "shot $1" || fail "screenshot $1: $r"; }   # drawn by the app itself: works with a locked screen
both() { dbg "appearance dark" >/dev/null; sleep 1.2; shot "$1-dark"; dbg "appearance light" >/dev/null; sleep 1.2; shot "$1-light"; dbg "appearance dark" >/dev/null; sleep 0.6; }
hash() { shasum -a 256 "$VAULT" | cut -d' ' -f1; }
rpc() { python3 -I - "$DEV/muyad.sock" "$1" "${2:-"{}"}" <<'PY' | tee -a "$TALK"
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
form() { # current, new, repeat: fills the open dialog and presses the button
  dbg "ssh-form set current $1" >/dev/null; dbg "ssh-form set new $2" >/dev/null; dbg "ssh-form set again $3" >/dev/null; dbg "ssh-form submit" >/dev/null; }
open_form() { dbg "ssh-secret changepw" >/dev/null; waitfor "--form--" 10; }
change() { open_form; form "$1" "$2" "$2"; }
unlock() { dbg "ssh-unlock-inline set $1" >/dev/null; dbg "ssh-unlock-inline submit" >/dev/null; }
lock() { dbg "ssh-secret lock" >/dev/null; waitfor "unlockCard=1"; }

OLD='SENTINEL old horse 3141' NEW='SENTINEL new horse 2718' THIRD='SENTINEL third horse 1618' WRONG='SENTINEL wrong horse 1414'
export MUYA_TEST_MASTER=$OLD
mkdir -p "$HOOKS"
HOME=$DEV/home "$CLASSIC" init >/dev/null && HOME=$DEV/home "$CLASSIC" add lab-router test-value-1 Lab admin >/dev/null && HOME=$DEV/home "$CLASSIC" add lab-db test-value-2 Lab dba >/dev/null || fail "classic wrote no vault"
dbg "window 1280 860" >/dev/null
for _ in $(seq 20); do [[ "$(dbg "rail SSH")" == ok* ]] && break; sleep 1; done; sleep 0.8; dbg "ssh-section vault" >/dev/null
for _ in $(seq 40); do dbg "ssh-reload" >/dev/null; sleep 1; [[ "$(dbg ssh-state)" == *"unlockCard=1"* ]] && break; done

echo "--- the checks before a change, on the locked store"
expect "the locked page offers the change" "$(dbg ssh-state)" "unlockCard=1"
both "unlock-card"
H=$(hash)
open_form && pass "the dialog opens from the unlock card" || fail "the dialog did not open"
both "dialog"
dbg "ssh-form submit" >/dev/null; S=$(dbg ssh-state)
expect "an empty current password is refused" "$S" "current: Type the current master password."
expect "a blank new password is refused" "$S" "new: Choose a new master password."
form "$OLD" "$NEW" "$WRONG"; expect "a differing repeat is refused" "$(dbg ssh-state)" "again: The two passwords differ."
form "$OLD" "$OLD" "$OLD"; expect "the same password is refused" "$(dbg ssh-state)" "new: The new password is the same as the current one."
shot "dialog-refused-dark"
form "$WRONG" "$NEW" "$NEW"; waitfor "current: Wrong master password."
expect "a wrong current password says so at its field" "$(dbg ssh-state)" "current: Wrong master password."
dbg "ssh-form submit" >/dev/null; expect "the fields were cleared" "$(dbg ssh-state)" "current: Type the current master password."
[ "$(hash)" = "$H" ] && pass "the file is unchanged" || fail "a refused change touched the file"
expect "Escape closes the idle dialog" "$(dbg "ssh-form escape")" "closed"

echo "--- the change, on the open store"
unlock "$OLD"; waitfor "rows=2"; expect "both entries are listed" "$(dbg ssh-state)" "rows=2"
dbg "window 1280 860" >/dev/null; sleep 0.6; both "page-wide"
dbg "window 900 760" >/dev/null; sleep 0.6; shot "page-narrow-dark"; open_form; both "dialog-narrow"; dbg "ssh-form cancel" >/dev/null; sleep 0.5; dbg "window 1280 860" >/dev/null
expect "an encrypted backup is exported" "$(rpc vault.export_backup "{\"dest\": \"$TMPDIR/backup.enc\"}")" "ok"
touch "$HOOKS/pause-P1"; change "$OLD" "$NEW"
expect "the dialog says that it works" "$(dbg ssh-state)" "busy: Changing the master password…"
dbg "ssh-form cancel" >/dev/null; expect "it cannot be closed meanwhile" "$(dbg ssh-state)" "busy: "
expect "nor with Escape" "$(dbg "ssh-form escape")" "open"
dbg "window-close" >/dev/null; sleep 0.5; expect "nor with the window's red button" "$(dbg ssh-state)" "busy: "
expect "the window stays too" "$(dbg window-state)" "visible=yes"
waitfor "busy: Still changing…"; expect "after its time limit it says so" "$(dbg ssh-state)" "busy: Still changing…"
both "still-changing"
rm -f "$HOOKS/pause-P1"; waitfor "message=Master password changed."
S=$(dbg ssh-state); expect "the change is confirmed" "$S" "message=Master password changed."; nexpect "the dialog is closed" "$S" "--form--"
expect "the store stayed open" "$S" "rows=2"
both "changed"
[ "$(hash)" != "$H" ] && pass "the file is another one" || fail "the file did not change"
lock; unlock "$OLD"; waitfor "unlockError=1"; expect "the old password no longer unlocks" "$(dbg ssh-state)" "unlockError=1"
unlock "$NEW"; waitfor "rows=2"; R=$(dbg "ssh-secret rows")
expect "the new password unlocks: first entry" "$R" "lab-router|admin|Lab"; expect "second entry" "$R" "lab-db|dba|Lab"

echo "--- the exported backup"
B=$TMPDIR/backup-home; mkdir -p "$B/.claude"; cp "$TMPDIR/backup.enc" "$B/.claude/muya-ssh-vault.enc"
expect "opens with the old password" "$(HOME=$B MUYA_TEST_MASTER=$OLD "$CLASSIC" list)" "lab-router,lab-db"
if HOME=$B MUYA_TEST_MASTER=$NEW "$CLASSIC" list >/dev/null 2>&1; then fail "the backup opens with the new password"; else pass "not with the new one"; fi

echo "--- another copy brings the old file back"
lock; cp "$TMPDIR/backup.enc" "$VAULT"; unlock "$OLD"; waitfor "rows=2"; sleep 1
expect "the page says that this is an earlier password" "$(dbg "ssh-secret notice")" "This store opened with an earlier master password. Another copy of Muya replaced the file; entries added since the change may be missing. Quit other copies and change the password again."
both "earlier-password"
dbg "window 900 760" >/dev/null; sleep 0.6; both "earlier-password-narrow"; dbg "window 1280 860" >/dev/null

echo "--- a Keychain that refuses"
mkdir "$HOOKS/keychain"; expect "Touch ID is on" "$(rpc vault.touchid.enable)" "ok"; rm -rf "$HOOKS/keychain"
change "$OLD" "$NEW"; waitfor "message=Master password changed."
S=$(dbg ssh-state); expect "the change worked, Touch ID is off with a reason" "$S" "Master password changed. Touch ID unlock was turned off: "
expect "and how to turn it on again" "$S" "Turn it on again in the Password Store."
sleep 1; expect "the earlier-password notice is gone" "$(dbg "ssh-secret notice")" "none"
both "touch-id-note"
dbg "window 900 760" >/dev/null; sleep 0.6; both "touch-id-note-narrow"; dbg "window 1280 860" >/dev/null

echo "--- an answer that never comes"
touch "$HOOKS/panic-P1"; change "$NEW" "$THIRD"
for _ in $(seq 60); do [[ "$(dbg "ssh-secret notice")" == none ]] || break; sleep 0.5; done
expect "the page says that it could not confirm the change" "$(dbg "ssh-secret notice")" "Muya could not confirm the change. Lock the store, then try the new password; if it fails, use the old one."
both "could-not-confirm"
dbg "window 900 760" >/dev/null; sleep 0.6; both "could-not-confirm-narrow"; dbg "window 1280 860" >/dev/null
rm -f "$HOOKS/panic-P1"; lock; expect "the advice stays while the store is closed" "$(dbg "ssh-secret notice")" "Muya could not confirm the change."
shot "could-not-confirm-card-dark"
unlock "$NEW"; waitfor "rows=2"; sleep 1; expect "and goes when a password opened it" "$(dbg "ssh-secret notice")" "none"

echo "--- the app during a change: it cannot be quit; when it is killed, the change goes on"
touch "$HOOKS/pause-P1"; change "$NEW" "$THIRD"; waitfor "busy: "; dbg "p4-quit" >/dev/null; sleep 2
expect "a quit waits for the answer" "$(dbg ssh-state)" "busy: "
kill -9 "$APP_PID"; sleep 1
rm -f "$HOOKS/pause-P1"; for _ in $(seq 40); do [[ "$(rpc vault.status)" == *'"changing":false'* ]] && break; sleep 0.5; done
./run-dev.sh app >/dev/null; . "$STATE"
for _ in $(seq 20); do [[ "$(dbg "rail SSH")" == ok* ]] && break; sleep 1; done; sleep 0.8; dbg "ssh-section vault" >/dev/null; waitfor "rows=2"
expect "after the next start the store is as it was, open" "$(dbg ssh-state)" "rows=2"
lock; unlock "$THIRD"; waitfor "rows=2"; expect "and the change was finished without the app" "$(dbg ssh-state)" "rows=2"

echo "--- an older copy saves what it had when it was unlocked"
O=$TMPDIR/older-home; mkdir -p "$O/.claude"; cp "$VAULT" "$O/.claude/muya-ssh-vault.enc"
expect "a secret is replaced here" "$(rpc vault.update '{"reference": "lab-router", "secret": "test-value-9"}')" "ok"
expect "and one is added" "$(rpc vault.add '{"label": "lab-new", "secretKind": "token", "secret": "test-value-8"}')" "ok"
HOME=$O MUYA_TEST_MASTER=$THIRD "$CLASSIC" add from-older test-value-7 Lab older >/dev/null && cp "$O/.claude/muya-ssh-vault.enc" "$VAULT" || fail "the older copy did not save"
lock; unlock "$THIRD"; waitfor "rows=4"; sleep 1
expect "nothing is lost on either side" "$(dbg ssh-state)" "rows=4"
dbg "ssh-secret show lab-router" >/dev/null; sleep 1; expect "the replaced secret keeps its new value" "$(dbg "ssh-secret rows")" "test-value-9"
N=$(dbg "ssh-secret notice")
expect "the page names what was put back" "$N" "An older copy of Muya overwrote the store. Muya put back: "
expect "the replaced one" "$N" "“lab-router”"; expect "the added one" "$N" "“lab-new”"; nexpect "no other" "$N" "lab-db"; nexpect "no value" "$N" "test-value"
both "put-back"
dbg "window 900 760" >/dev/null; sleep 0.6; both "put-back-narrow"; dbg "window 1280 860" >/dev/null
lock; unlock "$THIRD"; waitfor "rows=4"; sleep 1; expect "it stays until it was read" "$(dbg "ssh-secret notice")" "“lab-router”"
expect "OK takes it away" "$(dbg "ssh-secret notice-ok")" "ok"; sleep 1; expect "it is gone" "$(dbg "ssh-secret notice")" "none"
lock; unlock "$THIRD"; waitfor "rows=4"; sleep 1; expect "for good" "$(dbg "ssh-secret notice")" "none"

echo "--- no trace of a password"
ls "$DEV"/*.log >/dev/null 2>&1 && pass "there are logs to search" || fail "no logs"
HITS=$(grep -rlaE 'SENTINEL|horse' "$DEV" "$TALK" 2>/dev/null)
[ -z "$HITS" ] && pass "no password in the logs, the files or the app's answers" || fail "found in: $HITS"
echo "FAILS=$FAILS"
exit $((FAILS > 0))
