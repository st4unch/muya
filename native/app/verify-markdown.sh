#!/usr/bin/env bash
# muya-verify: gui
# Reading a Markdown file, and formatting a document, against the real app with real daemons.
#
#   1 the rendered view sees the structure: a GFM table, task boxes, an image, front matter, fenced code
#   2 the text is a measured column — a wide window grows the side inset instead of the line length
#   3 ⌘F opens the find bar in the rendered view
#   4 Edit / Preview still switches between the editor and the rendered view
#   5 Format Document lays out JSON / XML / CSS, refuses what it cannot prove safe, and is one undo step
#
# Runs in a throwaway HOME with its own sockets; starts and kills only its own processes. Screenshots the
# rendered view dark and light into build/.
#
#   native/app/verify-markdown.sh   (build first: native/app/build.sh; cargo build -p muyad -p muya-ptyd)
set -uo pipefail
cd "$(dirname "$0")"
HERE=$PWD
NATIVE=$(cd .. && pwd)
BIN=${MUYA_BIN_DIR:-$NATIVE/target/debug}
APP_BIN=$HERE/build/MuyaNative.app/Contents/MacOS/MuyaNative
[ -x "$BIN/muya-ptyd" ] && [ -x "$BIN/muyad" ] || { echo "FAIL build the daemons first: (cd native && cargo build -p muya-ptyd -p muyad)"; exit 1; }
[ -x "$APP_BIN" ] || { echo "FAIL build the app first: native/app/build.sh"; exit 1; }

WORK=$(mktemp -d /tmp/muya-md.XXXXXX)
WORK=$(cd "$WORK" && pwd -P)
export TMPDIR=$WORK
FAKE=$WORK/home
mkdir -p "$FAKE/work/assets"
printf "PROMPT='%%~ %%# '\nunsetopt BEEP PROMPT_SP\n" > "$FAKE/.zshrc"
PTYD= MUYAD= APP=
fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1: got [$2] want [$3]"; fi; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1: [$2] has no [$3]" ;; esac; }
hasnt() { case "$2" in *"$3"*) bad "$1: [$2] still has [$3]" ;; *) ok "$1" ;; esac; }
gt() { if [ "${2:-0}" -gt "$3" ]; then ok "$1 ($2 > $3)"; else bad "$1: got [${2:-none}], wanted more than $3"; fi; }

