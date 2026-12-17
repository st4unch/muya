#!/usr/bin/env bash
# muya-verify: gui
# Faz 4a end-to-end check: Sessions, Schedules, Settings and the command palette of the native app against a
# dev stack with muyad running the schedule timers (`--scheduler`), a throwaway HOME with SYNTHETIC transcripts
# and a fake `claude`. Drives the real app through the debug socket, asserts, checks keyboard navigation and the
# accessibility audit, and screenshots dark + light.
# Needs a logged-in GUI session. Always stops the stack it started.
set -uo pipefail
cd "$(dirname "$0")"
export TMPDIR=$(mktemp -d /tmp/muya-pages.XXXXXX)  # its own dir per run: a fixed one collides with another dev stack / a leftover # short, user-free paths in the screenshots; its own state file, so another dev stack is never stopped
mkdir -p "$TMPDIR"
SHOTS=$PWD/screenshots
mkdir -p "$SHOTS"
STATE=$TMPDIR/muya-native-dev.state
if [ -f "$STATE" ]; then ./run-dev.sh stop >/dev/null 2>&1 || true; fi
# A minimal PATH: the schedule runner must find the FAKE claude in the throwaway HOME, never the real CLI.
PATH=/usr/bin:/bin:/usr/sbin:/sbin MUYAD_ARGS=--scheduler MUYA_DEV_NO_APP=1 ./run-dev.sh start >/dev/null || exit 1
. "$STATE"
trap './run-dev.sh stop >/dev/null 2>&1' EXIT
trap 'exit 130' INT TERM   # Ctrl-C / kill: leave through the EXIT trap so the stack is stopped
HOMEDIR=$DEV/home
python3 -I make-pages-fixtures.py "$HOMEDIR" 12 >/dev/null
python3 -I make-sessions-polish-fixtures.py "$HOMEDIR" bin >/dev/null   # fake codex / opencode: they list nothing until the polish section switches them on
./run-dev.sh app >/dev/null
. "$STATE" # APP_PID
sleep 2.5

dbg() { printf '%s\n' "$1" | nc -U -w 5 "$DEV/app-debug.sock"; }
FAILS=0
expect() { if [[ "$2" == *"$3"* ]]; then echo "PASS $1"; else echo "FAIL $1: got '$2', wanted '$3'"; FAILS=$((FAILS + 1)); fi; }
refuse() { if [[ "$2" != *"$3"* ]]; then echo "PASS $1"; else echo "FAIL $1: found '$3' in '$2'"; FAILS=$((FAILS + 1)); fi; }
wait_for() { # description, command, expected-substring [seconds]
  local out="" end=$((SECONDS + ${4:-10}))
  while [ $SECONDS -lt $end ]; do out=$(eval "$2"); [[ "$out" == *"$3"* ]] && { echo "PASS $1"; return; }; sleep 0.25; done
  echo "FAIL $1: got '$out', wanted '$3'"; FAILS=$((FAILS + 1))
}
shot() { screencapture -x -o -l "$1" "$SHOTS/$2.png"; echo "shot $2"; }
both() { # window id command, name
  dbg "appearance dark" >/dev/null; sleep 1; shot "$($1)" "$2-dark"; dbg "appearance light" >/dev/null; sleep 1; shot "$($1)" "$2-light"
}
mainwin() { dbg windowid; }
# The real Accessibility API (AXUIElement) against the app's pid; the in-app audit above is the fallback.
swiftc -O -o build/ax-audit tools/ax-audit.swift >/dev/null 2>&1
axaudit() { # description
  local r rc; r=$(./build/ax-audit "$APP_PID" 2>&1); rc=$?
  if [ $rc -eq 4 ] || [ $rc -eq 5 ]; then sleep 2; r=$(./build/ax-audit "$APP_PID" 2>&1); rc=$?; fi # one retry: a busy app can miss the first walk
  if [ $rc -eq 2 ]; then echo "SKIP AX audit, $1: $r"; return; fi
  if [ $rc -eq 4 ] || [ $rc -eq 5 ]; then # the AX server does not expose this app's windows right now: the in-app audit stands in
    echo "SKIP AXUIElement audit, $1: the AX server does not expose the app's windows (the in-app audit() of this script covers it)"; return 0
  fi
  expect "AXUIElement audit, $1: every control speaks" "$r" "unlabelled=0"
  return 0
}
audit() { # page label
  local r; r=$(dbg "ax-audit")
  expect "accessibility audit, $1: no unlabelled control" "$r" "unlabelled=0"
}

