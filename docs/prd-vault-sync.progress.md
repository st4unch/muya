# Progress: notes vault sync

Spec: `docs/prd-vault-sync.md`

## Status

| Date | Entry |
|---|---|
| 2026-12-19 | Design drafted from a code survey and web research. Awaiting operator approval. No code written. |

## Decisions by the operator (2026-12-19)

- Transport: `iroh` now; own relay with a mailbox later, once a server exists.
- Scope: notes and attachments.
- One active device at a time, with a device group.
- Scheduled backup to external disks or folders.

## Phases

- [x] P0 Spike (2026-12-19, see P0 results)
- [x] P1 Engine (2026-12-19, see P1 results)
- [ ] P2 Transport and group
- [ ] P3 UI
- [ ] P4 Backup
- [ ] P5 Hardening

## P0 results (2026-12-19)

Crate: `native/spikes/vault-sync-iroh/` (iroh 1.7.0, `default-features = false, features = ["tls-ring"]`; lock seeded
from `native/Cargo.lock`). Run from that directory with `B=target/release/vault-sync-iroh-spike`.

| Q | Result | Evidence command | Number / note |
|---|---|---|---|
| Q1 builds next to muya-core | PASS | `cargo build` / `$B q1` | muya-core as path dependency + iroh link; no libghostty or zig needed (`ghostty-env.sh` itself failed: no pkg-config, irrelevant here) |
| Q2 crypto provider | PASS | `$B q2 rustls-first`; `$B q2 iroh-first` | ring `ServerConfig`/`ClientConfig` (TLS 1.3, bridge_remote.rs shape) completes an in-memory handshake, and iroh does a 1 MiB echo, in both orders. iroh does not install a process-default provider (`get_default()` is none) |
| Q3 identity (D13) | PASS | `$B q3` | seed at PKCS#8 offset 16 (`04 22 04 20`, key_der is 83 bytes); `SecretKey::from_bytes(seed).public()` == the 32 key bytes in the cert SPKI; SHA-256 of that SPKI == `BridgeIdentity.spki_hash` |
| Q4 allow-list (D4) | PASS | `$B q4` | listed peer: 1 MiB echo ok, handler ran once. Unlisted: echo fails (`read error: connection lost`), handler hits stayed 1. **Negative control** (same unlisted key, no hook): got in, handler ran = true |
| Q5 no third parties | PASS | `$B q5`; also `sandbox-exec` with `(deny network*)` + loopback allow wrapping `q4` | `lsof -nP -a -p PID -i` during the echo: 2 sockets, both `127.0.0.1`. Relay disabled, `presets::Minimal` (no address lookup), `portmapper` feature off. Limit: lsof does not show mDNSResponder DNS lookups; the sandboxed `q4` run still passed, but the control against an external IP timed out instead of failing fast, so the sandbox run is weak corroboration only |
| Q6 weight | measured | see below | +97 transitive crates; +23 s clean release build; +11.7 MB release binary |
| Q7 licences / advisories | PASS | see below | 97/97 added crates acceptable; 0 advisories on added crates |

Q6 detail (same `Cargo.toml` with and without the `iroh` line; baseline = muya-core + tokio + rustls + the same identity/rustls code):

| | with iroh | without | delta |
|---|---|---|---|
| unique crates in `cargo tree -e normal` | 378 | 281 | +97 (98 lines minus the spike itself; `cargo tree -p iroh` = 241 total, most already in the product) |
| clean `cargo build --release` wall time | 97.8 s | 74.4 s | +23.4 s (user CPU 623 s vs 463 s) |
| release binary | 15,078,336 B | 3,355,216 B | +11.7 MB (`strip = "debuginfo"`) |

Commands: `cargo tree -e normal --prefix none | sed 's/ (.*//' | sort -u | wc -l` (both manifests, diffed with `comm`);
`cargo clean && time cargo build --release`; `ls -l target/release/...`. The baseline was a temp copy outside the repo.

