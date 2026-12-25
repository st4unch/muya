<!-- Created by Claude — Classification: INTERNAL -->
# Mini-PRD: Change the master password of the Password Store

- Date: 2026-12-24 (revised the same day after two reviews)
- Type: mini-PRD
- Scope gate: fires on two signals (credential handling; the operator-only list of the daemon). Kept in mini-PRD form because the request asked for it; options, refutation and the 10-year answer are in §6–§7.
- Review: APPROVE after 2 rounds, 2 reviewers (`opus` security reviewers), 0 P0 left once these texts are in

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

The operator cannot change the master password in Muya 5, so a password that may have leaked cannot be rotated. The requirement is old (`docs/prd-ssh-cyberark.md:251`) and a core routine exists (`native/crates/muya-core/src/credstore.rs:311`, `:746`, test `:1264`), but only classic registers it (`src-tauri/src/lib.rs:590`), no screen calls it and the daemon has no method for it. The routine must not be wired up as it is:

| # | Defect today | Evidence |
|---|---|---|
| X1 | It reseals a snapshot read from disk and swaps the state in memory later, with no lock in between: a save in that window is lost or written under the old key | `native/crates/muya-core/src/credstore.rs:312`, `:322`, `:766` |
| X2 | Steps can fail after the file was replaced; memory keeps the old key and the next save puts the old password back silently | `native/crates/muya-core/src/credstore.rs:756`, `:759` |
| X3 | The result of the Keychain update is thrown away | `native/crates/muya-core/src/credstore.rs:764` |
| X4 | The file is synced, the folder entry is not; nothing reads the new file back | `native/crates/muya-core/src/fsutil.rs:33`, `:40` |
| X5 | No guard between processes; classic and Muya 5 share the file | `docs/SYSTEM.md:237` |
| X6 | Saves change the entries in memory before the write and do not take the change back when the write fails | `native/crates/muya-core/src/credstore.rs:621`, `:674`, `:875`, `:919`, `:932`, `:1165` |
| X7 | An unlock that is running installs what it read, whatever happened meanwhile | `native/crates/muya-core/src/credstore.rs:376`, `:578` |

## 2. Scope

- In: one daemon method, the core routine, a guarded save for every vault write, the dialog with two entry points, the Touch ID follow-up, the repair of the classic test helper, tests, one live check.
- Out: recovery of a forgotten password; scheduled rotation; any agent, broker, sidecar or `muyactl` path; repairing Touch ID (unavailable in current builds; separate work); a new file format; classic's screens.

> No effort / person-day / sprint estimate. Scope is product intent, not an engineering constraint.

### 2.1 Contract

```
muyad.vault.change_password(current: text, new: text) → { changed: true, unlocked: bool, touchId: null | { enabled: bool, error?: text }, notes: [text] }
  errors: [AppOnly, BadParameters, NoStore, StoreDamaged, BlankNew, SameAsCurrent, WrongCurrentPassword, StoreChangedElsewhere, StoreBusy, WriteFailed]
  idempotency: none (a repeat ends in WrongCurrentPassword)
  auth: the app's own connection only (operator)

muyad.vault.status() → adds saltDigest: text (short digest of the file's salt), earlierPassword: bool (§6 D6), changing: bool (§6 D8)
```

Every error means the vault file is byte for byte what it was. The handler does not poll the cancel flag (`native/crates/muyad/src/rpc.rs:598`), so a change that started runs to its end.

### 2.2 The rule that orders everything

The rename of the new file over the vault file is the only commit point. Before it, a failure is an error and nothing changed. After it, the result is always success with notes, and memory holds the new key before the locks are released. This holds for every guarded save: after the rename nothing counts as a failure, memory keeps the edit, and a failed folder sync is only a note.

### 2.3 Steps and pause points

Pause points exist only behind `test-hooks`: **P1** between derivation and commit, no lock held; **P2** just before the rename; **P3** just after it.

