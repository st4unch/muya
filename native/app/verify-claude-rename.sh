#!/usr/bin/env bash
# muya-verify: headless
# A tab's name follows a `/rename` inside its Claude session (classic parity): two tabs each run a fake `claude` typed at
# the prompt (no launch record, no mode line), whose transcripts under the throwaway HOME gain `custom-title` records.
# Tab A follows; tab B, renamed in Muya, keeps its name until Claude's session gets a newer one; an `ai-title` is never adopted. Own throwaway stack; the real
# `claude` never runs (the fake logs every call and is first on PATH and on the login shell's PATH).
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-crn.XXXXXX); WORK=$(cd "$WORK" && pwd -P); export TMPDIR=$WORK
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
mkdir -p "$WORK/bin"
cat > "$WORK/bin/claude" <<EOS
#!/bin/sh
echo "\$\$ \$*" >> "$WORK/claude-argv.log"
case "\$1" in
  --version) echo "9.9.9 (fake)"; exit 0 ;;
  agents) cat "$WORK/agents.json" 2>/dev/null || echo "[]"; exit 0 ;;
esac
echo \$\$ > "$WORK/pid-\$1"
echo "FAKE CLAUDE \$1"
exec sleep 100000
EOS
chmod +x "$WORK/bin/claude"
export PATH="$WORK/bin:$PATH" SHELL=/bin/zsh
./run-dev.sh start >/dev/null || exit 1
. "$TMPDIR/muya-native-dev.state"
H=$DEV/home
# The app also asks the login shell where `claude` is: /etc/zprofile runs first, so prepend the fake after it.
printf 'export PATH=%s/bin:$PATH\n' "$WORK" > "$H/.zprofile"
printf 'export PATH=%s/bin:$PATH\n' "$WORK" >> "$H/.zshrc"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock"; }
for _ in $(seq 80); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
fails=0
ok() { echo "PASS $1"; }
no() { echo "FAIL $1"; fails=$((fails + 1)); }
name_of() { dbg sessions | awk -F'\t' -v id="$1" '$1 == id { print $2 }'; }

open_tab() { # open_tab <cwd> <label>: a shell tab in <cwd> whose user types `claude <label>`
  local id; id=$(dbg "new $1" | sed -n 's/^ok //p'); [ -n "$id" ] || { echo "no tab"; return 1; }
  sleep 1.2; dbg "select $id" >/dev/null; dbg "type \"claude $2\\n\"" >/dev/null
  for _ in $(seq 50); do [ -s "$WORK/pid-$2" ] && break; sleep 0.1; done
  echo "$id"
}
A=$(open_tab "$H/projects/api" A); B=$(open_tab "$H/projects/web" B)
PA=$(cat "$WORK/pid-A" 2>/dev/null); PB=$(cat "$WORK/pid-B" 2>/dev/null)
[ -n "$PA" ] && [ -n "$PB" ] && ok "two typed fake Claude sessions run (tabs $A $B)" || { no "fake claude did not start"; exit 1; }
SA=1b0c7d2e-0000-4000-8000-00000000000a; SB=1b0c7d2e-0000-4000-8000-00000000000b
cat > "$WORK/agents.json" <<EOJ
[{"sessionId":"$SA","pid":$PA,"cwd":"$H/projects/api","kind":"interactive","status":"idle","startedAt":2},
 {"sessionId":"$SB","pid":$PB,"cwd":"$H/projects/web","kind":"interactive","status":"idle","startedAt":1}]
EOJ
P="$H/.claude/projects/-x-api"; Q="$H/.claude/projects/-x-web"; mkdir -p "$P" "$Q"
printf '{"type":"user","message":"hi"}\n{"type":"ai-title","aiTitle":"Auto summary"}\n' > "$P/$SA.jsonl"
printf '{"type":"user","message":"hi"}\n{"type":"custom-title","customTitle":"claude web","sessionId":"x"}\n' > "$Q/$SB.jsonl"
title() { printf '{"type":"custom-title","customTitle":"%s","sessionId":"x"}\n' "$2" >> "$1"; }
# poll_until <tab> <name>: run the follow-up (no 20 s wait) until the tab carries <name>, at most ~12 s.
poll_until() { for _ in $(seq 60); do dbg "ac-claude-titles" >/dev/null; [ "$(name_of "$1")" = "$2" ] && return 0; sleep 0.2; done; return 1; }

