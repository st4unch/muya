<!-- Created by Claude — Classification: INTERNAL -->
# Mini-PRD: Change the master password of the Password Store

- Date: 2026-12-24
- Type: mini-PRD
- Scope gate: fires on two signals (credential handling; the operator-only list of the daemon). Written in mini-PRD form because the request asked for this form; the full decision trail (options, refutation, 10-year answer) is included in §6–§8 so that nothing a larger PRD would hold is missing.
- Review: not run. `prd-review` has to return APPROVE before `prd-run`.

## 0. Intent Lock (the only operator input — closed)

Locked: `2026-12-24` · Approved by: `the operator`

| Field | Locked value |
|---|---|
| Actor — who triggers it | The operator, in the app |
| Success — observable, binary | The old password stops working on the current vault file, the new one works, every entry is still there, Touch ID keeps working if it was on |
| Failure — observable, binary | Nothing changed, and a clear message |
| Explicit out-of-scope | Recovering a forgotten password; automatic or scheduled rotation; any access for agents |
| User-facing naming | Not part of the lock: see AS1 |

Anything not covered here and needed later → §8 Assumption Register. No question goes back to the operator.

## 1. Problem

The operator cannot change the master password of the Password Store in Muya 5, so a password that may have leaked cannot be rotated. The requirement is old (AC1.5, `docs/prd-ssh-cyberark.md:251`) and a core routine exists (`native/crates/muya-core/src/credstore.rs:311`, `:746`, test at `:1264`), but only classic registers it (`src-tauri/src/lib.rs:590`, `src-tauri/src/credstore.rs:97`), no screen calls it, and the daemon has no method for it (`native/crates/muyad/src/rpc.rs:294` lists the vault methods of the app; none changes the password).

The existing routine must not be wired up as it is. Reading the code gave these defects:

| # | Defect in the existing routine | Evidence |
|---|---|---|
| X1 | It reseals a snapshot read from disk and replaces the in-memory state afterwards, with no lock in between. A save that lands in that window is lost, or is written under the old key after the file was already replaced | `native/crates/muya-core/src/credstore.rs:312`, `:322`, `:754`, `:766`; every other save holds the state lock (`:919`, `:932`) |
| X2 | Three steps can fail after the file was replaced (second derivation, task join, state lock). Memory then keeps the old key, and the next ordinary save puts the old password back without a word | `native/crates/muya-core/src/credstore.rs:756`, `:759`, `:766` |
| X3 | The result of the Keychain update is thrown away | `native/crates/muya-core/src/credstore.rs:764` |
| X4 | The write syncs the file but not the folder entry, and nothing reads the new file back before it replaces the old one | `native/crates/muya-core/src/fsutil.rs:33`, `:40` |
| X5 | No process-to-process guard exists for the vault file; classic and Muya 5 share it | `docs/SYSTEM.md:237`; the only lock between processes is the schedule lock (`native/crates/muya-core/src/schedules.rs:1057`) |

## 2. Scope

- In: one daemon method for the change, the core routine behind it, a guarded save for every vault write, the dialog and its two entry points, the Touch ID follow-up, tests and one live check.
- Out: recovery of a forgotten password; scheduled or automatic rotation; any agent, broker, sidecar or `muyactl` path to the change; repairing Touch ID itself (it is unavailable in current builds, which is separate work); a new file format; a password strength meter; changes to classic's screens.

> No effort / person-day / sprint estimate. Scope is product intent, not an engineering constraint.

### 2.1 The contract

```
muyad.vault.change_password(current: text, new: text) → { changed: true, unlocked: bool, touchId: null | { enabled: bool, error?: text }, notes: [text] }
  errors: [AppOnly, NoStore, StoreDamaged, BlankNew, SameAsCurrent, ChangeInProgress, WrongCurrentPassword, StoreChangedElsewhere, StoreBusy, WriteFailed]
  idempotency: none (a repeat with the same arguments ends in WrongCurrentPassword, because the first call already changed it)
  auth: the app's own connection only (operator); every other caller class is refused
```

Every error means the vault file is byte-for-byte what it was. `touchId` is `null` when Touch ID was off before the call. From S3 on the call ignores a cancel request and runs to its end.

### 2.2 The one rule that orders everything

The rename of the new file over the vault file is the only commit point.

- Before it, any failure ends in an error and nothing changed.
- After it, the result is always success, with notes. No step after the rename may turn the call into an error, and memory must hold the new key before the lock is released.

### 2.3 The steps