| Step | What happens | Locks |
|---|---|---|
| S1 | Refuse a non-operator caller; check the new password (not blank, not equal to the current one) | none |
| S2 | Read the header; derive the current key with its salt and the new key with a fresh salt, with the build's constants as unlock does. Then P1 | none |
| S3 | Take the process lock, then the state lock (§6 D4). Read the file again: its salt is the one of S2 and, when unlocked, the one in memory. Open it with the current key | both |
| S4 | Unlocked: the opened file and the entries in memory are equal as parsed values, else StoreChangedElsewhere with the text "The store file and the open store differ, so the password was not changed. Copy anything you still need, then lock the store, unlock it, check your entries and try again."; the entries are taken from memory. Locked: from the file | both |
| S5 | Seal under the new key into the one fixed temporary name (created anew, mode 0600, never through a link), full sync, read back, open with the new key, compare with S4. The fixed name is used only while the process lock is held. Without record locks, the temporary name gets a random suffix and is removed on failure. Then P2 | both |
| S6 | Rename: the commit point. Then P3 | both |
| S7 | Full sync of the folder; when unlocked, new key and header into memory; write the marker (§6 D6) | both |
| S8 | Release the locks; Touch ID follow-up (§6 D7); reply | none |

## 3. Acceptance Criteria (binary)

Core tests: `native/crates/muya-core/src/credstore.rs`. Daemon tests: `native/crates/muyad/tests/vault_change_password.rs`. App tests: `bash app/build.sh test`. "File unchanged" = same SHA-256 before and after.

