#!/usr/bin/env bash
# Tries push-check.sh in a throwaway repository with a stand-in for the search tool. Seconds, no network.
set -uo pipefail
S=$(cd "$(dirname "$0")" && pwd)/push-check.sh; T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; fails=0
export GIT_VERIFY=$T/tool.py MUYA_PUSH_RECORD=$T/record GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com
want() { local name=$1 code=$2; shift 2; bash "$S" "$@" >"$T/out" 2>&1; local got=$?
  if [ $got = "$code" ]; then echo "PASS $name"; else echo "FAIL $name: exit $got"; cat "$T/out"; fails=$((fails+1)); fi; }
commit() { echo "$1" >> f; git add f; git commit -qm "$1"; }
echo 'raise SystemExit(0)' > "$T/tool.py"
mkdir "$T/r"; cd "$T/r" || exit 1; git init -q; commit one; git update-ref refs/remotes/origin/main HEAD
want "nothing to push is refused" 1 record
commit two
want "no record, no push" 1 check
want "a clean search is recorded" 0 record
want "the recorded commit passes" 0 check
git update-ref refs/remotes/origin/main HEAD; want "it still passes after the push" 0 check
git update-ref refs/remotes/origin/main HEAD~1; echo x >> f; want "a changed file is refused" 1 check; git checkout -q f
commit three; want "a later commit is refused" 1 check
echo 'raise SystemExit(1)' > "$T/tool.py"; want "a finding is not recorded" 1 record; want "and the old record is gone" 1 check
echo 'raise SystemExit(0)' > "$T/tool.py"; want "clean again" 0 record
other=$(git commit-tree HEAD~2^{tree} -p HEAD~2 -m other); git update-ref refs/remotes/origin/main "$other"
want "a moved main is refused" 1 check; want "and cannot be recorded" 1 record
[ $fails = 0 ] && echo "RESULT: PASS" || { echo "RESULT: FAIL ($fails)"; exit 1; }