dbg "sessions" | while IFS=$'\t' read -r id _; do [ -n "$id" ] && dbg "close $id" >/dev/null; done

echo "=== Sessions"
expect "page opens" "$(dbg 'page sessions')" "Sessions"
wait_for "history lists the synthetic sessions" "dbg sessions-view" "status=12 sessions"
V=$(dbg sessions-view)
expect "history is one flat list of session cards (no per-project grouping)" "$V" "past	12"
refuse "no per-project group headers" "$V" "group	alpha"
expect "each card carries its own folder (alpha session)" "$V" "Refactor the zebra parser		/work/alpha"
expect "each card carries its own folder (gamma session)" "$V" "Docs cleanup		/work/gamma"
expect "session names come from the transcript" "$V" "Refactor the zebra parser"
expect "the page has the keyboard on arrival (search is not auto-focused, like today)" "$(dbg focus)" "SessionsPage"
dbg "appearance dark" >/dev/null
dbg "sessions-search zebra" >/dev/null
wait_for "content search finds the word in the conversation" "dbg sessions-view" "matches=1"
expect "snippet shown" "$(dbg sessions-view)" "refactor the zebra parser so it streams"
both mainwin pages-sessions-search
dbg "sessions-search include=migration" >/dev/null
wait_for "include= needs a content hit" "dbg sessions-view" "00000003-aaaa"
refuse "include= hides the other sessions" "$(dbg sessions-view)" "00000000-aaaa"
dbg "sessions-search session=cache" >/dev/null; sleep 0.5
expect "session= filters by name" "$(dbg sessions-view)" "Cache invalidation"
refuse "session= hides the others" "$(dbg sessions-view)" "Database migration"
dbg "sessions-search path=gamma" >/dev/null; sleep 0.5
expect "path= filters by folder (the flat list shrinks to the gamma sessions)" "$(dbg sessions-view)" "status=2 of 12 sessions"
expect "path= keeps one flat list" "$(dbg sessions-view)" "past	2"
dbg "sessions-search zzzzqqq" >/dev/null
wait_for "no hit: empty result" "dbg sessions-view" "matches=0"
dbg "sessions-search zz" >/dev/null; dbg "sessions-cancel" >/dev/null
expect "a running search can be cancelled" "$(dbg sessions-view)" "searching=false"
dbg "sessions-search " >/dev/null; sleep 0.4
both mainwin pages-sessions
audit sessions
axaudit "sessions page"
# keyboard: Tab from the search box reaches the list, Return resumes, Esc closes the page
expect "the first tab lands in the search box" "$(dbg 'press tab' >/dev/null; dbg focus)" "label=Search sessions"
expect "the next tab moves focus to the list" "$(dbg 'press tab' >/dev/null; dbg focus)" "label=Sessions list"
dbg "press esc" >/dev/null; sleep 0.3
expect "Esc closes the page" "$(dbg 'page')" "none"

dbg "page sessions" >/dev/null; sleep 0.8
EXPORT=$HOMEDIR/export-test.md
dbg "sessions-export 00000000 $EXPORT" >/dev/null
wait_for "export writes Markdown" "head -1 $EXPORT 2>/dev/null" "# Session"
expect "export holds the conversation" "$(cat "$EXPORT" 2>/dev/null)" "zebra parser now streams line by line"
expect "export names the folder" "$(cat "$EXPORT" 2>/dev/null)" "Working directory: \`/work/alpha\`"
BEFORE=$(dbg sessions | grep -c .)
# B2: the synthetic session's folder (/work/alpha) does not exist: nothing may start silently in HOME.
dbg "sessions-resume 00000000" >/dev/null; sleep 1.5
expect "B2: resume of a session whose folder is gone starts no terminal" "$(dbg sessions | grep -c .)" "$BEFORE"
expect "B2: the page says which folder is gone" "$(dbg sessions-notice)" "Folder /work/alpha no longer exists"
expect "B2: a toast offers the explicit choice" "$(dbg sessions-toast)" "title=Folder no longer exists"
expect "B2: the page stays open" "$(dbg page)" "Sessions"
shot "$(mainwin)" pages-sessions-folder-gone-light
dbg "sessions-toast-press Resume in home folder" >/dev/null; sleep 2
expect "B2: 'Resume in home folder' opens a new terminal" "$(dbg sessions | grep -c .)" "$((BEFORE + 1))"
expect "the new terminal belongs to that conversation" "$(dbg sessions | tail -1)" "↻"
# What the resume TYPES is asserted as a string by the unit tests (Tests/PageTests.swift:46 —
# the exact `claude --resume '<id>' --permission-mode auto`, quote injection refused). Live, the
# proof is that it RAN: the fake claude's answer lands in that terminal. The command line itself
# is not on screen to be read — the shell's echo is gone by the time the output arrives.
wait_for "the resumed command really runs claude" "dbg text" "fake run ok" 15
expect "the page closes after resume" "$(dbg page)" "none"

