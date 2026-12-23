# Vault sync P4 — scheduled backup: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or
> superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Copy the notes vault one way into one or more folders (an external disk included) on a schedule,
keeping what each run replaces or deletes.

**Architecture:** A pure mirror engine in `muya-core` (scan the vault, compare with the target, copy, stash
replaced files under `versions/`). The existing sync actor in `muyad` owns the schedule and runs one backup
at a time, never during a sync round's write. Three new operator RPCs; a BACKUP section in the existing
Notes vault sync sheet.

**Tech stack:** Rust (`muya-core`, `muyad`, tokio; no new crate), Swift/AppKit (programmatic, existing kit).

**Spec:** `docs/prd-vault-sync.md` §6.6, §6.7, §6.8, AC13. Record: `docs/prd-vault-sync.progress.md`.

## Global constraints

- Target layout: `<folder>/<vault name>/current/` and `<folder>/<vault name>/versions/<timestamp>/`.
- Muya writes only inside a subfolder it created and marked. An existing non-empty `<folder>/<vault name>/`
  without the marker is refused. Marker: `<folder>/<vault name>/.muya-backup.json`
  `{ "format": 1, "vault": "<vault name>", "created_ms": n }`.
- Exclusions are those of §6.1, except `.obsidian/` **is** backed up.
- A target that is not mounted or not writable is skipped, never created on the boot disk by mistake:
  `<folder>` itself must already exist; only `<vault name>/` under it is created.
- Intervals: `Hourly`, `Daily`, `Weekly`. Retention: the existing `retention_days` (7 / 30 / 90 / null).
- Backup never writes into the vault and never deletes from it.
- All RPCs are operator-only; errors are plain strings. UI text is English; colours only through tokens.
- No real vault, real `~/.claude`, or the operator's running Muya in any test. Tests use temp dirs.
- No new dependency. Comments: two lines at most, only why.
- A daemon change that alters sync behaviour (not backup) stops the task and goes back to the operator.

## Decisions (mine unless marked; the operator can overrule)

| # | Decision | Why |
|---|---|---|
| P4-1 | Backup works with sync switched off | A single-Mac user wants a backup too; D12 says a disk is not a device |
| P4-2 | A missed run (Mac asleep, disk away) runs once when the target is next seen, not once per missed slot | One catch-up copy is what a person expects |
| P4-3 | "Seen again" is checked on the actor's existing tick, no disk-mount watcher | No new mechanism; a few minutes' delay is fine for a backup |
| P4-4 | Compare by size + mtime, hash only when they differ in a way that needs it (same rule as `scan`) | A full re-hash of the vault every hour is waste |
| P4-5 | Copy to a temp name in the same directory, fsync, rename | A pulled-out disk must not leave a half file under its real name |
| P4-6 | Folder is chosen in the app with `NSOpenPanel` and sent as an absolute path; the daemon validates it | The daemon cannot show a picker |
| P4-7 | At most 8 targets; a target inside the vault, or the vault inside a target, is refused | Stops a backup that copies itself |
| P4-8 | `retention_days` gets its control in this section and applies to sync versions and backup versions | One setting, as the PRD says |
| P4-9 | Symlinks in the vault are not followed and not copied (reported as skipped) | Same rule as sync (§6.8); a link must not pull outside files into the backup |

**Open question for the operator (blocks Task 4 only):** macOS asks for "Removable Volumes" access the first
time a process reads an external disk. The process that asks will be `muyad`. Task 1 finds out what the
prompt says and whether a launchd daemon gets one at all; if it cannot be granted, the copy must run in the
app instead, which changes Tasks 3-4.

## Review focus

1. The disk is unplugged mid-run → no half file under a real name, `current/` stays consistent with the last
   finished file, status says why, the next run finishes the job (Task 2 test `interrupted_run_resumes`).
2. The volume is not mounted and `/Volumes/<name>` does not exist → skipped, nothing created
   (Task 2 `missing_folder_is_skipped_and_nothing_is_created`).
3. A folder the operator already uses, with their own files → refused, nothing touched
   (Task 2 `unmarked_non_empty_folder_is_refused`).
4. A file renamed only in letter case on a case-insensitive target → one file, not a lost one
   (Task 2 `case_only_rename_keeps_one_file`).
5. The target is full → the run stops with the reason, already-copied files stay, nothing is deleted from
   `versions/` to make room (Task 2 `write_error_stops_the_run_and_reports_it`).

