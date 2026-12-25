#!/usr/bin/env bash
# muya-verify: headless
# A terminal whose window changes size (a large display and a 14-inch one, a drag, panels, pages, tabs) while a program that
# repaints itself in the normal screen runs in it (verify-resize-tui.py: Claude without its full-screen mode).
#
# Reported on 2026-12-25: "developed on a big screen, on a 14-inch screen things shift"; a table stood there once at the wide
# width, then in pieces at a narrower one with two rows on one line, then wide again. Checked here, in the REAL app and daemons:
#   - the program is told one size per change that lasts, and none for a page or a tab that does not show it;
#   - the view, the app's copy, muyad's terminal, the PTY and a fresh terminal fed the same bytes hold the same rows;
#   - no row of the scrollback carries the end of one table row and the beginning of another.
# Safety: run-dev.sh's throwaway stack (own HOME, own sockets). Needs clang and python3 besides the build environment.
#   verify-resize.sh     exit 1 on any FAIL
set -uo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d /tmp/muya-rszv.XXXXXX)
export TMPDIR=$WORK MUYA_TEST_NO_ACTIVATE=1 MUYA_TEST_IGNORE_OCCLUSION=1
cleanup() { ./run-dev.sh stop >/dev/null 2>&1 || true; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

eval "$(bash ../scripts/ghostty-env.sh)" || { echo "FAIL build environment (see native/scripts/ghostty-env.sh)"; exit 1; }
[ -n "${MUYA_GATE_PREBUILT:-}" ] || (cd .. && cargo build -q -p muya-ptyd -p muyad) || { echo "FAIL could not build the daemons"; exit 1; }
[ -x build/MuyaNative.app/Contents/MacOS/MuyaNative ] || ./build.sh >/dev/null || { echo "FAIL could not build the app"; exit 1; }
lib=${PKG_CONFIG_PATH%/share/pkgconfig}
clang -I"$lib/include" tools/vt-replay.c "$lib/lib/libghostty-vt.a" -lc++ -o "$WORK/vt-replay" || { echo "FAIL could not build vt-replay"; exit 1; }
./run-dev.sh start >/dev/null || exit 1
. "$WORK/muya-native-dev.state"
python3 -I verify-resize.py "$DEV" "$WORK" "$PWD/verify-resize-tui.py"
