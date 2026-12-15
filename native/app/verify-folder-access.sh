#!/usr/bin/env bash
# muya-verify: gui
# Folder access (docs/prd-folder-access.md, app half): the offer rule on screen, the order of the probes, what an idle app never does,
# Ask again and its fallback, the Settings pills, the FDA ordering, the real wire in a throwaway stack. Own throwaway HOME and sockets;
# no probe, no tccutil and no listing ever touches the real home: the stack is not a real install, the daemons and the app are
# inert (skipped) and only an injected prober or runner returns results.
#
#   FA_RELEASE_CHECK=0   skip the release-build part of AC17 (it builds the app a second time)
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
NATIVE=$(cd .. && pwd)
ROOT=$(cd ../.. && pwd)
. ./lib-hooks-daemons.sh
WORK=$(mktemp -d /tmp/muya-fa.XXXXXX); export TMPDIR=$WORK
# The host's own opencode can hang on `session list` (muyad's upgrade.status then never answers); a stand-in answers at once.
mkdir -p "$WORK/shim"; printf '#!/bin/sh\ncase "$1" in --version) echo 0.0.0-test ;; session) echo "[]" ;; esac\nexit 0\n' > "$WORK/shim/opencode"; chmod +x "$WORK/shim/opencode"
export PATH="$WORK/shim:$PATH"
SHOTS=$HERE/build; mkdir -p "$SHOTS"
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
ensure_hooks_daemons "$BIN" "$NATIVE" || exit 1
trap './run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM
# Forces "real install" for the offer rules only (the probes themselves stay inert in a hooks build).
export MUYA_TEST_FOLDER_ACCESS=1
./run-dev.sh start >/dev/null || exit 1
. "$TMPDIR/muya-native-dev.state"
dbg() { printf '%s\n' "$1" | nc -U -w 20 "$DEV/app-debug.sock"; }
wait_debug() { for _ in $(seq 100); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && return 0; sleep 0.2; done; return 1; }
fails=0
ok() { echo "PASS $1"; }
no() { echo "FAIL $1"; fails=$((fails + 1)); }
field() { printf '%s\n' "$1" | tr ' ' '\n' | sed -n "s/^$2=//p" | head -1; }
st() { field "$(dbg folder-access-state)" "$1"; }
wait_st() { # key value seconds
  for _ in $(seq $(($3 * 5))); do [ "$(st "$1")" = "$2" ] && return 0; sleep 0.2; done; return 1; }
expect() { # name actual wanted
  [ "$2" = "$3" ] && ok "$1" || no "$1 (got '$2', wanted '$3')"; }
shot() { dbg "$1" >/dev/null 2>&1; sleep 0.7; screencapture -x -o -l "$(dbg windowid)" "$SHOTS/$2.png" && echo "shot $SHOTS/$2.png"; }
restart_app() {
  dbg folder-access-flush >/dev/null; sleep 0.5
  local pid; pid=$(sed -n 's/^APP_PID=//p' "$TMPDIR/muya-native-dev.state")
  case "$(ps -o command= -p "$pid" 2>/dev/null)" in *MuyaNative*) kill "$pid"; for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done ;; esac
  ./run-dev.sh app >/dev/null; . "$TMPDIR/muya-native-dev.state"
  wait_debug || { no "app came back"; return 1; }
  wait_st ptyd speaks 20 || no "ptyd speaks 1.5 after the restart ($(st ptyd))"
  sleep 1.5
}
sim_all() { # status  (every probe answers it)
  for f in documents desktop downloads; do for p in ptyd muyad app; do dbg "folder-access-sim $f $p $1 com.test.$p" >/dev/null; done; done; }
set_all() { for f in documents desktop downloads; do dbg "folder-access-set $f $1 ${2:-}" >/dev/null; done; }
quiet() { dbg "folder-access-reset" >/dev/null; dbg "folder-access-runner fail" >/dev/null; }

wait_debug || { echo "FAIL the app did not come up"; exit 1; }
dbg "appearance dark" >/dev/null
wait_st ptyd speaks 20 && ok "the stack's ptyd speaks protocol 1.5 (upgrade.status)" || no "ptyd availability: $(st ptyd)"
sleep 1.5