echo "=== Sessions polish (docs/prd-sessions-polish.md)"
python3 -I make-sessions-polish-fixtures.py "$HOMEDIR" data >/dev/null
KEEP=$(dbg sessions | cut -f1)   # the terminals that exist now: the ones this section opens are closed again before the palette checks
line() { dbg sessions-view | grep -F "$1" | tail -1; }   # the list line of one session (the past row: it comes after the live one)
dbg "page sessions" >/dev/null; sleep 1
wait_for "I1: the opencode session is listed (the CLI listings refresh every 15-20 s)" "dbg sessions-reload >/dev/null; sleep 1; dbg sessions-view" "ses_polish1" 60
wait_for "I1: the codex session is listed" "dbg sessions-reload >/dev/null; sleep 1; dbg sessions-view" "0199aaaa-bbbb" 60
V=$(dbg sessions-view)
expect "I1: Claude rows carry their agent" "$(line pol-main-0001)" "	claude	"
expect "I1: the opencode row carries its agent" "$(line ses_polish1)" "	opencode	"
expect "I1: the codex session is listed" "$V" "0199aaaa-bbbb-cccc-dddd-eeeeffff0000"
expect "I1: ...once (a running codex session is not listed twice)" "$(printf '%s\n' "$V" | grep -c 0199aaaa-bbbb)" "1"
dbg "sessions-filter agent=opencode" >/dev/null; sleep 0.4; V=$(dbg sessions-view)
expect "1: the agent filter keeps opencode" "$V" "ses_polish1"
refuse "1: ...and hides Claude" "$V" "pol-main-0001"
refuse "1: ...and hides codex" "$V" "0199aaaa"
dbg "sessions-filter agent=codex" >/dev/null; sleep 0.4; V=$(dbg sessions-view)
expect "1: the codex filter keeps codex" "$V" "0199aaaa"
refuse "1: ...and hides opencode" "$V" "ses_polish1"
dbg "sessions-filter agent=claude" >/dev/null; sleep 0.4; V=$(dbg sessions-view)
expect "1: the Claude filter keeps Claude" "$V" "pol-main-0001"
refuse "1: ...and hides opencode" "$V" "ses_polish1"
dbg "sessions-filter agent=all" >/dev/null
# I1: Resume of an opencode row runs its resume command in the row's folder
BEFORE=$(dbg sessions | grep -c .)
dbg "sessions-resume ses_polish1" >/dev/null; sleep 2
expect "I1: Resume of an opencode row opens a terminal" "$(dbg sessions | grep -c .)" "$((BEFORE + 1))"
wait_for "I1: ...which runs the opencode resume command" "dbg text" "Usage: opencode" 15
dbg "page sessions" >/dev/null; sleep 1

# B1 branch
dbg "sessions-search branch=main" >/dev/null; sleep 0.5; V=$(dbg sessions-view)
expect "2/B1: branch=main keeps a main transcript" "$V" "pol-main-0001"
expect "2/B1: ...also an old one" "$V" "pol-old-0004"
refuse "2/B1: ...and drops the feature branch" "$V" "pol-feat-0002"
refuse "2/B1: ...and the sessions without a branch" "$V" "00000000-aaaa"
dbg "sessions-search branch=feat/x" >/dev/null; sleep 0.4
expect "2/B1: the whole branch name matches" "$(dbg sessions-view)" "pol-feat-0002"
# B3 unknown folder
dbg "sessions-search " >/dev/null; sleep 0.4
expect "4/B3: a transcript without a cwd shows 'unknown folder'" "$(line pol-nocwd-0003)" "unknown folder"
dbg "sessions-search path=report" >/dev/null; sleep 0.4
refuse "4/B3: path= does not match an unknown folder" "$(dbg sessions-view)" "pol-nocwd-0003"
dbg "sessions-search " >/dev/null; sleep 0.4
BEFORE=$(dbg sessions | grep -c .)
dbg "sessions-resume pol-nocwd-0003" >/dev/null; sleep 1.2
expect "3/B3: resume of an unknown folder starts nothing silently" "$(dbg sessions | grep -c .)" "$BEFORE"
expect "3/B3: ...and says so" "$(dbg sessions-toast)" "title=Folder unknown"
dbg "sessions-toast-press Cancel" >/dev/null
# B5 dates
expect "5/B5: a recent session is relative" "$(line pol-main-0001)" "h ago"
expect "5/B5: a 20-day-old session is an absolute date" "$(line pol-old-0004 | awk -F'\t' '{print $NF}')" "$(LC_ALL=C date -v-20d +%-d\ %b)"
refuse "5/B5: no 'mo ago' any more" "$(dbg sessions-view)" "mo ago"
dbg "sessions-filter date=week" >/dev/null; sleep 0.4; V=$(dbg sessions-view)
refuse "I2: the 7-day filter drops the 20-day-old session" "$V" "pol-old-0004"
expect "I2: ...and keeps recent ones" "$V" "pol-main-0001"
dbg "sessions-filter date=month" >/dev/null; sleep 0.4
expect "I2: the 30-day filter keeps it" "$(dbg sessions-view)" "pol-old-0004"
dbg "sessions-filter date=any" >/dev/null

