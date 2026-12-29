#!/usr/bin/env bash
# Assemble the Muya app from the native app build and release builds of the Rust parts.
# Local only: builds into native/target-release, signs nothing (run sign.sh next).
#
#   native/scripts/bundle.sh                    -> native/target-release/bundle/release/Muya.app
#   MUYA_FLAVOR=bridge native/scripts/bundle.sh -> native/target-release/bundle/bridge/"Muya Native.app"
#   MUYA_E2E_ID=com.staunch.muya.e2e ...        -> the D17 e2e variant (target-release-e2e/bundle/<flavor>/); never the real id
#                                               (e2e ids, real-home guard, LaunchAgents with HOME=<root>, sockets in <root>/run)
#     MUYA_E2E_HOME=<abs path>                  the state root [~/Library/Application Support/MuyaE2E/home]
#     MUYA_E2E_HOOKS=1                          also compile the test hooks (bundle/<flavor>-hooks/); never shipped
#     MUYA_E2E_KEYCHAIN=<abs path>              the keychain file the e2e muyad keeps its scrollback key in [none: no key]
#     MUYA_E2E_LEDGER=<file>                    extra "<version> <cdhash>" lines for the e2e muyad's ptyd ledger (AC59)
#   MUYA_SKIP_APP_BUILD=1 ...                   reuse native/app/build-release as it is (throwaway e2e runs only; a
#                                               release always rebuilds, and the binary must be newer than the sources)
#   MUYA_SIDECAR=<path> ...                     ship this muya-ssh-mcp instead of building it
#
# Flavours (docs/prd-muya-v5-replace.md):
#   release  Muya.app          com.staunch.muya          Muya 5: classic's own identity, so macOS permissions carry over
#   bridge   Muya Native.app   com.staunch.muya.native   the last build on the native-beta pointer; it moves itself to Muya 5
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
NATIVE=$(cd "$HERE/.." && pwd)
REPO=$(cd "$NATIVE/.." && pwd)
TARGET=$NATIVE/target-release
PARTS=$NATIVE/labs/scripts/bundle-parts.sh
log() { echo "bundle: $*" >&2; }

FLAVOR=${MUYA_FLAVOR:-release}
BASE_ID=${MUYA_E2E_ID:-com.staunch.muya}
case "$FLAVOR" in
  release) BUNDLE_ID=$BASE_ID;        NAME="Muya";        APPFILE="Muya.app" ;;
  bridge)  BUNDLE_ID=$BASE_ID.native; NAME="Muya Native"; APPFILE="Muya Native.app" ;;
  *) log "MUYA_FLAVOR must be release or bridge (got '$FLAVOR')"; exit 2 ;;