dbg "ac-rename $B my web" >/dev/null
[ "$(dbg 'ac-claude-titles state')" = "renamed=$B" ] && ok "the Muya rename marks only tab B" || no "renamed flag: $(dbg 'ac-claude-titles state')"
# A poll that finds nothing to adopt: the ai-title (Claude's own summary) is not a rename.
: > "$WORK/claude-argv.log"; poll_until "$A" never;
grep -q ' agents --json' "$WORK/claude-argv.log" && ok "polls asked the fake claude" || no "the fake claude was never asked (argv: $(cat "$WORK/claude-argv.log"))"
[ "$(name_of "$A")" = api ] && ok "an ai-title is not adopted (tab A still 'api')" || no "tab A took '$(name_of "$A")' from an ai-title"

title "$P/$SA.jsonl" "release v5"
poll_until "$A" "release v5" && ok "tab A follows /rename -> 'release v5'" || no "tab A is '$(name_of "$A")', not 'release v5'"
[ "$(name_of "$B")" = "my web" ] && ok "tab B, renamed in Muya, keeps 'my web'" || no "tab B became '$(name_of "$B")'"
title "$P/$SA.jsonl" "hotfix"
poll_until "$A" "hotfix" && ok "a second /rename follows too" || no "tab A is '$(name_of "$A")', not 'hotfix'"
ui=$(find "$H" -name session-ui.json 2>/dev/null | head -1)
[ -n "$ui" ] && grep -q '"renamed"' "$ui" && grep -q '"hotfix"' "$ui" && ok "names and the renamed flag are saved ($ui)" || no "session-ui.json lacks the name or the flag (${ui:-none})"
# Right after an update the old service still names the version that was just installed (5.0.29: "Update ready" stayed for good).
VER=$(sed -n 's/^  "version": "\(.*\)",/\1/p' ../../package.json)
dbg "update-said $VER" >/dev/null; sleep 0.3; u=$(dbg update-said)
[ "$u" = "offered=- strip=hidden" ] && ok "the running version ($VER) is not offered as an update" || no "the running version $VER: $u"
dbg "update-said 99.0.0" >/dev/null; sleep 0.3; u=$(dbg update-said)
[ "$u" = "offered=99.0.0 strip=shown" ] && ok "a newer version is" || no "a newer version: $u"
# Restart only this stack's app: the flag and the names come back from session-ui.json, and B still does not follow.
kill "$APP_PID" 2>/dev/null; for _ in $(seq 50); do kill -0 "$APP_PID" 2>/dev/null || break; sleep 0.1; done
rm -f "$DEV/app-debug.sock"; ./run-dev.sh app >/dev/null; . "$TMPDIR/muya-native-dev.state"
for _ in $(seq 100); do [ -S "$DEV/app-debug.sock" ] && [ "$(name_of "$B")" = "my web" ] && break; sleep 0.1; done
poll_until "$A" never
[ "$(name_of "$A"):$(name_of "$B"):$(dbg 'ac-claude-titles state')" = "hotfix:my web:renamed=$B" ] && ok "after an app restart: A 'hotfix', B 'my web', B still marked" || no "after restart: A '$(name_of "$A")' B '$(name_of "$B")' $(dbg 'ac-claude-titles state')"
title "$Q/$SB.jsonl" "newer web"
poll_until "$B" "newer web" && [ "$(dbg 'ac-claude-titles state')" = "renamed=" ] && ok "a /rename after the Muya rename wins in tab B" || no "tab B is '$(name_of "$B")' $(dbg 'ac-claude-titles state')"
dbg "ac-rename $B mine again" >/dev/null; poll_until "$B" never
[ "$(name_of "$B")" = "mine again" ] && ok "renamed in Muya once more: kept against the older /rename" || no "tab B is '$(name_of "$B")', not 'mine again'"
grep -Ev ' (agents --json|--version|A|B)$' "$WORK/claude-argv.log" | grep -q . && no "unexpected claude calls: $(cat "$WORK/claude-argv.log")" || ok "only the fake claude ran, only for agents/version/the two tabs"
echo "$fails failure(s)"
exit $((fails > 0))