| Step | What happens | Lock held |
|---|---|---|
| S1 | Refuse a non-operator caller; refuse a second change while one runs; check the new password (not blank, not equal to the current one) | none |
| S2 | Read the file header; derive the current key with the header's salt and the new key with a fresh salt, both with the build's constants as unlock does today (the slow part) | none |
| S3 | Take the state lock of the store and the process-to-process lock. Read the file again: its salt must be the one seen in S2 and, when the store is unlocked, the salt held in memory. Open it with the current key | both |
| S4 | Take the entries from memory when unlocked (the in-memory key must equal the derived current key), else from the file just opened | both |
| S5 | Seal under the new key into a new file in the same folder under the guarded write's own temporary name, owner-only, full sync; read that file back from disk, open it with the new key and compare it with S4 | both |
| S6 | Rename over the vault file — the commit point | both |
| S7 | Full sync of the folder; when unlocked, replace key and header in memory (entries untouched); remove leftover temporary vault files as D10 defines; write the change marker | both |
| S8 | Release the locks. Touch ID follow-up (§6 D7). Reply | none |

## 3. Acceptance Criteria (binary)

Core tests live in `native/crates/muya-core/src/credstore.rs` (module `tests`), daemon tests in `native/crates/muyad/tests/vault_change_password.rs`, app tests in the Swift test target run by `bash app/build.sh test`. "File unchanged" means the SHA-256 of the vault file is the same before and after.

