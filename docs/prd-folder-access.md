# Mini-PRD: Folder access — Muya asks for Documents, Desktop and Downloads itself

- Date: 2026-12-11
- Type: mini-PRD (written on operator instruction; see the scope gate)
- Target release: Muya 5.0.16
- Scope gate: **ESCALATES to `spec-first-feature`** — `jev-prd-check.py size` returned `route: spec-first-feature (p=0.99)`, and the table fires on three rows: a privacy/consent boundary is touched (macOS TCC), an inter-process contract changes (`muyad` ↔ `muya-ptyd` protocol 1.4 → 1.5), and the work spans three processes. The operator asked for the best possible mini-PRD regardless; the main session decides whether the review gate runs on this document or on a full PRD built from it.
- Review: pending (run by the main session)

## 0. Intent Lock (the only operator input — closed)

Locked: `2026-12-11` · Approved by: `operator`

| Field | Locked value |
|---|---|
| Actor — who triggers it | Every Muya user, at first run and after updating to 5.0.16. |
| Success — observable, binary | At first run — and once after the update for existing users — Muya itself requests access to `~/Documents`, `~/Desktop` and `~/Downloads` (the grant covers everything below each folder) from the process(es) that actually run terminals and agent sessions, so that after the user clicks Allow, `ls` and Claude/Codex sessions work in those folders. Settings shows a per-folder status (granted / denied / not asked). A denial is detected and Muya offers "Ask again" (reset Muya's own TCC decision for its own bundle ids, then raise the prompt again) and "Open Settings" (Privacy > Files and Folders). The user sees as few prompts as possible. |
| Failure — observable, binary | A terminal still gets "Operation not permitted" after the user allowed; a prompt appears at a random background moment; the user is asked again after allowing; probing breaks something or raises a prompt when the user did not start the flow. |
| Explicit out-of-scope | Full Disk Access (stays exactly as it is); other users' folders (Unix permissions, not TCC); network and removable volumes; an MDM PPPC profile (follow-up note only). |
| User-facing naming | "Folder access" (Settings > Privacy group and the first-run card). UI text in English. |

Hard limit, stated plainly: **no app can click Allow for the user.** Muya can only ask, detect the answer and ask again.

Operator priority: it must work first; tests stay light and targeted.

Anything not covered here and needed later → §8 Assumption Register. No question goes back to the operator.

## 1. Problem

A user ran `ls` on a folder under `~/Documents` in a Muya terminal and got "Operation not permitted". macOS protects Documents, Desktop and Downloads with a per-folder consent (TCC "Files and Folders"). The shell is a child of `muya-ptyd`, a launchd agent, so macOS holds the daemon — not the window the user is looking at — accountable (`native/crates/muya-ptyd/build.rs:1`, `native/crates/muyad/build.rs:35`). The consent dialog came at an unrelated moment, was denied or missed, and macOS remembers a denial without asking again. Muya never checks and never re-asks; the only existing check (`native/app/Sources/Logic/FullDiskAccess.swift:29`) probes Full Disk Access from the app process, which says nothing about the daemon (known gap recorded in `docs/prd-full-disk-access.md:29`).

## 2. Scope

- In:
  - A probe that runs **inside `muya-ptyd`** (the parent of every shell and agent session), then inside `muyad` and the app, for the three folders, started only by a user action.
  - A first-run card and a once-after-update card ("Folder access") that starts the probe when the user presses Continue.
  - Settings > Privacy: a "Folder access" group with one status per folder and the buttons `Allow access`, `Ask again`, `Open Settings`.
  - "Ask again": `tccutil reset <service> <own id>` for the denied folder only, then the probe again.
  - Wire: one new request/notification pair between `muyad` and `muya-ptyd` (protocol minor 5), one new `muyad` RPC method.
- Out: everything in the Intent Lock's out-of-scope row; any change to the Full Disk Access step, its wording or its probe; changing which process spawns sessions; restarting `muya-ptyd`; the three usage strings (already shipped in all three identities: `native/scripts/bundle/Info.plist:70`, `native/crates/muya-ptyd/info.plist:11`, `native/crates/muyad/info.plist:11`).

> No effort / person-day / sprint estimate. Scope is product intent, not an engineering constraint.

### 2.1 Behaviour (the contract the AC test)

**Who asks.** Three Muya processes read user folders: `muya-ptyd` (shells, Claude, Codex are its children: `docs/SYSTEM.md:127`), `muyad` (git and inventory on workspace roots: `native/crates/muyad/src/rpc.rs:875`) and the app (file tree: `native/app/Sources/Logic/FileLogic.swift:37`). For each folder the flow probes in the fixed order **ptyd → muyad → app**, and moves to the next folder only when the current one is answered. Folders go in the order Documents, Desktop, Downloads. One macOS dialog is on screen at a time.

**What a probe is.** The process lists the folder (`opendir`/`readdir` of the folder itself, nothing below it is read or kept). Result: `granted` (listing worked), `denied` (EPERM or EACCES), `missing` (ENOENT: the folder does not exist; shown as granted-not-applicable, never as a problem), `error` (anything else), `skipped` (not a real install, see below). The daemons compute the three paths themselves from the account's passwd home; the request carries only the folder name (`documents` | `desktop` | `downloads`). No client can make a daemon probe an arbitrary path.

**A probe may block for as long as the macOS dialog is up.** It therefore runs on its own thread in each process. `muya-ptyd` answers the request at once with `Ok` and sends the result later as an unsolicited frame, the way it already reports `Exited` (`native/crates/muya-proto/src/lib.rs:218`). Session I/O, `Spawn`, `List`, `Attach`, `Handoff` and `Upgrade` are served normally while a probe waits. At most one probe per folder is in flight per process; a second request for the same folder joins the first.

**A pending probe always ends.** The card and the Settings window can be closed while a dialog is up (`Not now` / Esc / Close stay enabled); a result that arrives later still updates the stored status. If `muya-ptyd` gets `Handoff` or `Upgrade` while a probe is pending, it first sends the result `interrupted` for each pending probe, then proceeds (the handoff is not refused; the macOS dialog may stay on screen and the user's answer is still recorded by macOS). If the `muyad` link drops or `muyad` restarts, the RPC fails. In every such case the row returns to its previously stored status, shows "Interrupted. Try again.", and `Continue` / `Allow access` are enabled again. `interrupted` never changes a stored status.

**Status is Muya's record, not a live read.** macOS has no way to ask "was this folder answered?" without raising the dialog when it was not. So:

| Stored status (per folder) | Meaning | May Muya probe without a click? |
|---|---|---|
| `notAsked` (default, also for every existing install) | Muya has never run the flow for this folder | **No.** Only `Continue`, `Allow access` or `Ask again` probes it. |
| `granted` | Last probe: all three processes could list it | Yes, but only while the Folder access card or the Settings window is visible (re-read when the app becomes active, as the Full Disk Access row does at `native/app/Sources/App/FullDiskAccessUI.swift:26`). |
| `denied` | Last probe: at least one process got EPERM/EACCES | Same as `granted`. |
| `unknown` | The running `muya-ptyd` does not speak protocol 1.5, or the probe returned `error` | No. |

Nothing probes at launch, on a timer, on session start or in the background.

**First run and once after the update.** One rule covers both: the card is offered when the stored key `folderAccessOffered` is not set, the install is real (`LoginItem.isRealHome`, `native/app/Sources/App/Services.swift:111`), the background service is running without a problem, no other card is up, and `muya-ptyd` speaks protocol 1.5. An install updated from 5.0.15 has no such key, so it gets the card once. The key is set when the user presses `Continue` or `Not now`. If `muya-ptyd` is still an older build (an update replaces ptyd in place by `execve` only when the handoff is accepted, otherwise the old process keeps running with its sessions: `native/crates/muya-ptyd/src/lib.rs:675`, `native/crates/muya-ptyd/src/handoff.rs:616`), the card is **deferred** — not shown, key not set — and offered on a later launch once ptyd speaks 1.5. The Folder access card is offered before the optional Full Disk Access card; the two never show together.

**Card.** Title "Let Muya work in your folders". Body: "Your terminals and Claude sessions run inside Muya. macOS asks once for each of Documents, Desktop and Downloads. Press Continue, then choose Allow in each macOS dialog. Muya cannot answer the dialog for you." Three status rows. Buttons `Not now` (Esc) and `Continue` (Return, primary). While a dialog is pending the row reads "Waiting for your answer in the macOS dialog". When every folder is granted the primary button becomes `Done`.

**Settings > Privacy > Folder access.** Above the existing Full Disk Access rows. One row per folder: name, helper text, pill `Allowed` / `Denied` / `Not asked` / `Unknown`. Buttons: `Allow access` (enabled when any folder is `notAsked`), `Ask again` (enabled when any folder is `denied`), `Open Settings` (always).

**Ask again.** For each `denied` folder: run `/usr/bin/tccutil reset <service> <id>` once per Muya identity **whose own probe of that folder returned `denied`** (an identity that reported `granted` is never reset), where `<service>` is `SystemPolicyDocumentsFolder`, `SystemPolicyDesktopFolder` or `SystemPolicyDownloadsFolder` and the ids are the running app's bundle id plus the id each daemon reports about itself in its probe result (so a release, bridge or e2e build resets only its own ids). Then probe the folder again. If every `tccutil` call fails, or the new probe comes back `denied`, the row keeps `Denied` and shows: "macOS did not ask again. Switch Muya on under Privacy & Security > Files and Folders." with `Open Settings` as the primary button. Never `tccutil reset All`, never a reset without an id, never `SystemPolicyAllFiles`, never `sudo`. Because macOS may terminate a running program whose privacy decision changes (AS11), `Ask again` asks for confirmation first whenever at least one session is live: "macOS may close running terminals and sessions when it resets this permission. Ask again now?" with `Cancel` (default) and `Ask again`. With no live session it runs at once.

**Open Settings.** Opens `x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders`; if the URL cannot be opened, the Privacy & Security root (`x-apple.systempreferences:com.apple.preference.security`).

**Not a real install.** In a dev stack, a verify script or an e2e build (fake `HOME`), no process touches the real folders and `tccutil` is never run: daemons answer `skipped`, the app's prober and reset runner are replaced by test hooks.

## 3. Acceptance Criteria (binary)

Automated (run in the worktree; none touches the real home or the real TCC database):

- [ ] AC1: `PROTO_MINOR == 5` and `min_minor` returns 5 for the new probe request and its result frame — `cargo test -p muya-proto` passes with a test asserting both.
- [ ] AC2: `muya-ptyd` stays responsive during a pending probe — a `cargo test -p muya-ptyd` test injects a prober that blocks, sends the probe request, then gets a `List` reply on the same connection in under 1 second, and gets the probe result only after the prober is released.
- [ ] AC3: The daemon classifier maps success → `granted`, EPERM and EACCES → `denied`, ENOENT → `missing`, any other errno → `error` — unit test passes in `muya-core` (or the crate that owns it).
- [ ] AC4: A daemon whose `$HOME` differs from the passwd home answers `skipped` and performs zero filesystem calls on the three folders — unit test with a counting prober asserts count == 0.
- [ ] AC5: A probe request carrying anything but `documents`, `desktop` or `downloads` gets `BadRequest` from `muya-ptyd` and from the `muyad` RPC — unit tests pass.
- [ ] AC6: A `muyad` linked to a ptyd that announced minor 4 answers the RPC with `unavailable` and sends no probe frame — `cargo test -p muyad` test passes.
- [ ] AC7: The app offer rule returns `true` only when (not offered) ∧ (real install) ∧ (no service problem) ∧ (no other card) ∧ (ptyd speaks 1.5), and `false` for each single negation — `bash app/build.sh test` passes with one case per negation.
- [ ] AC8: With the card and the Settings window closed, launching the app and activating it three times makes zero prober calls and zero reset-runner calls, for each stored status `notAsked`, `granted`, `denied` and `unknown` — `native/app/verify-folder-access.sh` reads both counters from the debug socket and asserts 0 in all four runs.
- [ ] AC9: Pressing `Continue` with a simulated prober calls it in the exact order documents/ptyd, documents/muyad, documents/app, desktop/…, downloads/… and never starts a second call before the previous one returned — `verify-folder-access.sh` asserts the recorded sequence.
- [ ] AC10: After `Continue` or `Not now`, `folderAccessOffered` is set and the card is not shown on the next launch — `verify-folder-access.sh` asserts both.
- [ ] AC11: With ptyd reported as `unavailable`, the card is not shown and `folderAccessOffered` stays unset — `verify-folder-access.sh` asserts both.
- [ ] AC12: `Ask again` with one simulated folder where ptyd reported `denied` and muyad and the app reported `granted` records exactly one runner call, `/usr/bin/tccutil reset <that folder's service> <ptyd's reported id>`; with all three `denied` it records exactly three, one per id; no argv contains `All`, `SystemPolicyAllFiles` or `sudo` — unit test on the recorded argv list.
- [ ] AC13: When every simulated `tccutil` call exits non-zero, or the probe after the reset is `denied`, the row status is `Denied`, the fallback sentence is shown and `Open Settings` is the primary button — `verify-folder-access.sh` asserts the three facts for both cases.
- [ ] AC14: The Settings group shows three rows whose pills read `Allowed`, `Denied`, `Not asked` for the simulated statuses granted/denied/notAsked — `verify-folder-access.sh` reads the accessibility values and saves dark and light screenshots.
- [ ] AC15: The Folder access card and the Full Disk Access card are never on screen together; with both due, Folder access shows first — `verify-folder-access.sh` asserts via `fda-state` and the new state command.
- [ ] AC16: Full Disk Access is untouched — `git diff --stat origin/main -- native/app/Sources/Logic/FullDiskAccess.swift` is empty and the existing FDA unit tests (`native/app/Tests/FDATests.swift:13`) pass unchanged.
- [ ] AC17: The shipping build contains no test hook for this feature — `bash native/scripts/check-no-test-hooks.sh` passes.
- [ ] AC19: With the Settings window open, activating the app calls the prober for folders stored as `granted` or `denied` and makes zero calls for folders stored as `notAsked` or `unknown` — `verify-folder-access.sh` asserts the recorded folders.
- [ ] AC20: `muya-ptyd` with a pending (blocked) probe that receives `Upgrade` sends an `interrupted` result frame for that probe before it acts on the request — `cargo test -p muya-ptyd` test passes.
- [ ] AC21: A simulated `interrupted` result leaves the stored status unchanged, shows "Interrupted. Try again." and re-enables `Continue`; the card closes on Esc while a probe is pending — `verify-folder-access.sh` asserts the four facts.
- [ ] AC22: With one simulated live session, `Ask again` records zero runner calls until the confirmation's `Ask again` button is pressed, and zero after `Cancel`; with no live session it runs without the confirmation — `verify-folder-access.sh` asserts the three cases.
- [ ] AC18: Existing suites stay green — `cargo test --workspace --no-fail-fast` and `bash app/build.sh test` exit 0.

Manual (real macOS consent; **never on the operator's account** — a separate macOS user account or a VM, with a signed 5.0.16 build; result recorded in the progress file with the macOS version):

- [ ] M1: Fresh account, first run, press `Continue`, press Allow in every dialog: the number of dialogs is recorded; the criterion is met when it equals 3.
- [ ] M2: After M1, in a terminal that was **already open before** Continue was pressed, `ls ~/Documents` exits 0; a new Claude session started in `~/Documents` lists files.
- [ ] M3: Fresh account, press Don't Allow for Documents: the Documents row reads `Denied`; `Ask again` raises the macOS dialog again; after Allow the row reads `Allowed` and `ls ~/Documents` exits 0 in an already-open terminal; the pids of `muya-ptyd`, `muyad`, the app and that terminal's shell are the same before and after `Ask again` (recorded).
- [ ] M4: `Open Settings` lands on Privacy & Security > Files and Folders (or, failing that, on Privacy & Security); which one is recorded.
- [ ] M5: Account with every folder `notAsked`, `Not now` pressed, Muya left running with one idle terminal for 10 minutes: zero macOS folder dialogs appear.
- [ ] M7: The reported case: on 5.0.15, run `ls ~/Documents` in a terminal and press Don't Allow; keep the terminal; update to 5.0.16; press `Continue`: Documents reads `Denied` and no macOS dialog appears; `Ask again` raises the dialog; after Allow, `ls ~/Documents` exits 0 in the kept terminal.
- [ ] M6: Update path: install 5.0.15, open one terminal, update to 5.0.16 with the terminal kept: the card appears once; after Allow, `ls ~/Documents` exits 0 in the kept terminal.

## 4. Protection List (do not touch)

- The optional Full Disk Access step: `native/app/Sources/Logic/FullDiskAccess.swift` (no edit), the `FDASection` rows, the `FDAStepView` card, its `fdaStepDismissed` key, its offer rule and wording, the `fda-*` debug commands (`native/app/Sources/App/DebugAC1921.swift:125`).
- Login Items onboarding and the restart dialog (`native/app/Sources/App/Onboarding.swift:347`): the new card waits behind them exactly as the FDA card does.
- `muya-ptyd` session handling: `Spawn`, `Attach`, ring, tracker, in-place handoff (`native/crates/muya-ptyd/src/lib.rs:675`) and `Upgrade`. This feature never restarts, replaces or signals ptyd and never closes a session.
- Protocol compatibility: major stays 1, `MINOR_FLOOR` stays 0 (`native/crates/muya-proto/src/lib.rs:28`); a 1.4 peer keeps working; existing messages and their `min_minor` are unchanged.
- The embedded daemon plists and the app `Info.plist` usage strings and bundle ids; the LaunchAgent plists (`AssociatedBundleIdentifiers`, `BundleProgram`); signing identifiers in `native/scripts/sign.sh:25`.
- The operator's running Muya, real home and real TCC database: no test, script or agent runs `tccutil` or lists the real protected folders.
- `prefs.json` / `ui-prefs.json` format: new keys only. `~/.claude/muya-app.json` is not used (its writer drops unknown keys: `docs/SYSTEM.md:210`).
- Classic Muya 4 (`src/`, `src-tauri/`) including its `FileAccessGate` (`src/components/FileAccessGate.tsx:60`): reference only, no edit.
- Existing Settings rows, Save/Close behaviour, and the vault / Touch ID flows.

## 5. Integration / Harmony (do not leave blank)

> Filled from `docs/SYSTEM.md` §15 and targeted grep.

- Auth:
  - macOS consent is the "auth" here. The accountable process for sessions is the daemon: `native/crates/muya-ptyd/build.rs:1`, `native/crates/muyad/build.rs:35`. Both agents declare the app as their associated bundle: `native/scripts/bundle/LaunchAgents/com.staunch.muya.ptyd.plist:5`, `native/scripts/bundle/LaunchAgents/com.staunch.muya.muyad.plist:5`. The daemons' embedded identities are `native/crates/muya-ptyd/info.plist:5` and `native/crates/muyad/info.plist:5`; the e2e build renames them (`native/crates/muya-ptyd/build.rs:7`).
  - Socket auth is unchanged: `muya-ptyd` serves `muyad` and `muyactl` only, behind the signed-peer check (`docs/SYSTEM.md:129`, `docs/SYSTEM.md:136`); the new request needs no new privilege and is accepted from role `Muyad` only. The `muyad` RPC is reachable by the app through the existing `Rpc` control (`native/crates/muya-proto/src/lib.rs:230`).
- Service/Table:
  - Wire: add the probe request and its result frame to `Control` (`native/crates/muya-proto/src/lib.rs:161`), register them in `min_minor` (`native/crates/muya-proto/src/lib.rs:384`), bump `PROTO_MINOR` (`native/crates/muya-proto/src/lib.rs:26`) and add `MINOR_FOLDER_ACCESS = 5` beside `MINOR_HANDOFF` (`native/crates/muya-proto/src/lib.rs:36`). ptyd already refuses a message above the announced minor (`native/crates/muya-ptyd/src/lib.rs:500`).
  - ptyd: handle the request next to `Spawn` (`native/crates/muya-ptyd/src/lib.rs:588`); the result is pushed like `Exited`, which `muyad` already receives outside a request/reply pair (`native/crates/muyad/src/lib.rs:2171`).
  - muyad: one RPC method `folder_access.probe` in the method table (`native/crates/muyad/src/rpc.rs:513` shows the pattern); it learns ptyd's minor from the `Welcome` it already reads (`native/crates/muyad/src/lib.rs:468`).
  - Shared probe + classifier: `muya-core`, next to the classic helper that already names the three folders (`native/crates/muya-core/src/fs.rs:856`). The classic `file_access_status` (`native/crates/muya-core/src/fs.rs:870`) is not reused as is: it reads `$HOME` and returns only a boolean.
  - No table, no new file: the per-folder status and `folderAccessOffered` are keys in the app's existing prefs store (`native/app/Sources/Logic/PrefsLogic.swift:42`), the same store that holds `fdaStepDismissed` (`native/app/Sources/Logic/FullDiskAccess.swift:26`).
- Convention:
  - Logic/UI split and injected system calls, copied from Full Disk Access: pure logic with an injected opener in `Sources/Logic` (`native/app/Sources/Logic/FullDiskAccess.swift:38`), model + Settings section + card in `Sources/App` (`native/app/Sources/App/FullDiskAccessUI.swift:9`, `native/app/Sources/App/FullDiskAccessUI.swift:79`, `native/app/Sources/App/FullDiskAccessUI.swift:109`), card built on `ModalOverlay` and offered from `ServiceGate` (`native/app/Sources/App/Onboarding.swift:347`), Settings group registered like `fda` (`native/app/Sources/App/SettingsPalette.swift:51`, `native/app/Sources/App/SettingsPalette.swift:137`).
  - Real-install gate: `native/app/Sources/App/Onboarding.swift:340` and `native/app/Sources/App/Services.swift:111`.
  - Test hooks behind `MUYA_TEST_HOOKS` with debug-socket commands, as `fda-set` / `fda-state` (`native/app/Sources/App/DebugAC1921.swift:128`); unit tests registered in `native/app/Tests/main.swift:469`.
  - A surface is done only when its `native/app/verify-*.sh` passes (repo `CLAUDE.md`): this feature adds `native/app/verify-folder-access.sh`.
- Risk of breakage:
  - A blocked probe stalls ptyd → prevented by the dedicated thread and proven by AC2.
  - A prompt at a random moment → prevented by the stored-status rule (§2.1 table) and proven by AC8 and M5.
  - A dev or test run touches the real folders or resets real consent → prevented by the passwd-home gate in each daemon (AC4), the app's real-install gate and injected runner (AC8, AC12).
  - An old ptyd gets a message it does not know → prevented by `min_minor` (AC1, AC6); the card defers (AC11).
  - Resetting too much → the reset is per folder, only for an own id that was denied, with a fixed argv (AC12); Full Disk Access (`SystemPolicyAllFiles`) is never reset.
  - A reset makes macOS terminate a Muya process and its sessions (AS11) → a granted identity is never reset (AC12), a live session requires confirmation (AC22), and M3 records the pids before release.
  - A probe that never returns leaves the UI stuck → every pending probe ends (AC20, AC21).
  - The FDA card and this card fight for the screen → AC15.

## 6. Decisions (with agent attribution)

| # | Decision | Why | Decided by |
|---|---|---|---|
| D1 | The probe runs inside `muya-ptyd` first, then `muyad`, then the app. | The shell that failed is a child of ptyd; macOS judges the process tree that touches the file, so only a probe from ptyd proves what a terminal will get. The app-side probe is the known blind spot of the FDA check (`docs/prd-full-disk-access.md:29`). Rejected: *app-only probe* (wrong process, can say "granted" while terminals fail); *hidden probe session through the existing `Spawn`* (no wire change, but it consumes a session id, appears in `List`, the registry and scrollback, and a failed cleanup leaves a ghost session); *recommend Full Disk Access instead* (out of scope and far broader than three folders). | drafter |
| D2 | All three processes ask in one user-started pass, per folder, in sequence. | If macOS keeps one decision for the whole app (AS1), the second and third probe are silent and the user sees 3 dialogs — the minimum macOS allows, one per folder. If it keeps separate decisions, the extra dialogs appear right after the first one, in the flow the user started, instead of at a random moment later (a locked failure). Asking from ptyd only would leave muyad's git/inventory and the app's file tree to prompt later on their own. | drafter |
| D3 | Status is persisted by Muya; a folder marked `notAsked` or `unknown` is never probed without a click. | There is no silent read of an unanswered Files and Folders decision: the read itself raises the dialog (classic Muya documents the same: `native/crates/muya-core/src/fs.rs:865`). A live refresh on app activation, as FDA does, would break the locked failure "prompts when the user did not start the flow". | drafter |
| D4 | The probe is asynchronous in ptyd (immediate `Ok`, result as a later frame). | The listing blocks until the user answers the dialog, possibly for minutes; ptyd's request loop must keep serving sessions. Rejected: a synchronous reply (stalls `muyad`'s ptyd link, and with it every terminal). | drafter |
| D5 | "Ask again" resets only the denied folder's service for Muya's own ids, by running `/usr/bin/tccutil` from the app; ids come from the running bundle and from each daemon's own report. | Apple documents `tccutil reset <service> <bundle id>` as per-user and usable without `sudo`. Reporting ids at runtime keeps release, bridge and e2e builds from resetting each other. A reset `tccutil` cannot perform (unknown id) degrades to `Open Settings` (AC13). | drafter |
| D6 | One stored flag (`folderAccessOffered`) drives both "first run" and "once after update"; no version comparison. | An install coming from 5.0.15 simply lacks the key. A version compare would need a persisted last-run version that does not exist today. | drafter |
| D7 | The offer is deferred while the running ptyd is older than protocol 1.5. | ptyd survives an update with its sessions and is replaced in place only when the handoff is accepted (`native/crates/muya-ptyd/src/lib.rs:675`, `native/crates/muya-ptyd/src/handoff.rs:616`); forcing a restart to ask a question would kill the user's sessions. | drafter |
| D8 | Daemons compute the folder paths from the passwd home; the request carries only an enum. | No new "probe this path" primitive on a socket; a fake `HOME` cannot redirect or trigger a real probe. | drafter |

> A wire message and a consent flow are decisions of the kind the scope gate reserves for `spec-first-feature`. They are recorded here because the operator asked for a mini-PRD; `software-architect` should confirm D1–D5 if the main session escalates.

## 7. 10-Year Operation (short but not empty)

| Topic | This feature's answer |
|---|---|
| Dependency lifespan / EOL | No new dependency. It relies on three macOS behaviours that Apple may change without notice: the Files and Folders consent model, `/usr/bin/tccutil`, and the `x-apple.systempreferences` URL. Each has a degraded path that still leaves the user a working route: status `Unknown`, fallback sentence + `Open Settings`, Privacy & Security root. Re-run M1–M6 on every new macOS major; record the result in `docs/prd-folder-access.progress.md`. |
| Schema / data evolution | No table. Two kinds of pref keys (`folderAccessOffered`, one status per folder); an unknown value reads as `notAsked`, which is the safe default (never probes on its own). Wire: additive minor (1.5), old peers refuse the new message by `min_minor`; no message changes shape. |
| Key / cert rotation | No new secret. TCC ties a decision to the code-signing identity: a change of Team ID or bundle id makes macOS treat Muya as a new app and every folder returns to "not asked" at the OS level while Muya's stored status still says `granted`. The Settings re-read (granted/denied folders are re-probed while Settings is visible) corrects the pill; the release checklist for any signing change must include "clear `folderAccessOffered`". |
| Backward compatibility | 5.0.15 app ↔ 5.0.16 daemons and the reverse keep working: the new message is only sent when the peer announced minor ≥ 5. Existing prefs are untouched. The FDA step is unchanged. |
| Handover / runbook | Whoever maintains Muya in year 7 needs three facts, all in this document: the probe must run in the process that parents the sessions (D1); never probe a `notAsked` folder without a click (D3); never test on a real account (§3 manual block). User-facing recovery is always `Open Settings`. Follow-up noted, not built: an MDM PPPC profile for managed fleets. |

## 8. Assumption Register

Every decision made after the Intent Lock closed, without an authoritative answer, is logged here.

| # | Assumption | Why it's the most defensible choice | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | macOS stores one Files and Folders decision per folder for the whole Muya app, and it covers `muya-ptyd`, `muyad` and their children. | Apple DTS: a helper's prompt should be "recorded for the whole app", and a launchd agent is tied to its app with `AssociatedBundleIdentifiers` — which both agents set. The tccd log quoted in `docs/prd-full-disk-access.md:13` shows the app bundle id as the subject. Against it: the operator's report calls ptyd a separate identity, and DTS calls TCC's tracing from a launchd job to its app "rather limited". The design therefore does not depend on it (D2, D5). | M1 counts more than 3 dialogs; or a second dialog for the same folder names a different program. | If false: up to 9 dialogs in the first pass instead of 3 (still inside the user-started flow). Then a follow-up decides whether muyad and the app should stop touching the folders directly. |
| AS2 | A decision made (or reset) while `muya-ptyd` runs applies to it and to already-running shells without a restart. `[NEEDS-WEB-VERIFY]` | The blocked call itself returns success once the user allows; Eclectic Light's log shows authorisation changes applied in-session, while also noting a logout "might" be needed. | M2, M3 or M6 fail in an already-open terminal but pass in a new one or after a re-login. | If false: add the line "Open a new terminal" or "Log out and back in" to the granted state. ptyd is still never restarted by this feature. |
| AS3 | `tccutil reset <service> <id>` works without root for the current user and makes macOS ask again on the next access. | Apple's own page: "By default, the command affects only your current user account", and the next access "prompts the person for permission". | M3: `Ask again` raises no dialog. | Falls back to `Open Settings` (AC13). Users who denied must flip the switch by hand. |
| AS4 | `tccutil` accepts the app's bundle id but may refuse the daemons' embedded ids ("No such bundle identifier", error -10814) because they are not registered apps. `[NEEDS-WEB-VERIFY]` | Developer reports show that error for ids the system cannot resolve. A failed call is harmless; the reset of the app id is the one that matters under AS1. | M3 fails although the app-id reset succeeded: the decision is stored under an id `tccutil` cannot address. | Same fallback as AS3. |
| AS5 | `x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders` opens the Files and Folders pane on the macOS versions Muya supports. `[NEEDS-WEB-VERIFY]` | It is the long-standing anchor; no Apple document lists it, a community list marks it unavailable on older systems, and a 2026 forum thread reports the sibling Full Disk Access anchor regressing on a recent release. | M4 lands on the Privacy & Security root or elsewhere. | The user needs one more click. The fallback sentence names the pane in words. |
| AS6 | A per-user launchd agent can raise the dialog. | Apple DTS: the prompts "only show up if the process is running in a GUI login session"; both agents run in the user's GUI session, and the reported incident shows a dialog did appear from this process tree. | M1 shows no dialog and the probe returns `denied` on a fresh account. | The whole "Muya asks" promise would need a different asker (the app). Escalate. |
| AS7 | Re-probing a folder stored as `granted` or `denied` while Settings or the card is visible is acceptable even if the user has meanwhile removed Muya's entry in System Settings (the re-probe then raises a dialog). | The user is inside Muya's Folder access UI at that moment, coming straight from the pane where they changed it; this is not a random background moment. | A user reports an unexpected dialog on opening Settings. | Drop the automatic re-read; add a `Check again` button. |
| AS8 | Listing the folder itself is a sufficient probe for "everything below it". | The consent is per top-level folder and covers its subtree (Intent Lock). | M2 passes for `~/Documents` but a nested path still fails with EPERM. | Would point to a different protection (for example an app-data or file-provider location), which is out of scope; document it. |
| AS11 | `tccutil reset` of a Files and Folders decision does not terminate the app, `muyad` or `muya-ptyd`. `[NEEDS-WEB-VERIFY]` | macOS is known to quit apps when some privacy switches change, and an Apple forum thread is titled "Unexpected SIGKILL when privacy access to folder is unchecked" (https://developer.apple.com/forums/thread/649163 — the page could not be read during research, HTTP 429, so its content is unconfirmed). The design therefore assumes the kill is possible: only denied identities are reset and live sessions need a confirmation. | M3: any recorded pid changes after `Ask again`. | If a process is killed: sessions under a killed ptyd end (the registry restore path brings them back as restored sessions). Then `Ask again` must be disabled while sessions are live and the row must offer `Open Settings` only. If no pid ever changes on any supported macOS, the confirmation can be removed. |
| AS9 | Intent gap: "once after the update" means once per install, not once per future update. | Closest reading of the lock; asking on every update would break "asked repeatedly after allowing". | Operator says otherwise. | One flag to clear in a later release. |
| AS10 | Intent gap: when `muya-ptyd` is too old to probe, deferring the card is better than probing from `muyad` and the app only. | A partial pass would show `Allowed` while terminals can still fail — the exact reported bug. | Users stay on an old ptyd for weeks and never see the card. | Add a visible hint in Settings ("Available after Muya's background service restarts"); already the `Unknown` helper text. |

Sources: Apple DTS, "On File System Permissions" — https://developer.apple.com/forums/thread/678819 · Apple DTS on launchd jobs and TCC — https://developer.apple.com/forums/thread/853725 · Apple, "Resetting access to protected resources in macOS" — https://developer.apple.com/documentation/xcode/resetting-access-to-protected-resources-in-macos · Eclectic Light, "Privacy: Files & Folders or Full Disk Access?" — https://eclecticlight.co/2026/04/08/privacy-files-folders-or-full-disk-access/ · Qt, "The curious case of the responsible process" — https://www.qt.io/blog/the-curious-case-of-the-responsible-process · `tccutil` and unknown ids — https://developer.apple.com/forums/thread/790141 , https://developer.apple.com/forums/thread/815045 · helper binaries with their own TCC identity — https://github.com/anthropics/claude-code/issues/66216 · Settings URL anchors — https://gist.github.com/rmcdongit/f66ff91e0dad78d4d6346a75ded4b751 , https://developer.apple.com/forums/thread/858112 · other terminals: Ghostty — https://github.com/ghostty-org/ghostty/discussions/12947 .

How other terminals handle it: Terminal, iTerm2, Ghostty and Warp are ordinary apps that parent their shells directly, so macOS attributes the shell to the app and prompts on first access; none was found to ask up front, and their user guidance is "allow the app under Files and Folders, or give it Full Disk Access" (search results above; no vendor document found — `[NEEDS-WEB-VERIFY]`). Best-practice standard for an up-front Files and Folders request: none published by Apple.

## 9. Open Questions

The owner must be an **agent** — not the operator. Anything needing operator input isn't a question, it's a §8 assumption.

1. Should this run as a full `spec-first-feature` PRD because the scope gate escalates? — Owner: main session (`prd-review` / `software-architect`) — Status: open
2. Exact frame names and field shapes of the probe request/result, and whether the `muyad` RPC streams per-process results or returns once — Owner: `prd-run-impl` within D1/D4/D8 — Status: open
3. AS1–AS6 and AS11 need a real consent run on a non-operator account or VM (M1–M7); until then every claim about real macOS consent in this document is unverified — Owner: `qa-eval-developer` — Status: open
