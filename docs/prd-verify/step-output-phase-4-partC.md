# Step Output — Phase: phase-4, part C (signed e2e scenarios under real launchd) (PRD `docs/prd-update-keeps-sessions.md`)

> Append-only. Each implementation/fix round is added as a new `## Retry N` block. Do not delete earlier retries.
> Created by Claude · Classification: INTERNAL

---

## Retry 0

**Date:** 2026-12-08 · **Subagent:** implementer (model claude-opus-5-5) · **Base:** 614f646
**Binding:** `docs/prd-verify/phase-4-plan.md` rulings 1-4, part C, the M3 row. Signing identity: Developer ID Application,
team 7PG95YYJ64, pinned by sha-1 (`4E168557…`, the one Phase 0 used). Nothing notarized, nothing published, no push.

### Part A open issues closed first

| Part A finding | Now |
|---|---|
| #3 D17 keychain by explicit path (AC50) | e2e build only: `KeychainKeyStore` opens one keychain file named by `MUYA_E2E_KEYCHAIN` (absolute, written into the generated muyad plist by `bundle.sh`); no default search list, user interaction off (a prompt would land on the operator's screen); unset = no key. The vault's Touch ID item lives in the data-protection keychain, which has no path, so the e2e vault refuses every keychain call. Ruling 1 applied over D17's literal "login keychain derived from getpwuid": the runs point it at a throwaway file keychain |
| #8 guard in every helper (AC44 e) | `muya` launcher (`-DMUYA_E2E`), `MuyaNotifier` (`MUYA_NOTIFIER_E2E=1` → `-D MUYA_E2E`), `muya-ssh-mcp` (src-tauri feature `e2e-sidecar`, own target dir under `target-release-e2e`); same rule as `muya_peer::real_home_refusal`; `bundle.sh` gate now requires the guard string in all 7 binaries |
| #4 cleanup of agents the app registers | e2e-only app argument `--e2e-unregister-agents` (both agents + login item through `SMAppService`, which only the registering bundle can do), then a label-guarded `launchctl bootout` |
| #5 old script | rewritten (below) |

Also added (e2e only): `StandardErrorPath` `<root>/logs/<svc>.log` in the e2e plists; `--e2e-reregister-all` (AC45 control);
`MUYA_E2E_LEDGER` (muyad `build.rs`, feature `e2e`): extra ledger lines for the re-cut old e2e ptyd (AC59). The shipping
ledger file is unchanged.

### Script: `native/scripts/e2e-self-update.sh` (rewritten; part D's Trash note kept and extended)

Scenarios `happy reregister-all crash-after-exec keychain impostor caller-class from-1.3`. Root `~/Library/Application
Support/MuyaE2E` (state root `home/`, sockets `home/run`, install, own trash, signed copies, logs); every check of a
production object is read-only. Per scenario: preflight (no e2e job loaded, no state root), production snapshot, keychain
search list, throwaway keychain created; at the end app quit, unregister, bootout, kill only pids under the root or
recorded by the run, delete-keychain, `lsregister -u`, remove the root, then `PASS e2e cleaned up`, search list compared,
`PASS production untouched` (launchctl pids of `com.staunch.muya.{muyad,ptyd}`, every Muya process outside the root with
its image path, `statusLine`, `mcpServers["muya-mcp"]`, shasum of the MCP helper and of every statusline file, dev/inode
of both production sockets, the production socket directory listing). New tools: `scripts/e2e/muyad_call.swift` (role
override, `spawn`, JSON output), `scripts/e2e/impostor.swift` (logs `accept` / `frame <type>` / `eof`, never answers).
The update is the installer's same-volume swap (old bundle renamed into the run's trash, new one copied to the same
path, app relaunched with `--switched-from=update`).

### Builds

- `MUYA_E2E_ID=com.staunch.muya.e2e MUYA_E2E_HOME=<root>/home MUYA_E2E_KEYCHAIN=<root>/kc/e2e.keychain-db [MUYA_E2E_HOOKS=1] bundle.sh` → plain + hooks; signed copies only under `<root>/signed` (ruling 4).
- v5.0.12 re-cut: `git archive v5.0.12` into scratch + `native/scripts/e2e/v5.0.12-e2e-backport.patch` (part A hunks adapted to the tag: `ServiceTakeover` label constants in `ServiceIdentity.swift`, ptyd guard and features by hand; these part C guards/flag; one compile-only split of an expression in `SessionsRail.swift` that Swift 6.3.3 could not type-check in time). Re-cut ptyd signed cdhash `a24294f6…` fed to the new plain build via `MUYA_E2E_LEDGER`.
- Production `MUYA_FLAVOR=release bundle.sh` (unsigned) after all changes: `check-no-test-hooks: 7 binaries clean`, no e2e string gate hit, exit 0.
- Tests: `cargo test -p muyad --test handoff_link` 9/9; `muya-core` scrollback 21/21 default, 22/22 `--features e2e` (new: `e2e_keystore_refuses_without_absolute_keychain_path`), credstore 27/27.
- Committed back-port patch re-checked after stripping timestamps: `patch -p1 --dry-run` on a pristine `v5.0.12` archive, exit 0, no rejects.

### Runs (signed, real launchd)

Two full runs of all 7 scenarios with the final script: run 1 `RESULT: PASS` (92 PASS, 0 FAIL), run 2 `RESULT: PASS`
(92 PASS, 0 FAIL). After the review fixes (prefs cleanup, AC49 line, unit test) two more full signed runs: run 3 and run 4
`RESULT: PASS` (100 PASS, 0 FAIL each; the 8 new checks are `e2e preferences domain removed`). Earlier single-scenario runs that failed were harness bugs, all fixed before the two runs: the
real-home check exec'd through a shell (path with a space), the impostor waited on a restarted muyad (see O4), restore
count read from a later muyad.