- [ ] AC1: After a change, the old password fails on the vault file, the new one opens it, and credentials, gateway secrets, model-provider entries and unknown fields of a newer build are equal to before. Test: `change_password_old_fails_new_opens_every_entry_kept` (core).
- [ ] AC2: On an unlocked store the call leaves it unlocked; an entry added afterwards is listed after lock + unlock with the new password, and the old password answers "Wrong master password.". Test: `vault_change_password_keeps_the_store_unlocked_and_later_saves_use_the_new_key` (daemon).
- [ ] AC3: On a locked store the call succeeds and `vault.status` still says locked; the model-provider and gateway unlock hooks did not run. Test: `vault_change_password_on_a_locked_store_leaves_it_locked` (daemon).
- [ ] AC4: A wrong current password returns "Wrong master password." and the file is unchanged; three wrong attempts in a row followed by the right one succeed. Test: `a_wrong_current_password_changes_nothing_and_never_locks_the_operator_out` (daemon).
- [ ] AC5: A blank new password and a new password equal to the current one are refused before any key derivation, with the texts of §6 D9, and the file is unchanged. Test: `blank_or_same_new_password_is_refused_before_any_derivation` (core; a derivation counter stays at zero).
- [ ] AC6 (negative control, agent): An agent-class caller gets the operator-only refusal for `vault.change_password` and the file is unchanged; the method is in the list checked by the existing gate test. Tests: `an_agent_caller_is_refused_every_vault_read_write_export_and_import` extended (`native/crates/muyad/src/rpc.rs:1291`) and `vault_change_password_from_an_agent_caller_changes_nothing` (daemon).
- [ ] AC7 (negative control, sidecar): A broker request that names the change in any spelling used by the daemon or the core is answered as an unknown operation and the file is unchanged; `muyactl` gets "muyactl is read-only". Test: `the_broker_and_muyactl_have_no_way_to_change_the_master_password` (daemon).
- [ ] AC8 (negative control, lost update): A save that runs between S2 and S3 is in the file after the change, and that file opens with the new password only. The companion test drives the old order of X1 and shows the loss, so the first test is proven able to fail. Tests: `a_save_racing_the_change_is_neither_lost_nor_sealed_under_the_old_key` and `the_old_reseal_order_loses_the_racing_save` (core, pause point behind `test-hooks`).
- [ ] AC9: A second holder with the guard (another store state on the same file, unlocked before the change) is refused on its next save with the text of §6 D5, is locked by that refusal, and the file is unchanged. Test: `a_stale_holder_save_is_refused_and_the_holder_locks` (core).
- [ ] AC10: After a holder without the guard rewrote the file under the earlier password, this process's next save is refused and locks it, an unlock with the new password fails with the explanation of §6 D6, and an unlock with the earlier password works. Test: `a_rewrite_by_a_build_without_the_guard_is_detected_and_explained` (core).
- [ ] AC11 (negative control, interrupted write): For an injected failure at each step before the rename (temporary write with a full disk, its sync, the read-back, the rename) the call errors, the file is unchanged, the old password opens it and no temporary file is left. For an injected failure of the folder sync the call succeeds with a note, only the new password opens the file, and a save made afterwards is listed after lock + unlock with the new password. Test: `a_failure_at_each_step_leaves_exactly_one_password_valid` (core).
- [ ] AC12: `muyad` killed at the pause point before the rename, and in a second run after it, restarts with a vault that opens with exactly one of the two passwords and holds every entry; the next successful change removes the leftover temporary file. Test: `killing_muyad_mid_change_leaves_the_old_or_the_new_store_never_a_mix` (daemon).
- [ ] AC13: A temporary file whose content was altered after its sync is never renamed: the call errors and the file is unchanged. Test: `a_new_file_that_does_not_read_back_is_never_put_in_place` (core).
- [ ] AC14 (negative control, Keychain failure): With the Touch ID preference on and a Keychain that refuses the write, the call returns `changed: true` and `touchId.enabled: false` with a non-empty reason, the preference file says off, `vault.status` no longer offers Touch ID, and no key item is left. Test: `a_keychain_refusal_still_changes_the_password_and_turns_touch_id_off_with_a_reason` (daemon, fake Keychain).
- [ ] AC15: With the Touch ID preference on and a working Keychain, a Touch ID unlock after the change opens the store, and the Keychain holds the new key only. Test: `touch_id_unlock_uses_the_new_key_after_the_change` (daemon, fake Keychain).
- [ ] AC16: With Touch ID off, the Keychain is not called at all during a change. Test: `the_keychain_is_not_touched_when_touch_id_is_off` (daemon, fake Keychain call count is zero).
- [ ] AC17: A Touch ID unlock that finds a key which does not open the file answers with the stale-key text (`native/crates/muyad/src/rpc.rs:359`), removes that key and turns the preference off; the master password still unlocks. Test: `a_stale_touch_id_key_is_explained_removed_and_turned_off` (daemon, fake Keychain).
- [ ] AC18: With sentinel passwords, no error text, reply, event payload, preference file, debug-state line or daemon log line contains either sentinel. Test: `no_error_reply_event_or_log_line_carries_either_password` (daemon; the live check repeats it on the real stack).
- [ ] AC19: A broker secret read succeeds before the change, at the pause point and after it, and no `muya://vault-locked` event is sent. Test: `agents_read_secrets_through_a_change_and_see_no_lock` (daemon).
- [ ] AC20: A model-provider key marked to stay available and a gateway secret are served after the change exactly as before. Test: `provider_and_gateway_secrets_survive_the_change` (daemon).
- [ ] AC21: The file envelope keeps its marker, version and field set, and a vault written by classic's original code opens after a change made by Muya 5 and after one more save by that classic code. Tests: `the_envelope_format_is_unchanged_by_a_password_change` (core) and `bash native/scripts/test-classic-vault.sh` extended with a change.
- [ ] AC22: The dialog refuses an empty current password, a blank new password, a repeat that differs and a new password equal to the current one, each with its own field message; all three fields are secure fields and are cleared on submit; the dialog shows the texts of §6 D10 word for word. Test: `ChangeMasterPasswordFormTests` (Swift).
- [ ] AC23 (live): `bash native/app/verify-vault-change-password.sh` prints only PASS lines. It starts its own stack under a throwaway `HOME` with a `muyad` built with `test-hooks` and the file-backed fake Keychain, and drives the real dialog through the debug socket (`ssh-form`, `native/app/Sources/App/DebugTheme.swift:236`). It checks: a vault written by classic's code with two entries; wrong current password shows an error and the file hash is unchanged; a backup exported before the change; the change; lock; the old password fails and the new one unlocks; both entries are listed; the backup opens with the old password and not with the new one; a second run with a refusing fake Keychain shows the Touch ID note; the sentinel search of AC18 over the stack's logs; screenshots of the dialog in dark and light.
- [ ] AC24: The fake Keychain and the pause and failure points exist only behind `test-hooks` and are named `MUYA_TEST_*`; `bash native/scripts/check-no-test-hooks.sh` passes on a shipping bundle. In every `test-hooks` build the vault's Keychain is the file-backed fake under `HOME` with no switch to select it, and the system Keychain calls of the vault (write, read, delete, probe) are not reachable. Test: `a_test_hooks_build_cannot_reach_the_system_keychain_for_the_vault` (core).
- [ ] AC26: A second change started while one runs answers ChangeInProgress, and a save that cannot get the process-to-process lock within the bound of D4 answers StoreBusy; in both cases the file is unchanged by that call. Test: `a_second_change_and_a_blocked_save_are_refused_cleanly` (core).
- [ ] AC27: Guard edges. Creating a store runs under the same lock and still fails when a file exists. A save that finds the file missing or unreadable is refused with the text of D5 and locks the holder; it does not recreate the file. A save that finds the same salt (another copy saved with the same password) is written as today and nobody is locked. Test: `the_guard_handles_a_missing_file_a_new_store_and_a_same_password_save` (core).
- [ ] AC28: When the app gets no answer to the change (timeout or lost connection), the dialog shows the text of D12 and never "nothing changed"; a cancel sent after S3 does not stop the change. Tests: `ChangeMasterPasswordUnknownOutcomeTests` (Swift) and `a_cancel_after_the_commit_section_started_does_not_stop_the_change` (daemon).
- [ ] AC25: Classic still builds and its suite passes with the changed core: `cargo test --lib` in `src-tauri`, and classic's registered command (`src-tauri/src/credstore.rs:97`) runs the new routine. Test: `classic_command_runs_the_guarded_change` (src-tauri lib test).