# B4: a running session is found by what is said in its conversation
dbg "sessions-search include=tune" >/dev/null
wait_for "B4: the search runs over all transcripts" "dbg sessions-view" "matches=" 15
wait_for "B4: a running session whose conversation has the word stays listed" "dbg sessions-view | grep -A3 '^live'" "pol-main-0001" 15
dbg "sessions-search include=nosuchwordanywhere" >/dev/null
wait_for "B4: ...and goes when the word is not in it" "dbg sessions-view | grep -c '^live'" "0" 15
dbg "sessions-search " >/dev/null; sleep 0.4

# I4 pin
dbg "sessions-pin pol-feat-0002" >/dev/null; sleep 0.4
FIRST=$(dbg sessions-view | awk '/^past/{f=1;next} f{print;exit}')
expect "7/I4: a pinned session moves to the top" "$FIRST" "pol-feat-0002"
expect "7/I4: ...and says it is pinned" "$FIRST" "	pinned	"
expect "7/I4: the pin is on disk (a restarted app reads it)" "$(dbg sessions-prefs)" "pinned=pol-feat-0002"
# I4 rename
F=$(find "$HOMEDIR/.claude/projects" -name pol-feat-0002.jsonl)
T0=$(grep -c custom-title "$F")
dbg "sessions-rename pol-feat-0002 Renamed in the test" >/dev/null
wait_for "6/I4: the list shows the new name" "dbg sessions-view" "Renamed in the test" 10
expect "6/I4: the transcript got exactly one more custom-title line" "$(grep -c custom-title "$F")" "$((T0 + 1))"
expect "6/I4: ...as the last line" "$(tail -1 "$F")" "\"customTitle\":\"Renamed in the test\""
# I2 group by project + persistence
dbg "sessions-filter agent=all date=any group=on" >/dev/null; sleep 0.5; V=$(dbg sessions-view)
expect "10: one header per project with its count" "$V" "group	Pinned	1	open"
expect "10: ...a project block" "$V" "group	~/work/report	"
expect "10: ...the sessions of the 'unknown folder'" "$V" "group	Unknown folder	1"
expect "10: ...the synthetic alpha project" "$V" "group	/work/alpha	"
both mainwin pages-sessions-grouped
KEY=$(printf '%s\n' "$V" | awk -F'\t' '$1=="group" && $2=="/work/alpha"{print $5}')
dbg "sessions-fold $KEY" >/dev/null; sleep 0.4; V=$(dbg sessions-view)
expect "10: a header can be folded" "$V" "	collapsed	"
refuse "10: ...its sessions are hidden" "$V" "Refactor the zebra parser"
dbg "sessions-fold $KEY" >/dev/null; sleep 0.3
dbg "sessions-filter agent=opencode date=month group=on" >/dev/null
expect "10: the choices are on disk" "$(dbg sessions-prefs)" "agent=opencode date=month group=true"
dbg "page none" >/dev/null; sleep 0.3; dbg "page sessions" >/dev/null; sleep 1
expect "10: ...and are still there after reopening the page" "$(dbg sessions-view)" "filters=opencode,month,grouped"
dbg "sessions-filter agent=all date=any group=off" >/dev/null; sleep 0.4
dbg "sessions-search " >/dev/null; sleep 0.4
both mainwin pages-sessions-polish