esac
# A throwaway id must be visibly not the real one: the real id is only ever produced without MUYA_E2E_ID.
APP_BUILD_ENV=(MUYA_RELEASE=1)
APP_BUILD_DIR=build-release
if [ -n "${MUYA_E2E_ID:-}" ]; then
  # Exactly the namespace the binaries are compiled with (D17); any other value would not match their labels.
  [ "$MUYA_E2E_ID" = com.staunch.muya.e2e ] || { log "MUYA_E2E_ID must be com.staunch.muya.e2e"; exit 2; }
  HOOKS=${MUYA_E2E_HOOKS:+-hooks}
  RELEASE_TARGET=$NATIVE/target-release-e2e   # an e2e build is never mixed into the shipping build directory
  OUT=$RELEASE_TARGET/bundle/$FLAVOR$HOOKS
  # One cargo run per package with a plain --features: muyad and muya-ptyd have a self dev-dependency, so `muyad/e2e`
  # names that dependency's feature and is silently dropped (the e2e daemons were once built without it).
  DAEMON_FEATURES=(--features "e2e${HOOKS:+,test-hooks}")
  RUST_BUILDS=("muya-ptyd e2e${HOOKS:+,test-hooks}" "muyactl e2e")
  APP_BUILD_ENV=(MUYA_E2E=1 ${HOOKS:+MUYA_E2E_HOOKS=1})
  APP_BUILD_DIR=build-e2e$HOOKS
  # The state root: launchd does not expand `~`, so the absolute path goes into the generated plists (never committed).
  REAL_HOME=$(perl -e 'print((getpwuid($<))[7])')
  E2E_HOME=${MUYA_E2E_HOME:-$REAL_HOME/Library/Application Support/MuyaE2E/home}
  case "$E2E_HOME" in /*) ;; *) log "MUYA_E2E_HOME must be absolute"; exit 2 ;; esac
  E2E_HOME=${E2E_HOME%/}
  [ -n "$REAL_HOME" ] && [ "$E2E_HOME" != "${REAL_HOME%/}" ] || { log "the e2e state root must not be the real home"; exit 2; }
  E2E_RUN=$E2E_HOME/run
  E2E_LOGS=$(dirname "$E2E_HOME")/logs
  # D17: the e2e muyad opens one keychain file by this path (never the search list); unset = no scrollback key.
  E2E_KEYCHAIN=${MUYA_E2E_KEYCHAIN:-}
  case "$E2E_KEYCHAIN" in ""|/*) ;; *) log "MUYA_E2E_KEYCHAIN must be absolute"; exit 2 ;; esac
  # sockaddr_un holds 103 bytes; there is no temp-dir fallback in an e2e build, so every socket must fit here.
  for s in "$E2E_RUN/muyad.sock" "$E2E_RUN/ptyd.sock" "$E2E_RUN/muyad-broker.sock" "$E2E_HOME/.claude/muya-ssh-broker.sock"; do
    n=$(printf '%s' "$s" | wc -c | tr -d ' ')
    [ "$n" -le 103 ] || { log "socket path is $n bytes (> 103): $s; set a shorter MUYA_E2E_HOME"; exit 2; }
  done
else
  OUT=$TARGET/bundle/$FLAVOR
  DAEMON_FEATURES=()
  RUST_BUILDS=()
  RELEASE_TARGET=$TARGET
fi
APP="$OUT/$APPFILE"

eval "$(bash "$HERE/ghostty-env.sh")"

# One product version for both apps: the Tauri app's (the footer shows CFBundleShortVersionString).
# MUYA_PRODUCT_VERSION overrides it (a release cut from this branch before the version bump has been merged in).
VERSION=${MUYA_PRODUCT_VERSION:-$(sed -n 's/^[[:space:]]*"version":[[:space:]]*"\([0-9][0-9.]*\)".*/\1/p' "$REPO/src-tauri/tauri.conf.json" | head -1)}
[ -n "$VERSION" ] || VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$NATIVE/Cargo.toml" | head -1)
# The daemons announce this in their hello (build id) so the app can tell an older daemon from its own.
export MUYA_PRODUCT_VERSION="$VERSION"