## 4. Protection List (do not touch)

- The vault file: its path, envelope, marker, version numbers and cipher (`native/crates/muya-core/src/credstore.rs:30`, `:36`, `:164`). A shipped classic build must keep opening it (`docs/SYSTEM.md:237`).
- The operator-only gate and its test; the new method is added to both, nothing is removed (`native/crates/muyad/src/rpc.rs:294`, `:716`, `:1291`).
- Peer checking of the daemon socket and the read-only role of `muyactl` (`native/crates/muyad/src/main.rs:326`, `native/crates/muyad/src/lib.rs:1040`).
- The broker's operation set: no new operation (`native/crates/muya-core/src/broker.rs:141`).
- `atomic_write` for its other callers (ssh config, preferences, exports): its behaviour stays as it is; the vault gets its own guarded write (`native/crates/muya-core/src/fsutil.rs:9`).
- Unlock, lock, idle lock and their events and texts (`native/crates/muyad/src/rpc.rs:542`, `native/crates/muyad/src/vault_idle.rs:16`, `native/crates/muyad/src/rpc_agents.rs:186`).
- Fields of newer builds kept on every write (`native/crates/muya-core/src/credstore.rs:124`).
- The scrollback key and its own Keychain service (`native/crates/muya-core/src/scrollback.rs:42`).
- Classic's sidecar copy under `src-tauri/src/bin` (parity oracle) and classic's screens.
- The operator's running Muya, its vault file and its Keychain: every test and the live check use a throwaway `HOME` and the fake Keychain. `HOME` alone does not separate the Keychain (`native/crates/muya-core/src/credstore.rs:417`), which is why AC24 exists.

## 5. Integration / Harmony (do not leave blank)

- Auth: the caller class comes from the verified peer of the connection (`native/crates/muyad/src/lib.rs:1718`, `native/crates/muyad/src/main.rs:328`); `call_routed` refuses non-operator callers for the listed vault methods (`native/crates/muyad/src/rpc.rs:716`). The new method joins that list. The current password is checked by the daemon on every call, also when the store is unlocked.
- Service/Table: `muya_core::credstore` and the one store shared by the Rpc and the broker inside `muyad` (`native/crates/muyad/src/main.rs:192`, `:200`, `:293`; `native/crates/muyad/src/rpc.rs:503`). No new table, no change to the file format. Two small files are added next to the vault: a lock file for the process-to-process lock, and a change-marker file of its own. The marker does not go into `muya-vault-prefs.json`, because that file's writer replaces the whole document (`native/crates/muya-core/src/credstore.rs:478`, `:492`) and a shipped build would erase it.
- Convention: Rpc handler shape and error wording as `vault.unlock` (`native/crates/muyad/src/rpc.rs:336`, `:542`); Touch ID result reported beside the main result as `touchId` (`native/crates/muyad/src/rpc.rs:561`); process-to-process lock as the schedule lock, a POSIX record lock (`native/crates/muya-core/src/schedules.rs:1057`); test switches named `MUYA_TEST_*` behind `test-hooks` (`native/crates/muya-core/Cargo.toml:63`, `native/scripts/check-no-test-hooks.sh:2`); dialog built from `FormSheet` and `FormField` like the create and unlock sheet (`native/app/Sources/SSH/SSHForm.swift:25`, `native/app/Sources/SSH/SSHPage.swift:944`), typed text held in `SecretBuffer` (`native/app/Sources/SSH/SSHLogic.swift:150`), service call beside `unlock` and `createStore` with a mock answer (`native/app/Sources/SSH/SSHService.swift:111`, `:125`, `:281`); live check in the style of `native/app/verify-secrets-parity.sh` with the daemon built as in `native/app/verify-model-providers.sh:10`.
- Entry points: "Change master password…" in the More menu of the unlocked page (`native/app/Sources/SSH/SSHPage.swift:712`) and a text button on the unlock card of the locked page (`native/app/Sources/SSH/PasswordStoreCards.swift:388`).
- Risk of breakage: (1) every vault save moves to the guarded write, so a mistake there breaks all saves — AC9, AC10, AC21 and the existing suites (`native/crates/muyad/tests/secrets_parity.rs`, `native/crates/muyad/tests/rpc.rs:349`) cover it; (2) classic compiles the same core (`src-tauri/src/credstore.rs:102`) — AC25; (3) the commit holds the state lock for one seal, sync and read-back, as long as an ordinary save plus one read; the two derivations stay outside the lock so agents and SSH connects are not held up (AC19).