echo "=== AC10 / AC28: first run shows the card; Continue over the real wire"
expect "AC10 positive control: key unset, card shown on this launch" "$(st card) $(st offered)" "shown 0"
dbg "appearance dark" >/dev/null; sleep 0.5; dbg "folder-access-snap $SHOTS/folder-access-card-dark.png" >/dev/null; echo "shot folder-access-card-dark.png"
dbg "appearance light" >/dev/null; sleep 0.5; dbg "folder-access-snap $SHOTS/folder-access-card-light.png" >/dev/null; echo "shot folder-access-card-light.png"
dbg "appearance dark" >/dev/null
dbg "folder-access-reset" >/dev/null
dbg "folder-access-click card continue" >/dev/null
wait_st running 0 20 || no "the pass ended"
R=$(dbg folder-access-results)
echo "results: $R"
expect "AC28 ptyd documents: skipped + its compile-time id" "$(printf '%s' "$R" | tr ',' '\n' | grep '^documents/ptyd=')" "documents/ptyd=skipped:com.staunch.muya.ptyd"
expect "AC28 muyad documents: skipped + its compile-time id" "$(printf '%s' "$R" | tr ',' '\n' | grep '^documents/muyad=')" "documents/muyad=skipped:com.staunch.muya.muyad"
expect "AC28 app documents: skipped, no id" "$(printf '%s' "$R" | tr ',' '\n' | grep '^documents/app=')" "documents/app=skipped:"
expect "AC28 all nine answers are skipped (inert default)" "$(printf '%s' "$R" | tr ',' '\n' | grep -c '=skipped:')" "9"
expect "AC10: Continue set the key" "$(st offered)" "1"
expect "AC8 positive control: Continue made nine prober calls" "$(st probes)" "9"
# AC28 positive control: the same run with an injected prober returns the injected statuses
sim_all granted; dbg "folder-access-sim documents ptyd denied com.inj.ptyd" >/dev/null
dbg "folder-access-reset" >/dev/null; dbg "folder-access-click card continue" >/dev/null
wait_st running 0 20
R=$(dbg folder-access-results)
expect "AC28 positive control: injected statuses come back" "$(printf '%s' "$R" | tr ',' '\n' | grep '^documents/ptyd=' | tail -1)" "documents/ptyd=denied:com.inj.ptyd"
expect "the injected pass wrote Denied for Documents and Allowed for the rest" "$(dbg folder-access-prefs | sed 's/ offered.*//')" "documents=denied/passed=1 desktop=granted/passed=1 downloads=granted/passed=1"
dbg "folder-access-sim clear" >/dev/null
dbg "folder-access-click card notnow" >/dev/null
expect "Not now closes the card" "$(st card)" "hidden"

echo "=== AC9: the order of the probes, one at a time"
set_all notAsked; dbg "folder-access-sim clear" >/dev/null; sim_all granted
dbg "folder-access-sim documents ptyd hold com.test.ptyd" >/dev/null
dbg "folder-access-reset" >/dev/null
dbg "folder-access-show" >/dev/null
dbg "folder-access-click card continue" >/dev/null; sleep 1
expect "AC9 while the first probe is held, no second call starts" "$(dbg folder-access-log)" "documents/ptyd"
expect "the row reads the waiting text" "$(st cardNotes | tr ',' '\n' | grep '^documents=')" "documents=Waiting_for_your_answer_in_the_macOS_dialog"
W=$(st cardNoteWidth | tr ',' '\n' | sed -n 's/^documents=//p')
[ "${W:--1}" -ge 80 ] && ok "the waiting note spans the row (${W}% of its width)" || no "the waiting note is too narrow (${W:-?}% of the row)"
dbg "appearance light" >/dev/null; sleep 0.4; W=$(st cardNoteWidth | tr ',' '\n' | sed -n 's/^documents=//p'); dbg "folder-access-snap $SHOTS/folder-access-card-waiting-light.png" >/dev/null
dbg "appearance dark" >/dev/null; sleep 0.4; dbg "folder-access-snap $SHOTS/folder-access-card-waiting-dark.png" >/dev/null
[ "${W:--1}" -ge 80 ] && ok "light theme: the waiting note spans the row (${W}%)" || no "light theme: waiting note too narrow (${W:-?}%)"
dbg "folder-access-release documents ptyd granted com.test.ptyd" >/dev/null
wait_st running 0 20
expect "AC9 the recorded sequence" "$(dbg folder-access-log)" "documents/ptyd,documents/muyad,documents/app,desktop/ptyd,desktop/muyad,desktop/app,downloads/ptyd,downloads/muyad,downloads/app"
expect "with every folder granted the primary button is Done" "$(st cardPrimary)" "Done"
dbg "folder-access-click card done" >/dev/null
expect "Done closes the card" "$(st card)" "hidden"
dbg "folder-access-sim clear" >/dev/null

