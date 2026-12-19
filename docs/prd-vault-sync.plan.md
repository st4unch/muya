# Notes Vault Sync Implementation Plan (P0 + P1)

> **For agentic workers:** implement task by task; steps use checkbox (`- [ ]`) syntax. One writer per file.
> Research before code, no code the task does not need, Rust for logic and Swift for UI only.

**Goal:** Prove `iroh` can carry vault sync inside `muyad` (P0), and build the transport-independent sync
engine in `muya-core` (P1).

**Architecture:** The engine is pure logic over a `SyncTransport` trait: each device scans its vault into a
manifest, compares local / remote / last-agreed *base*, and only ever changes its **own** folder (pull-only,
symmetric). P0 is a throwaway crate that answers the open questions about `iroh` before any product code
depends on it.

**Tech Stack:** Rust (tokio 1.x, `sha2`, `serde_json`, `notify` already in the workspace); new: `iroh` 1.7
(`default-features = false, features = ["tls-ring"]`), `diffy`, `unicode-normalization`.

**Spec:** `docs/prd-vault-sync.md` (record: `docs/prd-vault-sync.progress.md`)

**Later plans:** P2 (transport, group, active device), P3 (UI), P4 (backup), P5 (hardening) are written after
P0's result is recorded, because P0 decides D13 (identity) and the transport's shape.

## Global Constraints

- Build from `native/` with `export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH` and
  `eval "$(bash scripts/ghostty-env.sh)"`.
- Never kill or restart the operator's running Muya, `muyad` or `muya-ptyd`. Tests use a throwaway `HOME`.
- Never read or write the operator's real bridge identity, peer registry, vault config or vault.
- No absolute home-directory paths and no private information in anything committed.
- Code comments: at most 2 lines, only *why*.
- New dependencies need a licence and advisory check before they enter `muya-core`.
- Sync state lives in `~/.claude/muya-vault-sync/`, never inside the vault.
- Never synced: `.obsidian/`, `.smart-env/`, `.trash/`, `.git/`, any other dot-folder, `.DS_Store`, symlinks,
  files over 200 MB.
- Path keys: relative, `/`-separated, Unicode NFC.
- No push, no commit to `main`; work on branch `feat/vault-sync`. Commits only when the operator asks.

## Review Focus

1. A file changes on disk between scan and apply (Obsidian saves mid-sync) → the local change must survive;
   the path is re-planned, nothing is overwritten. (Task 6)
2. Two names differing only by case or NFC/NFD (`Note.md` / `note.md`, `é` composed / decomposed) → reported,
   neither overwrites the other. (Tasks 2, 4)
3. A vault root or a parent folder that is itself a symlink, or becomes one during a sync → refused, nothing
   written outside the vault. (Tasks 2, 6)
4. Interrupted apply (process killed after the temp file is written) → no half-written note; the stray temp
   file is ignored by the next scan and cleaned up. (Tasks 3, 6)
5. Empty or missing vault folder on one side (disk not mounted, path moved) → sync refuses to run; it must
   never be read as "everything was deleted". (Task 7)

---

## P0 — Spike (throwaway)

### Task 1: `iroh` feasibility spike

**Files:**
- Create: `native/spikes/vault-sync-iroh/Cargo.toml` (own `[workspace]` table, so the product `Cargo.lock`
  is untouched), `native/spikes/vault-sync-iroh/src/main.rs`, `native/spikes/vault-sync-iroh/README.md`
- Modify: `docs/prd-vault-sync.progress.md` (results table)

**Produces:** a go / no-go and these recorded facts, each with the command that produced it:

| Question | Pass condition |
|---|---|
| Q1 Builds next to `muya-core` | One binary links `muya-core` (path dependency) and `iroh`; `cargo build` succeeds |
| Q2 Crypto provider | In one process: a `rustls` config built with `rustls::crypto::ring::default_provider()` the way `bridge_remote.rs` does, **and** an iroh endpoint, both work in either start order |
| Q3 Identity (D13) | An Ed25519 key generated the way `BridgeIdentity` generates it (fresh, in memory or under a temp dir): the 32-byte seed from its PKCS#8 DER fed to iroh's `SecretKey::from_bytes` yields a public key byte-equal to the key in that identity's certificate SPKI |
| Q4 Allow-list (D4) | Two endpoints in one process, relay disabled, no public discovery, loopback addresses: a listed peer connects and echoes 1 MiB over a bi-directional stream; an unlisted peer is rejected in `EndpointHooks::after_handshake` before the protocol handler runs |
| Q5 No third parties | In that configuration no DNS query or connection leaves loopback (show how it was observed) |
| Q6 Weight | Transitive crate count added by `iroh`, clean build time, release binary size with and without `iroh` |
| Q7 Licences and advisories | Every added crate's licence is acceptable under `native/scripts/licence-check.sh`'s rules; no open RustSec advisory |

