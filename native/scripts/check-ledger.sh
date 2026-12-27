#!/usr/bin/env bash
# Stops a release while a published Muya 5 (git tags v5.*) is missing in crates/muyad/handoff-ledger.txt. The line to add is
# "<version> <cdhash>", from the muya-ptyd inside the published zip: codesign -dvvv <muya-ptyd> 2>&1 | sed -n 's/^CDHash=//p'
set -euo pipefail
cd "$(dirname "$0")/.."
git fetch -q --tags origin || { echo "check-ledger: the tags of origin cannot be read" >&2; exit 1; }
tags=$(git tag -l 'v5.*' | sed -n 's/^v\([0-9][0-9.]*\)$/\1/p')
[ -n "$tags" ] || { echo "check-ledger: no v5 tags" >&2; exit 1; }
missing=$(comm -23 <(printf '%s\n' "$tags" | sort) <(awk '$2 ~ /^[0-9a-f]+$/ && length($2) == 40 { print $1 }' crates/muyad/handoff-ledger.txt | sort))
[ -z "$missing" ] || { echo "check-ledger: not in the ledger:" $missing >&2; exit 1; }
echo "check-ledger: every published release is listed"
