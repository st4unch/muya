---
status: done
completed: "2026-12-08"
operator_owed: "AC43 Keychain half (one read-only security query on the real login keychain); AC58 literal signed+notarized release-v5.sh run (needs notary credentials); download/Gatekeeper install path of AC36"
prd: docs/prd-update-keeps-sessions.md
started: 2026-12-06
intent_locked: 2026-12-06
review: closed 2026-12-06 after round 3 by binding ruling of software-architect (operator cap 3 rounds); all fixes applied (at most 3 rounds, exit P0 = 0)
prd_run_started: "2026-12-06"
tier_acknowledged: config
phases:
  phase-0: {status: done, checkpoint: "98358d39d94ea68a91a146266a75b9badb4cb554", retries: 0, subcase: "exec=ok reregister=isolated relaunch=new"}
  phase-1: {status: done, checkpoint: "98358d39d94ea68a91a146266a75b9badb4cb554", retries: 1, rulings: "D26-D30"}
  phase-2: {status: done, checkpoint: "87b322e", commits: "72eb300 cd25a57", retries: 0}
  phase-3: {status: done, checkpoint: "cd25a57", commits: "496ccb3 26eb855 ec82840 128aaba 806a737", retries: 1}
  phase-4: {status: done, checkpoint: "26eb855", commits: "a6eb274 380a2ca c7edb5d 3a7e832 41ef21b ee9b719 45a5871 e9a089d", retries: 1}
---

## Review log

| Round | Verdict | P0 fingerprint |
|---|---|---|
| 1 | CHANGES REQUESTED | {ISOLATION-SIGNED-RUN, SHUTDOWN-ORDER-REGISTRY, L121-WEBVERIFY, L120-D8-D14, DA-CRASH-LOOP} — fixes applied |
| 2 | CHANGES REQUESTED | {ISOLATION-SIGNED-RUN (residual), KEYCHAIN-LOCK-AC50, AC48-PHASE-ORDER, L120-D18-D19, D25-TRASH-EMPTIED} — fixes applied |
| 3 (final) | CHANGES REQUESTED → binding ruling by software-architect; loop closed | {ISOLATION/a, ISOLATION/b, D25-FALLBACK-UNANCHORED, PHASE0-BRANCH-LISTS} — all four fixed in the text; AS2 / AS3 / AS10 / AS16 and the kernel-cdhash behaviour formally accepted until their ACs run |

## Phase outputs

| Phase | State | ACs | Live script |
|---|---|---|---|
| 0 — signed spike gate | done | AC46 | `native/spikes/hello-bundle` |
| 1 — live handoff | done (23/23 ACs; AC58 final signed run owed to Phase 4) | AC1-AC14, AC42, AC48, AC38a, AC52, AC53, AC55, AC58, AC62, AC64 | `native/app/verify-update-keeps-sessions.sh` |
| 2 — durable restore | done (verify-durable-restore.sh 74 PASS / 0 FAIL / 1 SKIP x3 runs at 496ccb3; AC43 Keychain half owed to the Phase 4 signed run; M3 signed caller mapping owed to Phase 4) | AC15-AC27, AC43, AC47, AC48b, AC56, AC57, AC60, AC61, AC63 | `native/app/verify-durable-restore.sh` |
| 3 — identity, migration, GC | done (verify-session-identity.sh 59 PASS incl. early-rename gap; security review 5+2 findings fixed) | AC28-AC35 | `native/app/verify-session-identity.sh` |
| 4 — verification and document sync | done (signed e2e 7 scenarios 114 PASS; final verification at e9a089d all suites green, see docs/prd-verify/final-regression.md; operator-owed: AC43 Keychain half, AC58 notarized run) | AC36-AC41, AC44, AC45, AC49, AC50, AC51, AC58 (final run), AC59, AC59b | `native/scripts/e2e-self-update.sh` (signed) |

## Changes

| Date | File | What changed | AC |
|------|------|--------------|----|
| 2026-12-06 | docs/prd-update-keeps-sessions.md | PRD written (Intent Lock closed, decisions D1-D16, assumptions AS1-AS14) | — |
| 2026-12-06 | docs/prd-update-keeps-sessions.md | Review round 1 fixes: D17-D25, §6.2-§6.4, AS15, new AC46-AC58 + AC38a, evidence table rewritten (no open web-verify tags) | — |
| 2026-12-06 | docs/prd-update-keeps-sessions.md | Review round 2 fixes: Phase 0, D17 state root, D25 fallback, §6.5-§6.8, AS16, new AC48b, AC59-AC64 | — |
| 2026-12-06 | docs/prd-update-keeps-sessions.md | Review round 3 (final) fixes: D17 guard / sockets / keychain path, D25 cdhash ledger, §6.9-§6.10, Phase 0 branches, AC59b | — |
| 2026-12-06 | docs/SYSTEM.md | §15 "Muya 5 native: daemons, update and session lifecycle" added | AC41 (heading part) |

## Verification