## 6. Decisions (with agent attribution)

Decisions D1–D12 answer the eight questions of the request from the code. All were made by `software-architect` in this draft.

| # | Decision | Why | Decided by |
|---|---|---|---|
| D1 (Q1) | Yes, both can happen today (X1). The change commits under the same state lock as every save, from the entries in memory, and swaps key and header in memory before that lock is released. Only the two derivations run outside the lock | A snapshot from disk taken outside the lock is the cause; in-memory entries under the lock are by definition the newest of this process | `software-architect` |
| D2 (Q2) | Holders of an unlocked store: this `muyad` (one store for Rpc and broker, `native/crates/muyad/src/main.rs:192`); a second `muyad`, which nothing prevents (`native/crates/muyad/src/main.rs:303`, `:305`); classic Muya, its own state on the same file (`src-tauri/src/lib.rs:590`, `docs/SYSTEM.md:237`). Not holders: the sidecar (it only talks to the broker, `native/crates/muya-mcp/src/gateway.rs:527`) and `muya-ptyd` (`docs/SYSTEM.md:127`) | Read from the wiring, not assumed | `software-architect` |
| D3 (Q2) | Yes: such a holder's next save rewrites the file under the old key with its own entry list, so the old password is back and newer entries are gone. Every vault save in the core becomes a guarded save: process-to-process lock, read the file header again, compare its salt with the salt held in memory, and only then write. The nonce is deliberately not compared: a save by another copy with the same password keeps working as today (risk R7) | A change writes a fresh salt (`native/crates/muya-core/src/credstore.rs:313`) and ordinary saves keep theirs, so the salt marks a password generation with no format change. Comparing the nonce (`:209`) too would lock this daemon, and with it the agents, on every ordinary save by classic, against D11 | `software-architect` |
| D4 (Q2) | The wait for the process-to-process lock is bounded; the bound is set from the measured duration of the guarded section recorded in the progress file, and a timeout answers StoreBusy | The lock is released by the system when its holder dies, so only a hung holder can block; a measured bound avoids an arbitrary one | `software-architect` |
| D5 (Q2) | A guarded save that finds another file version is refused, the store of that process is locked (key and entries dropped), the lock event is sent and the text is: "The Password Store was changed by another copy of Muya on this Mac. Unlock it again; your last edit was not saved." | Dropping the stale state is the only way a stale holder cannot write later; losing one edit is recoverable, a silent overwrite is not | `software-architect` |
| D6 (Q2) | Builds shipped before this feature have no guard and cannot be stopped. For them: the dialog tells the operator to quit other copies first (D10); a change marker (time, digest of the new salt) is kept in its own file next to the vault; when an unlock fails and the file's salt is not the marker's, the text is: "Wrong master password. This file is not the one your last password change wrote: another copy of Muya or a restored copy replaced it, and the earlier master password may open it." Entries added between the change and such a rewrite are lost (risk R2) | Prevention is impossible for code already installed; detection plus an honest text is what remains | `software-architect` |
| D7 (Q3) | Touch ID is unavailable in current builds, so the change never depends on it. The Keychain is updated after the commit, outside the locks, and only when the preference is on. Success: Touch ID keeps working. Failure for any reason: the key item is removed if one exists, the preference is set to off, and the reply carries `touchId.enabled: false` with the reason, which the app shows as "Master password changed. Touch ID unlock was turned off: …. Turn it on again in the Password Store." The stale-key rule stays for builds where Touch ID works: a Touch ID unlock whose key does not open the file shows the existing text (`native/crates/muyad/src/rpc.rs:359`), removes the key and turns the preference off | After the commit nothing may fail the call (§2.2); the preference can say on while no item can be written, and then the honest state is off. A crash between commit and Keychain update is covered by the stale-key rule | `software-architect` |
| D8 (Q4, Q5) | See the table of crash points below. The write is fully synced (file, then folder). The new file is read back from disk, opened with the new key and compared before it replaces the old one. No old-key copy is kept after success. Nothing but the items in the dependents table below hangs on the password or its key | The read-back is the last moment a bad write can be caught while the old file still exists; an old-key copy left behind would defeat rotation | `software-architect` |
| D9 (Q6) | Wrong current password: "Wrong master password.", nothing changed, the dialog stays open with its fields cleared. Repeated guesses: no counter and no lockout; one change at a time, and each attempt costs one full key derivation (`native/crates/muya-core/src/credstore.rs:30`). New equal to current: "The new password is the same as the current one." Blank new: "Choose a new master password." The rule for the new password is the rule used at creation — not blank, used byte for byte, no trimming, no minimum length (`native/crates/muyad/src/rpc.rs:1119`, `native/app/Sources/SSH/SSHPage.swift:956`) — held in one shared check so the two cannot drift. Confirmation: a "Repeat new password" field checked in the app (`native/app/Sources/SSH/SSHPage.swift:957`). Wiping: `SecretBuffer` and `clearSecure` in the app (`native/app/Sources/SSH/SSHForm.swift:169`), zeroizing holders in the daemon with no plain copy made by the new code. Logs: the Rpc dispatch logs no parameters (`native/crates/muyad/src/lib.rs:1059`), and error texts are fixed strings | A lockout helps nobody: the file can be guessed offline, and a counter only lets a bystander lock the operator out; unlock has no throttle either (`native/crates/muyad/src/rpc.rs:542`). A stricter rule for change than for creation would be a product change (AS2). Wiping is best effort (AS4) | `software-architect` |
| D10 (Q7) | The dialog shows, before the operator confirms: "Backups you exported earlier and any other copy of the store file (Time Machine, another Mac, a synced folder) still open with the current password." · "If the current password may have leaked, also change the stored secrets themselves: an earlier copy still reveals them." · "A file made with “Export master password” will hold the old password." · "Quit classic Muya and any other running copy of Muya first." · "There is no way to recover a forgotten master password." The change removes leftover temporary vault files, which are old-key copies: files under the guarded write's own temporary name (only this code writes them, and only under the lock), and files under the shared older temporary name only when they read as a complete vault envelope. Other files with the older name belong to writers of other files in that folder (`native/crates/muya-core/src/fsutil.rs:18`) and are left alone | Exports are plain copies of the sealed file (`native/crates/muya-core/src/credstore.rs:727`) and the master export is plain text (`:585`); the app cannot reach copies elsewhere, so it has to say so | `software-architect` |
| D12 | Unknown outcome: when the app gets no answer (timeout, `native/app/Sources/Client/Connection.swift:243`, or a lost connection), the dialog says: "Muya got no answer, so the password may or may not have changed. Unlock with the new password first; if that fails, use the old one." The daemon does not stop a change on a cancel once S3 began | After the commit point the daemon cannot take the change back, so the app must not claim that nothing changed | `software-architect` |
| D11 (Q8) | A locked vault allows the change and stays locked; an unlocked vault stays unlocked. No lock event, no unlock hooks. Running agents and SSH sessions notice nothing: secrets are read from memory per use (`native/crates/muya-core/src/broker.rs:1260`, `native/crates/muyad/src/ssh_connect.rs:81`), open sessions already have theirs, and keys held for model providers are values, not bound to the vault key (`native/crates/muya-core/src/background/providers.rs:323`). The call counts as operator activity for the idle lock | The current password is the proof in both states, so the locked case gives nobody more than unlock-then-change would; keeping the state avoids exposing all secrets in memory just to rotate, and avoids hooks firing as a side effect (`native/crates/muyad/src/rpc.rs:575`, `:579`) | `software-architect` |