- [ ] Step 1: Read `bridge_remote.rs` identity code (`BridgeIdentity`, lines ~78-127) and the current `iroh`
  1.7 docs on docs.rs for `Endpoint::builder`, presets, `RelayMode`, `EndpointHooks`, `SecretKey`.
- [ ] Step 2: Write the crate; one subcommand per question (`q2` … `q4`), each printing `PASS` / `FAIL` and
  exiting non-zero on failure.
- [ ] Step 3: Run each; for Q4 also run the negative control (remove the hook → the unlisted peer gets in).
- [ ] Step 4: Measure Q6, check Q7.
- [ ] Step 5: Write the results table and the go / no-go into the progress file. If D13 fails, record the
  fallback (separate key in a `serde(default)` pairing field) as the decision.

Not in scope for the spike: hole punching, relays, mDNS, sleep/wake — those need two machines and belong to P2.

---

## P1 — Engine (`native/crates/muya-core/src/vault_sync/`)

Decisions the spec leaves open, fixed here:

- **Pull-only, symmetric.** A sync round changes only the local folder. A deletes a file → B sees "remote
  deleted, local same as base" and deletes its own copy. No "push" or "delete remote" operation exists.
- **One resolver per conflict.** Of two devices, the one with the smaller device id resolves a both-changed
  path (merge or conflict copy). Its new manifest entry lists the remote hash it absorbed in `supersedes`.
  The other device, seeing its own local hash in the remote entry's `supersedes`, treats it as a plain remote
  change. Without this both sides would create conflict copies.
- **Base** is updated per path only when local and remote hashes are equal at the end of a round.

### Task 2: Path rules — `path.rs`

**Produces:**
- `pub struct RelPath(String)` (`Ord`, `Clone`, serde as string), `RelPath::parse(&str) -> Result<RelPath, PathError>`
- `RelPath::fold_key(&self) -> String` (NFC + lowercase, for collision detection)
- `pub fn is_excluded(p: &RelPath) -> bool`
- `pub fn resolve_in(root: &Path, p: &RelPath) -> Result<PathBuf, PathError>` — fails if any existing parent
  is a symlink or the result leaves `root`

Tests (`#[cfg(test)]` in the file):
- [ ] `parse_rejects`: `""`, `"/a"`, `"a/../b"`, `".."`, `"a//b"`, `"a\\b"`, `"a\0b"`, `"./a"` → `Err`
- [ ] `parse_normalizes_nfc`: decomposed `"e\u{301}.md"` parses equal to composed `"\u{e9}.md"`
- [ ] `fold_key_case`: `Note.md` and `note.md` have equal `fold_key`, unequal `RelPath`
- [ ] `excluded`: `.obsidian/app.json`, `.smart-env/x.ajson`, `.trash/a.md`, `.git/HEAD`, `a/.DS_Store`,
  `.hidden/x.md` → true; `notes/a.md`, `assets/img.png`, `a.b/c.md` → false
- [ ] `resolve_refuses_symlinked_parent`: temp dir with `link -> /tmp/elsewhere`; `link/a.md` → `Err`
- [ ] Negative control recorded: with the symlink check disabled the last test fails.

### Task 3: Manifest and scan — `manifest.rs`, `scan.rs`

**Consumes:** Task 2.
**Produces:**
- `pub struct Entry { pub hash: String /* sha256 hex */, pub size: u64, pub mtime_ms: i64, #[serde(default)] pub supersedes: Vec<String> }`
- `pub struct Manifest { pub entries: BTreeMap<RelPath, Entry>, #[serde(default)] pub unsynced: BTreeSet<RelPath> }`
  (`unsynced` = present but not syncable: too large, symlink, case collision; a peer never reads them as deleted), `Manifest::load(&Path) -> io::Result<Manifest>`
  (missing file → empty), `Manifest::save(&self, &Path) -> io::Result<()>` (tmp + rename)
- `pub struct Limits { pub max_file_bytes: u64 /* 200 MiB */, pub max_files: usize /* 200_000 */, pub max_deletes: usize /* 50 */ }`
- `Entry` deserialization validates: `hash` = 64 lowercase hex, `supersedes` <= 8 items of the same form.
- `pub struct ScanResult { pub manifest: Manifest, pub skipped: Vec<(String, SkipReason)> }`
- `pub enum SkipReason { TooLarge, Symlink, BadName, CaseCollision }`
- `pub fn scan(root: &Path, prev: &Manifest, limits: &Limits) -> Result<ScanResult, ScanError>`;
  `ScanError::{RootMissing, RootNotVault, TooManyFiles, Io}`. `RootNotVault` = no `.obsidian/` in `root`.