- [ ] AC1: After a change the old password fails, the new one opens the file, and credentials, gateway secrets, provider entries and unknown fields equal those before; marker, version and field set of the envelope are as before. Test: `change_password_old_fails_new_opens_every_entry_kept`.
- [ ] AC2: Unlocked store: it stays unlocked; an entry added afterwards is listed after lock + unlock with the new password; a broker secret read succeeds before, at P1 and after; no `muya://vault-locked` event; a kept provider key and a gateway secret are served as before. Test: `a_change_on_an_unlocked_store_is_invisible_to_agents_and_later_saves_use_the_new_key`.
- [ ] AC3: Locked store: the change succeeds, `vault.status` still says locked, no unlock hook ran; with Touch ID on and a working fake Keychain, a Touch ID unlock then opens the store. Test: `a_change_on_a_locked_store_leaves_it_locked`.
- [ ] AC4: Wrong current password (three times, then the right one succeeds), blank new and new equal to current are refused with the fixed texts of D10, the file is unchanged, and the last two cost no derivation. Test: `refusals_before_the_commit_change_nothing`.
- [ ] AC5 (negative control, agent and sidecar): each vault method named by the rule of D2 is refused for an agent-class caller, one assertion per method, file unchanged; the broker answers the change in any spelling as an unknown operation; `muyactl` gets "muyactl is read-only". Tests: `an_agent_caller_is_refused_every_vault_read_write_export_and_import` extended (`native/crates/muyad/src/rpc.rs:1291`), `the_broker_and_muyactl_cannot_change_the_master_password`.
- [ ] AC6 (negative control, lost update): a save by this daemon at P1 is in the new file, which opens with the new password only. The control is done once: with the commit taken outside the state lock the test fails, and that output is recorded in the progress file. Test: `a_save_racing_the_change_is_neither_lost_nor_sealed_under_the_old_key`.
- [ ] AC7: An entry saved by a second holder with the same password makes the change fail with StoreChangedElsewhere, file unchanged; after lock + unlock the change succeeds and the entry is listed. Test: `a_change_refuses_when_the_file_and_memory_differ`.
- [ ] AC8: After a change by another holder, a save is refused with the text of D5, the store stays unlocked, memory holds the entries from before that edit, no event is sent, the file is unchanged. A missing file is written again from memory. An unreadable file or one that is not a vault is left alone and the save is refused. Test: `a_refused_save_keeps_the_store_open_and_the_entries_in_memory`.
- [ ] AC9: A refused or failed write restores the previous entries in memory, one test per save path: `add`, `edit`, `remove`, `import_key`, `import_secret`, `agent_add`, `agent_update`, `provider_set`, `oauth_set`, each named `a_failed_write_restores_memory_` plus that word. After the rename nothing counts as a failure: memory keeps the edit and a failed folder sync is only a note.
- [ ] AC10: An unlock (password, and Touch ID with the fake) paused after reading the file while a change commits does not install the old state: it reads again once and ends unlocked under the new key or refused. Test: `an_unlock_overtaken_by_a_change_never_installs_the_old_key`.
- [ ] AC11: A refused save of an OAuth token leaves that server in the `auth_required` state with the existing text 'Connect this OAuth server from Muya.' (`native/crates/muya-core/src/gateway/downstream/remote.rs:421`). Test: `a_refused_oauth_save_asks_for_sign_in_again`.
- [ ] AC12: Process lock: held by another process → retried, StoreBusy after the limit, and a read of the store succeeds while the saver waits; record locks unsupported → the save goes on and a change carries a note; any other error is named in the message; two writers without record locks each use their own temporary name and neither leaves one behind on failure. Test: `the_process_lock_tells_busy_unsupported_and_broken_apart`.
- [ ] AC13 (negative control, interrupted write): an injected failure at each step before the rename (full disk, sync, read-back of an altered file, rename) gives an error, file unchanged, old password opens it; a link planted at the temporary name is not followed; a failed folder sync gives success with a note and only the new password opens the file. Test: `a_failure_at_each_step_leaves_exactly_one_password_valid`.
- [ ] AC14: `muyad` killed at P2, and in a second run at P3, restarts with a vault that opens with exactly one password and holds every entry; a planned exit requested at P2 happens only after the commit. Test: `killing_or_upgrading_muyad_mid_change_never_leaves_a_mix`.
- [ ] AC15 (negative control, Keychain failure): preference on and a refusing fake → `changed: true`, `touchId.enabled: false` with a reason, preference off, no key item; a failing delete appears only in the note, and for a missing item the fake answers with macOS's own text ("could not be found"). Working fake → Touch ID unlock opens the store and only the new key exists. Preference off → zero Keychain calls. Test: `the_keychain_never_decides_the_outcome_of_a_change`.
- [ ] AC16: A Touch ID unlock whose key does not open the file shows the stale-key text (`native/crates/muyad/src/rpc.rs:359`), turns the preference off and removes the key — except when the file's salt is a superseded one: then the key stays. Test: `a_stale_touch_id_key_is_explained`.
- [ ] AC17: After a change and a rewrite of the file under the earlier password, an unlock with that password works, `vault.status` says `earlierPassword: true` and the page shows the text of D6 until the next change; the same holds for the password before the previous change. With no marker, with no match, and after a kill at P2 or P3, nothing is said. Test: `an_earlier_password_is_named_only_when_the_salt_proves_it`.
- [ ] AC18: With sentinel passwords, no error text, reply, event, file other than the vault, debug-state line or log line contains a sentinel, also for a malformed request, which gets a fixed text. Test: `no_text_or_log_line_carries_either_password`.
- [ ] AC19: While `vault.status` says `changing`, the app waits and says "Still changing…". A different `saltDigest` means changed; an equal one means not changed only when the call was refused or never sent. After a timeout or a connection closed after sending — both produced at P1 — with `changing` false and an equal digest, or with an unreadable status, the app shows the "could not confirm" text of D8. The sheet cannot be closed while the change runs. Tests: `ChangeMasterPasswordOutcomeTests` (Swift), `status_says_changing_from_start_to_every_exit_including_a_panic` (daemon).
- [ ] AC20: The dialog refuses an empty current password, a blank new one, a differing repeat and new equal to current, each at its field; the three fields are secure and cleared on submit; the field texts of D10 and the notices of D11 are shown word for word. Test: `ChangeMasterPasswordFormTests` (Swift).
- [ ] AC21: `bash native/scripts/test-classic-vault.sh` and the gate build the classic helper from `1108e21:src-tauri/src/credstore.rs` (an ancestor of `origin/main`, checked by the script) instead of a commit this repository does not have (`native/scripts/test-classic-vault.sh:10`, `native/scripts/gate.sh:107`), and fail hard on an empty source; a vault written by that code opens after a change by Muya 5 and after one more save by that code; an envelope with an unknown version is refused while that vault opens; `cargo test --lib` in `src-tauri` passes. Tests: the script, `an_unknown_envelope_version_is_refused`.
- [ ] AC22: In all tests the vault, preference, marker and lock paths come from one injected folder and resolving the real home folder panics; the system Keychain is unreachable under `cfg(test)` and `test-hooks`; `bash native/scripts/check-no-test-hooks.sh` passes on a shipping bundle. Test: `tests_cannot_reach_the_real_home_or_keychain`.
- [ ] AC23 (live): `bash native/app/verify-vault-change-password.sh` prints only PASS lines: own stack under a throwaway `HOME`, `muyad` built with `test-hooks`, the dialog driven through the debug socket (`native/app/Sources/App/DebugTheme.swift:236`); a classic-written vault with two entries; wrong current password, file hash unchanged; backup exported; change; lock; old fails, new unlocks, both entries listed; the backup opens with the old password only; a run with a refusing fake Keychain shows the Touch ID note; sentinel search over the stack's logs; screenshots dark and light.