echo "=== AC10 / AC8: nothing probes on its own"
dbg "folder-access-forget" >/dev/null
restart_app
expect "AC10 positive control after the restart: key unset, the card shows again" "$(st card)" "shown"
dbg "folder-access-click card notnow" >/dev/null
expect "AC10 Not now sets the key" "$(st offered)" "1"
restart_app
expect "AC10 the card is not shown on the next launch (Not now)" "$(st card)" "hidden"
dbg "folder-access-forget" >/dev/null; restart_app
dbg "folder-access-click card continue" >/dev/null; wait_st running 0 20
dbg "folder-access-click card notnow" >/dev/null
restart_app
expect "AC10 the card is not shown on the next launch (Continue)" "$(st card)" "hidden"
for s in notAsked granted denied unknown; do
  set_all "$s"; dbg "folder-access-reset" >/dev/null
  for _ in 1 2 3; do dbg "folder-access-activate" >/dev/null; sleep 0.3; done
  expect "AC8 stored $s, card and Settings closed: zero prober calls, zero runner calls" "$(dbg folder-access-log) $(dbg folder-access-runs)" "- -"
done

echo "=== AC11: ptyd too old defers the card; the sync shows it once ptyd speaks"
dbg "folder-access-forget" >/dev/null
dbg "folder-access-ptyd tooold" >/dev/null; dbg "folder-access-sync" >/dev/null; sleep 0.5
expect "AC11 ptyd unavailable: card hidden" "$(st card)" "hidden"
expect "AC11 ptyd unavailable: key stays unset" "$(st offered)" "0"
dbg "folder-access-ptyd speaks" >/dev/null; dbg "folder-access-sync" >/dev/null; sleep 0.5
expect "AC11 positive control: ptyd speaks 1.5, the sync shows the card in the same run" "$(st card)" "shown"
dbg "folder-access-click card notnow" >/dev/null

echo "=== AC15: the Folder access card and the Full Disk Access card never meet"
export MUYA_TEST_FDA=1; restart_app   # from here on the Full Disk Access step may be offered too
dbg "fda-click notnow" >/dev/null 2>&1; dbg "folder-access-click card notnow" >/dev/null 2>&1; dbg "fda-click notnow" >/dev/null 2>&1
fda_reset() { dbg "folder-access-fda-undismiss" >/dev/null; dbg "fda-set denied" >/dev/null; }
dbg "folder-access-forget" >/dev/null; fda_reset; dbg "folder-access-ptyd speaks" >/dev/null; dbg "folder-access-sync" >/dev/null; sleep 0.5
expect "AC15 both due: Folder access first, FDA waits" "$(st card) $(st fda)" "shown hidden"
dbg "folder-access-click card notnow" >/dev/null; sleep 0.5
expect "AC15 after Not now the FDA card follows, never together" "$(st card) $(st fda)" "hidden shown"
dbg "fda-click notnow" >/dev/null
dbg "folder-access-forget" >/dev/null; fda_reset; dbg "folder-access-ptyd tooold" >/dev/null; dbg "folder-access-sync" >/dev/null; sleep 0.5
expect "AC15 Folder access deferred: the FDA card still shows" "$(st card) $(st fda)" "hidden shown"
dbg "fda-click notnow" >/dev/null
dbg "folder-access-ptyd speaks" >/dev/null
dbg "folder-access-set documents notAsked" >/dev/null   # (key stays unset from forget) offered flag is set by the card only
dbg "folder-access-forget" >/dev/null; dbg "folder-access-mark-offered" >/dev/null; fda_reset; dbg "folder-access-sync" >/dev/null; sleep 0.5
expect "AC15 positive control: only FDA due, the FDA card shows" "$(st card) $(st fda)" "hidden shown"
dbg "fda-click notnow" >/dev/null