| AC | Result | Evidence (run 2 unless a row says run 3/4) |
|---|---|---|
| AC36 | PASS (swap path; O1) | leaders `[26897 26914]` children of ptyd 26694 before and after; ptyd image moved to trash then `install/…/muya-ptyd` under the same pid; muyad log `handoff done` once; `PASS sessions kept`. Old and new bundles are byte-identical builds (the latch pair carries one cdhash), so the handoff is a same-image handoff |
| AC37 | PASS | `launchctl print gui/<uid>/com.staunch.muya.e2e.ptyd` pid 26694 before and after, state running; `PASS ptyd job untouched` |
| AC44 a | PASS | strings of every binary + plist of every signed variant (plain, hooks, re-cut 5.0.12): no `com.staunch.muya.(muyad\|ptyd\|scrollback\|vault\|scheduler\|mcp\|muyactl)` |
| AC44 b, c | PASS | snapshot identical before/after every scenario (8 per run): `com.staunch.muya.muyad pid=53937`, `.ptyd pid=53942`, app 54230, socket dev/inode `16777230 110487050` / `16777230 114487214`, hashes |
| AC44 d | PASS (agent half) | both e2e labels unloaded, 0 processes under the root, root removed, keychain file deleted, no e2e item in it, e2e preferences domain removed (runs 3/4); `find ~/Library -maxdepth 3 -iname '*muya.e2e*'` after run 4 shows only the two `v5unit` files (O6), no Muya crash reports. Login-keychain half: operator |
| AC44 e | PASS | all 7 binaries of every variant with the real HOME: exit 78 ("test build refuses to run"), production socket directory and inodes unchanged |
| AC45 | PASS | `--e2e-reregister-all` from the new bundle: ptyd 28089 → 28302, session gone; `PASS control: reregister-all replaces ptyd` |
| AC49 | BLOCKED: PRD Deviation (O2) | sub-results PASS:  crash line once, launchd restarted ptyd (28492 → 28781); latch 1 handoff record `failed` and `sending Handoff` once after two `kickstart -k` of muyad; restore done 2 / spawns 2 in the first muyad, 0 after; `restore.status.cause = handoff_failed`, `upgrade.status.ptyd_deferred_reason = null`; listener signed (team) as `com.staunch.muya.e2e.muyactl`: `not one of ["com.staunch.muya.e2e.ptyd"] signed by our team`, 0 frames → `PASS wrong identifier refused`. Not met as written: AC49 asks for `handoff_failed` in `upgrade.status`; it is only in `restore.status`, and the script now prints `one handoff attempt, handoff_failed in restore.status only` plus a `PRD DEVIATION AC49` line instead of the AC's PASS line (runs 3/4) |
| AC50 | PASS | item `com.staunch.muya.e2e.scrollback` created by muyad in `<root>/kc/e2e.keychain-db`; after `kickstart -k` output `restored` in 0 s, same `cdat` (old and new muyad are the same image here, so this shows the key survives a restart, not a cross-version read); no vault item; item and keychain deleted; search list identical; hooks build with `MUYA_TEST_NO_SCROLLBACK_KEY=1`: `output: unavailable`, ptyd SIGKILL → restore done 2/2 |
| AC51 | PASS | 1.3 ptyd (minor 3) kept: leaders equal, `ptyd_deferred: true` (`legacy`); after the last session ended `replacing idle ptyd … (idle)`, `idle replacement done`, new ptyd from the install path |
| AC59 | PASS | the run's trashed bundle deleted (ptyd `proc_pidpath` empty), muyad restarted: `ptyd_linked: true`, `ptyd_unverified: false`, leaders equal. No negative control (a build without the ledger line) was run |
| AC59b | PASS | ad-hoc `com.staunch.muya.e2e.ptyd`, file unlinked: `file gone and peer cdhash … is neither a released build nor the installed sibling`; `ptyd_unverified: true`, `ptyd_linked: false`; listener log `accept`/`eof` only, 0 frames; same muyad pid |
| M3 | PASS | client signed `com.staunch.muya.e2e` (app identity): `sessions.registry` / `restore.status` ok; signed `com.staunch.muya.e2e.muyactl` with role App: `BadRequest: … is app-only` on both |

Production isolation after all four runs: pids 53937 / 53942 / 54230 alive with the same images, socket inodes unchanged,
`launchctl list` has no `e2e` label, `~/Library/Application Support/MuyaE2E` does not exist, `security list-keychains`
unchanged (checked 8 times per run). The real login keychain was never queried; the real `~/.Trash` was not used.

### Open issues for the operator