Crash points (D8, Q4). Salt, nonce and ciphertext are in one file (`native/crates/muya-core/src/credstore.rs:167`), so a complete file opens with exactly one password.

| Interrupted at | File under the vault's name | Password that opens it | Left behind |
|---|---|---|---|
| S1–S4 | the old file | old | nothing |
| S5, temporary file being written, synced or read back (also: disk full) | the old file | old | on a crash, one temporary file sealed under the new key; removed by the next change |
| S6, the rename itself | the old or the new file, each complete | old or new, never a mix | as above when the old file won |
| S7 before the folder sync is durable (power loss) | the old or the new file | old or new; the operator tries both | nothing |
| S7 after the folder sync | the new file | new | nothing |
| S8, before the Keychain update | the new file | new | a stale Touch ID key, handled by the stale-key rule (D7) |

Dependents on the password or its key (D8, Q5).

| Item | Depends on it? | Evidence |
|---|---|---|
| Credentials, gateway secrets, model-provider entries, unknown fields | Inside the sealed file; re-sealed as a whole | `native/crates/muya-core/src/credstore.rs:115`, `:118`, `:121`, `:124` |
| Touch ID key in the Keychain | Yes, it is the derived key | `native/crates/muya-core/src/credstore.rs:547` |
| Classic's own Touch ID key | Yes; Muya 5 cannot see or update it | `native/crates/muya-core/src/credstore.rs:516` |
| Exported backups; exported master password file | Yes; they keep the old password | `native/crates/muya-core/src/credstore.rs:727`, `:585` |
| Scrollback encryption | No, own key and Keychain service | `native/crates/muya-core/src/scrollback.rs:42` |
| Bridge pairing, schedules, CyberArk logon | No; the derived key never leaves the store module | `native/crates/muya-core/src/credstore.rs:176` |