echo "=== AC19 / AC33: re-reads only while the card or Settings is visible"
reset_probe_state() { dbg "folder-access-reset" >/dev/null; }
dbg "folder-access-set documents granted" >/dev/null; dbg "folder-access-set desktop denied" >/dev/null; dbg "folder-access-set downloads notAsked" >/dev/null
reset_probe_state; dbg "folder-access-activate" >/dev/null; sleep 0.5
expect "AC19 positive control: window closed, zero calls" "$(dbg folder-access-log)" "-"
dbg "settings-open" >/dev/null; sleep 1; reset_probe_state
dbg "folder-access-activate" >/dev/null; sleep 1.5
expect "AC19 Settings open: granted and denied folders are re-probed, nothing else" "$(dbg folder-access-log)" "documents/ptyd,documents/muyad,documents/app,desktop/ptyd,desktop/muyad,desktop/app"
dbg "folder-access-set documents unknown" >/dev/null; dbg "folder-access-set desktop notAsked" >/dev/null; dbg "folder-access-set downloads denied passive" >/dev/null
reset_probe_state; dbg "folder-access-activate" >/dev/null; sleep 1
expect "AC19 / AC33 unknown, notAsked and a passively recorded denied: zero calls" "$(dbg folder-access-log)" "-"

echo "=== AC14: the Settings pills"
dbg "folder-access-set documents granted" >/dev/null; dbg "folder-access-set desktop denied" >/dev/null; dbg "folder-access-set downloads notAsked" >/dev/null
sleep 0.5
expect "AC14 Allowed / Denied / Not asked" "$(st pills)" "documents=Allowed,desktop=Denied,downloads=Not_asked"
dbg "folder-access-set downloads unknown" >/dev/null; sleep 0.3
expect "AC14 Unknown pill, Allow access enabled" "$(st pills | sed 's/.*downloads=//') allow=$(st allow)" "Unknown allow=1"
dbg "settings-reload" >/dev/null; sleep 0.5
dbg "appearance dark" >/dev/null; sleep 0.6; dbg "settings-snap $SHOTS/folder-access-settings-dark.png" >/dev/null; echo "shot folder-access-settings-dark.png"
dbg "appearance light" >/dev/null; sleep 0.6; dbg "settings-snap $SHOTS/folder-access-settings-light.png" >/dev/null; echo "shot folder-access-settings-light.png"
dbg "appearance dark" >/dev/null

echo "=== AC29: ptyd below 1.5 or unknown, a Settings pass makes zero calls"
dbg "folder-access-ptyd tooold" >/dev/null; reset_probe_state; sleep 0.3
dbg "folder-access-activate" >/dev/null; sleep 0.5
expect "AC29 ptyd too old: zero calls on activation" "$(dbg folder-access-log)" "-"
expect "AC29 each row shows the restart hint" "$(st notes | tr ',' '\n' | grep -c "=Available_after_Muya's_background_service_restarts")" "3"
expect "AC29 Allow access and Ask again are disabled" "$(st allow) $(st ask)" "0 0"
dbg "folder-access-ptyd unknown" >/dev/null; dbg "folder-access-activate" >/dev/null; sleep 0.3
expect "AC29 ptyd minor unknown: zero calls, buttons disabled" "$(dbg folder-access-log) $(st allow) $(st ask)" "- 0 0"
dbg "folder-access-ptyd speaks" >/dev/null