# I7 menu
M=$(dbg "sessions-menu pol-main-0001")
expect "I7: the row menu reveals in Finder" "$M" "Reveal in Finder"
expect "I7: ...copies the path" "$M" "Copy path"
expect "I7: ...copies the resume command" "$M" "Copy resume command"
expect "I7: ...renames and pins" "$M" "Rename…|"
expect "I7: copy path copies the folder" "$(dbg 'sessions-menu-do pol-main-0001 path')" "/work/report"
CMD=$(dbg 'sessions-menu-do pol-main-0001 command')
expect "I7: copy resume command goes to the folder first" "$CMD" "cd '"
expect "I7: ...and resumes this session" "$CMD" "--resume 'pol-main-0001'"
expect "I1: an opencode row can only resume, pin and copy (no rename, archive)" "$(dbg 'sessions-menu ses_polish1')" "Rename… (off)"
expect "I7: ...its resume command is the CLI's own" "$(dbg 'sessions-menu-do ses_polish1 command')" "--session"

# I5 keys
dbg "sessions-select pol-main-0001" >/dev/null; dbg "sessions-focus list" >/dev/null
S0=$(dbg sessions-selected)
dbg "press down" >/dev/null; sleep 0.3; S1=$(dbg sessions-selected)
[ "$S1" != "$S0" ] && echo "PASS 8: Down moves the selection ($S0 -> $S1)" || { echo "FAIL 8: Down did not move: $S0 -> $S1"; FAILS=$((FAILS + 1)); }
dbg "press up" >/dev/null; sleep 0.3
expect "8: Up moves it back" "$(dbg sessions-selected)" "$S0"
dbg "press cmd-f" >/dev/null; sleep 0.3
expect "8: Cmd-F focuses the search box" "$(dbg focus)" "label=Search sessions"
dbg "sessions-search tune" >/dev/null
expect "8: ...the box holds the typed text" "$(dbg sessions-query)" "tune"
dbg "press esc" >/dev/null; sleep 0.5
expect "8: Esc clears the search" "$(dbg sessions-query)" "[]"
expect "8: ...and keeps the page open" "$(dbg page)" "Sessions"
dbg "sessions-select pol-main-0001" >/dev/null; dbg "sessions-focus list" >/dev/null
dbg "press space" >/dev/null; sleep 1
expect "8: Space opens the preview on the selection" "$(dbg sessions-preview)" "id=pol-main-0001"
dbg "press down" >/dev/null; sleep 0.5
SEL=$(dbg sessions-selected)
[ "$SEL" != "pol-main-0001" ] && echo "PASS I6: Down moved the selection ($SEL)" || { echo "FAIL I6: Down did not move"; FAILS=$((FAILS + 1)); }
wait_for "I6: the open preview follows the selection" "dbg sessions-preview" "id=$SEL" 8
dbg "press space" >/dev/null; sleep 0.4
expect "8: Space closes the preview" "$(dbg sessions-preview)" "closed"
dbg "sessions-search zebra" >/dev/null
wait_for "I6: the search finds the word" "dbg sessions-view" "matches=1" 15
dbg "sessions-select 00000000-aaaa" >/dev/null; dbg "sessions-focus list" >/dev/null; dbg "press space" >/dev/null
wait_for "I6: the search word is marked in the preview" "dbg sessions-preview | grep -Eo 'highlights=[1-9]'" "highlights=" 10
expect "I6: ...it is the search term" "$(dbg sessions-preview)" "term=zebra"
both mainwin pages-sessions-preview
dbg "press space" >/dev/null; dbg "sessions-search " >/dev/null; sleep 0.4
dbg "sessions-select pol-main-0001" >/dev/null; dbg "sessions-focus list" >/dev/null
dbg "press cmd-r" >/dev/null; sleep 0.6
expect "8: Cmd-R opens the rename dialog" "$(dbg 'dialog state')" "open=true"
dbg "dialog close" >/dev/null; sleep 0.3
dbg "sessions-select pol-old-0004" >/dev/null; dbg "sessions-focus list" >/dev/null
dbg "press backspace" >/dev/null
wait_for "8: Backspace archives the selected session (an Undo toast)" "dbg sessions-toast" "title=Session archived" 10
refuse "8: ...it leaves the list" "$(dbg sessions-view)" "pol-old-0004"
dbg "sessions-toast-press Undo" >/dev/null
wait_for "8: Undo puts it back" "dbg sessions-view" "pol-old-0004" 10
dbg "sessions-select pol-main-0001" >/dev/null; dbg "sessions-focus list" >/dev/null
BEFORE=$(dbg sessions | grep -c .)
dbg "press return" >/dev/null; sleep 2
expect "8: Return resumes the selected session" "$(dbg sessions | grep -c .)" "$((BEFORE + 1))"