## 4. Protection List (do not touch)

- The vault file: path, envelope, marker, versions, cipher, key-derivation constants (`native/crates/muya-core/src/credstore.rs:30`, `:36`, `:164`). Shipped classic builds keep opening it.
- Unlock, lock, idle lock, their events and texts (`native/crates/muyad/src/rpc.rs:542`, `native/crates/muyad/src/vault_idle.rs:16`). **Exceptions, the only ones:** (a) an unlock installs its result only if the store is still locked and the file's salt and nonce are those it read, else it reads again once (X7); (b) readers refuse an unknown envelope version (§7); (c) unlock and `vault.status` compare the file's salt with the marker and report `earlierPassword`, and status adds `saltDigest` and `changing` (D6, D8); (d) a stale Touch ID key is handled as in AC16; (e) the methods of D2 become operator-only.
- The operator-only gate: methods are added (D2), none removed (`native/crates/muyad/src/rpc.rs:294`, `:716`).
- Peer checking and the read-only role of `muyactl` (`native/crates/muyad/src/main.rs:326`, `native/crates/muyad/src/lib.rs:1040`); the broker's operation set.
- `atomic_write` for its other callers (`native/crates/muya-core/src/fsutil.rs:9`); fields of newer builds (`native/crates/muya-core/src/credstore.rs:124`); the scrollback key (`native/crates/muya-core/src/scrollback.rs:42`); classic's sidecar copy and screens.
- The operator's running Muya, vault file and Keychain (AC22). `HOME` alone does not separate the Keychain (`native/crates/muya-core/src/credstore.rs:417`).

## 5. Integration / Harmony (do not leave blank)