# Remap source, cargo and target paths so no home directory ends up in a binary.
export CARGO_INCREMENTAL=0
export RUSTFLAGS="--remap-path-prefix=$REPO=/src --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$RELEASE_TARGET=/target"
if [ ${#RUST_BUILDS[@]} -eq 0 ]; then
  (cd "$NATIVE" && cargo build --release --locked --target-dir "$RELEASE_TARGET" -p muya-ptyd -p muyactl)
else
  for b in "${RUST_BUILDS[@]}"; do
    (cd "$NATIVE" && cargo build --release --locked --target-dir "$RELEASE_TARGET" -p "${b% *}" --features "${b#* }")
  done
fi
bash "$HERE/build-product.sh" daemon --release --target-dir "$RELEASE_TARGET" ${DAEMON_FEATURES[@]+"${DAEMON_FEATURES[@]}"}

APP_BIN=$NATIVE/app/$APP_BUILD_DIR/MuyaNative.app/Contents/MacOS/MuyaNative
# ALWAYS build the Swift app. This was once "only if the binary is missing", and 5.0.7 shipped 5.0.6's app
# binary: the Rust daemons and Info.plist were fresh, so the package said 5.0.7 and notarized clean while
# none of that release's Swift work (⌘T split fix, update takeover) was in it (L105). MUYA_SKIP_APP_BUILD is
# for throwaway e2e runs only, never for a release: the gate below refuses a binary older than the sources.
if [ -z "${MUYA_SKIP_APP_BUILD:-}" ]; then
  log "building the Swift app"; env "${APP_BUILD_ENV[@]}" bash "$NATIVE/app/build.sh"
fi
[ -x "$APP_BIN" ] || { log "the Swift app was not built: $APP_BIN"; exit 1; }
# Freshness gate: the binary that goes into the bundle must be newer than every Swift source and than HEAD.
# A stale binary is invisible in the finished package (right version, right signature, right sha), so it is
# checked here, mechanically, on every flavour.
NEWER=$(find "$NATIVE/app/Sources" "$NATIVE/app/CGhostty" "$NATIVE/app/build.sh" -newer "$APP_BIN" -type f 2>/dev/null | head -3)
[ -z "$NEWER" ] || { log "the app binary is older than the sources (stale build, see L105):
$NEWER"; exit 1; }
if [ -f "$NATIVE/labs/Cargo.toml" ]; then bash "$PARTS" fresh "$APP_BIN"; fi
HEAD_EPOCH=$(git -C "$REPO" log -1 --format=%ct 2>/dev/null || echo 0)
BIN_EPOCH=$(stat -f %m "$APP_BIN")
[ "$BIN_EPOCH" -ge "$HEAD_EPOCH" ] || { log "the app binary ($(date -r "$BIN_EPOCH" '+%F %T')) is older than HEAD ($(date -r "$HEAD_EPOCH" '+%F %T')): stale build (L105)"; exit 1; }
# The sidecar is built alone in its own target dir. Its version comes from the repo-root package.json.
SIDECAR_TARGET=$TARGET/sidecar; SIDECAR_FEATURES=()
# D17: the e2e sidecar carries the real-home guard, so it is its own build (never the shipping one).
[ -z "${MUYA_E2E_ID:-}" ] || { SIDECAR_TARGET=$RELEASE_TARGET/sidecar; SIDECAR_FEATURES=(--features e2e-sidecar); }
if [ -z "${MUYA_SIDECAR:-}" ]; then
  RUSTFLAGS="--remap-path-prefix=$REPO=/src --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$SIDECAR_TARGET=/target" \
    bash "$HERE/build-product.sh" sidecar --release --target-dir "$SIDECAR_TARGET" ${SIDECAR_FEATURES[@]+"${SIDECAR_FEATURES[@]}"}
fi
SIDECAR=${MUYA_SIDECAR:-$SIDECAR_TARGET/release/muya-ssh-mcp}
[ -x "$SIDECAR" ] || { log "sidecar not found: $SIDECAR"; exit 1; }

BUILD=$(git -C "$REPO" rev-list --count HEAD 2>/dev/null || echo 1)

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Helpers" "$APP/Contents/Library/LaunchAgents"
sed -e "s|@VERSION@|$VERSION|g" -e "s|@BUILD@|$BUILD|g" -e "s|@BUNDLE_ID@|$BUNDLE_ID|g" -e "s|@NAME@|$NAME|g" "$HERE/bundle/Info.plist" > "$APP/Contents/Info.plist"
cp "$APP_BIN" "$APP/Contents/MacOS/MuyaNative"
# The main executable is a tiny launcher (native/launcher): on macOS 14+ it execs MuyaNative, below that it restores Muya Classic.
# Named `muya` like classic's executable. The e2e flavour gets the test build (fake-OS override), a shipping flavour never.
LAUNCHER_FLAGS=()
[ -z "${MUYA_E2E_ID:-}" ] || LAUNCHER_FLAGS=(-DMUYA_LAUNCHER_TEST -DMUYA_E2E)
clang -arch arm64 -mmacosx-version-min=11.0 -O2 -Wall -Werror ${LAUNCHER_FLAGS[@]+"${LAUNCHER_FLAGS[@]}"} -I "$NATIVE/launcher" -o "$APP/Contents/MacOS/muya" "$NATIVE/launcher/launcher.c"
cp "$RELEASE_TARGET/release/muya-ptyd" "$RELEASE_TARGET/release/muyad" "$RELEASE_TARGET/release/muyactl" "$APP/Contents/MacOS/"
cp "$SIDECAR" "$APP/Contents/MacOS/muya-ssh-mcp"
if [ -f "$NATIVE/labs/Cargo.toml" ]; then
  bash "$PARTS" install "$APP" "$RELEASE_TARGET"
  SNAPSHOT=$(bash "$PARTS" snapshot)
else
  SNAPSHOT=$(cat "$NATIVE/crates/muya-core/tests/snapshots/tools-list.json")
fi
# Self-check of the copied sidecar (an outdated MUYA_SIDECAR is invisible in the finished package): under a throwaway
# HOME with no broker its --version must carry the package.json version, and its tools/list line must be the snapshot.
PKG_VERSION=$(sed -n 's/^[[:space:]]*"version":[[:space:]]*"\([0-9][0-9.]*\)".*/\1/p' "$REPO/package.json" | head -1)
SC_HOME=$(mktemp -d)
SC_VERSION=$(HOME="$SC_HOME" "$APP/Contents/MacOS/muya-ssh-mcp" --version 2>/dev/null || true)
SC_LIST=$(printf '%s\n%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  | HOME="$SC_HOME" "$APP/Contents/MacOS/muya-ssh-mcp" 2>/dev/null | sed -n 2p || true)
rm -rf "$SC_HOME"
case "$SC_VERSION" in "muya-mcp $PKG_VERSION+tools-"*) ;; *) log "stale sidecar: --version is '$SC_VERSION', expected 'muya-mcp $PKG_VERSION+tools-<hash>' (rebuild it, or unset MUYA_SIDECAR)"; exit 1 ;; esac
[ "$SC_LIST" = "$SNAPSHOT" ] || { log "stale sidecar: its tools/list line differs from the snapshot"; exit 1; }
# Only the two Native services. Classic's scheduler agent (com.staunch.muya.scheduler) is NOT shipped: its program
# (Contents/MacOS/muya) does not exist here, and the app boots a leftover job out at first launch.
for p in "$HERE"/bundle/LaunchAgents/*.plist; do
  if [ -z "${MUYA_E2E_ID:-}" ]; then
    sed -e "s|@BUNDLE_ID@|$BUNDLE_ID|g" "$p" > "$APP/Contents/Library/LaunchAgents/$(basename "$p")"
    continue
  fi
  # D17: e2e label and plist name, HOME = the state root, explicit sockets (the e2e daemons have no default socket).
  svc=$(basename "$p" .plist); svc=${svc#com.staunch.muya.}
  q="$APP/Contents/Library/LaunchAgents/com.staunch.muya.e2e.$svc.plist"
  sed -e "s|@BUNDLE_ID@|$BUNDLE_ID|g" "$p" > "$q"
  plutil -replace Label -string "com.staunch.muya.e2e.$svc" "$q"
  plutil -insert EnvironmentVariables -dictionary "$q"
  plutil -insert EnvironmentVariables.HOME -string "$E2E_HOME" "$q"
  case "$svc" in
    # `open` would start the relaunched app with the real home, which the e2e app refuses; this passes HOME on.
    muyad) args=(--socket "$E2E_RUN/muyad.sock" --ptyd "$E2E_RUN/ptyd.sock")
           plutil -insert EnvironmentVariables.MUYA_SWITCHOVER_PASS_ENV -string 1 "$q"
           [ -z "$E2E_KEYCHAIN" ] || plutil -insert EnvironmentVariables.MUYA_E2E_KEYCHAIN -string "$E2E_KEYCHAIN" "$q" ;;
    ptyd)  args=(--socket "$E2E_RUN/ptyd.sock"); plutil -insert ProgramArguments -array "$q"
           plutil -insert ProgramArguments -string Contents/MacOS/muya-ptyd -append "$q" ;;
    *) log "no e2e mapping for LaunchAgent $svc"; exit 1 ;;
  esac
  for a in "${args[@]}"; do plutil -insert ProgramArguments -string "$a" -append "$q"; done
  # The signed scenarios read the daemons' own lines; next to the state root, which must end empty.
  plutil -insert StandardErrorPath -string "$E2E_LOGS/$svc.log" "$q"
done
# The notifier helper: muyad launches it for permission-prompt notifications while no Muya window runs (it posts through
# UNUserNotificationCenter, so the banner carries Muya's icon). Ad-hoc signed here; sign.sh re-signs it for release.
MUYA_NOTIFIER_E2E=${MUYA_E2E_ID:+1} bash "$NATIVE/helpers/notifier/build.sh" "$RELEASE_TARGET/helper" "$VERSION" "$BUILD" >/dev/null
cp -R "$RELEASE_TARGET/helper/MuyaNotifier.app" "$APP/Contents/Helpers/"
if [ -n "${MUYA_E2E_ID:-}" ]; then
  # D17: no second bundle on disk with a production id; muyad finds the notifier by path, not by id.
  N="$APP/Contents/Helpers/MuyaNotifier.app"
  plutil -replace CFBundleIdentifier -string com.staunch.muya.e2e.notifier "$N/Contents/Info.plist"
  codesign --force --sign - --identifier com.staunch.muya.e2e.notifier "$N" 2>/dev/null
fi
cp "$REPO/src-tauri/icons/icon.icns" "$APP/Contents/Resources/Muya.icns"
# The Swift app's OWN resources. The shipping bundle is assembled from scratch and only the binary is taken from the
# app build, so anything in its Resources has to be carried over by hand. Without MenuBarIcon.png the menu bar item
# falls back to a text title, and without Fonts/ the whole UI quietly runs on system fonts instead of the bundled
# IBM Plex Sans / JetBrains Mono — neither is visible in the finished package, so this is a hard gate (L105's lesson).
APP_RES=$(cd "$(dirname "$APP_BIN")/../Resources" && pwd)
for r in MenuBarIcon.png Fonts; do
  [ -e "$APP_RES/$r" ] || { log "the app build has no Resources/$r, so it would ship without it"; exit 1; }
  cp -R "$APP_RES/$r" "$APP/Contents/Resources/"
done
# Made from the code of this very build; the file in the repository can be older.
python3 -I "$HERE/licences.py" notices > "$APP/Contents/Resources/THIRD_PARTY_NOTICES.md"
python3 -I "$HERE/licences.py" check >&2 || { log "a dependency has no known licence"; exit 1; }
chmod 755 "$APP"/Contents/MacOS/*
plutil -lint "$APP/Contents/Info.plist" "$APP"/Contents/Library/LaunchAgents/*.plist >&2
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")" = "$BUNDLE_ID" ] || { log "bundle id did not take"; exit 1; }
[ ! -e "$APP/Contents/Library/LaunchAgents/com.staunch.muya.scheduler.plist" ] || { log "the classic scheduler agent must not ship in Muya 5"; exit 1; }

# No machine-specific string in anything we ship.
leak=$(strings "$APP"/Contents/MacOS/* "$APP"/Contents/Helpers/*/Contents/MacOS/* | grep -E "/Users/" | head -3 || true)
[ -z "$leak" ] || { log "a home path leaked into a binary:"; echo "$leak" >&2; exit 1; }
# A shipping flavour must not carry the e2e hooks (only the throwaway e2e build has them).
if [ -z "${MUYA_E2E_ID:-}" ]; then
  lh=$(strings "$APP/Contents/MacOS/muya" | grep -E "MUYA_LAUNCHER_FAKE_MAJOR|MUYA_LAUNCHER_NO_DIALOG" | head -3 || true)
  [ -z "$lh" ] || { log "the shipping launcher contains test overrides:"; echo "$lh" >&2; exit 1; }
  hooks=$(strings -a "$APP"/Contents/MacOS/* | grep -E "MUYA_SWITCHOVER_(E2E|PASS_ENV)" | head -3 || true)
  [ -z "$hooks" ] || { log "the shipping muyad contains e2e overrides:"; echo "$hooks" >&2; exit 1; }
  # Nor the handoff / park fault switches and debug RPCs (D11, AC58).
  bash "$HERE/check-no-test-hooks.sh" "$APP" >&2 || { log "the shipping bundle carries test hooks"; exit 1; }
  # Nor the D17 e2e namespace or its real-home guard, in any binary or LaunchAgent.
  e2e=$({ strings -a "$APP"/Contents/MacOS/* "$APP"/Contents/Helpers/*/Contents/MacOS/*; cat "$APP"/Contents/Library/LaunchAgents/*.plist; } | grep -E "com\.staunch\.muya\.e2e|MuyaE2E|test build refuses" | sort -u | head -3 || true)
  [ -z "$e2e" ] || { log "the shipping bundle names the e2e variant:"; echo "$e2e" >&2; exit 1; }
else
  # D17 the other way: no e2e binary or LaunchAgent may name a production id (AC44(a)), and each daemon has its own.
  prod=$({ strings -a "$APP"/Contents/MacOS/* "$APP"/Contents/Helpers/*/Contents/MacOS/*; cat "$APP"/Contents/Library/LaunchAgents/*.plist; } | grep -oE "com\.staunch\.muya\.(muyad|ptyd|scrollback|vault|scheduler|mcp|muyactl)([^A-Za-z0-9_-]|$)" | sort -u | head -5 || true)
  [ -z "$prod" ] || { log "the e2e bundle names a production id:"; echo "$prod" >&2; exit 1; }
  for b in muyad muya-ptyd muyactl MuyaNative; do
    s=$(strings -a "$APP/Contents/MacOS/$b")
    # muyactl names no peer id of its own; it only needs the guard.
    [ "$b" = muyactl ] || grep -q "com\.staunch\.muya\.e2e" <<<"$s" || { log "$b does not carry the e2e namespace"; exit 1; }
    grep -q "test build refuses" <<<"$s" || { log "$b has no real-home guard"; exit 1; }
  done
  # AC44(e): the helpers too (launcher, sidecar, notifier).
  for f in "$APP/Contents/MacOS/muya" "$APP/Contents/MacOS/muya-ssh-mcp" "$APP/Contents/Helpers/MuyaNotifier.app/Contents/MacOS/MuyaNotifier"; do
    strings -a "$f" | grep -q "test build refuses" || { log "$(basename "$f") has no real-home guard"; exit 1; }
  done
  for q in "$APP"/Contents/Library/LaunchAgents/*.plist; do
    case "$(basename "$q")" in com.staunch.muya.e2e.*) ;; *) log "an e2e LaunchAgent has a production name: $q"; exit 1 ;; esac
  done
fi
if [ -f "$NATIVE/labs/Cargo.toml" ]; then bash "$PARTS" check "$APP"; fi
log "assembled $APP ($BUNDLE_ID $VERSION)"
