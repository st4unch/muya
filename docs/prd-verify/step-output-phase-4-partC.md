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