---

### Task 1: Research and the disk-access question

**Files:** Modify `docs/prd-vault-sync.progress.md` (a "P4 research" entry).

- [ ] **Step 1:** Web research with sources: TCC "Removable Volumes" for a launchd agent started by an app;
  `F_FULLFSYNC` vs `fsync` on exFAT/APFS external disks; rename atomicity on exFAT; mtime resolution on
  exFAT (2 s) and what that does to P4-4.
- [ ] **Step 2:** Live check under a throwaway `HOME` with the dev `muyad`: read and write a file on a disk
  image mounted under `/Volumes` (`hdiutil create` + `attach`, exFAT and APFS). Record whether anything
  prompts. A disk image is not a USB disk: say so in the record.
- [ ] **Step 3:** Write the findings and answer the open question, or return it to the operator.

### Task 2: Mirror engine (`muya-core`)

**Files:** Create `native/crates/muya-core/src/vault_sync/backup.rs`; modify `vault_sync/mod.rs`,
`vault_sync/path.rs` (an exclusion rule that keeps `.obsidian/`).

**Interfaces — produces:**

```rust
pub enum Interval { Hourly, Daily, Weekly }
pub struct BackupTarget { pub id: String, pub folder: PathBuf, pub interval: Interval, pub enabled: bool }
pub struct BackupReport { pub copied: u32, pub replaced: u32, pub deleted: u32, pub skipped: u32, pub bytes: u64 }
pub enum BackupError { Missing, NotWritable(String), Unmarked, Overlaps, Io { path: String, why: String } }
pub fn prepare(folder: &Path, vault: &Path) -> Result<PathBuf, BackupError>;   // returns <folder>/<vault name>, marker written
pub fn run(vault: &Path, target_root: &Path, versions: &Versions, limits: &Limits, now: DateTime<Utc>, stop: &AtomicBool) -> Result<BackupReport, BackupError>;
pub fn is_excluded_for_backup(p: &RelPath) -> bool;
pub fn due(interval: Interval, last_ok_ms: Option<i64>, now_ms: i64) -> bool;
```

**Consumes:** `scan`, `Limits`, `Versions::{new, stash, prune}`, `RelPath`, `resolve_in`.

- [ ] **Step 1: failing tests** in `backup.rs` (temp dirs only):
  `first_run_copies_everything_and_writes_the_marker`, `second_run_copies_nothing`,
  `changed_file_is_replaced_and_the_old_one_is_in_versions`, `deleted_file_moves_to_versions`,
  `obsidian_folder_is_backed_up_and_other_exclusions_hold`, `symlink_is_skipped_not_followed`,
  `missing_folder_is_skipped_and_nothing_is_created`, `unmarked_non_empty_folder_is_refused`,
  `marked_folder_of_another_vault_name_is_refused`, `target_inside_vault_and_vault_inside_target_are_refused`,
  `case_only_rename_keeps_one_file`, `interrupted_run_resumes` (set `stop` after n files; no `*.muya-tmp`
  left under a real name; a second run completes), `write_error_stops_the_run_and_reports_it` (read-only
  target dir), `prune_respects_retention`, `due_table` (hourly/daily/weekly, never run, clock moved back).
- [ ] **Step 2:** run `cargo test -p muya-core --lib vault_sync::backup`; expect compile failure, then red.
- [ ] **Step 3:** implement. Temp name `.<name>.muya-tmp` in the destination directory; leftover temp files
  from a dead run are removed at the start of the next one.
- [ ] **Step 4:** green; `cargo test -p muya-core --lib vault_sync` whole module still green.
- [ ] **Step 5:** independent review, fix, commit.

### Task 3: Schedule and RPCs (`muyad`)

**Files:** Modify `native/crates/muya-core/src/vault_sync/config.rs` (targets in `SyncConfig`, validation),
`native/crates/muyad/src/sync_host.rs`, `native/crates/muyad/src/rpc_notes_sync.rs`,
`native/crates/muyad/tests/notes_sync_rpc.rs`.

**Interfaces — produces (wire):**

- `notes_sync.backup_targets` → `[{ id, folder, interval: "Hourly"|"Daily"|"Weekly", enabled, state:
  "Idle"|"Running"|{"Skipped": why}|{"Error": why}, last_ok_ms?, last_report?: {copied, replaced, deleted,
  skipped, bytes, at_ms} }]`
