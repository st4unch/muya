#!/usr/bin/env bash
# muya-verify: gui
# Terminal path links (classic's feature, in Muya Native) on a REAL daemon + app in a throwaway HOME (run-dev.sh): a shell prints
# paths of a real file, a real directory and things that do not exist; the app must find the token under a cell, resolve it
# (file / dir / none, relative against the shell's CURRENT directory, ~ against its home), underline it on hover, and open the
# classic menu (header, then Open in Muya | Open Terminal Here, Reveal in Finder, Copy Path) on right-click. A plain click opens a file
# beside the terminal, also while the program tracks the mouse (docs/prd-side-viewer.md); on a folder it opens the menu.
#   MUYA_BIN_DIR=<dir with muya-ptyd + muyad> native/app/verify-path-links.sh
set -euo pipefail
cd "$(dirname "$0")"
export TMPDIR=$(mktemp -d /tmp/muya-pl.XXXXXX)  # its own dir per run: the default /tmp state file collides with any other running dev stack
STATE=${TMPDIR:-/tmp}/muya-native-dev.state
./run-dev.sh start >/dev/null
trap './run-dev.sh stop >/dev/null' EXIT
trap 'exit 130' INT TERM   # Ctrl-C / kill: leave through the EXIT trap so the stack is stopped
. "$STATE"
dbg() { printf '%s\n' "$1" | nc -U -w 8 "$DEV/app-debug.sock" || true; }
for _ in $(seq 40); do [ -S "$DEV/app-debug.sock" ] && [ -n "$(dbg windowid)" ] && break; sleep 0.5; done
fail=0
expect() { # label, actual, substring
  if [[ "$2" == *"$3"* ]]; then echo "ok   $1"; else echo "FAIL $1: wanted '$3' in '$2'"; fail=$((fail + 1)); fi
}
expect_not() { # label, actual, substring
  if [[ "$2" != *"$3"* ]]; then echo "ok   $1"; else echo "FAIL $1: did not want '$3' in '$2'"; fail=$((fail + 1)); fi
}
D=$TMPDIR/work; mkdir -p "$D/folder/inner"; echo hello > "$D/note.txt"
dbg "window 1120 732" >/dev/null
dbg "new" >/dev/null; sleep 2
# The shell's HOME must be the throwaway one: the ~/ case creates a file there.
dbg 'type "printf \"HOME=%s\\n\" \"$HOME\"\n"' >/dev/null; sleep 1
case "$(dbg text)" in *"HOME=$DEV/home"*) ;; *) echo "FAIL the session's HOME is not the throwaway one"; exit 1 ;; esac
dbg 'type "clear; export D='"$D"'; touch ~/pl-tilde.txt; cd $D\n"' >/dev/null; sleep 1
dbg 'type "printf \"P1 %s\\nP2 %s\\nP3 %s/gone.txt\\nP4 ./note.txt\\nP5 folder/inner\\nP6 %s/note.txt.\\nP7 %s/note.txt:42\\nP8 ~/pl-tilde.txt\\nP9 just words\\nP10 (%s/note.txt)\\n\" \"$D/note.txt\" \"$D/folder\" \"$D\" \"$D\" \"$D\" \"$D\"\n"' >/dev/null; sleep 1.5
screen=$(dbg text)
rowof() { printf '%s\n' "$screen" | awk -v k="$1 " 'index($0, k) == 1 { print NR - 1; exit }'; }
link() { dbg "term-link $2 $(rowof "$1")"; }   # label, col

# detection + resolution
r=$(link P1 5); expect "P1 absolute file: token" "$r" "token=$D/note.txt "; expect "P1 absolute file: a file" "$r" "kind=file"
r=$(link P2 5); expect "P2 absolute dir: a dir" "$r" "kind=dir"
r=$(link P3 5); expect "P3 missing path: detected as a token" "$r" "token=$D/gone.txt "; expect "P3 missing path: none" "$r" "kind=none"
r=$(link P4 5); expect "P4 ./relative resolves against the shell's current directory" "$r" "work/./note.txt"; expect "P4 ./relative: a file" "$r" "kind=file"
r=$(link P5 5); expect "P5 folder/inner relative dir" "$r" "kind=dir"
r=$(link P6 5); expect "P6 trailing period is trimmed" "$r" "token=$D/note.txt "; expect "P6 trailing period: still a file" "$r" "kind=file"
r=$(link P7 5); expect "P7 file:42 stays one token" "$r" "note.txt:42 "; expect "P7 file:42 does not resolve (classic)" "$r" "kind=none"
r=$(link P8 5); expect "P8 ~/ resolves against the session's home" "$r" "path=$DEV/home/pl-tilde.txt"; expect "P8 ~/: a file" "$r" "kind=file"
expect "P9 plain words are no token" "$(link P9 5)" "none"
r=$(link P10 5); expect "P10 parenthesised path: a file" "$r" "kind=file"
expect "a cell outside the token is no hit" "$(link P1 1)" "none"

