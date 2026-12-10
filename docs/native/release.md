# Native release prep (Faz 5 prep, 2026-11-04)

Scripts live in `native/scripts/`. Everything here is local and ad-hoc: nothing was notarized, uploaded or signed with a real identity.

## Order of a release

| # | Step | Command | Status |
|---|---|---|---|
| 1 | Notices regenerated | `native/scripts/notices.sh` | done (349 rows) |
| 2 | Licence check | `native/scripts/licence-check.sh` | done: 348 components, 0 copyleft, 0 unknown |
| 3 | Assemble `Muya.app` | `native/scripts/bundle.sh` | done |
| 4 | Sign inside-out | `native/scripts/sign.sh` (ad-hoc) / `MUYA_SIGN_IDENTITY=... sign.sh` | ad-hoc done; real identity NOT run |
| 5 | Notarize + staple | (see `spikes/hello-bundle/build.sh --notarize`) | operator |
| 6 | Sparkle key + appcast | not set up yet | operator |
| 7 | Gatekeeper on a clean second user | `spctl -a -vvv -t exec Muya.app` | operator (needs a second macOS account) |

## Signing order (sign.sh)

1. `muya-ptyd` (`com.staunch.muya.ptyd`) 2. `muyad` (`.muyad`) 3. `muyactl` (`.muyactl`) 4. `muya-ssh-mcp` (`.mcp`)
5. Sparkle helpers (XPC services, Autoupdate, Updater.app, deepest first; the loop is in place, no framework is bundled yet)
6. The app (`com.staunch.muya`).

Each executable keeps the identifier `muya-peer` expects (`APP_ID`, `PTYD_ID`, ...): the peer gate matches identifier plus our Team ID, so re-signing under another identifier breaks the sockets. Hardened runtime on everything; entitlement files (`bundle/app.entitlements`, `bundle/daemon.entitlements`) are empty on purpose, add an entitlement only with a measured need.

## Bundle layout (bundle.sh)

`Contents/MacOS/{MuyaNative, muya-ptyd, muyad, muyactl, muya-ssh-mcp}`, `Contents/Library/LaunchAgents/com.staunch.muya.{ptyd,muyad}.plist` (`BundleProgram`, `ProcessType=Interactive`, `ThrottleInterval=1`, `AssociatedBundleIdentifiers=com.staunch.muya`, from the S2 spike measurements), `Contents/Resources/THIRD_PARTY_NOTICES.md`.
Rust builds go to `native/target-release` (release, `--locked`, paths remapped); the sidecar is built from `native/crates/muya-mcp` (`cargo build --release --locked -p muya-mcp --bin muya-ssh-mcp`) into `native/target-release/sidecar`, and `bundle.sh` refuses a stale one (`stale sidecar`).

## What was run

- `bundle.sh`: builds. Its leak gate (`strings | grep /Users/`) first FAILED on the prebuilt `src-tauri/binaries/muya-ssh-mcp-*` (cargo registry paths from the home directory); bundle.sh now builds the sidecar with path remapping instead. The prebuilt copy must not be shipped.
- `sign.sh` (ad-hoc): `codesign --verify --deep --strict` passes ("valid on disk", "satisfies its Designated Requirement"); flags `adhoc,runtime`, no Team ID. `spctl -a -vv` = **rejected**, as expected for ad-hoc.
- Launch test with a temp HOME and temp sockets: bundled `muya-ptyd`, `muyad`, `MuyaNative` started by hand, two sessions created and a command typed through the app, the sidebar listed both from the bundled daemons (`release-bundle-launch.png`, no user name visible); all three processes stopped by PID. Ad-hoc daemons log "unsigned build — accepting same-user peers", so the identifier + Team ID gate is only exercised with a real signature (see operator list).

## Licences

No GPL/AGPL/LGPL in the cargo graph (cargo metadata, all platforms, 348 crates); `webpki-roots` is CDLA-Permissive-2.0 (added to the allow list). The Swift app has no packages. Ghostty core, Highway, simdutf and Zig compiler_rt are listed by hand. The ADR note (Muya may move to GPL-3.0 if STTextView is chosen) is therefore the only copyleft question, and it is undecided: re-run `licence-check.sh` after that choice, it reports copyleft entries explicitly.

## Needs the operator