- Auth: the caller class comes from the verified peer (`native/crates/muyad/src/lib.rs:1718`); `call_routed` refuses non-operators for listed methods (`native/crates/muyad/src/rpc.rs:716`). The current password is checked on every call, also when unlocked.
- Service/Table: `muya_core::credstore`, one store for Rpc and broker (`native/crates/muyad/src/main.rs:192`, `:200`, `:293`). No new table, format unchanged. Next to the vault: a lock file and a marker file of its own — not in `muya-vault-prefs.json`, whose writer replaces the whole document (`native/crates/muya-core/src/credstore.rs:478`).
- Convention: handler shape and texts as `vault.unlock` (`native/crates/muyad/src/rpc.rs:336`); Touch ID reported beside the result (`:561`); record lock as the schedule lock (`native/crates/muya-core/src/schedules.rs:1057`), with its three failure kinds told apart, which `try_lock_file` does not do (`:1099`); `MUYA_TEST_*` switches behind `test-hooks` (`native/crates/muya-core/Cargo.toml:63`); dialog from `FormSheet` like the unlock sheet (`native/app/Sources/SSH/SSHForm.swift:25`, `native/app/Sources/SSH/SSHPage.swift:944`), text in `SecretBuffer` (`native/app/Sources/SSH/SSHLogic.swift:150`), service call with a mock answer (`native/app/Sources/SSH/SSHService.swift:111`, `:281`); live check as `native/app/verify-secrets-parity.sh`, daemon built as in `native/app/verify-model-providers.sh:10`.
- Entry points: "Change master password…" in the More menu (`native/app/Sources/SSH/SSHPage.swift:712`) and a text button on the unlock card (`native/app/Sources/SSH/PasswordStoreCards.swift:388`).
- Risk of breakage: every vault save moves to the guarded write (AC8, AC9, AC21 and the existing suites cover it); classic compiles the same core (`src-tauri/src/credstore.rs:102`, AC21); provider saves run while `Providers.inner` is held (`native/crates/muya-core/src/background/providers.rs:1107`), so the guarded save calls no hook and sends no event; the vault calls of the app have no time limit and lose the kind of a failure (`native/app/Sources/Client/Connection.swift:173`, `native/app/Sources/SSH/SSHDaemon.swift:10`), which D8 changes for this call only.

## 6. Decisions (with agent attribution)

"Ruling" = decided by the coordinator of this work after the reviews; the rest by `software-architect`.