# the menu: header, then classic's items in classic's order
expect "file menu" "$(dbg "term-link-menu 5 $(rowof P1)")" "📄 note.txt|-|Open in Muya|Reveal in Finder|Copy Path"
expect "dir menu" "$(dbg "term-link-menu 5 $(rowof P2)")" "📁 folder|-|Open Terminal Here|Reveal in Finder|Copy Path"
expect "no menu for a missing path" "$(dbg "term-link-menu 5 $(rowof P3)")" "none"
expect_not "a file has no Open Terminal Here" "$(dbg "term-link-menu 5 $(rowof P1)")" "Open Terminal Here"
expect_not "a dir has no Open in Muya" "$(dbg "term-link-menu 5 $(rowof P2)")" "Open in Muya"

# hover: underline only on an existing path, cleared when the pointer leaves
R1=$(rowof P1); R2=$(rowof P2); R3=$(rowof P3); R9=$(rowof P9)
dbg "mouse move 6 $R1" >/dev/null; sleep 0.6
r=$(dbg term-link-state); expect "hover: the file path is underlined" "$r" "kind=file"; expect "hover: the renderer draws it" "$r" "underlined=true"
dbg "mouse move 20 $R1" >/dev/null; sleep 0.2
expect "hover: moving along the same token keeps it" "$(dbg term-link-state)" "kind=file"
dbg "mouse move 6 $R3" >/dev/null; sleep 0.6
expect "hover: a path that does not exist is not underlined" "$(dbg term-link-state)" "none"
dbg "mouse move 6 $R1" >/dev/null; sleep 0.6; dbg "mouse move 5 $R9" >/dev/null; sleep 0.2
expect "hover: leaving the token clears it" "$(dbg term-link-state)" "none"
dbg "mouse move 6 $R1" >/dev/null; sleep 0.6; dbg "wheel 1" >/dev/null; sleep 0.2
expect "hover: scrolling clears it" "$(dbg term-link-state)" "none"; dbg "wheel -1" >/dev/null