- Developer ID identity: `MUYA_SIGN_IDENTITY="Developer ID Application: ..." native/scripts/sign.sh` (adds `--timestamp`), then notarize with the `apex-notary` keychain profile and staple.
- Re-run the peer-gate checks (identifier + Team ID, getsid refusal) on the real-signed bundle (AC6 note in the progress doc).
- `spctl` on a clean second macOS account; SMAppService approval states (S5).
- Sparkle EdDSA key and appcast; then add the framework and sign its helpers (step 5 of the order).
- STTextView / licence decision.
- Bundle id is `com.staunch.muya` (matches `muya-peer`); the app's `Info.plist` in `native/scripts/bundle/` is the release one, `native/app/Info.plist` stays the dev one.

## Runbook: updates that keep sessions

Specification: `docs/prd-update-keeps-sessions.md`. Lifecycle: `docs/SYSTEM.md` §15. Code: `native/crates/muyad/src/{lib,handoff,registry,restore,scrollback_host}.rs`.

### Where the state lives

The muyad state directory is the socket directory: `~/Library/Application Support/Muya`, or `$TMPDIR/muya` when that path would make a socket path longer than 103 bytes (`muya_peer::socket_dir`). `muyactl doctor` prints it on its `socket dir` line. A dev stack can move it with `muyad --state-dir <dir>`.

| File | What it holds | When it is damaged |
|---|---|---|
| `session-registry.json` | schema 1; one entry per session (uuid, state, resume facts) | unparsable: moved aside to `session-registry.json.corrupt-<ms>` at start and an empty registry is used; higher schema: left untouched, never written, `registry_unreadable: true` |
| `handoff-attempts.json` | schema 1; `attempts[]` (`pair`, `kind` = `handoff`/`idle`, `state` = `started`/`ok`/`refused`/`failed`, `pid`, `at_ms`, `detail`, `tries`) and `deaths[]` (ms) | unparsable or another schema: never overwritten; ptyd stays deferred with `handoff_failed` and detail `attempt latch unreadable: ...` |
| `scrollback/<uuid>.bin` | encrypted terminal output of one session (format D24) | a file that cannot be read is logged as `stored output unreadable` and the session is restored without its old output |
| `scrollback-key.json` | key id and write counter (no key bytes) | newer schema: persistence stays off for that start |
| `scrollback.key` | the key, only for dev-signed builds (no Team ID), mode 0600 | signed builds keep the key in the login Keychain instead: service `com.staunch.muya.scrollback`, account `scrollback-key` |

muyad writes its diagnostics ("logged" below) to stderr. The shipped LaunchAgent plist sets no `StandardErrorPath`, so on a release build those lines are not kept in any file; they are visible on dev stacks, which capture stderr.

These are plain files; read them with `jq` (for example `jq '.attempts' handoff-attempts.json`). Do not edit them while muyad runs, except for the moves described below.

### Read `upgrade.status`

A shipped build has no command-line client for it: `muyactl` speaks only `status`, `sessions`, `doctor` and `secret exec`, and the app reads `upgrade.status` for its restart dialog. On a release build, read the state files above. On a test-hooks dev stack (`bash app/build.sh`, never a release build), ask the app over its debug socket:

```bash
printf 'ac-upgrade-status\n' | nc -U -w 40 "$MUYA_DEBUG_SOCKET"     # upgrade.status, raw JSON
printf 'ac-rpc restore.status\n' | nc -U -w 8 "$MUYA_DEBUG_SOCKET"  # also sessions.registry
printf 'state restore\n' | nc -U -w 8 "$MUYA_DEBUG_SOCKET"          # the restore line the window shows
```

