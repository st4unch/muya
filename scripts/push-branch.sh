#!/usr/bin/env bash
#
# push-branch.sh — check a branch, show what would be sent, push it, and prove that it arrived.
#
#   bash scripts/push-branch.sh              the current branch
#   bash scripts/push-branch.sh <branch>     another local branch
#   bash scripts/push-branch.sh --check [<branch>]   only the checks
#   bash scripts/push-branch.sh --yes [<branch>]     push without asking, when every check passes
#
# It refuses `main` (a release pushes that), a branch that would need a force push, uncommitted changes, commits by
# another identity than this repository's, home folder paths and secrets. It never forces and never skips a hook.
# Exit 0 = pushed (or, with --check, ready), 1 = refused.
set -euo pipefail

fail() { printf '\033[1;31m  ✗ %s\033[0m\n' "$*" >&2; exit 1; }
ok()   { printf '\033[1;32m  ✓\033[0m %s\n' "$*"; }

check=""; yes=""; branch=""
for a in "$@"; do
  case "$a" in
    --check) check=1 ;;
    --yes) yes=1 ;;
    -h|--help) sed -n '3,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*) fail "unknown option $a" ;;
    *) [ -z "$branch" ] || fail "one branch at a time"; branch="$a" ;;
  esac
done

cd "$(git rev-parse --show-toplevel 2>/dev/null)" || fail "not in a git repository"
current="$(git symbolic-ref --quiet --short HEAD || true)"
branch="${branch:-$current}"
[ -n "$branch" ] || fail "no branch is checked out; name one"
git show-ref --verify --quiet "refs/heads/$branch" || fail "there is no local branch $branch"
[ "$branch" != main ] || fail "main is pushed as part of a release, not from here"
if [ "$branch" = "$current" ]; then
  [ -z "$(git status --porcelain --untracked-files=no)" ] || fail "there are uncommitted changes"
fi

git fetch --quiet origin || fail "origin cannot be reached"
head="$(git rev-parse "refs/heads/$branch")"
remote="$(git rev-parse --verify --quiet "refs/remotes/origin/$branch" || true)"
# The local copy of a branch that is gone from the remote is no base.
[ -z "$remote" ] || [ -n "$(git ls-remote origin "refs/heads/$branch")" ] || remote=""
if [ -n "$remote" ]; then
  [ "$remote" != "$head" ] || { ok "origin already has $branch at $(git rev-parse --short "$head")"; exit 0; }
  git merge-base --is-ancestor "$remote" "$head" || fail "origin/$branch has commits that are missing here: merge them first"
fi
# Every commit that origin does not have on any branch yet.
new() { git rev-list "$head" --not --remotes=origin; }
count="$(new | wc -l | tr -d ' ')"

me="$(git config user.email || true)"
[ -n "$me" ] || fail "git has no user.email for this repository"
others="$(git log --format='%h %ae %ce' "$head" --not --remotes=origin | awk -v me="$me" '$2 != me || $3 != me { print $1 }')"
[ -z "$others" ] || fail "commits by another identity than this repository's: ${others//$'\n'/ }"
ok "$count new commits, all by this repository's identity"

# Added lines and messages of every commit: something removed later is still in the history.
sent="$(mktemp)"; trap 'rm -f "$sent"' EXIT
git log -p --no-color --no-ext-diff --diff-merges=first-parent --format= "$head" --not --remotes=origin | grep '^+' >"$sent" || true
git log --format=%B "$head" --not --remotes=origin >>"$sent"
if grep -qE '/Users/[A-Za-z0-9._-]+/|/home/[A-Za-z0-9._-]+/' "$sent"; then
  grep -oE '/(Users|home)/[A-Za-z0-9._-]+/' "$sent" | sort | uniq -c | sed -E 's#/(Users|home)/(.).*/#/\1/\2***/#' >&2
  [ -n "${MUYA_PUSH_PATHS_OK:-}" ] || fail "home folder paths; if they are only examples: MUYA_PUSH_PATHS_OK=1"
fi
if command -v gitleaks >/dev/null 2>&1; then
  gitleaks git --redact --no-banner --log-opts="$head --not --remotes=origin" . >/dev/null 2>&1 || fail "gitleaks found something: gitleaks git --redact --log-opts='$branch --not --remotes=origin' ."
  ok "no secrets (gitleaks), no home folder paths"
else
  ! grep -v 'gitleaks:allow' "$sent" | grep -qE -- '-----BEGIN [A-Z ]*PRIVATE KEY-----|gh[pousr]_[A-Za-z0-9]{36}|AKIA[0-9A-Z]{16}|sk-(ant|proj)-[A-Za-z0-9_-]{40}' ||
    fail "something in the new commits looks like a key"
  ok "nothing looks like a key (install gitleaks for a full search), no home folder paths"
fi
git merge-base --is-ancestor origin/main "$head" || printf '  ! origin/main has %s commits that are not in this branch\n' "$(git rev-list --count "$head..origin/main")"

printf '\n  %s -> origin (%s)\n' "$branch" "$(git remote get-url --push origin)"
git log --format='    %h %s' -8 "$head" --not --remotes=origin
[ "$count" -le 8 ] || printf '    … and %s more\n' "$((count - 8))"
[ -z "$check" ] || { ok "ready to push"; exit 0; }

# An agent's push must be seen by the push gate, which reads the command and not what a script does.
if [ -n "${CLAUDECODE:-}" ]; then
  printf '\n  Checked. In an agent session run the push itself:\n    git push -u origin %s\n' "$branch"; exit 0
fi
if [ -z "$yes" ]; then
  [ -t 0 ] || fail "needs a terminal to ask; --yes pushes without asking, --check only checks"
  printf '\n  Push? [y/N] '; read -r answer
  case "$answer" in y|Y|yes|e|E|evet) ;; *) fail "nothing was pushed" ;; esac
fi
git push -u origin "$branch"
there="$(git ls-remote origin "refs/heads/$branch" | cut -f1)"
[ "$there" = "$head" ] || fail "origin has ${there:-nothing} instead of $head"
ok "origin has $branch at $(git rev-parse --short "$head")"