| # | Decision | Why | By |
|---|---|---|---|
| D1 (Q1) | Both losses of X1 can happen today. The change commits under the state lock from the entries in memory, after checking that they equal the file as parsed values (S4), and puts the new key into memory before the lock is released. Only the derivations run outside | A disk snapshot taken outside the lock is the cause; the comparison also catches a same-password save by another copy | `software-architect` |
| D2 | Rule of the gate: every vault method that reads or writes secret material, changes the store, or changes whether it is locked or how it unlocks, is for the operator's connection only; one test assertion per method. Added to the gate: `vault.change_password`, `vault.init`, `vault.unlock`, `vault.lock`, `vault.activity`, `vault.touchid.enable`, `vault.touchid.disable`. `vault.status` and `vault.list` stay open | The change must not be the only guarded door to the store's state. Checked: today only the app, the daemon tests and the verify scripts of dev stacks call these, all as the operator's connection (`native/crates/muyad/src/lib.rs:1725`); `muyactl` calls none | Ruling |
| D3 (Q2) | Holders of an unlocked store: this `muyad`; a second `muyad`, which nothing prevents (`native/crates/muyad/src/main.rs:303`); classic, own state on the same file (`docs/SYSTEM.md:237`). Not the sidecar (`native/crates/muya-mcp/src/gateway.rs:527`), not `muya-ptyd` (`docs/SYSTEM.md:127`). Their next save would bring the old password back with their own entries. So every save is guarded: under the process lock, the file's salt must equal the one in memory. Writers, all through `seal_to_path` in `credstore.rs`: init `:291`, import_key `:621`, import_secret `:674`, agent_add `:875`, add/edit `:919`, remove `:932`, oauth_set `:1008`, provider_set `:1037`, agent_update `:1165` (the broker's edit ends there too); the change replaces `:322`. Init takes both locks and is refused while the store is unlocked in memory, because with a missing file it would replace the last copy of the entries | A change writes a fresh salt (`native/crates/muya-core/src/credstore.rs:313`), ordinary saves keep theirs: the salt marks a password generation with no format change | `software-architect` |
| D4 (Q2) | Lock order for every writer: process lock, then state lock. Busy (EAGAIN, EACCES) only: retry every 20 ms for at most 2 s, then StoreBusy. No record locks on this file system: the save goes on with the salt check alone and a change adds a note. The fixed temporary name is used only while the process lock is held; without record locks the temporary name gets a random suffix and is removed on failure. Any other error is named in the message | Waiting never holds the state lock, so readers go on; the three cases need three answers | Ruling |
| D5 (Q2) | A refused save never locks the store and never drops the entries in memory: it takes back that one edit (X6, for failed writes too), sends no event and says: "The Password Store file was changed by another copy of Muya on this Mac. Your last edit was not saved. Copy anything you still need, then lock the store and unlock it again." This holds for every guarded save: after the rename nothing counts as a failure, memory keeps the edit, and a failed folder sync is only a note. Missing file: written again from memory under the lock (a save, not init: D3). Unreadable or not a vault: refused, file left alone, store stays unlocked. A refused OAuth token save shows "sign in again" on that server (`native/crates/muya-core/src/gateway/downstream/oauth.rs:141`) | The entries in memory can be the last copy | Ruling |
| D6 (Q2) | Builds shipped before this feature cannot be stopped. The marker file is written only after the commit and holds, for the last five changes, a digest of the superseded salt and the time. One question is asked at every unlock and in `vault.status`: is the file's salt a superseded one? Yes: the unlock works and the page shows until the next change: "This store opened with an earlier master password. Another copy of Muya replaced the file; entries added since the change may be missing. Quit other copies and change the password again." No marker or no match: nothing is said. If writing the marker fails while `muyad` lives, the reply carries a note and the write is retried at the next save or status | A crash before or after the rename can never cause wrong advice; losing the marker costs only the warning | Ruling |
| D7 (Q3) | Touch ID is unavailable in current builds; the change never depends on it. After the commit, outside the locks, only when the preference is on, the new key (from the derivation, so a locked store works too) is written. Failure: preference off first, then delete; a delete error goes only into the note; the app shows "Master password changed. Touch ID unlock was turned off: …. Turn it on again in the Password Store." Stale-key rule for later builds: AC16 | After the commit nothing may fail the call; a crash before the update is covered by the stale-key rule | `software-architect`, order by ruling |
| D8 | Unknown outcome: `vault.status` adds `changing: bool`, in memory only, true from S1 until the call ends, cleared on every exit including a panic. While it is true the app waits and says "Still changing…". The app reads `saltDigest` before and after: a different digest means changed; an equal digest means not changed only when the call was refused or never sent. After a timeout or a connection closed after sending, with `changing` false and an equal digest, or with an unreadable status, the app shows: "Muya could not confirm the change. Lock the store, then try the new password; if it fails, use the old one." This call carries the failure kinds refused, closed after sending and not connected, and has its own time limit: the 2 s of D4 plus ten times the duration of a change measured on the test Mac, recorded in the progress file. The sheet cannot be closed while a change runs. A planned exit of `muyad` waits for the commit (`native/crates/muyad/src/lib.rs:1678`) | The salt is the fact; no change ids, no marker states | Ruling, joining both reviewers |
| D9 (Q4, Q5) | Crash points and dependents: tables below. Durability rests on the full sync of file and folder; the read-back catches sealing mistakes while the old file still exists. No old-key copy is kept | An old-key copy left behind would defeat rotation | `software-architect` |
| D10 (Q6) | A wrong current password gets the text "Wrong master password.", fields cleared, dialog stays. No counter, no lockout: each attempt costs a full derivation (`native/crates/muya-core/src/credstore.rs:30`), and unlock has no throttle either. Same as current: "The new password is the same as the current one." Blank: "Choose a new master password." Bad parameters: "The request was not understood." — fixed, because the parser can quote a value (`native/crates/muyad/src/rpc.rs:206`). The new password meets at least the rule of creation and gets no new restriction (`native/crates/muyad/src/rpc.rs:1119`, `native/app/Sources/SSH/SSHPage.swift:956`). Repeat field checked in the app. Wiping is best effort (AS3) | A lockout only lets a bystander lock the operator out; the file can be guessed offline anyway | `software-architect` |
| D11 (Q7) | Shown before confirming: "Backups you exported earlier and any other copy of the store file (Time Machine, another Mac, a synced folder) still open with the current password." · "If the current password may have leaked, also change the stored secrets themselves: an earlier copy still reveals them." · "A file made with “Export master password” will hold the old password." · "Quit classic Muya and any other running copy of Muya first. An older copy that saves afterwards brings the old password back, and one that does not know model-provider or gateway entries drops them." · "There is no way to recover a forgotten master password." | The app cannot reach copies elsewhere (`native/crates/muya-core/src/credstore.rs:727`, `:585`), so it says so | `software-architect` |
| D12 (Q8) | A locked vault allows the change and stays locked; an unlocked one stays unlocked. No event, no hooks. Agents and SSH sessions notice nothing: secrets are read from memory per use (`native/crates/muya-core/src/broker.rs:1260`, `native/crates/muyad/src/ssh_connect.rs:81`) and held provider keys are values (`native/crates/muya-core/src/background/providers.rs:323`) | The current password is the proof in both states; no secrets are exposed in memory just to rotate | `software-architect` |