| Field | Meaning |
|---|---|
| `ptyd_linked` | muyad reaches ptyd now (the call tries the link) |
| `ptyd_deferred`, `ptyd_deferred_reason` | ptyd runs an image other than muyad's sibling and is kept: `legacy` (a protocol 1.3 ptyd, no handoff possible), `writer_denied` (this release's handoff policy declines that ptyd build), `handoff_retrying` (a transient refusal; retried after 30 s, at most 3 tries), `handoff_failed` (the latch says this image pair failed, or the latch file is unreadable), `disabled` (test-hooks builds only) |
| `ptyd_replace_required` | this release's policy requires the running ptyd build to be replaced (D23): never automatic and no `Handoff`; the app's restart dialog asks, and its Restart ends the sessions |
| `last_handoff_refused` | the detail of the last refusal or failure (ptyd's `HandoffRefused` reason, or the latch detail) |
| `handoff_in_progress` | a handoff is running; the link is held for up to 15 s |
| `ptyd_unverified` | the ptyd on the socket could not be verified as ours; muyad did not link |
| `registry_unreadable` | `session-registry.json` is from a newer build; nothing is written, nothing is restored |
| `registry_stale` | the last registry write failed (for example a full disk); the previous file is kept |
| `restart_needed`, `ptyd_compat`, `ptyd_required` | protocol skew between muyad and ptyd (the restart dialog's case) |

`restore.status` adds `pending`, `done`, `total`, `failed[]`, `output` (`restored` / `unavailable`), `suspended`, `offered`, `cause` (`reboot` / `ptyd_lost` / `handoff_failed`), `opted_out`, `running`, `in_flight`.

### Force the restore path

Sessions are restored from `session-registry.json` whenever muyad's link finds that ptyd lost them.

- **Release build:** `launchctl kickstart -k gui/$(id -u)/com.staunch.muya.ptyd` restarts ptyd. This ends every session process. When the app is connected it sees `pending > 0` and calls `restore.begin`, and muyad restores each entry (cause `ptyd_lost`), resuming Claude and Codex conversations from the registry; without a connected app nothing is restored until one connects. Each such kill counts as a ptyd death, so three within 10 minutes suspend automatic restore (next point). Only do this on purpose.
- **Restore paused:** after 3 ptyd deaths within 10 minutes automatic restore stops (`suspended: true`) and the window shows `Restore paused — N sessions` with **Restore now**. That button calls `restore.now`, which lifts the suspension and the reboot opt-out for this pass and retries the failed entries.
- **Test-hooks dev stack only** (compiled out of release builds, AC58): `MUYA_TEST_RESTORE_CAUSE=reboot|ptyd_lost|handoff_failed` on muyad forces the cause; `MUYA_TEST_DISABLE_DURABLE_RESTORE=1` is the negative control; `MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC=1` on ptyd makes a handoff fail after the exec. `native/app/verify-durable-restore.sh` drives all of them on a throwaway stack.

### Clear a failed-handoff latch

A failed image pair never gets `Handoff` again; ptyd stays deferred (`handoff_failed`) until it holds no sessions.

1. Preferred (latch file readable): let the built-in path finish. When the last session is closed and an app speaking protocol 1.4 or newer is connected, muyad replaces ptyd once (`idle` record). A new release forms a new pair, so the latch does not block it.
   An unreadable latch file also blocks this idle replacement (muyad logs `no idle replacement: ...`), so step 2 is then the only route.
2. Manual, only after the cause is understood (read `last_handoff_refused` and `jq '.attempts' handoff-attempts.json`): move the file aside, `mv handoff-attempts.json handoff-attempts.json.cleared-$(date +%s)`. muyad re-reads it on every check, so a missing file counts as an empty latch at once: the next check (within about 2 s) may send `Handoff` again while sessions run. The same file holds the `deaths` used for the restore suspension and the `idle` records, so both reset too. If the retried handoff fails the same way, the session processes are lost and restored from the registry, and the pair is latched `failed` again.

### Recover a damaged or unreadable session registry

- **Unparsable file:** muyad already moved it to `session-registry.json.corrupt-<ms>` and started empty. Running sessions keep running and are entered again on the next link as plain shell entries (resume facts that lived only in the old file are gone). Keep the `.corrupt-` file for diagnosis; it is never read again.
- **`registry_unreadable: true` (written by a newer build, usually after a downgrade):** the file is left untouched on purpose. Reinstall the newer build, or move the file aside (`mv session-registry.json session-registry.json.aside-$(date +%s)`) and restart muyad with `launchctl kill SIGTERM gui/$(id -u)/com.staunch.muya.muyad` (KeepAlive starts it again; on `SIGTERM` muyad records `teardown_at` before it exits). A muyad restart keeps the sessions; the new muyad enters the running ones again as plain shell entries. Entries that were only in the moved file (sessions not running) are not restored.
- **Stored output of moved entries:** at its next start muyad deletes every `scrollback/<uuid>.bin` that no entry of a readable registry names. While the registry is missing or unreadable that cleanup is skipped.

### Recover an unusable scrollback key

The key is fetched off the start path with retries after 1 s, 5 s and 30 s. If it stays unavailable, persistence is off until the next muyad start: `restore.status.output` is `unavailable`, sessions are still restored, without their old output.

- **Signed build:** the key is in the login Keychain (`com.staunch.muya.scrollback`). The operator checks it with `security find-generic-password -s com.staunch.muya.scrollback` (read-only). If the item is gone, muyad creates a new key at the next start; files written under the old key cannot be read and their sessions come back without old output.
- **Dev-signed build:** move `scrollback.key` aside; the next start creates a new key. A key found without a matching `scrollback-key.json` is retired and replaced (its write count is unknown).

### Signed end-to-end run

`native/scripts/e2e-self-update.sh <happy|badsha|wrongsigner|readonly>` runs today's updater test under a throwaway `HOME`. Inputs (env, see the script header): `NATIVE_ZIP`, `E2E_KEY` / `E2E_PUB`, `TAURI_CLI_DIR`, `SIGN_IDENTITY` (required); `WORK`, `E2E_MUYAD` (`cargo build -p muyad --features e2e`), `APP_FOLDER` / `APP_NAME`, `OLD_VERSION` (optional). An e2e bundle is built with `MUYA_E2E_ID=com.staunch.muya.e2e bash native/scripts/bundle.sh` into `native/target-release/bundle/e2e-<flavour>/`, never the shipping path. Pin `SIGN_IDENTITY` by its SHA-1 when the keychain holds two identical identities.

The PRD's launchd scenarios in the `com.staunch.muya.e2e.*` namespace (`happy` under real launchd, `reregister-all`, `crash-after-exec`, `from-1.3`, `impostor`, `keychain`) are added by Phase 4 part C; this section lists their flags once that lands.

Before publishing, `bash native/scripts/check-no-test-hooks.sh <Muya.app>` must print `check-no-test-hooks: N binaries clean` (AC58); `bundle.sh` runs it on every shipping flavour.

## Agent client connect check

The sidecar `Contents/MacOS/muya-ssh-mcp` (source `native/crates/muya-mcp`) is what Claude Code and Codex start over stdio. A bundle that
passes its own tests can still be refused by a client that changed, so before a publish the current Claude Code and the current Codex are
pointed at the bundled sidecar and must list its tools (48 in the default `full` mode: the 45 tools and `search_tools`, `describe_tool`,
`run_tool`). The two client versions are written down with the evidence below (D35).

- Claude Code: `claude mcp add muya-check -- <bundle>/Contents/MacOS/muya-ssh-mcp`, start a session, ask it to list the `muya-check` tools; remove the entry afterwards. Note `claude --version`.
- Codex: add the same command as an MCP server in a throwaway Codex config, start `codex`, ask it to list the tools. Note `codex --version`.

Recorded evidence step (D41). Run it on the publishing machine after `release-v5.sh` and before `publish-v5.sh`, and before anything else
rebuilds `native/target-release`: that directory holds the signed bundle of the release flavour, and the bridge flavour is built into it
afterwards with another product version.

1. `shasum -a 256` of the signed `Contents/MacOS/muya-ssh-mcp` of each flavour, and that file's `--version` line (`muya-mcp <version>+tools-<8 hex>`).
2. `MUYA_GW_RELEASE_CHECK=1 MUYA_GW_SIDECAR=<signed file> bash native/app/verify-mcp-gateway.sh`, with `<signed file>` the
   `native/target-release/bundle/release/Muya.app/Contents/MacOS/muya-ssh-mcp` of the signed bundle. The run starts the daemons that
   lie beside the sidecar, `Contents/MacOS/muyad` of the same signed bundle with `muya-ptyd` beside it, the pair `release-v5.sh` built and
   copied there, inside a throwaway `HOME`; it prints a `PASS` line for steps 0 to 11 and a `SKIP` line for steps 12 and 13, which compare timings and memory with the `BASE` daemons that exist only on the build machine. It builds nothing and never touches the running Muya.
3. The two client versions from the check above.
4. Everything above, written to `native/target-release/v5-release/sidecar-evidence.txt` beside the release artifacts.

A failing evidence run, or a client that cannot list the tools, is a reason not to publish. `publish-v5.sh` does not check this file:
reading it is the operator's step.