kill_wait() {
  [ -n "${1:-}" ] || return 0
  kill "$1" 2>/dev/null || true
  for _ in $(seq 25); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.2; done
  kill -9 "$1" 2>/dev/null || true
}
cleanup() { kill_wait "$APP"; kill_wait "$MUYAD"; kill_wait "$PTYD"; rm -rf "$WORK"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

dbg() { printf '%s\n' "$1" | nc -U -w 6 "$WORK/app-debug.sock"; }
field() { dbg "$1" | tr ' ' '\n' | sed -n "s/^$2=//p"; }
shot() { screencapture -x -o -l "$(dbg windowid)" "$HERE/build/$1.png" 2>/dev/null && echo "shot build/$1.png"; }

start_stack() {
  rm -f "$WORK/ptyd.sock" "$WORK/muyad.sock" "$WORK/app-debug.sock" "$WORK/app.pid"
  env HOME="$FAKE" "$BIN/muya-ptyd" --socket "$WORK/ptyd.sock" >>"$WORK/ptyd.log" 2>&1 &
  PTYD=$!
  for _ in $(seq 60); do [ -S "$WORK/ptyd.sock" ] && break; sleep 0.1; done
  env HOME="$FAKE" "$BIN/muyad" --socket "$WORK/muyad.sock" --ptyd "$WORK/ptyd.sock" --broker >>"$WORK/muyad.log" 2>&1 &
  MUYAD=$!
  for _ in $(seq 60); do [ -S "$WORK/muyad.sock" ] && break; sleep 0.1; done
  [ -S "$WORK/muyad.sock" ] || { bad "muyad did not come up"; tail -5 "$WORK/muyad.log"; exit 1; }
  HOME=$FAKE MUYA_SOCKET=$WORK/muyad.sock MUYA_DEBUG_SOCKET=$WORK/app-debug.sock APP_BIN=$APP_BIN D=$WORK \
    nohup bash -c '"$APP_BIN" >>"$D/app.log" 2>&1 & echo $! > "$D/app.pid"; wait' >/dev/null 2>&1 &
  for _ in $(seq 60); do [ -s "$WORK/app.pid" ] && break; sleep 0.1; done
  APP=$(cat "$WORK/app.pid" 2>/dev/null || true)
  for _ in $(seq 100); do [ -S "$WORK/app-debug.sock" ] && [ -n "$(dbg windowid 2>/dev/null)" ] && break; sleep 0.1; done
  [ -n "$(dbg windowid 2>/dev/null)" ] || { bad "the app never answered on its debug socket"; tail -5 "$WORK/app.log"; exit 1; }
}

MD=$FAKE/work/readme.md
JSONF=$FAKE/work/data.json
BROKEN=$FAKE/work/broken.json
XMLF=$FAKE/work/feed.xml
SWIFTF=$FAKE/work/code.swift
PNG=$FAKE/work/assets/shot.png

python3 -I - "$MD" "$JSONF" "$BROKEN" "$XMLF" "$SWIFTF" "$PNG" <<'PY'
import sys, zlib, struct
md, jsonf, broken, xmlf, swiftf, png = sys.argv[1:7]

open(md, "w").write("""---
status: active
created: 2026-12-03
---
# Reading test

A paragraph with **bold**, *italic*, `code` and a [link](https://example.com) that is long
enough to wrap when the window is wide, which is the whole point of a measured column.

| Key | What it does | Default |
| --- | :----------: | ------: |
| `keepRunning` | stays in the menu bar | on |
| `claudeStatus` | shows status in the footer | off |

## Tasks

- [ ] not done yet
- [x] finished
- plain bullet
  continuing on the next line

> A quotation that should have a bar next to it, not just an indent.

```swift
let greeting = "hello"   // a comment
print(greeting)
```

![a screenshot](assets/shot.png)

---

Tail paragraph.
""")

open(jsonf, "w").write('{"zebra":1,"alpha":{"nested":[1,2,{"deep":true}],"empty":{}},"text":"\\u00e7 and \\\\ and \\""}')
open(broken, "w").write('{"a": }')
open(xmlf, "w").write('<rss version="2.0"><channel><title>Muya</title><item><link>https://example.com</link></item></channel></rss>')
open(swiftf, "w").write("let x = 1\n")

# A 120x60 red PNG, written by hand so the fixture needs no image library.
w, h = 120, 60
raw = b"".join(b"\x00" + b"\xd0\x40\x40" * w for _ in range(h))
def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
open(png, "wb").write(b"\x89PNG\r\n\x1a\n"
    + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    + chunk(b"IDAT", zlib.compress(raw))
    + chunk(b"IEND", b""))
PY

start_stack
sleep 0.6
dbg "window 1400 900" >/dev/null; sleep 0.8

echo "== 1 the rendered view sees the structure"
dbg "viewer-open $MD" >/dev/null
for _ in $(seq 30); do case "$(dbg viewer)" in *Loading*) sleep 0.2 ;; *) break ;; esac; done
has "the file opens in the Markdown view" "$(dbg viewer)" "MarkdownPane"
B=$(dbg md-blocks)
echo "   md-blocks: $B"
has "the GFM table is a table, not a paragraph of pipes" "$B" "table=1"
has "its shape is 3 columns x 2 rows" "$B" "first-table=3x2"
has "the delimiter row's alignments are kept" "$B" "aligns=left,center,right"
has "an unchecked task box" "$B" "task-open=1"
has "a checked task box" "$B" "task-done=1"
has "the fenced block knows it is Swift" "$B" "code:swift"
has "the image on its own line is an image" "$B" "image=1"
has "the YAML header is one dim block" "$B" "frontmatter=1"
has "the quote survived" "$B" "quote=1"
has "the --- after a blank line is a rule" "$B" "rule=1"
hasnt "no stray paragraph made of table pipes" "$B" "paragraph=9"
M=$(dbg md-metrics)
echo "   md-metrics: $M"
gt "the image is laid out as an attachment" "$(field md-metrics attachments)" "0"
gt "tables, code, quote and rule are real text blocks" "$(field md-metrics textblocks)" "8"

echo "== 2 the text is a measured column"
# The rule: the side inset is whatever keeps the line box at the measured column (740pt), and never less than
# the 26pt gutter. The viewer is only part of the window, so what matters is the pane's own width.
column() { # label
  local w i t want
  w=$(field md-metrics width); i=$(field md-metrics inset); t=$(field md-metrics text | cut -dx -f1)
  want=$(python3 -I -c "print(max(26, int((($w) - 740) / 2)))")
  check "$1: the inset follows the column (pane ${w}pt)" "$i" "$want"
  if [ "${t:-0}" -le 760 ]; then ok "$1: the line box is ${t}pt, not the window width"; else bad "$1: the text is ${t}pt wide, wanted <= 760"; fi
}
dbg "window 2400 900" >/dev/null; sleep 1.0
column "wide window"
WIDE=$(field md-metrics inset)
dbg "appearance dark" >/dev/null; sleep 1.0; shot markdown-dark
dbg "appearance light" >/dev/null; sleep 1.0; shot markdown-light
dbg "appearance auto" >/dev/null; sleep 0.5
dbg "window 760 900" >/dev/null; sleep 1.0
column "narrow window"
NARROW=$(field md-metrics inset)
check "a narrow window falls back to the gutter" "$NARROW" "26"
gt "the wide window gave the text more air than the narrow one" "$WIDE" "$((NARROW - 1))"
dbg "window 1400 900" >/dev/null; sleep 0.8