- `notes_sync.set_backup_target { id?, folder?, interval?, enabled?, remove? }` → the target. No `id` =
  add (needs `folder`); `remove: true` forgets the target and deletes nothing on disk.
- `notes_sync.backup_now { id? }` → Ok; no `id` = every enabled target.
- `notes_sync.status` gains `backup: { running: bool, last_ok_ms? }`; `set_config` accepts `retention_days`
  as today.
- Event: the existing `notes-sync-changed`.

- [ ] **Step 1: failing tests:** `sync_host` unit tests `backup_runs_when_due_and_not_before`,
  `backup_runs_with_sync_off`, `missing_target_is_skipped_with_a_reason_and_retried`,
  `one_backup_at_a_time_and_not_during_a_round_write`, `removing_a_target_leaves_its_files`,
  `more_than_eight_targets_is_refused`, `status_read_after_set_backup_target_shows_it`; RPC tests: each
  method refuses a non-operator role (negative control: disable the role check, see it fail), bad `folder`
  (relative, `..`, inside the vault) is refused.
- [ ] **Step 2:** red.
- [ ] **Step 3:** implement: targets persisted in the sync config file; `Job::Backup { id }` on the actor's
  queue; due check on the tick and after wake; the engine runs on `spawn_blocking` with the `stop` flag set
  on shutdown and on `set_backup_target { enabled: false | remove }`; audit line per run (counts, no paths).
- [ ] **Step 4:** green: `cargo test -p muyad --lib sync_`, `--test notes_sync_rpc`, `--test vault_sync`.
- [ ] **Step 5:** independent review (security checklist: path validation, role check), fix, commit.

### Task 4: Panel section (Swift)

**Files:** Modify `native/app/Sources/NotesSync/NotesSyncLogic.swift`, `NotesSyncPanel.swift`,
`DebugNotesSync.swift`, `native/app/Sources/App/Mock.swift`, `native/app/Tests/NotesSyncTests.swift`.

```
BACKUP
  Keep old versions                          [ 30 days ▾ ]
  /Volumes/Backup/notes   daily   Last: today 09:00   [ On ]  [Remove]
    Skipped: the folder is not there
                                     [Add folder…] [Back up now]
```

- [ ] **Step 1: failing tests:** decoding `BackupTarget` (all states, unknown values survive),
  `NotesSyncText.backupLine` table (never run / ok / skipped / error / running), `retentionChoices`,
  service methods send exactly the documented params, writes go through `SyncWriteQueue`.
- [ ] **Step 2:** red. **Step 3:** implement; `NSOpenPanel` (directories only) for Add; Remove asks with
  `Dialogs.shared.confirm` and says the files on the disk stay. Debug commands: `notes-sync-backup add
  <path>|set <id> <key> <value>|remove <id>|now [<id>]`.
- [ ] **Step 4:** green (`bash app/build.sh test`), build with 0 warnings, mock run, dark and light
  screenshots with `screencapture -l` only, looked at.
- [ ] **Step 5:** independent review, fix, commit.

### Task 5: Live verification and record

**Files:** Modify `native/app/verify-vault-sync.sh`, `docs/prd-vault-sync.progress.md`,
`docs/prd-vault-sync.md` (§6.6/§6.7 as built; tick AC13).

| Row | Check |
|---|---|
| B1 | Add a target (a temp dir) through the panel → `current/` holds the vault's bytes, marker present |
| B2 | Change and delete a note, Back up now → new bytes in `current/`, old ones under `versions/` |
| B3 | Target folder removed → row says Skipped with the reason; nothing created; folder back → next run ok |
| B4 | A non-empty unmarked folder → refused, its files untouched |
| B5 | Sync off on this stack → Back up now still works |
| B6 | Interval: a target due in the past runs by itself within the tick; one not due does not |

- [ ] Negative controls: remove the marker check → B4 red; remove the `Missing` check → B3 red.
- [ ] Three runs in a row, numbers in the record; no leftover process or temp dir; no test app brought to
  the front.
- [ ] Independent review of the whole P4 diff; commit.

## Not in P4

Encryption of the backup. Restore UI (files are plain; the operator copies them back). Backup to a network
service or cloud. A disk-mount watcher. Per-target retention. Backing up anything but the notes vault.