- **O1 AC36 "real update path":** the installer's download / minisign / Gatekeeper step is not exercised. `verify.rs` requires `spctl` "Notarized Developer ID"; no notary API key file exists and the keychain-profile route reads a login-keychain item, so nothing was notarized. The swap itself is the installer's.
- **O2 AC49 wording:** under real launchd the crashed ptyd is restarted from the bundle path, i.e. the new image (Phase 0: `relaunch=new`), so nothing is deferred and `upgrade.status` shows no `handoff_failed`; it appears as `restore.status.cause`. The AC text expects it in `upgrade.status`: PRD owner decides (wording or a status field).
- **O3 Operator's read-only checks:** AC44 d / AC43 keychain halves (`security find-generic-password -s com.staunch.muya.e2e.scrollback` / `.e2e.vault`, expect "not found").
- **O4 Product behaviour seen:** a muyad that meets an unverified listener on the ptyd socket at start exits (main.rs, fatal), and launchd restarts it every second while the listener stays. Fail-closed, but a loop; not changed here.
- **O6 Preferences:** `cfprefsd` ignores the redirected HOME, so the e2e app wrote `com.staunch.muya.e2e.plist` (one key, `muya.legacyDomainMigrated`) into the real `~/Library/Preferences`. Removed; `end` now deletes that exact domain and checks it is gone. Two other files there, `com.staunch.muya.e2e.v5unit.plist` and `.v5unit.native.plist` (01:39, before these runs), come from the app unit test `native/app/Tests/V5Tests.swift:61` (`build.sh test`, not run in this part) and were left alone. The v5.0.12 re-cut's `migrateLegacyDomain` reads only `<bundle id>.native` of its own e2e id, so no production domain is read or written.
- **O5** AC58 signed/notarized `release-v5.sh` run not done (O1). The v5.0.12 re-cut is not byte-identical to the tag plus D17 (helper guards, cleanup flag, one compile-only Swift split).

### Self-review (org rule 6)