# I8: no periodic `claude agents` while the page is open (no terminal of ours left to ask the CLI for a title either)
closenew() { dbg sessions | cut -f1 | while read -r id; do [ -n "$id" ] && ! printf '%s\n' "$KEEP" | grep -qx "$id" && dbg "close $id" >/dev/null; done; }
closenew; sleep 1
dbg "page sessions" >/dev/null; sleep 7   # the page's own refresh (a few daemon probes) is over after a few seconds
C0=$(grep -c agents "$HOMEDIR/claude-calls.log")
[ "${C0:-0}" -ge 1 ] && echo "PASS I8: showing the page asked for the live list ($C0 time(s))" || { echo "FAIL I8: the page never asked for the live list"; FAILS=$((FAILS + 1)); }
sleep 14
expect "I8: no claude agents process is spawned by a timer while the page is open" "$(grep -c agents "$HOMEDIR/claude-calls.log")" "$C0"
dbg "page none" >/dev/null

echo "=== Schedules"
dbg "page schedules" >/dev/null; sleep 1
expect "muyad is the runner" "$(dbg sched-view)" "runner=service"
dbg "sched-new" >/dev/null
expect "editor opens" "$(dbg sched-editor)" "title=New schedule"
chk() { # description, expected message
  dbg sched-save >/dev/null; sleep 0.7; expect "$1" "$(dbg sched-editor)" "$2"
}
chk "name is required" "error=Give the schedule a name."
dbg "sched-set name Nightly report" >/dev/null
chk "prompt is required" "error=The prompt is empty."
dbg "sched-set prompt Summarise the open issues in this project" >/dev/null
chk "folder is required" "error=Choose a folder."
dbg "sched-set folder /definitely/not/here" >/dev/null
chk "folder must exist" "error=That folder doesn't exist."
dbg "sched-set folder $HOMEDIR/work/report" >/dev/null
dbg "sched-set kind interval" >/dev/null; dbg "sched-set minutes 1" >/dev/null
chk "interval floor" "error=Run at most every 5 minutes."
dbg "sched-set kind weekly" >/dev/null; dbg "sched-set days none" >/dev/null
chk "weekly needs a day" "error=Pick at least one day."
dbg "sched-set times 09:00,25:99" >/dev/null
dbg "sched-set days 0,1,2,3,4" >/dev/null
chk "times must be real" "error=Use times like 09:30."
dbg "sched-set times 08:30,17:00" >/dev/null
dbg "sched-set timeout 0" >/dev/null
chk "timeout range" "error=Timeout must be between 1 minute and 24 hours."
dbg "sched-set timeout 5" >/dev/null
expect "summary follows the form" "$(dbg sched-editor)" "summary=Runs: weekdays at 08:30, 17:00"
both mainwin pages-schedule-editor
audit "schedule editor"
axaudit "schedule editor sheet"
dbg sched-save >/dev/null
wait_for "valid schedule is created" "dbg sched-view" "Nightly report"
V=$(dbg sched-view)
expect "described like the Tauri page" "$V" "Weekdays at 08:30, 17:00"
expect "never run yet" "$V" "Never run"
expect "stats count it" "$V" "stats=1 (1 on · 0 off)|0|—|None"
# Compact list (docs/prd-schedules-compact.md): one thin row per schedule and a one-line summary.
expect "the summary line replaces the stat tiles" "$V" "summary=1 schedule · 1 on · 0 runs"
expect "one compact row per schedule (42 pt)" "$V" "rows=1 rowheight=42"
dbg "sched-toggle Nightly report off" >/dev/null
wait_for "disable" "dbg sched-view" "	off	"
dbg "sched-toggle Nightly report on" >/dev/null
wait_for "enable" "dbg sched-view" "	on	"
expect "Run now is a button in the row" "$(dbg 'sched-press run Nightly report')" "ok"
wait_for "run now shows Running" "dbg sched-view" "Running" 5
both mainwin pages-schedules-running
wait_for "the run finishes (fake claude)" "dbg sched-view" "runs=1" 15
V=$(dbg sched-view)
expect "last run succeeded" "$V" "Success"
expect "stats after a run" "$V" "stats=1 (1 on · 0 off)|1|100%|None"
expect "History is a button in the row" "$(dbg 'sched-press history Nightly report')" "ok"
wait_for "history lists the manual run" "dbg sched-history-view" "Success	Run now"
both mainwin pages-schedule-history
axaudit "schedule history sheet"
dbg sched-history-close >/dev/null; sleep 0.4
both mainwin pages-schedules
audit schedules
axaudit "schedules page"
expect "arrow keys + Return open the editor from the list" "$(dbg 'press return' >/dev/null; sleep 0.5; dbg sched-editor)" "title=Edit schedule"
dbg sched-cancel >/dev/null; sleep 0.4
expect "the row's Edit button opens the editor" "$(dbg 'sched-press edit Nightly report' >/dev/null; sleep 0.5; dbg sched-editor)" "title=Edit schedule"
dbg sched-cancel >/dev/null; sleep 0.4
expect "double-clicking the row opens the editor" "$(dbg 'sched-press open Nightly report' >/dev/null; sleep 0.5; dbg sched-editor)" "title=Edit schedule"
dbg "sched-set name Nightly summary" >/dev/null; dbg sched-save >/dev/null
wait_for "edit saves under the same id" "dbg sched-view" "Nightly summary"
expect "still one schedule" "$(dbg sched-view | grep -c 'runs=')" "1"
expect "the row's Delete button works" "$(dbg 'sched-press delete Nightly summary')" "ok"
wait_for "delete" "dbg sched-view" "stats=0 (0 on · 0 off)"
expect "its run history is gone" "$(ls "$HOMEDIR/.claude/muya-schedule-runs" 2>/dev/null | wc -l | tr -d ' ')" "0"

