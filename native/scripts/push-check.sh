#!/usr/bin/env bash
#
# push-check.sh - the search for secrets and private details in the commits of a release, and the proof that it was done.
#
#   push-check.sh record    search origin/main..HEAD; if it is clean, write down for which commits
#   push-check.sh check     exit 0 only if that was done for exactly the commit that is checked out now
#
# Agents in the background may not read the folder the search tool is in. So the session that starts a release records, and
# whoever pushes or publishes checks. A new commit, or a moved origin/main, makes the record worthless: record again.
#
# Env: GIT_VERIFY (the search tool, default ~/.claude/skills/git-verify/scripts/git_verify.py), MUYA_PUSH_RECORD (the record)
set -euo pipefail
REPO=$(git rev-parse --show-toplevel)
RECORD=${MUYA_PUSH_RECORD:-$REPO/native/target-release/push-check.txt}
TOOL=${GIT_VERIFY:-$HOME/.claude/skills/git-verify/scripts/git_verify.py}
die() { echo "push-check: $*" >&2; exit 1; }
head=$(git rev-parse HEAD); main=$(git rev-parse refs/remotes/origin/main)
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "there are changes that are not committed"

case "${1:-}" in
  record)
    rm -f "$RECORD"
    [ -f "$TOOL" ] || die "the search tool is missing: $TOOL"
    [ "$head" != "$main" ] || die "nothing to push: HEAD is origin/main"
    git merge-base --is-ancestor "$main" "$head" || die "HEAD is not on top of origin/main"
    python3 "$TOOL" --push "$main..$head" || die "the search found something; nothing was recorded"
    mkdir -p "$(dirname "$RECORD")"
    printf 'base %s\nhead %s\nwhen %s\n' "$main" "$head" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$RECORD"
    echo "push-check: recorded for $main..$head" ;;
  check)
    [ -f "$RECORD" ] || die "no record; the session that started this runs: bash native/scripts/push-check.sh record"
    base=$(sed -n 's/^base //p' "$RECORD"); seen=$(sed -n 's/^head //p' "$RECORD")
    [ "$seen" = "$head" ] || die "the record is for $seen, not for $head"
    # Before the push origin/main is the base; after it, the commit itself.
    [ "$main" = "$base" ] || [ "$main" = "$head" ] || die "origin/main moved to $main since the search"
    echo "push-check: ok, $base..$head was searched $(sed -n 's/^when //p' "$RECORD")" ;;
  *) sed -n '5,6p' "$0" | sed 's/^# *//'; exit 2 ;;
esac
