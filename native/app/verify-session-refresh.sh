#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-session-refresh.md: a tab with an old Claude in the real dev app, on a throwaway stack (own HOME, own sockets) with a stand-in `claude`
# that has one folder per version. The mark, the confirmation and the restart, in dark and light. Stops only the pids it started.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
HERE=$PWD/app; fails=0
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash scripts/ghostty-env.sh)" >/dev/null 2>&1
WORK=$(mktemp -d /tmp/muya-rfv.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() { [ -f "$WORK/home/pids" ] && while read -r p; do case "$(ps -o command= -p "$p")" in *"$WORK"*) kill -9 "$p";; esac; done < "$WORK/home/pids"; for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done; for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM
cargo build --locked -p muyad -p muya-ptyd --features muyad/test-hooks >"$WORK/build" 2>&1 || { tail -20 "$WORK/build"; echo "FAIL building the daemons"; exit 1; }
APP="$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative"
[ -x "$APP" ] || bash app/build.sh >/dev/null || { echo "FAIL building the app"; exit 1; }
H=$WORK/home; mkdir -p "$H/bin" "$H/live" "$H/project"
echo 'PATH="$HOME/bin:$PATH"; export PATH' | tee "$H/.profile" > "$H/.zprofile"
for v in 999.0.1 999.0.2; do
  mkdir -p "$H/claude/versions/$v"
  cat > "$H/claude/versions/$v/claude" <<'CLI'
#!/bin/sh
v=$(basename "$(dirname "$(readlink -f "$0")")")
case "$1" in agents) printf '['; s=; for f in "$HOME"/live/*; do [ -f "$f" ] && kill -0 "${f##*/}" 2>/dev/null && { printf '%s' "$s"; cat "$f"; s=,; }; done; echo ']'; exit;; --version) echo "$v (Claude Code)"; exit;; --help) exit;; esac
echo $$ >> "$HOME/pids"; echo "$v $*" >> "$HOME/argv"
now=$(($(date +%s) * 1000))
id=$(printf '%s' "$*" | grep -o 'verify-refresh-[a-z0-9]*' | head -1)
echo '{"sessionId":"'$id'","pid":'$$',"cwd":"'$PWD'","kind":"interactive","status":"idle","startedAt":'$now'}' > "$HOME/live/$$"
case "$*" in *STUBBORN*) trap '' TERM;; *) trap 'exit 0' TERM;; esac
stty -echo
l=────────────────────────────────────────
printf '%s\n' "Claude $v" "$l" "❯ " "$l" "  ⏸ plan mode on (shift+tab to cycle)"
while :; do sleep 0.1; done
CLI
  chmod +x "$H/claude/versions/$v/claude"
done
ln -s "$H/claude/versions/999.0.2/claude" "$H/bin/claude"
env -i HOME="$H" TMPDIR="$WORK" PATH=/usr/bin:/bin MUYA_PTYD_EXIT_WITH_PARENT=1 target/debug/muya-ptyd --socket "$WORK/p.sock" >"$WORK/ptyd.log" 2>&1 & PIDS+=($!)
for _ in $(seq 100); do [ -S "$WORK/p.sock" ] && break; sleep 0.1; done
env -i HOME="$H" TMPDIR="$WORK" PATH="$H/bin:/usr/bin:/bin" SHELL=/bin/sh MUYA_SSH_BROKER_SOCK="$WORK/b.sock" \
  target/debug/muyad --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker --state-dir "$WORK" >"$WORK/muyad.log" 2>&1 & PIDS+=($!); DAEMON=$!
for _ in $(seq 150); do [ -S "$WORK/m.sock" ] && break; sleep 0.1; done
env HOME="$H" TMPDIR="$WORK" PATH="$H/bin:/usr/bin:/bin" MUYA_SOCKET="$WORK/m.sock" MUYA_DEBUG_SOCKET="$WORK/app.sock" "$APP" >"$WORK/app.log" 2>&1 & PIDS+=($!); APPPID=$!
for _ in $(seq 100); do [ -S "$WORK/app.sock" ] && break; sleep 0.1; done
[ -S "$WORK/app.sock" ] || { echo "FAIL the app never bound its debug socket"; tail -5 "$WORK/muyad.log" "$WORK/app.log"; exit 1; }
SHOTS=${RF_SHOTS:-$HERE/screenshots}; mkdir -p "$SHOTS"
python3 -I "$HERE/verify-session-refresh.py" "$H" "$WORK/app.sock" "$SHOTS" || fails=$((fails + 1))
kill -0 "$DAEMON" 2>/dev/null || bad "muyad died during the run"
kill -0 "$APPPID" 2>/dev/null || bad "the app died during the run"
[ "$fails" = 0 ] || tail -5 "$WORK/muyad.log" "$WORK/app.log"
echo "verify-session-refresh: $fails failure(s)"
[ "$fails" = 0 ]