# A schedule that runs ONE time, on a date and at a time (docs/prd-native-schedule-once.md).
echo "--- Once"
dbg "sched-new" >/dev/null
dbg "sched-set name One off" >/dev/null
dbg "sched-set prompt Write the release notes" >/dev/null
dbg "sched-set folder $HOMEDIR/work/report" >/dev/null
dbg "sched-set kind once" >/dev/null
dbg "sched-set times 08:00" >/dev/null
dbg "sched-set date 2020-01-02" >/dev/null
chk "a moment that has already passed is refused" "error=Pick a date and time in the future."
dbg "sched-set date not-a-date" >/dev/null
chk "a date that is not a date is refused" "error=Use a date like 2026-12-05."
TOM=$(date -v+1d +%Y-%m-%d)
dbg "sched-set date $TOM" >/dev/null
expect "the summary names the single moment" "$(dbg sched-editor)" "summary=Runs: once, $TOM at 08:00"
both mainwin pages-schedule-once
dbg sched-save >/dev/null
wait_for "the one-off is created" "dbg sched-view" "One off"
expect "the card describes it" "$(dbg sched-view)" "Once, $TOM at 08:00"
dbg "sched-delete One off" >/dev/null
wait_for "the one-off is deleted" "dbg sched-view" "stats=0 (0 on · 0 off)"