Q7 detail:
- Licences: `native/scripts/licences.py` logic (`verdict()` and its `OK` list) applied to this crate's `cargo metadata`
  (the script hard-codes `native/Cargo.toml`, so a patched copy in a temp dir was run). Added crates: MIT OR Apache-2.0
  (46), MIT (19), Apache-2.0 OR MIT (18), BSD-3-Clause (3), the rest Zlib/CC0/MIT-0 alternatives. No copyleft, none unknown.
- The product check already fails today, independent of iroh: `bash native/scripts/licence-check.sh` reports
  `borrow-or-share 0.2.4: MIT-0` and the two OFL-1.1 fonts as UNKNOWN (3 unknown). `MIT-0` and `OFL-1.1` are not in
  `OK`. Needs an operator decision (add them to `OK`) before the gate can guard iroh.
- Advisories: `cargo audit` is not installed (and was not installed, per instructions); OSV batch query with crate
  name + version only, 523 registry crates in the spike graph. 3 hits, none added by iroh (all already in the product graph):
  `chrono 0.4.45` RUSTSEC-2026-0543, `curve25519-dalek 4.1.3` RUSTSEC-2026-0620, `fxhash 0.2.1` RUSTSEC-2025-0057.
  iroh brings `curve25519-dalek 5.1.0` (not flagged).

Facts that change the design:
- `EndpointHooks::after_handshake` docs: NAT traversal starts before the hook runs, so a rejected peer may already have
  received our direct addresses. Reject keeps the *connection* from the app, not the addresses. Add this to section 6.8
  ("Unknown peer" row) and to the Local network switch text.
- The product graph already contains `aws-lc-rs` (via rustls default features) next to `ring`. A `rustls::ClientConfig::builder()`
  call without an explicit provider would panic. bridge_remote.rs always passes the ring provider; iroh's `presets::Minimal`
  does too. P2 code must keep doing so.
- A rejected peer sees a generic `connection lost` on its stream, not the 403 code, so the UI cannot tell "not in group" from a network error.
- Not tested (needs two machines, P2): hole punching, relay, mDNS, sleep/wake. Not tested: the real `muyad` process.

### Go / no-go