# click: mouse up on the link that the press started on opens the file (a folder: the menu); a drag or a click elsewhere does not
dbg "term-link-capture on" >/dev/null
click() { # col row: hover, press, release in the same cell; answers with the menu the release opened
  dbg "term-link-capture reset" >/dev/null
  dbg "mouse move $1 $2" >/dev/null; sleep 0.6; dbg "mouse down $1 $2" >/dev/null; dbg "mouse up $1 $2" >/dev/null; dbg "term-link-capture last"
}
expect "click on a file link opens no menu" "$(click 6 "$R1")" "none"; sleep 0.5
r=$(dbg viewer-place); expect "click on a file link opens the file" "$r" "shown=true"; expect "… that file" "$r" "path=$D/note.txt"
expect "… beside the terminal" "$r" "place=beside"; expect "… and the keyboard stays in the terminal" "$r" "focus=TerminalView"
echo "     $r"
h=$(dbg editor-diff-frames); [[ "$h" =~ pane=\(0\.0,\ 0\.0,\ [0-9.]+,\ ([0-9]+) ]] && [ "${BASH_REMATCH[1]}" -gt 200 ] && echo "ok   the text has the height of the pane (${BASH_REMATCH[1]})" || { echo "FAIL the text of the document is squeezed: $h"; fail=$((fail + 1)); }
expect "the underline does not stay behind when the terminal gets narrower" "$(dbg term-link-state)" "none"
python3 - "$r" <<'P' && echo "ok   the document is right of the terminal, both at least 320 wide" || { echo "FAIL panes: $r"; fail=$((fail + 1)); }
import re, sys
a, b, c, d = map(int, re.search(r"content=(\d+)-(\d+) viewer=(\d+)-(\d+)", sys.argv[1]).groups())
sys.exit(0 if c >= b and b - a >= 320 and d - c >= 320 else 1)
P
if [ -n "${MUYA_SHOTS:-}" ]; then screencapture -x -o -l "$(dbg windowid)" "$MUYA_SHOTS/beside-terminal.png"; fi
wide=$(dbg viewer-place); dbg viewer-close >/dev/null; sleep 0.5
expect "closing it gives the terminal the room back" "$(dbg viewer-place)" "shown=false"
python3 - "$wide" "$(dbg viewer-place)" <<'P' && echo "ok   the terminal is wide again" || { echo "FAIL the terminal kept the narrow width"; fail=$((fail + 1)); }
import re, sys
w = [(lambda m: int(m[2]) - int(m[1]))(re.search(r"content=(\d+)-(\d+)", s)) for s in sys.argv[1:]]
sys.exit(0 if w[1] > w[0] + 300 else 1)
P
# The text was laid out for another width meanwhile: print it again, the rows are where they were.
dbg 'type "clear; printf \"P1 %s\\nP2 %s\\nP3 %s/gone.txt\\nP4 ./note.txt\\nP9 just words\\n\" \"$D/note.txt\" \"$D/folder\" \"$D\"\n"' >/dev/null; sleep 1.2; screen=$(dbg text)
R1=$(rowof P1); R2=$(rowof P2); R3=$(rowof P3); R9=$(rowof P9)
expect "click on a dir link opens its menu" "$(click 6 "$R2")" "📁 folder|-|Open Terminal Here|Reveal in Finder|Copy Path"
expect "click on a missing path opens no menu" "$(click 6 "$R3")" "none"
expect "click on plain text opens no menu" "$(click 5 "$R9")" "none"
dbg "term-link-capture reset" >/dev/null
dbg "mouse move 6 $R1" >/dev/null; sleep 0.6; dbg "mouse down 6 $R1" >/dev/null; dbg "mouse drag 12 $R1" >/dev/null; dbg "mouse up 12 $R1" >/dev/null
expect "a drag over the link selects and opens no menu" "$(dbg term-link-capture last)" "none"
dbg "term-link-capture off" >/dev/null
expect "right-click on a file link shows the link menu" "$(dbg "mouse right 6 $R1")" "📄 note.txt|-|Open in Muya|Reveal in Finder|Copy Path"
expect "right-click off a link keeps the terminal menu" "$(dbg "mouse right 5 $R9")" "Paste as Path|"
expect "the terminal menu itself is unchanged" "$(dbg term-menu)" "Copy    ⌘C|Paste    ⌘V|Paste as Path|Select All    ⌘A|-|Find…    ⌘F|Clear Scrollback"

# actions
r=$(dbg "term-link-run 5 $R1 Copy Path"); expect "Copy Path puts the resolved path on the clipboard" "$r" "clipboard=$D/note.txt "
r=$(dbg "term-link-run 5 $R1 Open in Muya"); expect "Open in Muya opens the file in the viewer" "$r" "viewer=$D/note.txt"; dbg viewer-close >/dev/null; sleep 0.5
before=$(dbg sessions | grep -c . || true)
dbg "term-link-run 5 $R2 Open Terminal Here" >/dev/null; sleep 1.5
dbg 'type "pwd\n"' >/dev/null; sleep 0.8
expect "Open Terminal Here starts a session in that directory" "$(dbg text)" "$D/folder"
[ "$(dbg sessions | grep -c . || true)" -gt "$before" ] && echo "ok   Open Terminal Here added a session" || { echo "FAIL Open Terminal Here added no session"; fail=$((fail + 1)); }

# a program that tracks the mouse (Claude Code): the path is still a link; with Option held the mouse is the program's
dbg 'type "printf \"\\033[?1000h\\033[?1006hQQ %s\\n\" '"$D"'/note.txt\n"' >/dev/null; sleep 1   # (the new session has no $D)
rq=$(dbg text | awk 'index($0, "QQ ") == 1 { print NR - 1; exit }')
dbg "mouse move 8 $rq" >/dev/null; sleep 0.6
expect "mouse tracking on: the link is live" "$(dbg term-link-state)" "kind=file"
dbg "mouse move 8 $rq shift" >/dev/null; sleep 0.6
expect "mouse tracking on + Shift: the link works again" "$(dbg term-link-state)" "kind=file"
dbg "mouse move 8 $rq cmd" >/dev/null; sleep 0.6
expect "mouse tracking on + Cmd: the link works" "$(dbg term-link-state)" "kind=file"
dbg "mouse move 8 $rq opt" >/dev/null; sleep 0.3
expect "mouse tracking on + Option: no link" "$(dbg term-link-state)" "none"
# clicks: a program that echoes what it receives shows which clicks reached it (mouse reports start with ESC [ <)
dbg 'type "stty -icanon -echo; cat -v\n"' >/dev/null; sleep 1
dbg "term-link-capture on" >/dev/null; dbg "term-link-capture reset" >/dev/null
dbg "mouse move 8 $rq" >/dev/null; sleep 0.6; dbg "mouse down 8 $rq" >/dev/null; dbg "mouse up 8 $rq" >/dev/null; sleep 0.8
expect "mouse tracking on: a plain click opens the file" "$(dbg viewer-place)" "path=$D/note.txt"
expect_not "mouse tracking on: that click is not sent to the program" "$(dbg text)" "^[[<0;"
dbg viewer-close >/dev/null; sleep 0.5; rq=$(dbg text | awk 'index($0, "QQ ") == 1 { print NR - 1; exit }')
dbg "mouse move 8 $rq" >/dev/null; sleep 0.6; dbg "mouse down 8 $rq" >/dev/null; dbg "mouse drag 14 $rq" >/dev/null; dbg "mouse up 14 $rq" >/dev/null; sleep 0.8
expect "mouse tracking on: a drag from the path reaches the program, press first" "$(dbg text)" "^[[<0;9;"
expect "… and opens nothing" "$(dbg viewer-place)" "shown=false"
dbg "mouse move 8 $rq opt" >/dev/null; sleep 0.3; dbg "mouse down 8 $rq opt" >/dev/null; dbg "mouse up 8 $rq opt" >/dev/null; sleep 0.8
expect "mouse tracking on + Option: the click is the program's" "$(dbg text)" "^[[<8;9;"
expect "… and opens nothing" "$(dbg viewer-place)" "shown=false"
dbg 'type "\u0003"' >/dev/null; sleep 0.5
dbg 'type "clear; printf \"\\033[?1000h\\033[?1006hQQ %s\\n\" '"$D"'/note.txt; stty -icanon -echo; cat -v\n"' >/dev/null; sleep 1.2
rq=$(dbg text | awk 'index($0, "QQ ") == 1 { print NR - 1; exit }')
dbg "term-link-capture reset" >/dev/null
dbg "mouse move 8 $rq cmd" >/dev/null; sleep 0.6; dbg "mouse down 8 $rq cmd" >/dev/null; dbg "mouse up 8 $rq cmd" >/dev/null; sleep 0.8
expect "mouse tracking on + Cmd: a click opens the file" "$(dbg viewer-place)" "path=$D/note.txt"
expect_not "mouse tracking on + Cmd: that click is not sent to the program" "$(dbg text)" "^[[<0;"
dbg "term-link-capture off" >/dev/null
dbg 'type "\u0003"' >/dev/null; sleep 0.3
dbg 'type "stty sane; printf \"\\033[?1000l\\033[?1006l\"\n"' >/dev/null

# a picture and a PDF open as what they are
python3 - "$D" <<'P'
import struct, sys, zlib
d = sys.argv[1]
def chunk(t, b): return struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b))
rows = b"".join(b"\0" + bytes((x, y, 160)) * 1 if False else b"\0" + b"".join(bytes((x, y, 160)) for x in range(200)) for y in range(120))
open(d + "/pic.png", "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 200, 120, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
objs = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>", b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>",
        b"<</Length 44>>stream\nBT /F 24 Tf 40 100 Td (Muya PDF test) Tj ET  \nendstream", b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
out, off = b"%PDF-1.4\n", []
for i, o in enumerate(objs): off.append(len(out)); out += b"%d 0 obj" % (i + 1) + o + b"endobj\n"
x = len(out); out += b"xref\n0 6\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % o for o in off) + b"trailer<</Size 6/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % x
open(d + "/doc.pdf", "wb").write(out)
P
dbg viewer-close >/dev/null; dbg "new" >/dev/null; sleep 2
dbg 'type "clear; printf \"I1 %s\\nI2 %s\\n\" '"$D"'/pic.png '"$D"'/doc.pdf\n"' >/dev/null; sleep 1.2
for t in "I1 image PNG pic.png" "I2 pdf PDF doc.pdf"; do
  set -- $t; screen=$(dbg text); row=$(rowof "$1")
  dbg "mouse move 6 $row" >/dev/null; sleep 0.6; dbg "mouse down 6 $row" >/dev/null; dbg "mouse up 6 $row" >/dev/null; sleep 1
  r=$(dbg viewer); expect "a click on $4 opens it as $2" "$r" "$2 "; echo "     $r"
  if [ -n "${MUYA_SHOTS:-}" ]; then screencapture -x -o -l "$(dbg windowid)" "$MUYA_SHOTS/open-$2.png"; fi
  dbg viewer-close >/dev/null; sleep 0.6
done

[ "$fail" = 0 ] && echo "verify-path-links: all passed" || { echo "verify-path-links: $fail failures"; exit 1; }