- Temp files written by apply are named `.muya-sync-<random>.tmp`; scan ignores and deletes any older than 1 hour.

Tests:
- [ ] `scan_hashes_and_excludes`: fixture vault → only non-excluded regular files appear, hashes correct
- [ ] `scan_reuses_hash_when_size_and_mtime_match` (file content swapped with same size and restored mtime
  keeps the old hash — proves reuse) and `rehashes_when_mtime_changes`
- [ ] `scan_skips_symlink_and_oversize` with reasons
- [ ] `scan_reports_case_collision`: both names skipped with `CaseCollision`, neither in the manifest
  (skip on case-insensitive volumes where the fixture cannot be created — detect, do not assume)
- [ ] `scan_root_missing_or_not_vault` → the two errors
- [ ] `save_is_atomic_and_roundtrips`

### Task 4: Plan — `plan.rs`

**Consumes:** Tasks 2–3.
**Produces:**
- `pub enum Action { TakeRemote(RelPath), DeleteLocal(RelPath), Resolve(RelPath), KeepLocal(RelPath), AdoptBase(RelPath), CollisionSkip(RelPath) }`
- `pub fn plan(local: &Manifest, remote: &Manifest, base: &Manifest, is_resolver: bool) -> Vec<Action>`

| Local vs base | Remote vs base | Action |
|---|---|---|
| same | changed or new | `TakeRemote` |
| changed or new | same or absent | `KeepLocal` |
| same | deleted | `DeleteLocal` |
| deleted | same | `KeepLocal` |
| both present, equal hash | — | `AdoptBase` |
| changed | changed, different; local hash ∈ remote `supersedes` | `TakeRemote` |
| changed | changed, different; otherwise | `Resolve` if `is_resolver`, else `KeepLocal` |
| deleted | changed | `TakeRemote` (edit beats delete) |
| changed | deleted | `KeepLocal` |
| deleted | deleted | `AdoptBase` (drops the path from base) |
| remote path collides by `fold_key` with a different local path | | `CollisionSkip` |

Tests: one test per row, named `row_<n>_<short>`; plus `empty_base_two_full_vaults_never_deletes`
(AC14: no `DeleteLocal` in the output for any input with an empty base).

### Task 5: Merge and conflict names — `merge.rs`

**Produces:**
- `pub enum MergeOutcome { Clean(String), Conflict }`
- `pub fn merge_md(base: &str, local: &str, remote: &str) -> MergeOutcome` (`diffy::merge`; any conflict
  region → `Conflict`, the marker text is discarded)
- `pub fn conflict_name(path: &RelPath, device: &str, at: chrono::DateTime<Utc>) -> RelPath` →
  `dir/<stem> (conflict <device> <YYYYMMDD-HHMM>).<ext>`; device sanitised to `[A-Za-z0-9 _-]`, max 32 chars

Tests:
- [ ] `non_overlapping_edits_merge_clean` (result contains both edits, no `<<<<<<<`)
- [ ] `overlapping_edits_conflict`
- [ ] `identical_edits_clean`
- [ ] `conflict_name_keeps_extension_and_dir`; `conflict_name_sanitises_device` (`"a/../b"` → no `/` or `..`)
- [ ] `conflict_name_no_extension`

Adds `diffy` to `muya-core/Cargo.toml` after the licence and advisory check.

### Task 6: Version history and apply — `versions.rs`, `apply.rs`

**Consumes:** Tasks 2–3.
**Produces:**
- `pub struct Versions { dir: PathBuf, retention_days: Option<u32> }`, `Versions::stash(&self, root: &Path, p: &RelPath, now: DateTime<Utc>) -> io::Result<()>`
  (copies the current file, opened with `O_NOFOLLOW`, to `<dir>/<YYYYMMDD-HHMMSS>/<path>` and returns `Stashed { path, hash }` of the copy; the caller then replaces or removes the original),
  `Versions::prune(&self, now) -> io::Result<usize>`
- `pub enum ApplyError { LocalChanged, Path(PathError), Io(io::Error) }`
- `pub fn write_file(root: &Path, p: &RelPath, bytes: &[u8], expect: Option<&Entry>, v: &Versions, now: DateTime<Utc>) -> Result<Entry, ApplyError>`
  — `expect` is the local entry the plan was made against (`None` = the file must not exist). Order: write temp
  in the target folder → snapshot size+mtime, re-hash current local → mismatch ⇒ remove temp, `LocalChanged` → stash current
  (stash hash must equal `expect.hash`) → re-compare size+mtime → rename; any mismatch removes temp and stash copy, `LocalChanged`.
- `pub fn delete_file(root, p, expect: &Entry, v, now) -> Result<(), ApplyError>` (same check, then stash)