**GO** for iroh as the transport (D3, D4) and for D13 (the bridge identity is the iroh identity; no fallback needed).
Conditions: (1) accept the +11.7 MB / +97 crates cost; (2) fix the existing licence-check failures (MIT-0, OFL-1.1)
so the gate is green before iroh enters `muya-core`; (3) triage the three existing advisories separately (not iroh's);
(4) section 6.8 wording as above.

## P1 results (2026-12-19)

Code: `native/crates/muya-core/src/vault_sync/` (path, manifest, scan, plan, merge, versions, apply, transport, engine, mod).
Run from `native/` with `export PATH=/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/zig@0.15/bin:$PATH`.

| Check | Command | Result |
|---|---|---|
| Baseline before Task 2 | `cargo test -p muya-core --no-fail-fast` | lib 701 passed / 18 ignored; every test binary green except `slow_codex` (see below) |
| P1 tests | `cargo test -p muya-core vault_sync` | 61 passed, 0 failed |
| Final | `cargo test -p muya-core --no-fail-fast` | lib 762 passed (701 + 61) / 18 ignored; same single failure as baseline |
| Lints | `cargo clippy -p muya-core --all-targets` | 0 warnings in `vault_sync` (other modules have existing warnings) |
| Workspace | `cargo test --workspace --no-fail-fast` | does not build here: `muyad` build.rs: libghostty-vt not found via pkg-config. Not installed, per instructions |

- `slow_codex::a_codex_app_server_that_never_answers_costs_the_listing_at_most_the_first_wait` fails (timing: ~2 s listing vs its limit). It fails identically on a clean `git archive HEAD` copy built in a temp dir, so it is not caused by P1.
- `scan_reports_case_collision` is SKIPPED on this machine (case-insensitive APFS: the fixture `note.md` cannot be created next to `Note.md`; the test detects this and prints `SKIPPED`). The collision logic is covered by the pure test `collision_logic_by_fold_key` (also NFC/NFD) and `plan::row_11_fold_key_collision_is_skipped`.

### Negative controls (check disabled -> test red -> restored)

| Check disabled | Test(s) that went red |
|---|---|
| symlink check in `resolve_in` (the `is_symlink()` arm) | `path::resolve_refuses_symlinked_parent`, `apply::write_refuses_symlinked_parent` |
| `RelPath::parse` rules only | `path::parse_rejects` (red). `engine::hostile_manifest_paths_rejected` stays green: the excluded-path filter and `resolve_in` still stop it |
| parse + `Component::Normal` check in `resolve_in` | `parse_rejects` red; `hostile_manifest_paths_rejected` still green (excluded filter backstops: `..` and the dot-folder temp dir are dropped) |
| parse + excluded-path filter in `sync_round` | `hostile_manifest_paths_rejected` red at "nothing is fetched" (writes were still blocked by `resolve_in`) |
| parse + excluded filter + `Component::Normal` | `hostile_manifest_paths_rejected` red at "hostile paths must not be taken" |

So the hostile-path defence has three layers (parse, excluded filter, `resolve_in`); the engine test only goes red when the first two are off. All files restored; `diff` against the saved copies was empty and the suite is green again.

### Deviations from the plan

- Plan table gained a rule: both changed and the local entry's `supersedes` already holds the remote hash -> `KeepLocal` (`row_7b`). Without it the resolver made a new conflict copy every round until the peer caught up.
- `AdoptBase` is emitted only when base differs from the agreed hash (no no-op actions).
- `Versions::stash` copies instead of moving; `write_file` then renames over the target and `delete_file` removes it. A crash between the two steps therefore never leaves the vault without the file (a missing file would propagate as a delete to the peer). Same observable result under `versions/`. Two stashes in the same second go to `<stamp>` and `<stamp>-1` (no silent overwrite).
- `SyncTransport` methods are declared `fn ... -> impl Future<...> + Send` (same call shape as `async fn`, keeps the rustc `async_fn_in_trait` lint quiet and lets a host spawn a round). Implementors still write `async fn`.
- `TransportError` is `TransportError(pub String)`; `PathError` is `Invalid | Symlink | Outside`.
- Extra engine rules from Review Focus: the remote manifest is untrusted, so excluded paths are dropped, entries over `max_file_bytes` are skipped as `TooLarge`, more than `max_files` entries fails with `TooManyFiles`; `peer` must be `[A-Za-z0-9_-]+` (`BadPeer`); `RelPath` deserialization validates; a symlinked vault root is refused (`resolve_in`, and `scan` reports `RootNotVault`).
- (Superseded by P1 review fixes: `EmptyVault` became `MassDelete`.) `SyncError::EmptyVault`: the peer's manifest is empty while a base exists -> the round aborts. Review Focus 5 names "empty", and an emptied peer would otherwise delete everything here. Limit: a peer that legitimately deletes all of its files is refused until the operator intervenes (P2 needs a confirm flow).
- `local_manifest(root, state, limits)` is public: the host serves it to a peer and `sync_round` starts from it, so `supersedes` survives rescans (`scan` keeps `supersedes` while the hash is unchanged).
- `sync_round` saves `manifest.json` and `base-<peer>.json` even when a later action fails, so an absorbed conflict is not redone.
- (Superseded by P1 review fixes: the copy is now named after the peer via `peer_label`.)
- Dot-files are synced (only dot-folders and `.DS_Store` are excluded), as written in PRD 6.1. The hostile-manifest test uses absolute and `..` paths inside its temp dir instead of `/etc/x`, so a disabled check can never write outside it.
- Extra tests beyond the plan: `resolve_refuses_symlinked_root`, `collision_logic_by_fold_key`, `scan_fails_over_file_limit`, `interrupted_apply_temp_is_ignored_and_stale_one_cleaned`, `row_7b`, `two_stashes_in_one_second_do_not_overwrite_each_other`, `bad_peer_id_is_refused`, `emptied_peer_vault_aborts_and_deletes_nothing`.
- `first_sync_of_two_full_vaults_deletes_nothing`: the side that takes the peer's `shared.md` does stash its own copy under `versions/` (a replacement, not a deletion); both versions stay on both vaults.

### Dependencies added to `muya-core`

| Crate | Version | Licence | Advisory |
|---|---|---|---|
| `diffy` | 0.5.2 (crates.io latest, `merge(ancestor, ours, theirs) -> Result<String, String>` checked on docs.rs) | MIT OR Apache-2.0 | OSV: none (query by name + version only) |
| `unicode-normalization` | 0.1.26 (already in `Cargo.lock`) | (MIT OR Apache-2.0) AND Unicode-3.0 | OSV: none |

`native/Cargo.lock` gained only the `diffy` package (its `hashbrown` dependency was already locked). `native/scripts/licence-check.sh` was not run (it already fails on MIT-0 / OFL-1.1, see P0); `Unicode-3.0` may need adding to its `OK` list.

### Not verified

- Only `muya-core` was built; the workspace (`muyad`, Swift) was not, so nothing that depends on `vault_sync` was compiled.
- No real Obsidian, no real vault, no network: all tests use temp dirs and an in-memory transport. Cross-volume stash (copy across volumes) is untested. Crash mid-apply is simulated only by a stray temp file, not by killing a process.
- `diffy` merge quality beyond the fixtures (only distant-line and same-line fixtures were run).

## P1 review fixes (2026-12-19)

Eight review findings plus the naming decision, fixed test-first. Tests: `cargo test -p muya-core vault_sync` now 76 passed (was 61);
`cargo test -p muya-core --no-fail-fast`: lib 777 passed / 18 ignored, only `slow_codex` fails (as at baseline); clippy 0 warnings in `vault_sync`.
"Red first" = the test was run against unchanged behaviour and failed before the fix.

| # | Finding | Test(s) | Red first | Fix |
|---|---|---|---|---|
| 1 | A skipped file vanished from the manifest, so the peer deleted it | `remote_oversize_file_is_not_deleted_locally`, `remote_symlinked_file_is_not_deleted_locally`, `plan::unsynced_remote_never_deletes`, `scan_skips_symlink_and_oversize` (unsynced set) | yes, all | `Manifest.unsynced`; scan records TooLarge / Symlink / CaseCollision paths; engine also marks remote oversize entries; plan gives `KeepLocal` for any unsynced path |
| 2 | Only a fully empty peer manifest was caught | `mass_delete_is_refused`, `emptied_peer_vault_aborts_and_deletes_nothing` (now `MassDelete`), `mass_delete_allowed_when_confirmed`, `small_delete_passes` | refused + emptied tests red; the allow and small tests passed before (no guard existed) | `Limits.max_deletes`, `allow_mass_delete`, `SyncError::MassDelete`; `EmptyVault` removed. The "peer lists nothing" case only refuses when something would be deleted |
| 3 | One bad path aborted the round | `one_bad_path_does_not_block_others`, `bad_content_hash_writes_nothing` (updated) | yes | per-action errors go to `Report.failed`, base untouched; only scan/manifest/state errors abort |
| 4 | Fetch size unbounded, entries unvalidated | `oversized_fetch_rejected`, `entry_rejects_bad_hash_and_long_supersedes` | yes | size and `max_file_bytes` checked before the hash; `Entry` validates on deserialize; transport doc contract |
| 5 | Edit lost between stash and rename | `write_refuses_when_changed_before_rename` (apply split into `stage` / `commit`), `stash_returns_hash_of_copied_bytes` | rename test red after the split; the hash test passed because the signature stub came first | stash hash must equal `expect.hash`; size+mtime re-checked before rename and remove (also in `delete_file`) |
| 6 | No `O_NOFOLLOW` | `hash_refuses_symlink_target`, `stash_refuses_symlink_and_copies_nothing` | hash test red; the stash test was already green (`resolve_in` refuses a symlink first) | reads, stash copy (open handle + `io::copy`) and temp creation use `O_NOFOLLOW` |
| 7 | `.muya-sync-*.tmp` could arrive from a peer | `excluded` (extended), `remote_temp_name_is_ignored` | yes | `is_excluded` covers the temp name; scan uses the same predicate |
| 8 | `supersedes` lost on a crash mid-round | `resolve_persists_supersedes_immediately` (a spawned round panics on the next fetch) | yes | `manifest.json` saved after every `Resolve` action |
| 9 | `hostile_manifest_paths_rejected` accepted `Err` or skip | same test, now asserts `Err(SyncError::Transport(_))`, no fetch, nothing outside the vault | it already passed (behaviour was right); with parse checks disabled it now goes red | assertion tightened |
| - | Conflict copy named after the peer | `overlapping_md_edits_keep_both` checks `(conflict bbb ` | green only after the signature change (the stub carried the label) | `sync_round(root, state, peer, peer_label, is_resolver, t, limits, allow_mass_delete, now)`; `device` was replaced, not kept, because nothing else used it |

Negative controls (disabled, red, restored, files diffed identical):

| Check disabled | Red |
|---|---|
| `O_NOFOLLOW` in `open_nofollow` | `manifest::hash_refuses_symlink_target` (the stash test stays green: `resolve_in` is the first layer) |
| size+mtime re-check in `commit` | `apply::write_refuses_when_changed_before_rename` |
| symlink check in `resolve_in` | `write_refuses_symlinked_parent`, `resolve_refuses_symlinked_parent`, `stash_refuses_symlink_and_copies_nothing` |
| both `RelPath::parse` rule blocks | `parse_rejects` and, with the strict assertion, `hostile_manifest_paths_rejected` (parse alone, first block only, stays green) |

Not covered: the stash-hash mismatch branch (a file changing during the copy) has no deterministic test without a hook; it is exercised only through the happy path.
`mass_delete` with `max_deletes` (more than 50) has no dedicated test; the 5-and-half rule is tested.

## Post-commit security review (2026-12-19)

Two findings, fixed test-first (all new tests were run red before the fix). `cargo test -p muya-core vault_sync`: 81 passed (was 76); clippy: 0 warnings in `vault_sync`.

| # | Finding | Tests | Fix |
|---|---|---|---|
| 1 | `is_excluded` skipped dot-names in the last component, so a peer could write `.envrc`, `.gitmodules`, `notes/.gitattributes`, a file named `.git` | `path::excluded` (extended), `engine::remote_dotfile_is_never_fetched`, `engine::dotfile_only_vault_changes_nothing_on_peer` (A holds only dot-files, B stays empty), `scan::scan_ignores_dotfiles_entirely` (not in `entries`, not in `unsynced`, not in `skipped`) | any component starting with `.` excludes the path; scan and the remote-manifest filter call the same `is_excluded`, so both sides agree. PRD 6.1 row reworded |
| 2 | `supersedes` grew without bound; the `Entry` loader rejects more than 8, so the engine could no longer load its own `manifest.json` | `manifest::add_supersedes_dedups_and_drops_oldest`, `engine::supersedes_is_capped_and_manifest_reloads` (10 resolutions on one path) | one helper `add_supersedes` (dedup, keep newest `MAX_SUPERSEDES = 8`, the same constant the loader checks) used by the merge branch, the conflict-copy branch and the rescan carry-over |

Negative controls (disabled, red, restored, diffed identical): dot rule limited to folders -> `excluded`, `remote_dotfile_is_never_fetched`, `dotfile_only_vault_changes_nothing_on_peer`, `scan_ignores_dotfiles_entirely`, `remote_temp_name_is_ignored`; cap removed -> `add_supersedes_dedups_and_drops_oldest`, `supersedes_is_capped_and_manifest_reloads`.

Consequence: dot-files at the vault root (for example `.gitignore`) are no longer synced; this supersedes the earlier deviation note "dot-files are synced".