echo "=== AC22 / AC12 / AC13: Ask again"
dbg "settings-open" >/dev/null
sim_all granted; dbg "folder-access-sim desktop ptyd denied com.test.ptyd" >/dev/null
dbg "folder-access-set documents granted" >/dev/null; dbg "folder-access-set desktop denied" >/dev/null; dbg "folder-access-set downloads granted" >/dev/null
dbg "folder-access-runner fail" >/dev/null
dbg "folder-access-live 1" >/dev/null; reset_probe_state
dbg "folder-access-click settings ask" >/dev/null; sleep 0.5
expect "AC22 one live session: the confirmation shows first, zero calls" "$(st confirm) $(dbg folder-access-log) $(dbg folder-access-runs)" "pending - -"
dbg "folder-access-click confirm cancel" >/dev/null; sleep 0.5
expect "AC22 Cancel: zero prober calls, zero runner calls" "$(dbg folder-access-log) $(dbg folder-access-runs)" "- -"
dbg "folder-access-click settings ask" >/dev/null; sleep 0.3; dbg "folder-access-click confirm ok" >/dev/null; wait_st running 0 20; sleep 0.3
expect "AC22 confirmed: the silent re-probe runs, then the reset, then the probe again" "$(dbg folder-access-log)" "desktop/ptyd,desktop/muyad,desktop/app,desktop/ptyd,desktop/muyad,desktop/app"
expect "AC12 exactly one reset, for ptyd's reported id and the Desktop service" "$(dbg folder-access-runs)" "/usr/bin/tccutil reset SystemPolicyDesktopFolder com.test.ptyd"
expect "AC13 every tccutil failed: Denied, fallback shown, Open Settings primary" "$(st pills | tr ',' '\n' | grep desktop) fallback=$(st fallback) open=$(st open)" "desktop=Denied fallback=1 open=primary"
dbg "folder-access-live 0" >/dev/null; dbg "folder-access-runner ok" >/dev/null; reset_probe_state
dbg "folder-access-click settings ask" >/dev/null; wait_st running 0 20; sleep 0.3
expect "AC22 no live session: no confirmation, it runs at once" "$(st confirm) probes=$(st probes) runs=$(st runs)" "none probes=6 runs=1"
expect "AC13 the reset worked but the probe after it is still denied: Denied, fallback, Open Settings primary" "$(st pills | tr ',' '\n' | grep desktop) fallback=$(st fallback) open=$(st open)" "desktop=Denied fallback=1 open=primary"
for f in documents desktop downloads; do dbg "folder-access-sim $f ptyd denied com.test.ptyd" >/dev/null; dbg "folder-access-sim $f muyad denied com.test.muyad" >/dev/null; dbg "folder-access-sim $f app denied" >/dev/null; done
reset_probe_state; dbg "folder-access-set documents denied" >/dev/null; dbg "folder-access-set downloads denied" >/dev/null
dbg "folder-access-click settings ask" >/dev/null; wait_st running 0 30
RUNS=$(dbg folder-access-runs)
expect "AC12 all denied: one reset per identity and folder, and the app's own id" "$(printf '%s' "$RUNS" | tr ';' '\n' | grep -c 'tccutil reset SystemPolicy')" "9"
case "$RUNS" in *" All "*|*"SystemPolicyAllFiles"*|*sudo*) no "AC12 an argv names All, SystemPolicyAllFiles or sudo" ;; *) ok "AC12 no argv names All, SystemPolicyAllFiles or sudo" ;; esac
dbg "folder-access-click settings open" >/dev/null
expect "Open Settings counts the click and names the Files and Folders pane" "$(st openCalls) $(st openURL)" "1 x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders"
dbg "folder-access-sim clear" >/dev/null; dbg "settings-close" >/dev/null

echo "=== AC21: interrupted, and Esc while a probe is pending"
set_all notAsked; dbg "folder-access-set documents granted" >/dev/null; dbg "folder-access-show" >/dev/null
dbg "folder-access-sim documents ptyd interrupted com.test.ptyd" >/dev/null
dbg "folder-access-click card continue" >/dev/null; wait_st running 0 20; sleep 0.3
expect "AC21 interrupted: stored status unchanged" "$(dbg folder-access-prefs | sed 's/ desktop.*//')" "documents=granted/passed=1"
expect "AC21 the row shows the interrupted text" "$(st cardNotes | tr ',' '\n' | grep '^documents=')" "documents=Interrupted._Try_again."
expect "AC21 Continue is enabled again" "$(st cardPrimaryOn)" "1"
dbg "folder-access-sim documents ptyd hold com.test.ptyd" >/dev/null
dbg "folder-access-sim documents muyad granted" >/dev/null
dbg "folder-access-set documents notAsked" >/dev/null
dbg "folder-access-click card continue" >/dev/null; sleep 0.5
dbg "folder-access-key esc" >/dev/null; sleep 0.3
expect "AC21 Esc closes the card while a probe is pending" "$(st card)" "hidden"
dbg "folder-access-release documents ptyd granted com.test.ptyd" >/dev/null; wait_st running 0 20
expect "a result that arrives later still updates the stored status" "$(dbg folder-access-prefs | sed 's/ desktop.*//')" "documents=granted/passed=1"
dbg "folder-access-sim clear" >/dev/null

