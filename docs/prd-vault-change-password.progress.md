---
status: done
prd: docs/prd-vault-change-password.md
started: 2026-12-24
---

## Phase Outputs
- Built on `feat/vault-change-password` (`7a19202`..`b7f746e`). 22 of 23 criteria met on the merged code; `verify-vault-change-password.sh` 40 PASS.
  AC21 is met except for `cargo test --lib` in `src-tauri`, which does not compile at the base commit either; classic opens a changed vault.

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-25 | `muya-core/src/credstore/` (`change.rs`, `save.rs`, `process_lock.rs`, `marker.rs`), `credstore.rs`, `gateway/downstream/oauth.rs`, `background/providers.rs` | The change, the guard of every save, the lock between processes | AC-1 to AC-18, AC-21, AC-22 |
| 2026-12-25 | `muyad/src/rpc*.rs`, `lib.rs`; `app/Sources/SSH/ChangeMasterPassword*.swift`, `verify-vault-change-password.sh` | The call for the operator only, the dialog, the live check | AC-2, AC-5, AC-14, AC-19, AC-20, AC-23 |

## Decisions

- 2026-12-24 — PRD drafted by `software-architect`; decisions D1–D12 and the option trail are in the PRD §6. `prd-review` has not run yet.
- 2026-12-24 — Revised after two reviews (6 P0): rulings of the coordinator adopted as D2, D4, D5, D6, D8; criteria reduced from 28 to 23.
- 2026-12-24 — Final texts of both reviewers applied (status `changing`, gate list, writer list, marker retry); review line set as ruled by the coordinator.

- 2026-12-25 — Security review: 0 Critical, 1 High (two overlapping saves in one `muyad` could wait for each other for good), 2 Medium, 5 Low; all repaired.
  Delta review: no High or Medium, 6 Low; four repaired, two kept as ruled below.
- 2026-12-25 — A save whose file was changed by another copy with the same password takes over that copy's entries first, then applies its edit.
  A password change still refuses then, so that the operator looks first. A restored older file with the same key is taken over.
- 2026-12-25 — `vault.status` has a new field `lastChange`, for the operator only: the app uses it when an answer was lost.
- 2026-12-25 — Limit: 5.0.27 and older, and classic, do not take over entries of another copy. The dialog asks to quit them first.

## Lessons
- 2026-12-25 — Review for 5.0.28: a file written by such an older copy may lack entries it never knew of. Every save now marks the file (`takes_over`);
  a file without the mark gets back what memory still has and it lacks. An entry both have stays as in the file. A removal made in the older
  copy while the store is open in the new one therefore comes back: a removed entry that is there again is seen, a lost one is not.