echo "== 3 the find bar"
check "the find bar is off before ⌘F" "$(field md-metrics findbarshown)" "false"
dbg md-find >/dev/null; sleep 0.6
check "⌘F opens it in the rendered view" "$(field md-metrics findbarshown)" "true"

echo "== 4 Edit / Preview"
dbg md-edit >/dev/null; sleep 1.2
has "Edit hands the file to the editor" "$(dbg editor-state)" "path=readme.md"
dbg md-edit >/dev/null; sleep 1.2
has "Preview comes back to the rendered view" "$(dbg viewer)" "MarkdownPane"
has "and the rendered view still has its table" "$(dbg md-blocks)" "table=1"

echo "== 5 Format Document"
dbg "viewer-open $JSONF" >/dev/null; sleep 1.2
BEFORE=$(dbg editor-text)
check "the minified JSON is one line" "$(field editor-state lines)" "1"
R=$(dbg editor-format); echo "   editor-format: $R"
has "formatting reports what it did" "$R" "ok "
gt "the JSON is laid out over many lines now" "$(field editor-state lines)" "10"
check "and the file is dirty, so Save is offered" "$(field editor-state save)" "true"
T=$(dbg editor-text)
has "the first key stays first (key order is not sorted)" "$T" "\\\"zebra\\\""
Z=$(python3 -I -c 'import json,sys; t=json.loads(sys.stdin.read()); print(list(json.loads(t).keys()))' <<< "$T")
check "the key order is the source order" "$Z" "['zebra', 'alpha', 'text']"
has "the unicode escape is copied, not re-encoded" "$T" "u00e7"
R2=$(dbg editor-format)
has "formatting again changes nothing (idempotent)" "$R2" "unchanged"
dbg editor-undo >/dev/null; sleep 0.5
check "one undo puts the file back exactly" "$(dbg editor-text)" "$BEFORE"

dbg "viewer-open $BROKEN" >/dev/null; sleep 1.2
BB=$(dbg editor-text)
R3=$(dbg editor-format); echo "   broken JSON: $R3"
has "a file it cannot parse reports where it failed" "$R3" "error 1:"
check "and the text is left exactly as it was" "$(dbg editor-text)" "$BB"
check "so nothing is dirty" "$(field editor-state save)" "false"

dbg "viewer-open $XMLF" >/dev/null; sleep 1.2
R4=$(dbg editor-format); echo "   XML: $R4"
has "XML formats too" "$R4" "ok "
gt "the one-line feed became a tree" "$(field editor-state lines)" "5"
has "the attribute is untouched" "$(dbg editor-text)" 'version=\"2.0\"'

# A real file from this repository, not a fixture: the data it carries has to survive the round trip.
REAL=$FAKE/work/real.json
cp "$NATIVE/../package.json" "$REAL" 2>/dev/null || cp "$NATIVE/../src-tauri/tauri.conf.json" "$REAL"
dbg "viewer-open $REAL" >/dev/null; sleep 1.2
R6=$(dbg editor-format); echo "   real file: $R6"
has "a real project file formats" "$R6" "ok "
AFTER=$(dbg editor-text)
SAME=$(python3 -I -c '
import json, sys
after = json.loads(json.loads(sys.stdin.read()))
before = json.load(open(sys.argv[1]))
print("same" if after == before and list(after) == list(before) else "CHANGED")
' "$NATIVE/../package.json" <<< "$AFTER" 2>/dev/null || echo "CHANGED")
check "and it still holds exactly the same data, in the same key order" "$SAME" "same"

dbg "viewer-open $SWIFTF" >/dev/null; sleep 1.2
R5=$(dbg editor-format); echo "   Swift: $R5"
has "a language without a safe formatter says so instead of guessing" "$R5" "unsupported swift"

echo
[ "$fails" = 0 ] && echo "RESULT: PASS" || echo "RESULT: $fails FAILED"
exit "$fails"