echo "=== M6: the offer follows a late ptyd answer (in-place update: muyad answers ptyd:null until the handoff is done)"
export MUYA_TEST_PTYD_RETRY=0.4; restart_app
dbg "fda-click notnow" >/dev/null 2>&1; dbg "folder-access-click card notnow" >/dev/null 2>&1; dbg "fda-click notnow" >/dev/null 2>&1
dbg "folder-access-ptyd clear" >/dev/null; dbg "folder-access-forget" >/dev/null
dbg "folder-access-script unknown,unknown,speaks" >/dev/null
dbg "folder-access-learn unknown" >/dev/null     # the first answer of a handoff: ptyd not linked yet
sleep 0.2
expect "M6 first answer unknown: no card yet, offer key unset" "$(st card) $(st offered)" "hidden 0"
wait_st card shown 10 && ok "M6 the card appears without a relaunch once the answer turns speaks" || no "M6 no card after the late answer ($(dbg folder-access-state | cut -c1-120))"
expect "M6 it asked exactly three times (unknown, unknown, speaks), then stopped" "$(st asks)" "3"
sleep 2; expect "M6 no polling after the answer: still three asks" "$(st asks)" "3"
dbg "folder-access-click card notnow" >/dev/null; dbg "fda-click notnow" >/dev/null 2>&1
dbg "folder-access-script clear" >/dev/null
for kind in unknown tooold; do
  dbg "folder-access-learn speaks" >/dev/null; dbg "folder-access-click card notnow" >/dev/null; dbg "fda-click notnow" >/dev/null 2>&1; dbg "folder-access-forget" >/dev/null
  dbg "folder-access-script $(printf "$kind,%.0s" $(seq 15) | sed 's/,$//')" >/dev/null
  dbg "folder-access-learn $kind" >/dev/null
  sleep 7
  expect "M6 ptyd $kind for good: bounded to 10 asks, no card" "$(st asks) $(st card)" "10 hidden"
  sleep 1.5; expect "M6 ptyd $kind: the asks stopped (still 10)" "$(st asks)" "10"
  dbg "folder-access-script clear" >/dev/null
done
dbg "folder-access-learn speaks" >/dev/null; dbg "folder-access-mark-offered" >/dev/null

echo "=== M3 / M7: a denied folder on the card: Ask again + Done, no dead Continue"
dbg "folder-access-sim clear" >/dev/null; sim_all granted; set_all granted; dbg "folder-access-set desktop denied" >/dev/null
dbg "folder-access-show" >/dev/null; sleep 0.4
expect "M3 Denied folder: primary Ask again, secondary Done, both enabled" "$(st cardPrimary) $(st cardSecondary) $(st cardPrimaryOn)" "Ask_again Done 1"
expect "M3 the Ask again body is fully visible (its text fits the label)" "$(st cardBodyFits)" "1"
expect "M3 the body follows the mode: no Continue in the Ask again text" "$(st cardBody)" "macOS_remembers_a_Don't_Allow._Press_Ask_again_and_macOS_will_ask_once_more_for_the_denied_folder;_choose_Allow._Muya_cannot_answer_the_dialog_for_you."
dbg "appearance dark" >/dev/null; sleep 0.4; dbg "folder-access-snap $SHOTS/folder-access-card-denied-dark.png" >/dev/null; echo "shot folder-access-card-denied-dark.png"
dbg "appearance light" >/dev/null; sleep 0.4; dbg "folder-access-snap $SHOTS/folder-access-card-denied-light.png" >/dev/null; echo "shot folder-access-card-denied-light.png"
dbg "appearance dark" >/dev/null
dbg "folder-access-sim desktop ptyd denied com.test.ptyd" >/dev/null; dbg "folder-access-runner ok" >/dev/null
dbg "folder-access-live 1" >/dev/null; dbg "folder-access-reset" >/dev/null
dbg "folder-access-click card askagain" >/dev/null; sleep 0.4
expect "M3 Ask again on the card shows the same confirmation as Settings, nothing ran yet" "$(st confirm) $(dbg folder-access-log) $(dbg folder-access-runs)" "pending - -"
dbg "folder-access-click confirm ok" >/dev/null; wait_st running 0 20; sleep 0.3
expect "M3 confirmed: the same tccutil reset for the denied folder's identity" "$(dbg folder-access-runs | tr ';' '\n' | grep -c 'tccutil reset SystemPolicyDesktopFolder')" "1"
dbg "folder-access-click card done" >/dev/null
expect "M3 Done closes the card" "$(st card)" "hidden"
dbg "folder-access-live 0" >/dev/null
dbg "folder-access-set desktop notAsked" >/dev/null; dbg "folder-access-set documents denied" >/dev/null
dbg "folder-access-show" >/dev/null; sleep 0.4
expect "M3 Denied plus a folder nobody answered: still Continue + Not now, original body" "$(st cardPrimary) $(st cardSecondary) $(st cardBody | cut -c1-30)" "Continue Not_now Your_terminals_and_Claude_sess"
expect "M3 the Continue body is fully visible (its text fits the label)" "$(st cardBodyFits)" "1"
dbg "folder-access-click card notnow" >/dev/null
set_all granted; dbg "folder-access-show" >/dev/null; sleep 0.4
expect "M3 the Done-mode body is fully visible" "$(st cardBodyFits)" "1"
expect "M3 all Allowed: Done + Not now" "$(st cardPrimary) $(st cardSecondary)" "Done Not_now"
dbg "folder-access-click card done" >/dev/null; dbg "folder-access-sim clear" >/dev/null