| # | Severity | Finding | State |
|---|---|---|---|
| 1 | Medium | real-home check exec'd through a shell (path with a space): nothing ran, false negative | fixed |
| 2 | Low | throwaway keychain password on the `security` command line (visible in `ps` for the call) | accepted: random, single-use, file deleted |
| 3 | Low | e2e-only app arguments can unregister / re-register e2e agents | accepted: compile-time `MUYA_E2E`; production gate clean |
| 4 | Low | `MUYA_E2E_KEYCHAIN` and `MUYA_E2E_LEDGER` are build/run inputs of the e2e variant | accepted: `cfg(feature = "e2e")` only; shipping ledger and keychain path unchanged |
| 5 | Low | sidecar guard duplicates the muya-peer rule (src-tauri does not link muya-peer) | accepted: avoids a Cargo.lock change in the classic crate |
| 6 | Low | e2e daemon logs (`<root>/logs`, kept copies in `E2E_KEEP`) carry local paths | accepted: never committed; root removed |
| 7 | Info | cleanup kills only pids under the root, recorded listener pids, and recorded session pids that are still orphans of the gone ptyd | — |
| 8 | Info | O4 (product, not in this part's scope) | reported |
| 9 | Medium | e2e app wrote its preferences domain into the real `~/Library/Preferences` (O6) | fixed: exact-domain delete + check in `end` |
| 10 | Medium | AC49 fallback branch printed the AC's PASS line although the AC is not met as written | fixed: distinct line + `PRD DEVIATION AC49` |
| 11 | Low | GR-8 (credential handling): new e2e unit test proves load/store refuse an unset, empty or relative `MUYA_E2E_KEYCHAIN` before any keychain opens. Negative control (drop the absolute-path filter) not run: it would hand a relative/empty path to `SecKeychainOpen`, which may resolve into the user's keychain directory, and this part must not touch it | accepted, reported |
| 13 | Low | the new unit test is the first in `scrollback.rs` to set process env; no other test reads `MUYA_E2E_KEYCHAIN` (only the e2e `KeychainKeyStore` does) | accepted |
| 12 | Info | Rule-6 checklist: injection (labels guarded to `com.staunch.muya.e2e.*`, variables quoted, JSON parsed with `python3 -I`), XSS/SSRF n/a (no web surface, local sockets only), authZ (M3 caller class + ledger, e2e-only additions), secrets (none committed; keychain password random, single-use), crypto unchanged, deserialization (serde/JSON only), no new dependency, input validation (absolute keychain path, label guard), no PII or secrets in logs | no further finding |

Security-Review: done (Claude) - 13 findings, 3 fixed

## Follow-up fixes

**Date:** 2026-12-08 · **Subagent:** hot-fix (model claude-opus-5-5) · **Base:** 3a7e832. The PRD is unchanged.

| Issue | Root cause | Fix |
|---|---|---|
| O2 / AC49 | `upgrade.status` named a failed handoff only through `ptyd_deferred_reason`. Under real launchd the crashed ptyd restarts from the new image, so nothing is deferred and the field stays `null` | New additive field `upgrade.status.handoff_failed: bool`, read from `handoff-attempts.json` on each call (`Latch::last_handoff_failed`): true when the newest `handoff` record is `failed` (idle records ignored, `started` is not failed, an unreadable file counts as failed, no state dir = false). A later successful handoff clears it. `ptyd_deferred*` unchanged. The e2e script now prints the AC's `PASS no handoff loop under launchd` (`handoff_failed == true` and one handoff record); the `PRD DEVIATION AC49` branch is gone |
| O4 | `main.rs` start loop sent `PtydUnverified` to `fail()` (exit 1); launchd (ThrottleInterval 1) restarted muyad every second while the listener stayed | At start an unverified peer is refused and logged (`serving unlinked, retrying with backoff`); muyad serves and `Muyad::retry_link_backoff` retries through `ensure_link` (verification before the first byte, AC59b unchanged) every 1, 2, 4 … s, capped at 30 s, until linked; it pauses during a handoff/replacement/upgrade. `upgrade.status` reports `ptyd_unverified: true`, `ptyd_linked: false`. Other start errors still exit as before |
| O6 | `V5Tests.swift` used real suites; cfprefsd ignores HOME, writes into the account's `~/Library/Preferences`, and `removePersistentDomain` leaves an empty 42-byte plist | The test uses an in-memory `UserDefaults` subclass as reader and writer, and checks that the real store has no such domain. An in-process `removePersistentDomain` + `CFPreferencesAppSynchronize` + file delete was tried first and lost the race: cfprefsd wrote both files again 20 s later |

No `tasks/lessons.md` exists in the repo or globally (checked).

**Tests (new):** `cargo test -p muyad --test handoff_daemon handoff_crash_after_exec_relaunched_new_reports_handoff_failed` (AC48's stand-in launchd, restarted from the **new** image; three muyads on one state dir; `upgrade.status` read through the rpc after `restore.status`: `handoff_failed: true`, `ptyd_deferred: false`; a later `ok` record clears it). `handoff::tests::handoff_latch_reports_the_newest_handoff_failure`. `cargo test -p muyad --test ptyd_unverified_start` runs the real `muyad` binary against a recording stand-in ptyd, refused through the test-hooks-only `MUYA_TEST_PTYD_REFUSE_WHILE` gate (an unsigned build verifies any same-user peer): alive after start + 5 s, `ptyd_unverified: true`, 2-8 connects, 0 bytes received; gate removed → linked by the background retry with no request asking, `ptyd_unverified: false`.

**Negative controls** (`hotfix-negative-control.sh`, tests committed first as a temporary WIP, then squashed; the wrapper touches the crate sources so cargo rebuilds after the script restores old mtimes):
- AC49, fix files `handoff.rs`, `lib.rs`: RED `left: Null` at the `handoff_failed` assertion → GREEN ok → `NEGATIVE-CONTROL: PROVEN`.
- O4, fix files `lib.rs`, `main.rs`: RED `muyad exited at start instead of serving` (exit status 1) → GREEN ok → `PROVEN`. Mutation: the start branch kept, `retry_link_backoff()` dropped → FAILS `muyad never re-linked after the impostor left`.
- O4 again (manual, after the test hardening below): start branch removed from `main.rs` → RED `muyad exited at start instead of serving` (0.75 s) → restored byte-identical → GREEN (7.94 s).
- Test hardening: 2 of 13 looped runs timed out on the second `upgrade.status`. After the relink, D15 sent `Handoff` to the stand-in (the sibling `target/debug/muya-ptyd` is another image), which never answers, and the status call waited out the 20 s reply window. The test now sets the existing `MUYA_TEST_DISABLE_HANDOFF`: 8/8 green, 0 `Handoff` sent.
- O6 (manual): the earlier removal-based variant ran, then `ls` 20 s later showed both `v5unit` plists again (02:34). With the in-memory store, 0 files at +10/+30/+60/+90 s after `build.sh test`.

**Runs:** `cargo test --workspace --no-fail-fast` 941 passed, 0 failed. `bash app/build.sh test` 454 tests, 0 failures (twice). `SCENARIOS=main bash app/verify-update-keeps-sessions.sh` RESULT: PASS (21 PASS). `bash app/verify-durable-restore.sh` 74 PASS, 0 FAIL, 1 SKIP (AC43 real-keychain half, by design). Fresh e2e bundles (plain, hooks); `muyad` of both carries the fix; `MUYA_TEST_PTYD_REFUSE_WHILE` only in the hooks build. Signed (identity `4E168557…`) `e2e-self-update.sh crash-after-exec impostor happy` twice: run 1 and run 2 `RESULT: PASS`, 48 PASS, 0 FAIL each.
- AC49: `upgrade.status handoff_failed=true ptyd_deferred=false ptyd_deferred_reason=null; restore.status cause=handoff_failed`, one handoff record (`failed`), `Handoff` sent once, restored 2 / 2 / 0, `PASS no handoff loop under launchd`, `PASS wrong identifier refused`.
- O4 (`impostor`): `kickstart -k` of the e2e muyad with the unlinked ad-hoc listener on the socket → new muyad keeps its pid for 12 s, launchd `runs` 2 → 3 (only the kickstart), `ptyd_unverified: true`, `ptyd_linked: false`, listener `frame` lines 0, 6 accepts in 12 s (start, backoff retries, status polls). AC59b `PASS unlinked impostor refused` still passes before it.

**Isolation:** production `com.staunch.muya.muyad pid=53937`, `.ptyd pid=53942`, app 54230, sockets dev/inode `16777230 110487050` / `16777230 114487214` identical at the start, before the e2e runs, after each run and at the end (6 `PASS production untouched` in the e2e runs). No `e2e` launchd label, `MuyaE2E` root gone, search list identical. The real login keychain was not queried (`security find-identity` listed signing identities only). Preferences: the two leftover files `com.staunch.muya.e2e.v5unit{,.native}.plist` (42 bytes, empty) were listed and deleted. They came back once (02:37:39) as cfprefsd's delayed flush of the cached removal-based attempt, were deleted again, and stayed gone through a 90 s idle wait and a 90 s wait after the final test run. Name diff of `~/Library/Preferences` against the start of this work: only those two removed, none added.

### Candidates weighed

O4 (trust boundary):

| # | Candidate | Eliminated because |
|---|---|---|
| 1 | Treat `PtydUnverified` at start like "unavailable": serve unlinked, retry through `ensure_link` with a capped backoff (mirrors the AC21 "serving without it" branch) | **Chosen**: every try re-verifies before the first byte; nothing new is trusted |
| 2 | Keep exiting but with a delay (sleep before `fail`) | still a restart loop, only slower; muyad stays unreachable for the app, and the condition cannot be reported |
| 3 | Treat an unverified peer as "unavailable" inside `ensure_link` (same error type) | the app would show "approve the Login Item" for an impostor and the `PtydUnverified` / `PtydUnavailable` split of AC55 would be lost; widens the change to every caller |
| 4 | Remove the stale socket / signal the listener so launchd's ptyd can bind | acts on a process muyad has not verified, and on a genuine ptyd whose cdhash is missing from the ledger it would cut live sessions (D25: never signalled) |
| 5 | Set the launchd job's `ThrottleInterval` higher | the loop stays (only slower), the plist is the app's registration, and it slows every legitimate restart (update, crash) |
| 6 | Retry without a cap (fixed 100 ms) | unbounded connects to an unverified process for as long as it stays; the e2e bound (≤ 12 accepts in 12 s) would fail |

AC49 clearing rule:

| # | Candidate | Eliminated because |
|---|---|---|
| 1 | Newest `handoff` record is `failed` | **Chosen**: survives restarts (file), clears after a later successful handoff |
| 2 | Report `ptyd_deferred_reason: handoff_failed` although ptyd is current | changes a field the app acts on (`deferred` note, idle replacement) for a ptyd that needs nothing |
| 3 | Any `failed` record in the file (`handoff_failed_since(0)`) | stays true after a later successful update until the record ages out of the bounded list |
| 4 | The failed pair matches the running ptyd | false in exactly the AC49 case: ptyd already runs the new image, so no pair matches |
| 5 | In-memory `handoff_failed_at_start` | consumed by the first restore classification and lost on the next muyad start; AC49 asks after two restarts |

### Caller classes (O4)

| Caller class | Reaches the change? | Before | After | Intended? |
|---|---|---|---|---|
| Impostor on ptyd's socket at muyad start | yes | refused, 0 bytes, muyad exits 1, launchd restarts every second | refused, 0 bytes, muyad serves; a connect + verify every 1-30 s (plus app status polls) | yes |
| Genuine ptyd with live sessions failing verification (D25 ledger miss) | yes | same loop; ptyd untouched; app cannot reach muyad | ptyd untouched, sent nothing, never signalled; muyad serves unlinked; `restore.begin` fails at `ensure_link`, so no duplicate restore | yes |
| Verified ptyd | no (links in the first branch) | linked | linked | — |
| No ptyd listening | no | serves after 2 s, links lazily | same | — |
| App (verified on muyad's socket) | indirectly | muyad unreachable → `recoverIfNeeded`: after the grace it may re-register **muyad** (ptyd's socket answers, so `deadAgents` never lists ptyd) | reaches muyad, `ptyd_linked: false` → `.needsApproval` card, polled every 2 s; no automatic re-register or bootout on this path | yes (less automatic action than before) |
| muyactl / operator | indirectly | unreachable | status readable, `ptyd_unverified: true` | yes |
| Unauthenticated / another user | no | muyad's socket verifies the peer as before; socket dir 0700 | same | — |

Now allowed: muyad serving its own socket while an unverified process holds ptyd's socket. Now denied: nothing. No row is more permissive toward the unverified peer.

### Self-review (org rule 6)

| # | Severity | Finding | State |
|---|---|---|---|
| 1 | Info | O4 caller classes: app / muyactl on muyad's socket (verified as before), impostor on ptyd's socket (verified on every connect, 0 bytes, only accepts), background retry (only `ensure_link`, never trusts an error), verified ptyd (linked as before). Nothing becomes more permissive; serving unlinked was already the state when no ptyd listens | checked |
| 2 | Low | With the impostor present, the app sees `ptyd_linked: false` and shows the "needs approval" onboarding text (`RestartDialog.swift`); `ptyd_unverified` is parsed but not shown. This screen was already reachable when a running muyad met an impostor (AC59b); before O4 the app saw no muyad at all | reported, not changed (app UI outside this fix). Low: `.needsApproval` only shows the card and polls; Open Settings needs a click; nothing re-registers or boots out ptyd on this path (`RestartDialog.swift` `serviceConnected`, `ServiceRecovery.deadAgents` lists ptyd only when its socket answers nothing) |
| 3 | Low | `ptyd_unverified` stays true after the impostor leaves while nothing listens, until a verified link | accepted: it is the last verdict; a refusal is never cleared without a successful verification |
| 4 | Low | `handoff_failed` reports true for an unreadable latch file | accepted: status only, same rule as the trigger (unreadable latch → `handoff_failed` defer) |
| 5 | Info | `MUYA_TEST_PTYD_REFUSE_WHILE` is compiled only with `test-hooks`; release e2e muyad has 0 hits for the string | checked |
| 6 | Info | Perf: `upgrade.status` reads one small bounded JSON file per call; at most one connect + verification per 30 s from the retry thread. With the app open, its 2 s onboarding poll also makes one verify-connect to the impostor per poll, for as long as it stays (pre-existing path of AC21's poll) | no finding |
| 7 | Info | Rule-6 checklist: no injection surface added (no shell, no SQL), no new dependency, no secret or PII in logs (peer pid and socket path only), crypto unchanged, no deserialization of untrusted input added (latch file is muyad's own, 0600) | no finding |

| 8 | Low | Pre-existing, not changed: `run_handoff` takes `link_lock` + `request_lock`, writes the fsync'd latch record, then sets `Phase::Handoff`. An `upgrade.status` arriving in that window sees `Normal`, calls `ensure_link` and waits out the handoff (up to the 20 s reply window), although the handler's comment means to answer during a handoff. Found by the O4 test loop | reported |

Security-Review: done (Claude) - 8 findings, 0 fixed (3 Low reported, 2 Low accepted, 3 Info)

## Final review fixes

**Date:** 2026-12-08 · **Subagent:** hot-fix (model claude-opus-5-5) · **Base:** 41ef21b. The PRD is unchanged. Each finding
was re-checked against the code before it was fixed.

| # | Finding (checked) | Root cause | Fix |
|---|---|---|---|
| M1 | Confirmed. The e2e `service_labels()` took `MUYA_SWITCHOVER_E2E_LABELS` unfiltered, `Post::HandOver` boots out every label, and `v5::ids()` took any non-empty release / legacy id. All of this is already compiled only with cargo feature `e2e`, so a production build has no override | No namespace filter at the source. The peer filter in `main.rs` was a bare prefix (`…e2evil` passed) | `muya_switchover::in_e2e_namespace` (feature `e2e` only): `com.staunch.muya.e2e` or a dotted child, label characters only (`label_is_safe`). The charset matters because muyad puts accepted ids into `identifier "{id}"` of a code requirement (`muya-peer` `verify`), so a quoted id such as `…e2e.x" or identifier "com.staunch.muya` would otherwise have reached it. Labels are filtered one by one (the compiled e2e labels if none are left), ids as a pair (both or neither). `main.rs` uses the same helper |
| M2 | Confirmed. The EXIT trap was set after signing, so a `die` in `variant` / `sign_tool` left `<root>/signed` and `<root>/tools` | Trap order | The trap is installed before the first `mkdir` and after the "root exists" / "label loaded" refusals, so a refusal never removes another run's root. `declare -F` guards the functions defined later |
| L1 | Confirmed. The production 5.0.12 `muyad` and `MuyaNative` each carry `MUYA_SWITCHOVER_PASS_ENV` (1 string hit each). Nothing in production sets it; only `bundle.sh` (e2e plist) and the test scripts do | Reads not gated | The `sysplatform.rs` read is under `#[cfg(feature = "e2e")]` and `V5Startup` under `#if MUYA_E2E`. Release gates: `bundle.sh` scans every `MacOS` binary for `MUYA_SWITCHOVER_(E2E\|PASS_ENV)`, and the `app/build.sh` release build checks for `MUYA_SWITCHOVER_PASS_ENV` |
| L2 | Confirmed, and worse than reported. A session whose start time is unreadable writes under an unbuffered `id:pid` key. Close skipped that key (`persistable` guard), and GC keeps `id:pid` keys (AC32). A later session with the same `id:pid` inherited the state; if it already had its uuid, `rekey` moved the name, pin, opener and split onto the uuid, which **is** persisted | The `forgetUI` guard, and `adoptKey` clearing only when a buffer existed | `adoptKey(fresh:)`: on a new adoption (`Store.adopt`) unbuffered state under the runtime key is forgotten. A re-key of the session already shown (`learnedUUID`, migration) keeps it. Close goes through `SessionUIState.closed` for any key |
| L3 | Confirmed. `kill -9 $IMP_PID` was unguarded, the `ppid == 1` test matches any launchd child, and `kill $s1 $s2` after a failed spawn gets `null` / `0` (`kill 0` = own process group) | Pids not tied to an identity | `ident` records `pid\|start time` (numeric, > 1). `safe_kill` signals only while the start time still matches, and never `$$`. Used for the listener, ptyd's children, recorded sessions and the from-1.3 sessions |
| L4 | Confirmed. An empty `PH` gives `ROOT=/Library/Application Support/MuyaE2E` and `rm -f /Library/Preferences/...` | No validation | `PH` must be an existing absolute directory (not `/`); `KEEP` must be absolute |
| L5 | Confirmed. The real `statusLine` and `muya-mcp` block were written to `prod.before/after`, and the diff printed them | Raw values logged | Only a 16-hex sha-256 prefix of each value is logged |
| L6 | Confirmed. `ptyd_unverified` was cleared only by a successful verification | A failed connect returned early | Cleared when connect fails with `NotFound` / `ConnectionRefused` (nothing listens). It is a status-only flag: no trust decision reads it (`main.rs` uses the error type) |
| L7 | Confirmed. Verification is time-bounded and never waits on the peer: audit token, `getsid`, the `SecCode` dynamic check, `csops`, and `proc_pidpath` + `stat` of the peer's file (never read). A signed build also statically validates **its own** sibling `muya-ptyd` on every call (`sibling_cdhash`, not cached): about 1 MB, 0.03-0.04 s warm and 0.44 s cold (`codesign --verify` on the 5.0.12 file as a proxy). That cost is bounded by our own file, not by anything the peer controls. The 5 s welcome wait follows only a passed verification. It was not backed off: every `upgrade.status` and `List` from any accepted caller did a connect + verify under `link_lock` + `request_lock` | No rate limit on the status probe | `Muyad::probe_link` for `upgrade.status` and `List`. After an unverified verdict it tries at most once per O4 window (1, 2, 4 … 30 s, the same constants). Concurrent callers share one try: they wait for it, as at base, and then read its outcome (linked, or the new gate). Spawn, restore and the relink thread keep `ensure_link`. AC21 is unchanged: an unavailable (not yet approved) ptyd leaves the gate open. Through `upgrade.status`, the L6 clear and a status-driven relink can lag by up to one window (≤ 30 s) |
| Inv | A probe binary (output masked) shows `NSHomeDirectory`, `homeDirectoryForCurrentUser`, `~` expansion and the `.applicationSupportDirectory` URL all return the real home under a redirected `HOME`. In FileTree, OpenFilesList, Inspector and Queue these values only abbreviate paths for display or set `HOME` for read-only git (`check-ignore`, `rev-parse`, `show`); Queue's writes use `ProcessInfo` `HOME`. Writes to the real home: `UserDefaults.standard` (cfprefsd, domain `com.staunch.muya.e2e`, already removed by `end()`), and `trashItem` (Sessions archive, file delete), which needs a user action no scenario performs | — | No change to where these write. Isolation assertions are new: while the happy scenario runs, the real `~/Library` holds nothing e2e-named except the known prefs file, and after every scenario it holds nothing at all (names only, depth 2, `Containers` pruned) |

Reported, not changed: the classic copy `crates/muya-switchover/src/sysplatform.rs:156` reads the same variable ungated. It ships
only with a classic release, which is a separate lane. Changed in the script for the verification itself: `procs.py` (the production
process probe) also skips a checkout's `native/app/build` and `native/target`. The first signed run reported "production changed"
5 times, each for another agent's dev `MuyaNative` in the main checkout; production pids, start times and socket inodes were identical.

### Candidates weighed (M1, L7, L2)

| # | Candidate | Eliminated because |
|---|---|---|
| M1-1 | Filter at the source (`service_labels`, `ids`) with a dotted namespace test | **Chosen**: every consumer (`switchover_host.rs` 222/432/484/541/647/714, `main.rs`) receives only e2e names |
| M1-2 | Filter only in `handover_script` | `ids()` would still admit a production app id to the swap / kind decisions |
| M1-3 | Bare `starts_with("com.staunch.muya.e2e")` | admits `com.staunch.muya.e2evil.*` |
| M1-4 | Remove the env overrides | the e2e scripts (`e2e-v5.sh`) pass their labels and ids through the env and would lose their isolation |
| M1-5 | Refuse to start on a bad override | under launchd this becomes a restart loop, with the same end state as dropping the value |
| L7-1 | Backoff gate on the status probe only, one shared try (blocking lock) | **Chosen**: mirrors O4, and spawn / restore keep their immediate link |
| L7-2 | Gate inside `ensure_link` | a spawn or restore would wait up to 30 s after an impostor leaves |
| L7-3 | Make `upgrade.status` app-only | agent / bridge callers lose the status, and `List` keeps the same path |
| L7-4 | `try_lock`: a status call never queues behind a running try | a `List` that arrives while the peer is being verified answers an empty session list, which is the 5.0.9 "sessions did not load" bug. This was in my first commit; the advisor review caught it and it is pinned by `status_probe_list_during_a_running_link_answers_after_it` (the `try_lock` mutation fails it). The blocking lock keeps the bound: 40 concurrent calls, at most 1 verification |
| L7-5 | Cache the last verdict and never re-probe | a genuine ptyd arriving after the impostor would never be linked from status |
| L2-1 | `adoptKey(fresh:)` + Close for any key | **Chosen** |
| L2-2 | Clear on every `adoptKey` with no buffer | `learnedUUID` would wipe what a live session set before its uuid arrived |
| L2-3 | Let GC collect `id:pid` keys | breaks AC32 |
| L2-4 | Fix Close only | a session that vanishes without a Close (`syncWithDaemonList`) still leaks into the next one |
| L2-5 | Never write under an unbuffered key | a rename made before the uuid arrives would be lost in the UI, not only on disk |

### Caller classes

| Caller class | Reaches change? | Before | After | Intended? |
|---|---|---|---|---|
| Production muyad (no `e2e` feature) | M1/L1 code compiled out | no override | no override, no PASS_ENV read | yes |
| e2e muyad with a production label / id in its env | M1 | boots it out / accepts it | dropped; e2e defaults | yes |
| App / legacy app / muyactl (Operator) on `upgrade.status`, `List` | L7 | one verify per call | after an unverified verdict, ≤ 1 verify per backoff window; otherwise unchanged | yes |
| MCP / bridge client (Agent) on `upgrade.status` | L7 | one verify per call | same bound (the test interleaves Agent and Operator) | yes |
| Impostor on ptyd's socket | L6/L7 | refused, 0 bytes | refused, 0 bytes, fewer accepts | yes |
| Spawn / restore / relink thread | no | `ensure_link` | unchanged | — |
| Unauthenticated / another user | no | refused at muyad's socket | same | — |

No row is more permissive. `probe_link` reports linked only when `is_linked()` is true, and L6 clears a status flag only.
Now allowed: nothing new. Now denied: within a backoff window after an unverified verdict, `upgrade.status` and `List` answer
from the current state instead of connecting to and verifying the process on ptyd's socket.

### Tests and negative controls

- `muya-switchover/tests/e2e_namespace.rs` (`cargo test -p muya-switchover --features e2e --test e2e_namespace`): mixed labels through `handover_script`, the ids fallback, the dotted rule. `hotfix-negative-control.sh`, fix files `launchd.rs` + `v5.rs`: RED `left: ["com.staunch.muya.muyad", "com.staunch.muya.e2e.ptyd", "com.staunch.muya.e2evil.muyad", "com.staunch.muya.ptyd", …]` → GREEN → **PROVEN**. `v5.rs` alone: RED `left: ("com.staunch.muya", "com.staunch.muya.e2e.native")` → **PROVEN**. The charset clause (added after review): manual mutation `label_is_safe(id)` → `true` fails both tests; restored (sha identical) → GREEN. The signed run does not exercise it: `e2e-self-update.sh` sets no `MUYA_SWITCHOVER_E2E_*` override, and the default ids are already accepted.
- `muyad/tests/status_probe.rs` (real `serve` + rpc dispatcher, `Caller::Agent` and `Operator`, counting verifier). L7, fix file `rpc.rs`: RED `30 status calls from two callers verified the socket's process 30 times` → GREEN (1) → **PROVEN**. L6 manual NC (clear removed): RED `left: Bool(true)` → restored (sha identical) → GREEN. L6 through the rpc: cleared within one window. `List` during a running verification (800 ms verifier) waits for the link; the `try_lock` mutation fails it with `List answered before the running link finished`. 6 of 6 runs green while `handoff_daemon` (16/16) ran in parallel.
- `app/Tests/SessionUIStoreTests.swift` (L2). `Model.swift` is not compiled into the test runner, so the test follows its call sequence on the Logic type it calls. Manual NC with the adopt half disabled: RED on 2 checks, including `nothing flushed onto its uuid: names: [u1: "old"]`. Close half with the old guard: RED on 2 checks. Restored (sha identical) → GREEN.
- Scripts: a harness evaluates the real function text (`safe_kill`, `ident`, `session_ids`, the L4 guards, `real_e2e_paths`): 15 PASS. Mutation without the start-time check: `FAIL forged record killed`. M2 with a failing `swiftc` shim: the fixed script leaves `ROOT: gone`; the base script leaves `./tools/{pidpath,jget,procs}.py`, and exactly those files were removed afterwards.

### Runs

| Check | Result |
|---|---|
| `cargo test --workspace --no-fail-fast` | 945 passed, 0 failed (final code). A first run had 40 failures, all `cargo build -p muya-ptyd --features test-hooks failed`: the nested `--offline` build runs under the tests' fake `HOME` and had no `CARGO_HOME` (environment). Green with `CARGO_HOME` set |
| `cargo check`, with and without `--features e2e` | clean |
| `bash app/build.sh test` | 455 tests, 0 failures |
| `SCENARIOS=main bash app/verify-update-keeps-sessions.sh` | RESULT: PASS (21) |
| `bash app/verify-session-identity.sh` | RESULT: PASS (59 PASS, 0 FAIL) |
| `MUYA_FLAVOR=release bash scripts/bundle.sh` | `check-no-test-hooks: 7 binaries clean`; 0 hits for `MUYA_SWITCHOVER_(PASS_ENV\|E2E)\|com.staunch.muya.e2e\|MuyaE2E` in all 7. The e2e bundles (both flavours) keep the string (1 hit each in `muyad` and `MuyaNative`) |
| Signed e2e, all seven scenarios incl. `from-1.3`, on the final code (Developer ID by sha-1) | **RESULT: PASS, 114 PASS, 0 FAIL**: `PASS signed from-1.3 keeps sessions`, `PASS deferred ptyd survives an emptied Trash`, `PASS idle replacement` (the session end now goes through `safe_kill`), `PASS unlinked impostor refused`, `PASS ...link retries are backed off`, and the isolation checks in every scenario. `from-1.3` ran against the documented v5.0.12 re-cut: `git archive v5.0.12` + `scripts/e2e/v5.0.12-e2e-backport.patch` (applied clean), with its signed ptyd cdhash `a24294f6…` in `MUYA_E2E_LEDGER`, the same hash as the earlier run, so the re-cut is reproducible. The cdhash was read from a signed throwaway copy that was deleted at once. Earlier attempts: one with bundles built without `MUYA_E2E_KEYCHAIN` (my invocation: 4 scrollback-key failures), and one at the first commit (six scenarios: 100 PASS, 0 FAIL) |

**Isolation:** my own fingerprint is the proof here, not the script's `production untouched` lines (whose process probe now skips dev
build outputs). Production `com.staunch.muya.muyad` pid 53937, `.ptyd` 53942 and app 54230, their start times, and the socket dev/inode
`16777230 110487050` / `16777230 114487214` were identical before the first build, after each run and at the end. No
`com.staunch.muya.e2e` job is loaded, and the `MuyaE2E` root is gone. The login keychain was not queried; only the script's throwaway
file keychain was used.

### Performance

| Path | Before → after |
|---|---|
| `probe_link` when linked | one `is_linked()` check, no new lock |
| `probe_link` when unlinked | callers serialise on `probe_lock`, as they did on `link_lock`; within a backoff window they answer without connecting |
| Verification | one static validation of the own sibling ptyd per verification (signed builds, 0.03-0.04 s warm); after an unverified verdict it runs ≤ 1 per window (1 → 30 s) instead of once per status / `List` call |
| `in_e2e_namespace` | only in e2e builds, once per id at start / handover |
| e2e script | `real_e2e_paths` is a depth-2 `find` in `~/Library` (`Containers` pruned), twice per scenario |
| Pre-existing, not changed | `upgrade.status` calls `live_sessions()`, whose default `claude_ids` runs `list_agent_sessions_fresh` on every call (about 175 ms per status in the test diagnostic, before it was stubbed) |

### Self-review (org rule 6)

| # | Severity | Finding | State |
|---|---|---|---|
| M1 | Medium | e2e overrides could name production jobs / ids, including requirement syntax in an id | fixed |
| M2 | Medium | signed artifacts left on an early die | fixed |
| L1 | Low | PASS_ENV read in shipping code | fixed (+ release gates) |
| L2 | Low | runtime-key UI state inherited, persisted through the uuid | fixed |
| L3 | Low | pid-reuse / `kill 0` kills in the e2e script | fixed |
| L4 | Low | empty `PH` / `KEEP` | fixed |
| L5 | Low | real settings in logs | fixed |
| L6 | Low | stale `ptyd_unverified` | fixed |
| L7 | Low | unthrottled verification from status calls | fixed |
| 10 | Low | classic copy of PASS_ENV ungated (`crates/muya-switchover`) | reported, classic lane |
| 11 | Info | real-home writes by the e2e app: only the cfprefsd e2e domain (cleaned) and user-action Trash | reported, now asserted |
| 12 | Medium | my own first L7 version (`try_lock`): a `List` during a verification answered an empty session list | fixed before the final commit, pinned by a test + mutation |
| 13 | Info | open by design: spawn / restore still verify once per call (they need the link now); the status relink lags ≤ 30 s after an impostor; L2's `Store` wiring is covered by a call-sequence test only (`Model.swift` is not in the test runner); the re-cut cdhash came from a signed throwaway copy in the run's scratch dir (deleted at once), not under `<root>/signed` | reported |

Security-Review: done (Claude) - 13 findings, 10 fixed