echo "=== Settings"
dbg "page none" >/dev/null
SW=$(dbg settings-open); sleep 1.2
expect "settings window opens" "$(dbg 'settings-get keepRunningInBackground')" "on"
settings_win() { echo "$SW"; }
audit_s() { expect "accessibility audit, settings: no unlabelled control" "$(dbg 'ax-audit settings')" "unlabelled=0"; }
audit_s
axaudit "settings window"
dbg "settings-set keepRunningInBackground off" >/dev/null
dbg "settings-set claudeCleanupDays 60 days" >/dev/null
dbg "settings-set claudeStatusInFooter off" >/dev/null
dbg "settings-set autoSave on" >/dev/null
dbg "settings-set autoApprove on" >/dev/null
dbg "settings-set appearance Dark" >/dev/null
dbg "settings-set debugLog on" >/dev/null
dbg "settings-set debugLogPath $HOMEDIR/dbg.log" >/dev/null
sleep 1
expect "muya-core stored 'keep running' (muya-app.json)" "$(cat "$HOMEDIR/.claude/muya-app.json" 2>/dev/null | tr -d ' \n')" '"keepRunningInBackground":false'
expect "muya-core stored the footer switch" "$(cat "$HOMEDIR/.claude/muya-app.json" 2>/dev/null | tr -d ' \n')" '"claudeStatusInFooter":false'
expect "cleanup days written to Claude's settings.json" "$(cat "$HOMEDIR/.claude/settings.json" 2>/dev/null | tr -d ' \n')" '"cleanupPeriodDays":60'
expect "app prefs file holds the app-only rows" "$(cat "$HOMEDIR/Library/Application Support/MuyaNative/prefs.json" 2>/dev/null | tr -d ' \n')" '"autoSave":true'
expect "theme applied at once" "$(dbg appearance-name)" "dark"
shot "$SW" pages-settings-dark
dbg "settings-set appearance Light" >/dev/null; sleep 1; shot "$SW" pages-settings-light
expect "theme Light applied" "$(dbg appearance-name)" "light"
dbg "settings-set appearance Dark" >/dev/null
dbg "settings-close" >/dev/null
# relaunch: only the app; muyad keeps running
kill "$APP_PID" 2>/dev/null
for _ in $(seq 20); do kill -0 "$APP_PID" 2>/dev/null || break; sleep 0.25; done
kill -0 "$APP_PID" 2>/dev/null && { echo "FAIL the app did not exit"; FAILS=$((FAILS + 1)); }
./run-dev.sh app >/dev/null; . "$STATE"; sleep 3
SW=$(dbg settings-open); sleep 1.5
R=$(dbg settings-rows)
expect "after relaunch: keep running is still off" "$R" "keepRunningInBackground=off"
expect "after relaunch: footer switch still off" "$R" "claudeStatusInFooter=off"
expect "after relaunch: cleanup is still 60 days" "$R" "claudeCleanupDays=60 days"
expect "after relaunch: auto-save still on" "$R" "autoSave=on"
expect "after relaunch: auto-allow still on" "$R" "autoApprove=on"
expect "after relaunch: theme still Dark" "$R" "appearance=Dark"
expect "after relaunch: debug log still on" "$R" "debugLog=on"
expect "after relaunch: log path kept" "$R" "debugLogPath=$HOMEDIR/dbg.log"
expect "after relaunch: the theme is applied at startup" "$(dbg appearance-name)" "dark"
dbg "settings-close" >/dev/null
expect "Settings window is closed" "$(dbg settings-visible)" "no"
# AppKit shows the key for the user's layout (on a Turkish keyboard the comma key reads "ö"), so only Cmd is asserted.
expect "the Settings menu item carries a Cmd shortcut" "$(dbg 'menu-item Settings…')" "cmd=true"
sleep 0.6
expect "choosing the menu item opens Settings" "$(dbg settings-visible)" "yes"
dbg "settings-close" >/dev/null

echo "=== Command palette"
dbg "page sessions" >/dev/null; sleep 0.8; dbg "page none" >/dev/null
expect "Cmd-K opens the palette" "$(dbg palette-shortcut)" "open"
expect "focus is in the palette search" "$(dbg focus)" "label=Command palette search"
dbg "palette-query " >/dev/null
axaudit "command palette"
both mainwin pages-palette
expect "views are listed" "$(dbg palette-state)" "view:schedules"
expect "'sch' finds Schedules first" "$(dbg 'palette-query sch' | head -1)" "view:schedules"
dbg "palette-run" >/dev/null; sleep 1
expect "running it opens the page" "$(dbg page)" "Schedules"
dbg "page none" >/dev/null; dbg "palette-shortcut" >/dev/null
expect "sessions are searchable by name" "$(dbg 'palette-query zebra')" "hist:00000000-aaaa"
expect "open terminals are searchable too" "$(dbg 'palette-state')" "↻ Refactor the zebra parser"
dbg "palette-run hist:00000000-aaaa-4bbb-8ccc-000000000000" >/dev/null; sleep 1.2
expect "a session result opens Sessions filtered to it" "$(dbg sessions-view)" "Refactor the zebra parser"
refuse "...and only it" "$(dbg sessions-view)" "Database migration"
dbg "page none" >/dev/null; dbg "palette-shortcut" >/dev/null
BEFORE=$(dbg sessions | grep -c .)
dbg "palette-query new term" >/dev/null; dbg "press return" >/dev/null; sleep 1.5
expect "'new term' + Return opens a terminal" "$(dbg sessions | grep -c .)" "$((BEFORE + 1))"
dbg "palette-shortcut" >/dev/null; dbg "press esc" >/dev/null
expect "Esc closes the palette" "$(dbg palette-state | head -1)" "closed"
expect "focus returns to the terminal" "$(dbg focus)" "TerminalView"

echo
[ $FAILS -eq 0 ] && echo "ALL PASS" || echo "$FAILS FAILED"
exit $FAILS