Crash points (Q4). Salt, nonce and ciphertext are one file (`native/crates/muya-core/src/credstore.rs:167`): a complete file opens with exactly one password.

| Interrupted at | File under the vault's name | Opens with | Left behind |
|---|---|---|---|
| S1–S5 (also: disk full) | the old file | old | at most the temporary file, sealed under the new key, overwritten by the next write |
| S6, S7 before the folder sync is durable | the old or the new file, each complete | old or new; try both | no marker when the old file won, so no advice |
| S7 after the sync, S8 | the new file | new | possibly no marker for this change; possibly a stale Touch ID key (AC16) |

Dependents (Q5): inside the file and re-sealed as a whole — credentials, gateway secrets, provider entries, unknown fields (`native/crates/muya-core/src/credstore.rs:115`). Bound to the key — the Touch ID key (`:547`), classic's own key, which Muya 5 cannot update (`:516`), exported backups and the exported master file. Not bound — scrollback (`native/crates/muya-core/src/scrollback.rs:42`), bridge, schedules, CyberArk; the key never leaves the store module (`native/crates/muya-core/src/credstore.rs:176`).

### 6.1 Option trail

| Option | Verdict |
|---|---|
| O1 Wire the existing routine | Eliminated: X1–X4. |
| O2 Derive outside; commit under process lock and state lock from memory; salt check on every save; read-back; folder sync; format unchanged | Chosen. |
| O3 Key wrapping (the password only wraps a data key) | Eliminated: an old password plus an old copy yields the data key, which opens every later file, so rotation would have to re-seal anyway; needs an envelope version shipped builds cannot read — a one-way door. |
| O4 Lock the store, re-seal, unlock again | Eliminated: agents and model access lose the store mid-work (`native/crates/muyad/src/rpc_agents.rs:193`); still needs the guard. |
| O5 A new file name per version and a pointer | Eliminated: the old-key file stays on disk; shipped builds read the fixed name. |
| K1 Keychain after the commit, off with a reason on failure | Chosen. |
| K2 Keychain before the commit, cancel on failure | Eliminated: makes the change depend on Touch ID. |
| K3 Keychain item named after the salt | Eliminated for now: renames stored items with no working Touch ID to verify on. |
| Removed after review | A "change in progress" error (the salt check of S3 covers a second change); a scan for leftover files (one fixed temporary name); a test that keeps the old order alive (AC6 records the control once); a cancel test (the handler never polls the flag). |

Pre-mortem. Near term: an error after the rename with the old key in memory (§2.2, AC13); a vanished save (AC6, AC7); another copy restoring the old password (AC8, AC17); an unreadable new file (AC13); Touch ID failing unexplained (AC15, AC16); a test touching the operator's Keychain (AC22). Ten years: the derivation constants are raised and old files stop opening (§7); nobody remembers what "changed by another copy" means (§7 runbook); macOS changes Keychain rules again (the change never depends on it).