echo "=== AC16: Full Disk Access is untouched"
BASE=${FA_BASE:-v5.0.15} # the release before the folder card shipped: the proof is relative to it, not to whatever main is now
cd "$ROOT"
D=$(git diff --stat "$BASE" -- native/app/Sources/Logic/FullDiskAccess.swift native/app/Sources/App/FullDiskAccessUI.swift)
expect "AC16 FullDiskAccess.swift and FullDiskAccessUI.swift: empty diff" "$D" ""
ON=$(git diff -U0 "$BASE" -- native/app/Sources/App/Onboarding.swift | grep '^-[^-]' | sed 's/^-//' | sed 's/^[[:space:]]*//')
OS=$(git diff -U0 "$BASE" -- native/app/Sources/App/SettingsPalette.swift | grep '^-[^-]' | sed 's/^-//' | sed 's/^[[:space:]]*//')
expect "AC16 Onboarding.swift: the only removed FDA line is the otherScreenUp argument" "$(printf '%s' "$ON" | grep -c .)/$(printf '%s' "$ON" | grep -c 'otherScreenUp: onboarding != nil || restart != nil, realInstall: realInstall)')" "1/1"
expect "AC16 SettingsPalette.swift: no existing line removed (the privacyAnchor line is untouched)" "$(printf '%s' "$OS" | grep -c .)" "0"
cd "$HERE"

echo "=== AC17: no test hook ships"
SC=$NATIVE/scripts/check-no-test-hooks.sh
grep -q "folder-access-" "$SC" && ok "AC17 the script's PATTERN names folder-access-" || no "AC17 PATTERN lacks folder-access-"
printf 'folder-access-state\n' > "$WORK/hit.txt"
OUT=$(bash "$SC" "$WORK/hit.txt" 2>&1); rc=$?
[ $rc -ne 0 ] && printf '%s' "$OUT" | grep -q "folder-access-state" && ok "AC17 control run: exits non-zero and names a folder-access- hit" || no "AC17 control run ($rc: $OUT)"
OUT=$(bash "$SC" "$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative" 2>&1); rc=$?
[ $rc -ne 0 ] && ok "AC17 control run on the MUYA_TEST_HOOKS build exits non-zero" || no "AC17 the hooks build passed the check"
if [ "${FA_RELEASE_CHECK:-1}" = 1 ]; then
  REL=$HERE/build-release/MuyaNative
  (MUYA_RELEASE=1 bash ./build.sh >"$WORK/release-build.log" 2>&1) || { no "AC17 release build failed: $(grep -m3 error "$WORK/release-build.log")"; REL=; }
  [ -f "$REL" ] || { no "AC17 no release binary"; echo "$fails failure(s)"; exit 1; }
  OUT=$(bash "$SC" "$REL" 2>&1); rc=$?
  [ $rc -eq 0 ] && ok "AC17 check-no-test-hooks.sh on the release app binary exits 0" || no "AC17 release binary carries hooks: $OUT"
  expect "AC17 strings | grep -c 'folder-access-' prints 0 on the release build" "$(strings -a "$REL" | grep -c 'folder-access-' || true)" "0"
fi

echo "$fails failure(s)"
exit $((fails > 0))
