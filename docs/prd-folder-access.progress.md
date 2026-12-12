---
status: done
prd: docs/prd-folder-access.md
started: 2026-12-11
prd_hash: "12cec2ff056dab2f7c679436bbebe471564e9c2e582291cfcafb77f7afd73f51"
tier_acknowledged: config
phases:
  fa-1:
    title: "Daemons and wire (muya-peer probe, proto 1.5, ptyd FolderProbe, muyad folder_access.probe, SYSTEM.md 15.2): AC1-AC6, AC20, AC23-AC27, AC30, AC36"
    status: done
    checkpoint: "59e920c21f9e9d538ca4116b573c26d84360f2a2"
    wall_clock_started_at: "2026-12-11T23:30:00+03:00"
    retries: 0
    previous_strategy_hashes: []
  fa-2:
    title: "App (offer rule, card, Settings rows, Ask again, hooks, verify-folder-access.sh): AC7-AC17, AC19, AC21, AC22, AC28, AC29, AC31-AC34, then AC18"
    status: done
    depends_on: [fa-1]
    checkpoint: "b8475faba7f1372bbb5652cb81bae894f63c3551"
    wall_clock_started_at: "2026-12-12T00:05:00+03:00"
    retries: 0
    previous_strategy_hashes: []
---

## Phase Outputs

### fa-1 ✅ — 2026-12-11
**Changed files:** muya-proto (1.5, golden 1.4 fixture), muya-peer/src/folder_probe.rs, muya-ptyd (FolderProbe thread, tests/folder_probe.rs), muyad/src/folder_access.rs + rpc.rs gate + read_ptyd arm (tests/folder_access.rs), docs/SYSTEM.md §15.2
**Concrete checks:** proto 20, peer 18, ptyd all green, muyad folder_access 4; full muyad 264/2 — 2 pre-existing (handoff ledger lacks 5.0.15 entry at base aa59513; sidecar tools/list snapshot vs seeded sidecar binary). Verify: all 14 ACs PASS.
**Decisions:** ptyd < minor 5 → Ok {status:"unavailable"} (PRD "answers the RPC with unavailable"); AC30 uses a short real deadline instead of an injected clock; the muyad leg blocks only its own RPC call thread (muyad runs each Rpc concurrently, lib.rs serve_inner), cancel is ignored there.

### fa-2 ✅ — 2026-12-12
**Changed files:** Logic/FolderAccess.swift, App/FolderAccessUI.swift, App/Onboarding.swift (otherScreenUp only), Settings group, App/DebugFolderAccess.swift (test hooks only), FileLogic.swift (passive EPERM), Tests/FolderAccessTests.swift, verify-folder-access.sh, scripts/check-no-test-hooks.sh
**Concrete checks:** build.sh test 499/0; verify-folder-access.sh 63/63; release binary has 0 `folder-access-` strings. Verify: 20/21 PASS.
**AC18 waiver (orchestrator, evidence):** the 2 failing muyad tests are independent of this branch — handoff_link ledger has no 5.0.15 entry at base aa59513 (release-time item, fa-1 verify confirmed); broker sidecar test compares `muya-core/tests/snapshots/tools-list.json` (unchanged since origin/main 7c36dd0, src-tauri untouched) with the gitignored seeded `src-tauri/binaries/muya-ssh-mcp-*`, whose catalog differs (built from another tree). muya-core excluded because one lib test probes the real `claude`.
**Decisions:** passive EPERM hooked at FileTreeModel.list only (the app's only listing of the three folders; AC33 satisfied); a failing first upgrade.status leaves availability pending (retry once), only "unknown method" means unknown. Release gate still open: M1–M7 on a non-operator macOS account or VM.

### fix/5.0.16-folder-card — 2026-12-12 (M6, M3/M7 from the VM run)
**M6 cause (confirmed by reading, not yet in a VM):** muyad's `upgrade.status` returns `ptyd: self.ptyd_version`, which is `None` until the link's hello sets it (muyad lib.rs `ptyd_version`, set at the hello; the rpc skips `probe_link` while `phase != Normal`). After an in-place update the first answer is `ptyd: null`, `PtydAvailability.parse` maps it to `.unknown`, and nothing re-asked: `offerFolderAccessIfNeeded` retried only for `.pending`, and the later `learnPtyd` (the 2 s `serviceConnected` loop while `ptyd_linked` is false and the handoff holds the link) changed `service.ptyd` without re-evaluating the offer. Relaunch asks again, hence "appears after quit and relaunch".
**Fix:** `service.ptyd` has an `onPtyd` observer that re-runs the offer; `PtydRetry` (Logic) re-asks `upgrade.status` every 2 s, at most 10 times, one one-shot delay at a time, while the answer is unknown/tooOld, then stops. A genuinely old ptyd is asked 10 times and never gets the card.
**M3/M7:** `FolderAccess.cardMode` -- all Allowed: Done; something Denied and nothing unanswered: Ask again + Done (Ask again = `FolderAccessModel.askAgain`, the Settings path: confirmation, tccutil reset, re-probe); else Continue + Not now. `Tccutil.reset` logs every exit code to the app log (64 = unknown bundle id, expected).
**Evidence:** see the commit; build.sh test and verify-folder-access.sh counts below.

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|

## Decisions

## Lessons