Evidence: verify the current password in an active session — https://cheatsheetseries.owasp.org/cheatsheets/Authentication_Cheat_Sheet.html and https://github.com/OWASP/ASVS/blob/master/5.0/en/0x15-V6-Authentication.md; length guidance — https://pages.nist.gov/800-63-4/sp800-63b.html [NEEDS-WEB-VERIFY: read through summaries]; temporary file, sync, rename, folder sync — https://github.com/dkoosis/atomicfile; the standard library's file sync being a full flush on Apple systems [NEEDS-WEB-VERIFY: the builder confirms it in the library source].

## 7. 10-Year Operation (short but not empty)

| Topic | This feature's answer |
|---|---|
| Dependency lifespan / EOL | No new dependency; record lock and full sync are system calls already used here. |
| Schema / data evolution | Format unchanged. From now on readers refuse an envelope version they do not know instead of guessing (`native/crates/muya-core/src/credstore.rs:255` checks only the marker today). Today's files stay readable: classic's original code and the current core both write version 1 (`native/crates/muya-core/src/credstore.rs:37`; checked in the commit the classic helper is built from). Keys are derived with the build's constants (`:197`); these must not change before separate work makes every reader use the header's parameters within bounds. |
| Key / cert rotation | This feature rotates the vault's key, not the stored secrets; the dialog says so. |
| Backward compatibility | Shipped builds keep opening the file (AC21) but lack the guard (D6). Passwords stay byte for byte, no normalisation. |
| Handover / runbook | "Changed by another copy": copy what is needed, lock, unlock, repeat the edit. "Opened with an earlier master password": quit other copies, change again. Power loss during a change: try both passwords. "Could not confirm": lock, try the new password, then the old. Forgotten password: no recovery. Touch ID off after a change: turn it on again. |

## 8. Assumption Register

| # | Assumption | Why it's the most defensible choice | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | Names: "Change master password…", fields "Current master password", "New master password", "Repeat new password", button "Change password", method `vault.change_password` | The store says "master password" everywhere (`native/app/Sources/SSH/SSHPage.swift:945`) | The operator prefers other words | R4 |
| AS2 | No minimum length; the dialog advises "A long passphrase is stronger." This departs from NIST's minimum length for a password used alone | Creation has none, and the request rules out a new restriction | The operator asks for a floor, on both screens | R3 |
| AS3 | Wiping is best effort: the request travels as plain text on both sides (`native/app/Sources/SSH/SSHService.swift:113`, `native/crates/muyad/src/lib.rs:1064`) | Same exposure as unlock today; closing it changes the transport | A memory-inspection requirement | R4 |
| AS4 | A folder sync that fails or is unsupported still counts as done, with a note | The rename happened; undoing it could overwrite a newer file | It fails on the default file system of the test Mac | R5 |
| AS5 | Five superseded salts are kept | Covers changes in a row while the file stays a few lines | A case with more changes between two saves of an old copy | R2 |

Risks: R1 Touch ID stays off after a change until turned on again. R2 A build without the guard rewrites the file: the old password returns and entries added in between are lost — named by D6, not prevented; not named if the marker was never written (crash inside S7) or is lost. R3 A weak new password is accepted. R4 Wording changes; password bytes may linger in freed memory. R5 After a power loss inside S7 the operator must try both passwords. R6 Two copies with the same password still overwrite each other's ordinary saves, as today; only the change itself detects it (AC7).

## 9. Open Questions

1. Should unlock and change read the derivation parameters from the header? — Owner: `software-architect` — Status: resolved: not here; it lets a file choose the cost and needs bounds and tests of its own (§7).
2. Does a full flush work on a folder handle where the vault lives? — Owner: `devops-engineer` — Status: converted to assumption (AS4).