Tests:
- [ ] `write_new_creates_parents`
- [ ] `write_over_existing_stashes_old_version` (old bytes readable under `versions/`)
- [ ] `write_refuses_when_local_changed` (file edited after planning → `LocalChanged`, file untouched, no temp left)
- [ ] `write_refuses_when_file_appeared` (`expect = None` but a file exists)
- [ ] `delete_stashes`; `delete_refuses_when_local_changed`
- [ ] `write_refuses_symlinked_parent` (nothing written at the link target) + negative control recorded
- [ ] `prune_removes_only_older_than_retention`; `prune_none_keeps_all`

### Task 7: Sync round — `transport.rs`, `engine.rs`, `mod.rs`

**Consumes:** Tasks 2–6.
**Produces:**
- `pub trait SyncTransport { async fn remote_manifest(&mut self) -> Result<Manifest, TransportError>; async fn fetch(&mut self, p: &RelPath, hash: &str) -> Result<Vec<u8>, TransportError>; }`
- `pub struct SyncState { pub dir: PathBuf }` → files `manifest.json`, `base-<peer>.json`, `base-<peer>/` (copies
  of `.md` at base), `versions/`
- `pub struct Report { pub taken: usize, pub deleted: usize, pub merged: usize, pub conflicts: Vec<RelPath>, pub skipped: Vec<(String, SkipReason)>, pub retried: usize, pub failed: Vec<(RelPath, String)> }`
- `pub async fn sync_round(root: &Path, state: &SyncState, peer: &str, peer_label: &str, is_resolver: bool, t: &mut impl SyncTransport, limits: &Limits, allow_mass_delete: bool, now: DateTime<Utc>) -> Result<Report, SyncError>`
  (`peer_label` replaces the old `device`: the name of the peer the conflict copy's bytes came from)
- `fetch` results are hash-verified before apply; a mismatch is `SyncError::BadContent` and nothing is written.
- A failure on one path (apply I/O, bad content or size, fetch error) goes to `Report.failed` and the round continues; only scan, manifest and state-file errors abort.
- Mass delete: more than `max_deletes` `DeleteLocal`, or at least 5 and more than half of the base, or every file of a peer that now lists none, returns `SyncError::MassDelete { count, base }` before anything is applied, unless `allow_mass_delete`.
- `fetch` bytes must equal the entry's `size` and stay within `max_file_bytes`. Plan: a path in either side's `unsynced` is always `KeepLocal`.
- `LocalChanged` from apply → that path is skipped this round and counted in `retried`.
- `SyncError::Scan(RootMissing | RootNotVault)` aborts before anything else: a missing vault is never a deletion.
- `Resolve` for `.md`: fetch remote, `merge_md` with the base copy; `Clean` → write merged, entry `supersedes = [remote hash]`;
  `Conflict` or no base copy → keep local, write remote bytes at `conflict_name(..)`, entry `supersedes = [remote hash]`.
  `Resolve` for other files: the conflict-copy branch.
- `pub mod` re-exports in `mod.rs`; `pub mod vault_sync;` in `muya-core/src/lib.rs`.

Tests use `MemTransport` (serves a second temp vault's manifest and bytes) and run rounds on both sides until
quiet:
- [ ] `create_edit_delete_propagate` (AC2 logic)
- [ ] `rename_propagates_as_delete_plus_create_and_old_is_stashed`
- [ ] `offline_non_overlapping_md_edits_merge` (AC4): both vaults end byte-equal, no conflict copy
- [ ] `overlapping_md_edits_keep_both` (AC5): both vaults end equal, exactly one conflict copy, no `<<<<<<<`
- [ ] `binary_conflict_keeps_both`
- [ ] `delete_vs_edit_keeps_file_on_both` (AC6)
- [ ] `every_replaced_or_deleted_file_is_in_versions` (AC7)
- [ ] `excluded_and_symlinks_never_fetched` (AC10): `MemTransport` records every `fetch`
- [ ] `first_sync_of_two_full_vaults_deletes_nothing` (AC14)
- [ ] `hostile_manifest_paths_rejected` (AC9): remote manifest JSON with `../x`, `/etc/x`, `a/../../x` →
  round fails or skips, no file outside the vault + negative control recorded
- [ ] `bad_content_hash_writes_nothing`
- [ ] `local_edit_during_round_survives` (Review Focus 1): `MemTransport::fetch` edits the local file before returning
- [ ] `missing_vault_root_aborts_and_peer_keeps_files` (Review Focus 5)
- [ ] `converges`: after quiet, a further round on each side reports all zeros

**Done for P1:** `cargo test -p muya-core vault_sync` green; `cargo test --workspace --no-fail-fast` shows no
new failure against a run taken before Task 2; results with numbers in the progress file.
