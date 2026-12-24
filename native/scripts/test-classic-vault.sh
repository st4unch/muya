#!/usr/bin/env bash
# Backward-compat proof for the password store: a vault written by classic Muya's ORIGINAL code opens in Native with the
# same master password and no migration, and what Native adds is readable by that classic code again.
# The same holds after Native changed the master password.
#   native/scripts/test-classic-vault.sh
# Fake HOME only: the operator's real ~/.claude/muya-ssh-vault.enc is never touched.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
TOOL=$HERE/../tools/classic-vault
log() { echo "classic-vault: $*" >&2; }

bash "$HERE/build-classic-vault.sh"
CLASSIC=$TOOL/target/debug/classic-vault

FAKE=$(mktemp -d /tmp/muya-classic-vault.XXXXXX)
trap 'rm -rf "$FAKE"' EXIT
mkdir -p "$FAKE/.claude"
# cargo itself needs its own folders, which it looks for under HOME.
export RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup} CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
export HOME=$FAKE MUYA_TEST_MASTER='correct horse battery staple'

log "1/5 classic code creates the vault and a secret"
"$CLASSIC" init
"$CLASSIC" add classic-prod 'classic-secret-value'
[ "$("$CLASSIC" list)" = "classic-prod" ]

log "2/5 Native (muyad) opens it, lists it, adds one, locks"
export MUYA_CLASSIC_COMPAT_HOME=$FAKE
eval "$(bash "$HERE/ghostty-env.sh")"
(cd "$ROOT/native" && cargo test --quiet -p muyad --test rpc vault_ -- --nocapture)

log "3/5 classic code reads Native's secret back"
[ "$("$CLASSIC" list)" = "classic-prod,native-added" ] || { log "classic list: $("$CLASSIC" list)"; exit 1; }
[ "$("$CLASSIC" reveal native-added)" = "native-secret-value" ]
[ "$("$CLASSIC" reveal classic-prod)" = "classic-secret-value" ]
log "4/5 Native changes the master password; classic code opens the vault with the new one only and saves once more"
export MUYA_TEST_NEW_MASTER='another horse battery staple'
native() { (cd "$ROOT/native" && MUYA_CLASSIC_CHANGE=$1 cargo test --quiet -p muyad --test rpc vault_compat_a_classic_vault_opens_after_a_change -- --nocapture); }
native change
if "$CLASSIC" list 2>/dev/null; then log "the old password still opens the vault"; exit 1; fi
export MUYA_TEST_MASTER=$MUYA_TEST_NEW_MASTER
[ "$("$CLASSIC" list)" = "classic-prod,native-added" ]
"$CLASSIC" add classic-later 'classic-later-value'

log "5/5 Native opens what classic code saved after the change"
native open
[ "$("$CLASSIC" reveal classic-prod)" = "classic-secret-value" ]
[ "$("$CLASSIC" list)" = "classic-prod,native-added,classic-later,native-last" ] || { log "classic list: $("$CLASSIC" list)"; exit 1; }
log "PASS"