- Nothing implemented yet; no AC has been run.
- Second pre-PRD spike (same host): `posix_spawn` with `POSIX_SPAWN_SETEXEC | POSIX_SPAWN_CLOEXEC_DEFAULT` + inherit list —
  same pid, child reaped, unlisted descriptor closed; the inherit action needs `FD_CLOEXEC` cleared first (D20).
- Pre-PRD spike (throwaway program, macOS 26.7.2, unsigned, not under launchd): a multi-threaded process with a child on
  a PTY called `execve` on itself — same pid, inherited PTY master readable and writable, inherited shared-memory object
  readable, `waitpid` on the child returned its exit status. Becomes the permanent test of AC9.

## Decisions

- See PRD §6 (D1-D25), §6.1 (eight approaches, seven refuted), §6.2 (D8), §6.3 (D14), §6.5 (D18), §6.6 (D19), §6.7 (D24), §6.9 (D25), §6.4 / §6.8 / §6.10 (review rulings).
- Scope gate: the mini-PRD gate would escalate (data migration + architectural mechanism); the operator chose the
  mini-PRD form with a review loop of at most 3 rounds (2026-12-06).

## Release gates

- AC46 (Phase 0, signed spike under real launchd) decides whether the live path is built. The two failure branches and
  the ACs each one voids are listed in PRD §2.2. Record the sub-case line AC46 prints here before Phase 1 starts:
  `exec=… reregister=… relaunch=…` (not run yet).
- AC37 (signed e2e-variant run: ptyd job untouched) is the per-release gate for the live path.
- All signed runs use the e2e namespace (D17); AC44 proves the production installation was not touched.

## Known limitation recorded

- Accepted deviation (AS13): while a protocol-1.3 daemon is in the chain (first update from ≤ 5.0.12, and for as long
  as a 1.3 ptyd stays deferred with sessions) a session keeps its process and its last 1 MiB of output, not older
  scrollback. One CHANGELOG line.

## Open items

- PRD §9 questions 1, 2, 5 (owners: devops-engineer, backend-developer, frontend-developer); Q3 resolved (D25).
- `tasks/lessons.md` is absent in this worktree (AS12).

## Lessons

---
Created by Claude · Classification: INTERNAL

## Phase Outputs

### phase-0 ✅ — sub-case `exec=ok reregister=isolated relaunch=new`

### phase-1 ✅ — 2026-12-06
**Delivered:** P1.1–P1.8 — in-place ptyd handoff (SETEXEC, shm blob, probe/verify, cdhash ledger, latch), idle replacement, park/unpark, input hold, takeover policy `keep`, restart-dialog keep wording.
**Fix loop (retry 1):** D26 stale muyad never self-hands-off; D27 upgrade.begin serialized behind a running handoff and the installer exit parks; D28 input hold released only on a new `instance` + linked ptyd; D29 AC7 discriminated by ptyd image; D30 1.3 path keeps-wording accepted.
**Evidence:** verify-update-keeps-sessions.sh 126 PASS / 0 FAIL (fix agent); independent rerun 111 PASS with the only FAIL the unset MUYA_OLD_BIN_DIR, then `from-5.0.12` alone 17 PASS; muyad-restart 20/20; verify-stale-service 63 PASS; verify-update-takeover 10 PASS; Swift 420 tests 0 failures; cargo failures only the baseline set. Negative controls in docs/prd-verify/step-output-phase-1.md Retry 3–4. Operator processes untouched.

### after release — agent identity (5.0.25, 2026-12-19)

A power cut brought 10 of 10 tabs back, several without their conversation. Decisions, replacing the Codex half of D22:

| What | Decision | Why |
|---|---|---|
| Codex id | muyad matches the rollout files to the running TUIs (folder + start time, each file judged once when first seen); no match when two could own it | The shared app-server daemon writes every rollout, so a tab's process shows no id; a wrong conversation is worse than a shell |
| M2 (a child `codex resume <other id>`) | Only the foreground, top-level Codex of a tab names it | Keeps the protection while a fresh thread and `/new` are recorded |
| Changed or hand-typed agents | The app records what it sees running; mode unknown = the agent's own defaults, for opencode the explicit `default` | A missing opencode mode means `--auto` |
| Restored tabs | `sessions.registry` carries `verified` and `permission_mode` only for facts whose MAC verifies; the app continues from them | The app's next annotate signs them, so a planted mode must not pass through |
| Remembered list | Used beside a durable restore only for tabs that come back blank, same folder, once per tab; a conversation the user ended leaves the list | Never runs a conversation twice or opens one from another terminal app |
| Reboot | Told by `kern.bootsessionuuid`, the clock only for older registries | The real reboot was classified `ptyd_lost` (why the clock rule failed there is not known) |

Known limits: two Codex tabs of one folder where `/new` is typed keep their earlier id; `/resume` inside Codex is not seen; `codex -C <dir>` is not matched.
**Evidence:** `verify-durable-restore.sh` scenario `agent-identity` green, 9 FAIL on the previous code.