### 6.1 Option trail

| Option | What it is | Verdict |
|---|---|---|
| O1 | Wire the existing routine to a new method and a dialog | Eliminated: X1–X4. Near-term failure: a save by an agent during the change vanishes, or the old password returns after a failed step. |
| O2 | Derive outside the lock; commit under the state lock and a process-to-process lock from the entries in memory; file-version check on every save; read-back; folder sync; format unchanged | Chosen. |
| O3 | Key wrapping: a random data key seals the entries, the password only wraps that key; a change rewrites a small header and the Keychain key never goes stale | Eliminated for rotation: whoever had the old password and an old copy holds the data key, which opens every later file, so a real rotation would need to replace the data key and re-seal anyway. It also needs a new envelope version that shipped classic builds cannot read (`native/crates/muya-core/src/credstore.rs:37`, `docs/SYSTEM.md:237`) — a one-way door. |
| O4 | Lock the store, re-seal on disk, make the operator unlock with the new password | Eliminated: agents and model access lose the store mid-work (`native/crates/muya-core/src/credstore.rs:402`, `native/crates/muyad/src/rpc_agents.rs:193`), against D11; it still needs the guard of D3. |
| O5 | Write each version under a new name and switch a pointer, keeping the old file until the new one proved itself | Eliminated: the old-key file stays on disk, against the purpose; shipped builds read the fixed name only. |
| K1 | Keychain after the commit; on failure turn Touch ID off with a reason | Chosen (D7). |
| K2 | Write the new key to the Keychain before the commit and cancel the change when that fails | Eliminated: it makes the change depend on Touch ID, which is unavailable in current builds. |
| K3 | Name the Keychain item after the file's salt so a key can never be stale | Eliminated for now: it renames stored items with no working Touch ID to verify the move on; the stale-key rule gives the same explained outcome. |

### 6.2 Pre-mortem and failure modes

| Horizon | "It failed because…" | Severity | Likelihood | Seen by | Answer |
|---|---|---|---|---|---|
| Near | A step after the rename returned an error and memory kept the old key | High | Was certain in O1 | AC11 | §2.2 |
| Near | An agent stored a secret during the change and it vanished | High | Medium | AC8 | D1 |
| Near | A second copy of Muya saved later and restored the old password | High | Low | AC9, AC10 | D3, D5, D6 |
| Near | The new file was unreadable and the old one was already gone | Critical | Low | AC13 | D8 |
| Near | Touch ID failed with no explanation after the change | Medium | Medium | AC14, AC17 | D7 |
| Near | The live check touched the operator's Keychain | High | Medium without AC24 | AC24 | fake Keychain behind `test-hooks` |
| 10 years | The key-derivation constants were raised and old files stopped opening | Critical | Medium | §7, §9 | the constants stay as they are until all readers use the header's parameters within accepted bounds; that is its own work |
| 10 years | Nobody remembers why a save can answer "changed by another copy" | Low | High | §7 runbook | texts name the cause and the remedy |
| 10 years | macOS changes Keychain rules again | Medium | Medium | AC14, AC17 | the change never depends on the Keychain |

Evidence used: the change-password rule "verify the current password in an active session" — OWASP Authentication Cheat Sheet and ASVS 5.0 §6.2.3 (https://cheatsheetseries.owasp.org/cheatsheets/Authentication_Cheat_Sheet.html, https://github.com/OWASP/ASVS/blob/master/5.0/en/0x15-V6-Authentication.md); length guidance and "no composition rules" — NIST SP 800-63B-4 (https://pages.nist.gov/800-63-4/sp800-63b.html) [NEEDS-WEB-VERIFY: read through secondary summaries only]; temporary file, sync, rename, then folder sync as the durable replace sequence — https://github.com/dkoosis/atomicfile and https://docs.rs/weftos-fsutil/latest/weftos_fsutil/; the Rust standard library's file sync being a full flush on Apple systems [NEEDS-WEB-VERIFY: seen in secondary sources, the builder confirms it in the standard library source and uses the same full flush for the folder].

## 7. 10-Year Operation (short but not empty)

| Topic | This feature's answer |
|---|---|
| Dependency lifespan / EOL | No new dependency. The record lock and the full sync are system calls already used in this codebase (`native/crates/muya-core/src/schedules.rs:1057`, `native/crates/muya-core/src/fsutil.rs:33`). |
| Schema / data evolution | File format unchanged. Keys are derived with the build's constants, as unlock does today (`native/crates/muya-core/src/credstore.rs:197`, `:297`); the parameters stored in the header are written but not read. Those constants must therefore not change before a separate piece of work makes every reader use the header within accepted bounds — see §9. After that work, a password change is the natural upgrade path to stronger parameters. The change marker is a small JSON file of its own; builds that do not know it ignore it. |
| Key / cert rotation | This feature is the rotation of the vault's key. It does not rotate the stored secrets; the dialog says so (D10). No new secret is introduced. |
| Backward compatibility | Shipped classic and Muya 5 builds keep opening the file (AC21). They lack the guard; D6 covers what then happens. Passwords are compared and derived byte for byte as today, with no normalisation, so existing passwords keep working. |
| Handover / runbook | "Changed by another copy of Muya": quit the other copy, unlock, repeat the edit. "This file is not the one your last password change wrote": unlock with the earlier password, quit other copies, change again. Power loss during a change: one of the two passwords opens the file; try both. Forgotten password: no recovery, by design. Touch ID turned off by a change: turn it on again in the Password Store. |

## 8. Assumption Register

| # | Assumption | Why it's the most defensible choice | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | Names: menu item "Change master password…", dialog title "Change master password", fields "Current master password", "New master password", "Repeat new password", button "Change password", method `vault.change_password` | The store already calls it "master password" everywhere (`native/app/Sources/SSH/SSHPage.swift:945`) | The operator prefers other wording | R5: a rename touches texts and tests only |
| AS2 | No minimum length for the new password; the dialog only advises "A long passphrase is stronger." | Creation has no minimum; a floor on change alone would be inconsistent, and a floor on both is a product decision outside the lock | The operator asks for a floor; then it goes into the shared check for both screens | R3: a weak new password is accepted, as at creation |
| AS3 | A running copy of a build shipped before this feature cannot be detected reliably, so the dialog asks the operator to quit other copies and D6 detects a rewrite afterwards | The only signal in the code is the broker socket of classic, which exists only when classic serves a broker (`native/crates/muyad/src/broker_host.rs:108`) | A reliable signal is found; then the change is refused while such a copy runs | R2 |
| AS4 | Wiping typed passwords is best effort: the request frame and the text handed to the Rpc are plain strings on both sides (`native/app/Sources/SSH/SSHService.swift:113`, `native/crates/muyad/src/lib.rs:1064`) | Same exposure as unlock and creation today; closing it means a change to the Rpc transport, not to this feature | A memory inspection requirement is set for the app | R4: password bytes may stay in freed memory until reuse |
| AS5 | Entry point on the locked page as well as the unlocked one | D11 allows the locked case; hiding it there would force an unlock just to rotate | Review finds the locked card too crowded; the daemon behaviour stays | R5 |
| AS7 | When the folder sync answers "not supported" or fails, the change still counts as done and the reply carries a note | The rename already happened; undoing it could overwrite a newer file | The test Mac shows the folder sync failing on the default file system; then the note would appear on every change and the step needs another call | R6 |
| AS6 | The rule "state only that Touch ID is unavailable in current builds" came from the coordinator of this draft during writing; the cause is tracked elsewhere | It keeps this document independent of that repair | Touch ID is repaired; AC15 then also runs live | R1 |

Risks: R1 Touch ID stays off after a change until it is turned on again (visible, explained). R2 A build without the guard rewrites the file after a change: the old password returns and entries added in between are lost (detected and explained by D6, not prevented). R3 Weak new password accepted. R4 Password bytes linger in process memory. R5 Wording or placement changes after review. R6 After a power loss in the short window of S7 the operator does not know which password applies (runbook: try both). R7 Two copies of Muya that hold the store with the same password still overwrite each other's entries, as they do today; this feature guards a password change, not that older defect.

## 9. Open Questions

1. Unlock and change derive keys with the build's constants and ignore the parameters in the file header (`native/crates/muya-core/src/credstore.rs:197`, `:297`). Should this feature make them read the header? — Owner: `software-architect` — Status: resolved: no. Reading the header would let a file choose the cost of the derivation, which needs accepted bounds and its own tests, and it changes unlock, which §4 protects. The constraint is recorded in §7.
2. Does a full flush work on a folder handle on the file systems the vault can live on? — Owner: `devops-engineer` — Status: converted to assumption (AS7); the builder records what the test Mac reports in the progress file.
