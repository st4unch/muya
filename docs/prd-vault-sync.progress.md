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
- [x] P3 UI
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

## P2 Task 1-6 results (2026-12-19)

Tasks 7-11 not started (`iroh` is in no `Cargo.toml`, `muyad` untouched). The P2 box stays unchecked.

Baseline before Task 1: `cargo test -p muya-core --no-fail-fast`: lib 782 passed / 18 ignored; `history_agents` 1, `screen_claude_2_1_347` 1, `screen_golden` 1, `screen_subagents` 8, `screen_truncated_prompt` 6 passed; `slow_codex` 1 failed (`a_codex_app_server_that_never_answers_...`, a timing test outside this work). After Task 6: lib 831 passed (+49), the same single `slow_codex` failure, nothing else changed. `vault_sync` filter: 121 passed (82 before, +39); `bridge` filter: 99 passed (89 before, +10). Clippy `--all-targets`: 148 warnings before and after, identical per-file warning set. `cargo build -p muyad`: builds.

| Task | Tests (all new unless noted) | Count | Red first |
|---|---|---|---|
| 1 bridge group membership | `old_registry_json_loads_with_defaults`, `key_from_cert_matches_spki_hash`, `wrong_key_does_not_match`, `pairing_stores_pub_key`, `set_vault_sync_requires_pub_key`, `sync_members_lists_only_switched_on_peers`, `revoke_removes_member`, `identity_seed_roundtrip`, plus `data_connection_fills_a_missing_pub_key` and `listener_fills_a_missing_pub_key` (real loopback TLS through `remote_listen_impl`); `faz3_real_socket_...` extended (dialer learns the key) | 10 new, 1 extended | Not before the code: the types and functions were written first. Red shown afterwards by disabling each behaviour (below) |
| 2 config | `defaults_are_off`, `enable_without_network_is_rejected`, `bad_interval_rejected`, `bad_retention_rejected`, `roundtrip`, `corrupt_file_falls_back_to_off`, `bind_vault_changed_rotates_id`, `bind_vault_missing`, `label_is_sanitised`, `sync_dir_follows_home` | 10 | yes: 10/10 failed against `todo!()` stubs |
| 3 wire | the seven planned tests | 7 | yes: 7/7 failed against stubs |
| 4 group | `claim_accepted_moves_active`, `stale_claim_is_answered_with_newer`, `simultaneous_claims_converge`, `newer_reply_is_adopted`, `unreachable_peers_give_unconfirmed`, `roundtrip` | 6 | yes: 6/6 failed against stubs |
| 5 serve | `full_round_over_streams_converges`, `get_refuses_path_not_in_manifest`, `get_refuses_excluded_and_dotfiles`, `get_refuses_stale_hash`, `get_never_follows_symlink`, `open_verified_refuses_symlink_leaf_and_parent_on_its_own`, `dropped_stream_mid_file_fails_only_that_path`, `proto_mismatch_refused`, `claim_over_stream_updates_group` | 9 | yes: 9/9 failed against stubs |
| 6 watch | `note_change_fires_once`, `burst_fires_once`, `obsidian_and_dotfile_changes_do_not_fire`, `temp_sync_files_do_not_fire`, `drop_stops_callbacks`, `drop_cancels_a_pending_callback`, `watching_a_missing_folder_is_an_error` | 7 | yes: 6/6 failed against a stub, the 7th added afterwards |

Watcher stability: `vault_sync::watch` run 20 times in a row (all 7 passed each time), then 6 processes x 5 runs at once (30 of 30 passed). Waits are bounded polling loops; the only fixed sleeps are inside `drop_cancels_a_pending_callback`, which needs a known window.

### Negative controls (disabled -> red -> restored, file diffed identical)

| Check disabled | Red |
|---|---|
| `key_matches_spki_hash` always true | `wrong_key_does_not_match`, `sync_members_lists_only_switched_on_peers`, `data_connection_fills_a_missing_pub_key` |
| `set_peer_vault_sync` ignores a missing key | `set_vault_sync_requires_pub_key` |
| `sync_members` ignores `vault_sync` | `sync_members_lists_only_switched_on_peers` |
| `revoke_impl` does not remove | `revoke_removes_member` |
| dialer-side / listener-side `remember_peer_key` call removed | `faz3_real_socket_...` / `listener_fills_a_missing_pub_key` |
| Task 5: manifest membership + hash filter | `get_refuses_path_not_in_manifest`, `get_refuses_stale_hash` |
| Task 5: `resolve_in` in `open_verified` | `open_verified_refuses_symlink_leaf_and_parent_on_its_own` |
| Task 5: all four layers (membership/hash filter, `resolve_in`, `O_NOFOLLOW`, content hash of the open handle) | `get_never_follows_symlink` (plus the three above) |
| Task 6: exclusion filter | `obsidian_and_dotfile_changes_do_not_fire`, `temp_sync_files_do_not_fire` |
| Task 6: both drop guards | `drop_cancels_a_pending_callback` |

`get_never_follows_symlink` goes red only with all four layers off: any one of them left on keeps it green (defence in depth). `O_NOFOLLOW` alone is not caught by the serve tests because `resolve_in` also refuses a symlink leaf; its own test is `manifest::hash_refuses_symlink_target` from P1. The content-hash layer alone is covered by no serve test.

### Deviations from the plan

- `set_peer_vault_sync(.., false)` works without a key; only switching on needs `pub_key`. Switching off must never be blocked.
- `sync_members` also drops a peer whose stored key does not match its pinned SPKI hash (P2-3 enforced at read time, not only at write time).
- `on_claim` accepts `from <= active` at the same epoch (plan: `<`), so a repeated claim is idempotent. `finish_claim` lets our claim compete by the same rule instead of overriding: with the plain rule two simultaneous claims leave both sides active.
- `bind_vault`: a first bind (no stored path) counts as `Changed`, so a lost config can never pair an old `base-*` with a new folder.
- `wire::Response` uses adjacent tagging (`t` + `c`): serde cannot serialise `Refused(String)` under internal tagging. `Request` is internally tagged as planned.
- `serve::Local` has an extra `addrs: Vec<String>` field, offered in the `Hello` reply (P2-6 learns addresses from each `hello`).
- `Get` hashes the opened file handle before sending (second read of the file) so a path swapped after the scan cannot send other bytes.
- Not checked on the serving side: `Hello.vault_id` and the address list size. The host (Task 8) compares `vault_id` (P2-5) and must cap how many addresses it keeps.

### Findings for Tasks 7-10

- The watcher ignores temp files, but a sync that renames a temp file onto a note still fires `on_change` for the note. Task 8 must not treat that as a local edit (suppress during a round, or compare manifests).
- Every `Get` and `Manifest` scans the whole vault; on a large vault that is the cost per file fetched. A short-lived cache in the host may be needed.
- `Hello` addresses come from `Local.addrs`; the host builds a fresh `Local` per request or keeps it current.
- Group state is saved by `serve_request` on an accepted claim; the host saves after `finish_claim` itself.
- `bridge_remote::der_tlv_len` adds lengths unchecked and now sits on a path that handles a peer certificate for `pub_key`; it predates this work (it already parsed peer certificates for pairing).

### Not verified

Everything runs over `tokio::io::duplex` and loopback TLS; nothing used `iroh`, two processes, or `muyad`. The macOS watcher was checked on this Mac's temp directories only (FSEvents); a vault on iCloud Drive or a network volume was not tried.

## P2 Task 1-6 review fixes (2026-12-19)

Seven findings from the independent review, each fixed test-first. Numbers: lib 851 passed (was 831, +20), the same single `slow_codex` failure; `vault_sync` filter 138 passed (121); `bridge` filter 104 passed (99); clippy 148 warnings, identical per-file set; `cargo build -p muyad` builds. `vault_sync::watch` (8 tests) 20 runs in a row and 6 x 5 concurrent runs: all passed.

| # | Finding | Tests | Red first |
|---|---|---|---|
| 1 | A member could lock the group with `epoch: u64::MAX` or a forged `Newer`; `epoch + 1` overflowed | `huge_epoch_claim_is_refused_and_state_unchanged`, `newer_with_unknown_active_is_ignored`, `newer_with_huge_epoch_is_ignored`, `begin_claim_saturates` | yes, 4/4 |
| 2 | No timeouts: a silent peer held a fetch or a server task forever | `stalled_file_body_times_out` (wire), `slow_but_steady_body_succeeds`, `stalled_file_body_times_out_and_fails_only_that_path`, `stalled_request_times_out` (paused clock) | yes, 3 red; `slow_but_steady_body_succeeds` was green before (guards that the limit is per read, not total) |
| 3 | Every `Manifest`/`Get` scanned and hashed; no concurrency limit | `manifest_is_cached_within_ttl`, `concurrent_gets_are_bounded`, `get_after_file_changed_within_ttl_is_refused_not_stale`, `get_refuses_same_size_different_content_within_ttl` | cache and bound tests red; the two refusal tests were green before (a fresh scan already refused them) and guard the cache, shown red by the controls below |
| 4 | DER length arithmetic panicked on hostile certificates; a panic in a pairing handler leaked an in-flight slot | `malformed_cert_never_panics` (panicked with "attempt to add with overflow"), `valid_cert_hash_unchanged` (fixed certificate and hash recorded before the fix; green before and after), `panicking_pairing_handlers_do_not_pin_the_window_open` | yes, 2 red |
| 5 | Re-pairing reset `vault_sync`; a failed registry save left the change in memory | `repairing_same_peer_keeps_vault_sync`, `failed_save_rolls_back_vault_sync` | yes, 2/2 |
| 6 | A file written without a pause postponed the callback forever | `continuous_writes_still_fire_within_max_wait` | yes |
| 7 | `load` made a new random `vault_id` per call and did not validate | `corrupt_file_load_is_stable_across_calls`, `invalid_interval_on_disk_loads_as_off` (+ `defaults_are_off` and `bind_vault_changed_rotates_id` adjusted) | yes, 4 red |

Negative controls (disabled -> red -> restored, diffed identical): content-hash comparison in `open_verified` alone -> `get_refuses_same_size_different_content_within_ttl` (this is the test that catches that layer by itself); size check alone -> `open_verified_refuses_symlink_leaf_and_parent_on_its_own`; size and hash both -> `get_after_file_changed_within_ttl_is_refused_not_stale` plus the other two; semaphore removed -> `concurrent_gets_are_bounded`; request timeout removed -> `stalled_request_times_out`.

Notes:
- `finish_claim` counts a rejected `Newer` as an unreachable peer: our claim then stands but unconfirmed.
- The DER parser accepts at most 4 length bytes and checks every offset; a certificate that is not Ed25519 or is malformed gives an error, never a panic. The in-flight guard is a `Drop` on the handler task (`Settle`): a panicking handler is reported as a failed attempt.
- The `insert` rollback sits in `PeerRegistry::insert`, so every caller (capability change, key learning) gets it, not only `set_peer_vault_sync`.
- A re-pair keeps `vault_sync` only if the stored key is unset or equal to the new one.
- `tokio` `test-util` was added to `muya-core` dev-dependencies for the paused-clock tests (a feature of the existing crate, dev only).
- Watcher: when the vault root is deleted, the next round stops with "vault missing" (the engine's root check); the watcher itself reports nothing.
- Not done: writes to a peer that stops reading (response side) have no timeout yet; the request, response-header and body-read sides do.

## P2 Task 7-9 results (2026-12-20)

Tasks 10-11 not started. The P2 box stays unchecked. Environment as always: `export PATH=/opt/homebrew/opt/rustup/bin:/opt/homebrew/opt/zig@0.15/bin:$PATH`, from `native/`, `eval "$(bash scripts/ghostty-env.sh)"` first (not inside a pipe, or the environment is lost).

| Task | Code | Tests | Count | Red first |
|---|---|---|---|---|
| 7 iroh endpoint | `muyad/src/sync_net.rs` | `member_connects_and_exchanges_hello`, `non_member_rejected_at_handshake`, `member_removed_mid_connection_is_refused_on_next_request`, `local_mode_binds_only_expected_sockets`, `a_silent_peer_loses_the_connection_after_the_idle_timeout` | 5 | yes: 4/4 failed against a `todo!()` `start`; the idle test was red when the endpoint ignored `NetOptions.idle` (control below) |
| 8 sync host | `muyad/src/sync_host.rs` | `next_interval_due_for_each_interval`, `next_interval_due_never_for_realtime_and_manual`, `peer_book_caps_addresses_and_pins_the_vault_id`, `status_is_off_by_default`, `endpoint_exists_only_while_enabled`, `no_watcher_while_off`, `applying_a_sync_does_not_echo_changed`, `a_local_edit_while_passive_claims_and_notifies`, `app_active_claims_and_the_peer_turns_passive`, `mass_delete_waits_for_confirm`, `vault_path_change_stops_sync_and_clears_bases`, `vault_missing_pauses_and_the_same_folder_resumes`, `a_different_vault_id_is_refused_until_the_device_is_switched_off_and_on`, `a_device_removed_from_the_group_gets_nothing`, `set_device_validates_addresses_and_unknown_devices`, `audit_lines_hold_counts_and_no_names`, `a_revoke_made_elsewhere_closes_the_connection_within_a_tick` | 17 | yes: 16/16 failed against `todo!()` for `start`, `learn`, `clean_addrs`, `check_addrs`, `next_interval_due`; the 17th (revoke) was red before `SyncNet::retain` existed |
| 9 RPCs | `muyad/src/rpc_notes_sync.rs`, `rpc.rs` (`with_sync`), `main.rs` | `tests/notes_sync_rpc.rs`: `agent_caller_is_refused_on_every_method`, `the_operator_reaches_every_method`, `status_when_off`, `set_config_rejects_enable_without_network`, `set_config_takes_only_known_fields_and_keeps_the_rest` | 5 | yes: 5/5 failed against a `call` that returned `None` |

Runs (all from `native/`): host and net tests `cargo test -p muyad --lib sync_` (22 passed; the 16 host tests of the first pass ran 8 times in a row, all green, ~1.8 s; the full `sync_` set ~13 s because of the 7 s idle test).

| Check | Command | Before | After |
|---|---|---|---|
| muyad | `cargo test -p muyad --no-fail-fast` (after: `-- --skip muyactl_secret_exec_reaches_200_and_stays_redacted`, see below) | 253 passed, 25 failed (+1 hung, killed) | 281 passed, 27 failed |
| muya-core | `cargo test -p muya-core --no-fail-fast` | 869 passed (lib 851), 0 failed, 18 ignored (`slow_codex` happened to pass) | lib 851, 868 passed, 1 failed (`slow_codex`, the known timing test), 18 ignored |
| clippy | `RUSTFLAGS="--cap-lints=warn" CARGO_TARGET_DIR=/tmp/clippy-target cargo clippy -p muyad --all-targets` | - | 0 warnings in `sync_net.rs`, `sync_host.rs`, `rpc_notes_sync.rs`, `notes_sync_rpc.rs` |
| release | `cargo build -p muyad --release` | 35,178,512 B | 46,267,088 B (+11,088,576 B, +31.5%) |
| licences | `bash native/scripts/licence-check.sh` | 415 components, 0 copyleft, 0 unknown | 542 components, 0 copyleft, 0 unknown |
| advisories | `osv-scanner scan source --lockfile native/Cargo.lock` (sends crate names and versions only) | HEAD lock: 418 packages, 3 advisories | 545 packages, the same 3 (`chrono 0.4.45` RUSTSEC-2026-0543, `curve25519-dalek 4.1.3` RUSTSEC-2026-0620, `fxhash 0.2.1` RUSTSEC-2025-0057); none in the 127 added registry packages |

Plain `cargo clippy -p muyad` stops at a deny-level lint in `muya-proto` that exists on a clean tree, hence the `--cap-lints=warn` run in a separate target dir.

muyad baseline failures (all environment: no verified Muya session, `claude agents --json` without `--all`, keychain, timing): `ac19` 3, `ac22` 3, `ac25` 2, `agent_mcp` 6, `gateway_audit` 1, `handoff_link` 1, `rpc` 2, `secrets_parity` 1 (+ `muyactl_secret_exec_reaches_200_and_stays_redacted` hung over 5 minutes in `secrets_parity` and was killed by pid in the baseline run; it is skipped in the after runs), `term_tools` 3, `tool_policies` 4 = 26. After: the same names plus `inventory_cli_limits` once (a load flake: it passes 3 of 3 alone, and passed at baseline). No test of this work is among the failures.

### Dependencies

`iroh = { version = "1.7", default-features = false, features = ["tls-ring"] }` in `muyad`. `tokio` in `muyad` gained the `io-util` feature and a dev-only `macros` + `test-util` (features of the existing crate, no new crate). `native/Cargo.lock`: 127 new registry (name, version) pairs; no existing package changed version or was removed (only second versions next to existing ones: `aead`, `aes`, `aes-gcm`, `cipher`, `ctr`, `curve25519-dalek 5.1.0`, `derive_more 2`, `ghash`, `jni`, `polyval`, `windows-*`, ...).

### Negative controls (disabled -> red -> restored, diffed identical)

| Check disabled | Red |
|---|---|
| `after_handshake` always accepts | `non_member_rejected_at_handshake` (the connection must be closed by the hook with "not in group" before any stream) |
| per-request membership check in `serve_conn` | `member_removed_mid_connection_is_refused_on_next_request` |
| idle timeout taken from the constant instead of `NetOptions.idle` | `a_silent_peer_loses_the_connection_after_the_idle_timeout` (15 s, no close) |
| echo check in `on_local_change` (`known == fp`) | `applying_a_sync_does_not_echo_changed` |
| vault binding check (`bind_vault` result ignored) | `vault_missing_pauses_and_the_same_folder_resumes`, `a_different_vault_id_is_refused_...` (b's folder change goes unnoticed), `vault_path_change_stops_sync_and_clears_bases` |
| `clear_bases` call | `vault_path_change_stops_sync_and_clears_bases` |
| `PeerBook::learn` mismatch arm | `peer_book_caps_addresses_and_pins_the_vault_id`, `a_different_vault_id_is_refused_...` |
| mass-delete flag forced to `true` | `mass_delete_waits_for_confirm` |
| `Caller::Operator` guard in `rpc_notes_sync::call` | `agent_caller_is_refused_on_every_method` |

### Live check (real binary, throwaway HOME, own sockets)

A real `target/debug/muyad` with a fake HOME (the p10 harness, a temporary test file, deleted afterwards): `notes_sync.status` -> `state: "Off"`, `lsof -a -p <pid> -i UDP` empty, no `muya-vault-sync` directory. After `set_config {enabled, network: Local, mode: Manual}`: `state: "Idle"`, two UDP sockets (`*:port`, IPv4 and IPv6), `local_addrs` lists the LAN IPv4 and the global IPv6 address (no loopback). After `{enabled: false}` the sockets are gone and the vault listing is unchanged. The two-daemon version is Task 10.

### Deviations from the plan

- `SyncNet::start` takes a `Members` oracle and a `Handler` trait object instead of a `RemoteBridgeState` and a closure (a test then needs no `HOME` and no bridge); `close` takes `&self`; `SyncNet::peer` and `SyncNet::retain` were added. See the plan.
- `SyncHost::spawn` returns `Result`; the real constructor is `SyncHost::start(Env)`. `Directory` is the seam to the bridge registry.
- `muya_core::vault_sync` re-exports `chrono` (`pub use chrono;`): the engine takes a `DateTime<Utc>` and `muyad` has no `chrono` of its own. The only change in `muya-core`.
- Hello-learned addresses replace the stored list when non-empty (the peer's own view is the freshest); the operator's `set_device` addresses replace it too. One list per peer, at most 8, each at most 64 characters, parsed as `SocketAddr`, not unspecified, not multicast, port not 0.
- A first bind and a path change clear the `base-*` files and also `manifest.json` (its `supersedes` and mtimes describe the old folder).
- A vault folder that changed while sync was on switches sync off (`enabled = false`, saved) with a reason shown as `state: Error(..)`; a vault that is only missing pauses it (`NoVault`) and resumes when the same folder returns.
- `changed` from a peer is acted on only in Realtime mode; Interval and Manual devices pull on their own schedule (AC3).
- A host tick closes connections of peers that left the group (`SyncNet::retain`), so a revoke done through the bridge, the MCP tool or classic Muya ends open sessions within one tick (15 s) and new requests at once. Only `notes_sync.set_device(off)` drops the connection immediately.
- `Timing` has a fourth field `scan_ttl` (tests use zero, production 3 s).

### Findings for Task 10 and later

- Local mode binds every interface (wildcard, IPv4 and IPv6). The group allow-list keeps strangers out of the data, but a peer that knows our id can learn our addresses (as noted in P0). Two daemons on one Mac reach each other at `127.0.0.1:<port>` with the port taken from any entry of the other's `local_addrs`; `local_addrs` itself holds no loopback.
- AC12 by `lsof`: iroh's UDP sockets are unconnected (`*:port`), so `lsof -i` shows no peer address. The check needs another way to see where packets go (a sandbox profile that denies non-loopback, or `nettop`/`tcpdump` on the interface).
- RPC order for two daemons: pair over the bridge (stores `pub_key`) -> `notes_sync.set_config {enabled: true, network: "Local", mode}` on both -> read `notes_sync.status.local_addrs` on both -> `notes_sync.set_device {spki_hash, sync: true, addrs: ["127.0.0.1:<port>"]}` on both. The vault folder is the one `muya_core::vault` resolves (`vault_path` in `~/.claude/muya-vault-config.json`; the folder needs `.obsidian/`; without one the status is `NoVault`). `muyad` emits `notes-sync-changed` (payload `null`) after each status change.
- Production timing: watcher debounce 2 s, host tick 15 s, reconnect backoff up to 5 min, realtime rescan 30 min. Reconnection after a restart can take up to one tick plus backoff; poll with a timeout well above that. A device switched on or off through `set_device` queues a round at once.
- `stats` in `notes_sync.status` (rounds, claims sent, `changed` sent / received) tells a test what happened without reading the audit.
- A watcher event is a local edit only if the vault differs from `known`, which folds in the delta each finished round wrote. A round that fails after writing some files does not fold its writes in, so one spurious claim and `changed` is possible after such a failure (it stops there: the next round converges).
- The `Local` the host serves from is built at start with the addresses of that moment; after a network change the `hello` still offers the old list. Task 11 (mDNS) or a later pass should refresh it.
- Serving is bounded by serve.rs' 4-permit semaphore and its read timeouts; writes to a peer that stays connected but stops reading are bounded only by iroh's idle timeout, which flow-control stalls do not trigger. A group member could therefore hold the 4 permits. Not fixed here.
- An open `Get` is not aborted when a device is removed; the connection is closed within a tick (or at once through `set_device`), the receiver rejects the short body, and the round reports the path as failed.
- `Network::Any` (`presets::N0`) compiles and is wired but was not run: no test may reach the n0 servers.

### Not verified

`Network::Any`; two real Macs, sleep and wake, IPv6-only paths, a vault on iCloud Drive; two daemons in two processes (Task 10); `notes_sync.app_active` called by the app (no Swift side yet); the advisory scan was run on the lock file as a whole, not per crate.

## P2 Task 7-9 review fixes (2026-12-20)

18 review findings (19 skipped by decision), each fixed test-first. Numbers: `cargo test -p muyad --lib sync_` 43 passed (was 22); `--test notes_sync_rpc` 6 passed (5); `cargo test -p muya-core --lib vault_sync` 144 passed (138); `--lib bridge` 104 passed (104); `cargo build -p muyad` builds; clippy (`--cap-lints=warn`, separate target dir): 0 warnings in the files in scope; `licence-check.sh`: 542 components, 0 copyleft, 0 unknown. Flake runs: `sync_host` 22 runs and `sync_net` 12 runs all green after the two test races below were fixed.

"Red" means the test failed against the old behaviour for the reason named; "compile" means the test needs a new type, so it first failed to build, and was then run red against a stub with the old behaviour where noted.

| # | Finding | Fix | Tests | Red seen | Negative control |
|---|---|---|---|---|---|
| 1 | Write side held a serve permit for good | `StallGuard` in `serve_request` (a write with no progress for `IDLE_TIMEOUT` fails; progress resets); `max_concurrent_bidi_streams` 8, uni 0 (`MAX_STREAMS`) | `a_peer_that_never_reads_gives_its_permit_back`, `a_slow_reader_that_keeps_reading_is_served_past_the_idle_limit` (green before: guards "no total cap"), `a_member_cannot_keep_more_than_the_stream_cap_open` | yes (permit: another peer never served; cap: 9th stream opened) | guard removed -> permit test red; cap removed -> cap test red |
| 2 | `confirm_deletes` not bound to what was shown | `count` required (RPC, host); `sync_round(.., confirmed_deletes: Option<usize>, ..)` holds again when the re-planned count is larger | engine `a_confirmed_count_does_not_cover_more_deletes`, host `confirm_deletes_is_bound_to_the_count_that_was_shown`, rpc `confirm_deletes_needs_the_count_that_was_shown` | engine: yes (deleted 9 on `Some(5)`); host: written after the engine fix, so first seen red only in the control; rpc: same | `is_none_or(\|n\| deletes > n)` -> `is_none()`: engine + host red; `count` made `serde(default)`: rpc red |
| 3 | Echo suppression could swallow a user edit | no host-side before/after scan; `known` takes only `Report::wrote` (`fold_known`) | engine `the_report_lists_what_the_round_wrote`, host `fold_known_takes_only_what_the_round_wrote` | engine yes (`wrote` empty); host: new pure function, green on creation | not a guard |
| 4 | Unbounded handshake tasks | semaphore of 16 around `accepting`; excess `incoming.refuse()`; 15 s handshake timeout; membership stays live | `unfinished_handshakes_are_bounded_and_a_member_still_gets_in` | yes (30 entered at once) | semaphore 1000 -> red |
| 5 | Serial dial of every member | `Ctx::fan_out` (`JoinSet`, 25 s per member) for the `changed` notices and the claim sends; notices skip members in backoff | `one_unreachable_member_does_not_delay_notifying_another` (blackhole UDP address listed before the reachable member) | yes (timed out at 4 s) | not required |
| 6 | Dropped `JoinHandle` | the handle is awaited; a panic sends `Done` with `Failed("the sync job crashed")` | `a_panicking_job_does_not_wedge_the_queue` | yes (no failure ever shown) | - |
| 7 | "starting" refusal sticky | `bind` then `serve` (slot set before the accept loop is live); an answer "starting" is `Unreachable` (backoff) | `a_peer_that_says_starting_is_unreachable_not_refused` | yes (`Refused("starting")`) | - |
| 8 | Peer text and addresses | `clean_text` (no control chars, 64 chars) at the one place text is stored; `PeerInfo.addrs` is the operator's, `learned` is the peer's (<= 8, `SocketAddr`), `dial_addrs` = operator first | `clean_text_strips_controls_and_caps_the_length`, `a_peers_refusal_text_is_capped_and_cleaned_in_the_status` (real endpoint answering a hostile `Refused`), `learned_addresses_never_replace_the_operators` | yes (3/3) | `clean_text` off -> 2 red; learn writing `addrs` -> red |
| 9 | Note path in `last_error` | `BadContent` displays a fixed string | `a_bad_content_error_names_no_file` | yes | - |
| 10 | Failed round left writes unfolded | `SyncError::Interrupted { wrote, cause }`; `classify` returns the writes with the failure | engine `a_save_failure_still_reports_what_was_written` (read-only state dir), host `a_round_that_stopped_after_writing_still_reports_what_it_wrote` | yes (`Err(Io)`; `wrote` empty) | - |
| 11 | `set_config` partial commit | `build` makes the new state first; config is saved, then memory and the running state change | `a_failed_set_config_leaves_the_old_state_running` | yes (old endpoint gone) | - |
| 12 | Bound vault not visible | `SyncStatus.vault_path` | `the_status_names_the_bound_folder`, rpc `status_when_off` | yes | - |
| 13 | Blocking IO on the 2-thread runtime | `clear_bases` and every `PeerBook` call in `spawn_blocking`; the book is written only when something changed; `manifest_fp` (a `Manifest::load` per round) is gone | `the_peer_book_writes_only_when_something_changed` | yes | - |
| 14 | Unbounded channel | `Inbox`: `changed` and "touched" collapse into one `Cmd::Wake` plus a set of spki hashes (bounded by the group) | `a_flood_of_requests_leaves_one_wake_up_in_the_queue`, `the_limiter_...` | yes (2000 queued, against a stub that sent each) | - |
| 15 | Duplicate connection survives revoke | `serve_conn` closes the connection it replaces | `a_second_connection_replaces_and_closes_the_first` | yes | - |
| 16 | Audit logged only success | `outcome` is a parameter: `denied` for rejected handshakes, refused requests and refused rounds, `failed` for failed rounds (reason `unreachable`/`failed`, no text); `Limiter` (one line per peer and event per minute, 256 keys) | `a_failed_round_is_audited_without_the_reason_text`, `a_rejected_handshake_is_audited_once_per_minute_per_peer`, `the_limiter_lets_one_line_per_key_per_interval_and_stays_bounded` | yes (3/3) | - |
| 17 | Seed copies | `Directory::seed` and the host hold `Zeroizing<[u8; 32]>`; `SyncNet::bind` takes `&[u8; 32]` | none (as agreed) | - | - |
| 18 | `pub use chrono` | removed; `chrono` added to `muyad` (same version and features) | none | - | - |
| - | `non_member_rejected_at_handshake` | kept as it was: the dial succeeds in 3 of 3 runs, because QUIC finishes the client's handshake before the server's hook runs; the test asserts the hook's close with "not in group" | - | - | - |
| - | Forged epoch over the wire | `a_claim_with_a_huge_epoch_over_the_wire_does_not_move_the_epoch` (real endpoints, real `serve_request`) | green on first run (serve.rs already refused it) | no | - |
| - | Stream open when a member is revoked | `a_stream_being_served_stops_when_its_member_is_removed`: the current design already stops it, because `SyncNet::retain` closes the connection (host tick, <= 15 s; `set_device(off)` at once) and the write fails. No per-chunk check was added. | green on first run | no | - |

Notes and deviations:
- Claim rounds still try every member, even one in backoff: a first version that skipped them made `a_local_edit_while_passive_claims_and_notifies` fail 1 run in 12 (the claiming device never reached its peer, then both claimed epoch 1). A request that arrives from a member now clears its backoff entry. The brief asked to skip members in backoff in both places; only the `changed` notices do.
- The pull rounds of a claim stay one after another (they write the vault); only the notices and the claim sends are concurrent.
- Closing the older connection on insert (15): if two Macs dial each other at the same instant, each may close the connection the other kept; the next request redials. Not seen in tests.
- The exact window of finding 3 (an edit between the host's old `before` scan and the engine's scan) cannot be hit on purpose; the fix removes the host-side scan, so there is no window left, and the engine's `wrote` list is tested.
- The ghost test for finding 5 builds a `Ctx` directly: through a whole host a dead member also gets a round job first (Realtime tick), which serialises behind its own 10 s connect timeout and would hide the effect.
- Finding 13: moving the blocking calls off the runtime has no test of its own (it cannot be observed deterministically); the changed-only write is tested.
- Finding 17 covers the host's copies. `identity_seed` (muya-core) still returns a plain array first; changing it was out of scope.
- Two test races found and fixed while stabilising: the member connect in the handshake test could land while the pile was still draining (retry loop, as the tick would); the replace test read the map before the spawned insert ran (poll).
- Disk: the volume filled during this work; the incremental caches of `muya-core` and `muyad` under `native/target/debug/incremental` (about 5 GB, regenerated by the next build) were removed, and builds ran with `CARGO_INCREMENTAL=0`.
- Open for a later phase (UI): the bound folder is now in the status, but nothing asks the operator to confirm which folder a first enable binds. Not added, as agreed.

## P2 Task 10 results (2026-12-20)

`native/crates/muyad/tests/vault_sync.rs`: 17 tests, two or three real `muyad` processes per test (own temp `HOME`, own vault with `.obsidian/`, bridge pairing over loopback, `Network::Local`, driven only through the RPC socket as the operator; the harness kills only the PIDs it spawned, also on panic). No product timing knob was added: production timings are used (debounce 2 s, tick 15 s). Runtime: 54 s to 120 s with default threads (parallel-safe), about 390 s with `--test-threads=1`. Flake runs: 7 full runs (5 default threads, 2 `--test-threads=1`) all 17/17 green with the final code. Debugging runs before the three product fixes below were red as listed there.

| Scenario | Test | AC | Result |
|---|---|---|---|
| off: no UDP socket, vault untouched; on: socket; off again | `off_means_no_endpoint_and_no_writes` | AC1 | pass |
| create on A reaches B in 10 s; edit back; no further rounds/notices for 10 s after the first host tick | `create_and_edit_flow_both_ways_without_ping_pong` | AC2 | pass |
| rename and delete reach the peer | `rename_and_delete_reach_the_peer` | AC2 | pass |
| 4 MB binary attachment byte for byte | `attachment_transfers_intact` | AC2 | pass |
| interval device does not pull a change for 12 s; `sync_now` pulls at once | `interval_mode_waits_and_sync_now_forces` | AC3 | pass (the 5 minute due-time itself is the unit test `next_interval_due_*`) |
| non-overlapping edits made while B is off merge | `offline_edits_merge_on_reconnect` | AC4 | pass |
| same-line edits: conflict copy `<stem> (conflict <device> <stamp>).md`, both texts kept, no markers, vaults identical | `overlapping_edits_keep_both` | AC5 | pass |
| delete reaches B and is in B's versions; edit on B beats delete on A | `delete_reaches_peer_with_history_and_edit_beats_delete` | AC6, AC7 | pass |
| 9 of 10 deleted on A: B holds, count 9 shown; a smaller count does not apply; count 9 does; copies in versions | `mass_delete_waits_for_confirm` | (P2-8) | pass, negative controls red |
| dot-files, `.obsidian/`, `.smart-env/`, `.trash/`, symlink never travel, either direction | `dot_and_obsidian_files_never_arrive` | AC10 | pass |
| active device: edit on passive side claims, both statuses agree, role moves back | `active_device_follows_the_last_local_edit` | AC11 | pass (status has no epoch field: only `active`, `this_is_active`, `claim_confirmed` are compared) |
| `set_device {sync:false}` on B: nothing crosses either way, B runs no round | `switching_a_device_off_stops_sync_at_once` | AC8 | pass |
| bridge `revoke_peer` on A: B's note never arrives | `revoking_the_bridge_peer_stops_sync` | AC8 | pass |
| third paired, non-member daemon gets and gives nothing | `paired_but_not_in_group_is_refused` | AC8 | pass, negative control red |
| kill B (its own PID), restart, both converge, no duplicates, no conflict copies | `restart_resumes_without_duplicates` | AC4 | pass |
| two non-empty vaults end as the union | `first_sync_of_two_full_vaults_deletes_nothing` | AC14 | pass |
| sync disabled: no UDP socket for that PID (`lsof -a -p`), peer unaffected | `disabling_sync_closes_the_endpoint` | AC1 | pass |
| `Caller::Agent` against a live daemon | none | - | skipped: the agent door (`--broker`) serves `bridge_*` tools only; `tests/notes_sync_rpc.rs` (`agent_caller_is_refused_on_every_method`) covers the refusal |

### Product bugs found by the e2e tests and fixed

1. **Two Macs that dial each other at once ended with no connection** (`sync_net.rs` `serve_conn`). Review fix 15 made every new connection replace and close the older one; with a mutual dial each side closed the one the other kept, and the devices stayed `Offline` ("connection lost") until the backoff expired (seen in 3 of 8 early e2e runs). Now both sides keep the connection whose dialer has the lower key; a second connection from the same dialer still replaces the first. Test: `two_peers_dialing_each_other_at_once_keep_one_connection` (red against the old rule in 2 of 2 runs).
2. **A served manifest could be older than the vault** (`serve.rs` `Local::forget_scan`, called in `sync_host.rs` on a watcher event and after a round that wrote). The 3 s scan cache outlived the 2 s debounce, so an edit made within 3 s of an earlier request was announced to the peer and then hidden by the cache; the notice is not repeated, so the change waited for the 30 minute rescan. Same for a round's own writes (the creator saw the taker's manifest from before the take). Test: `a_forgotten_scan_shows_the_new_file_within_the_ttl`; e2e `rename_and_delete_reach_the_peer`, `active_device_follows_the_last_local_edit` and `create_and_edit_...` go red without either call.
3. **Create on A, edit on B later: conflict copy or lost edit** (`sync_host.rs` `on_done`). After B took A's file, B did not notify A, so A never ran a round that adopts the new base; A's base for B stayed empty, and B's next edit looked like a concurrent one (no base: conflict copy, or A kept its old text). A round that changed the vault now notifies every member including the one it came from; the source's round only adopts the base, changes nothing and sends no notice, so it ends there. **This changes the earlier "no notice back to the source" behaviour:** the host test `applying_a_sync_does_not_echo_changed` asserted `changed_sent == 0`; it now asserts exactly one notice back and no loop (the watcher echo it guards, no claim and no change of the active device, is still asserted). Flag for the operator: this is the one product change that revises a recorded P2-7 decision.

Negative controls (guard weakened, e2e red, restored, `cmp` identical): `engine.rs` mass-delete check off -> `mass_delete_waits_for_confirm` red; confirm count not compared -> same test red ("a smaller count applied the delete"); `sync_members` without the `vault_sync` filter -> `paired_but_not_in_group_is_refused` red; notice back to the source restored to the old exclusion -> `create_and_edit_...` red; both `forget_scan` calls removed one at a time -> `rename_and_delete_...`/`active_device_...`/`create_and_edit_...` red; `keep_old` off -> unit test red (the e2e mutual-dial failure is a race and passed 4 of 4 in that control run).

Other numbers: `cargo test -p muyad --lib sync_` 44 passed (43 + the mutual-dial test; the host test changed as above); `--test notes_sync_rpc` 6 passed; `cargo test -p muya-core --lib vault_sync` 145 passed (144 + `a_forgotten_scan_shows_the_new_file_within_the_ttl`).

### Still unverified / known limits

- A device that edits a just-received note within the same round (sub-second, before the creator adopted its base) still gets a conflict copy: with no common base the engine cannot tell a descendant from a concurrent edit. Seen only when the test edited within about 100 ms of the file arriving; the test waits for the pair to settle first.
- The first host tick after a connection runs one "reconnected" round (up to 15 s after connecting); the no-ping-pong check starts after it.
- AC9 (path traversal over the wire), AC12 (`lsof` cannot show UDP peers), AC13 (backup), `Network::Any`, mDNS, real hardware: not covered here.
- Epoch is not in `notes_sync.status`, so "same epoch on both sides" is checked only through `active` / `this_is_active`.
- The e2e is slow by design (production timers, 54 to 120 s parallel); a timing env var was not added.

## P2 Task 10 review fixes (2026-12-20)

| # | Finding | Fix | Test | Red seen | Negative control |
|---|---|---|---|---|---|
| 1 | A dead peer's old connection won the duplicate rule and the fresh inbound one was closed | `sync_net.rs` `admit`: before preferring an older rival, probe it (empty stream, `finish`, `stopped()` within 2 s); no answer: close it, offer the new one | `a_peer_that_died_silently_is_replaced_by_its_fresh_connection` (UDP black hole, same key reborn) | yes: request failed after 7 ms ("duplicate" close) | not run (red was seen against the old code) |
| 2 | `connect` could return the loser of a mutual dial, closed mid-request | `connect` runs `admit` before returning; the loser of a tie-break stays open, unoffered, for 10 s (`SPARE_GRACE`); `PeerConn::open` uses the offered connection at each call | `two_peers_dialing_each_other_at_once_keep_one_connection` (20 rounds, a request on each returned `PeerConn` at once) | yes: round 0, "connection lost" | as above |
| 3 | A scan in flight when `forget_scan` ran cached its pre-edit result | `Local::scan_gen`, bumped by `forget_scan`; `scan_with` stores only if unchanged | `a_scan_in_flight_when_the_scan_is_forgotten_is_not_cached` (scan held, forget, release) | yes (guard forced open: 0 entries instead of 1) | the forced-open guard is the control; restored |
| 4 | Peer-taught address filter gaps | `learnable()` also refuses unspecified, multicast, 0/8, 240/4, 192.0.0/24, IPv6 unspecified/multicast, `64:ff9b::/96`, `2002::/16`; mapped IPv4 judged as IPv4; operator path unchanged | `a_peer_cannot_teach_us_special_purpose_dial_targets` (extended) | yes (mapped 0.0.0.0, 224.0.0.1, 0/8, 240/4, 192.0.0/24, NAT64, 6to4 leaked) | NAT64/6to4 clause off: red; restored, `cmp` identical |
| 5 | Harness leaked a daemon if startup panicked | `Reaper` (kill + wait on drop) wraps the child from spawn | `a_reaper_kills_its_child_when_dropped` | compile-red only (type absent) | - |
| 6 | Tight deadlines | positive `until` waits of 10 s and 15 s raised to 30 s | all e2e | - | - |
| 7 | Coverage | `three_devices_converge_and_settle`, `conflict_copy_and_delete_settle`, helpers `stay_settled`, `quiet_all` | both | yes (see below) | - |
| 8 | `Job::Notify { except }` always `None` | field and parameter removed | existing host tests | - | - |
| 9 | Unused `sa` | removed | - | - | - |

Notes:
- Item 7: no loop. After a conflict copy the counters moved once more (rounds 5 to 6 on both, about 2 s after `quiet`'s old 4 s window): the round that wrote the copy is followed by one more round once the watcher debounce has seen that write; then nothing for 60 s of tracing. `quiet_all` therefore uses an 8 s still window. A reconnect also runs one "reconnected" round at the next host tick, so the test waits past it (as the existing ping-pong test does).
- `Node::drop` kills the daemon before removing its directory; the first version removed the directory while the daemon was alive and left one `/tmp/muya-vs-*` behind once in 5 runs.
- Deviation in 2: the tie-break loser is not closed at once but after a 10 s grace; a revoke still ends it, since every request re-checks membership.
- Numbers: `sync_` lib 46, `notes_sync_rpc` 6, `muya-core vault_sync` 146, `vault_sync` e2e 20 (18 scenarios + 2 new), all green.

## Flaky claim test — root cause

`a_local_edit_while_passive_claims_and_notifies` failed about 1 run in 10 under the parallel `sync_` filter. Cause: a test race, not a product bug (case b).

Traced failing run (A = receiver, B = writer of `first.md`):
1. B writes `first.md`; its watcher needs the 100 ms debounce plus FSEvents delay before B claims.
2. A's periodic round pulls `first.md` before that, so the test's `has(a, "first.md")` passes while nobody is active (epoch 0).
3. The test writes `second.md` on A at once. A's watcher fires first, A claims epoch 1 (B accepts), and B pulls `second.md`.
4. B's watcher for `first.md` fires only now: B's `known` lacks `first.md`, so it is a real local edit. B is passive, claims epoch 2, A accepts. B ends active, A passive. Stable, no loop.

Both edits were genuine and about 30 ms apart; the claim processed last wins by epoch (PRD 6.3), so the host is correct. The test assumed B's claim precedes A's edit and never waited for it.

Fix: the test now waits until B's claim is confirmed and A reports B as active before A edits (`sync_host.rs`, that test). Not hiding a bug: it waits on the precondition the scenario states ("A takes over from an active B"). The earlier backoff workarounds were not the cause.
Evidence: `sync_` x30 = 0 failures (46 passed each); `--test vault_sync` 20, `--test notes_sync_rpc` 6, `muya-core --lib vault_sync` 146, all green.

## P2 Task 11 — real hardware checklist

Fill in on two real Macs (A and B), both on the same build, both paired over the bridge (pairing has no UI in
the notes panel; pair them the usual bridge way first). Everything below is done in **Settings > Notes >
"Notes vault sync…"**. Controls, top to bottom: **Sync notes vault** (switch, status line under it),
**Network** (Any network / Local network only), **Find devices on this network** (switch), **Mode**,
**This Mac's name**, **This Mac's addresses** (+ Copy), then one row per paired device (status text, address
field, Sync switch), **Conflicts**, **Sync now**, **Done**. "Typed address" = paste the other Mac's
"This Mac's addresses" value into its device row and press Return.

| # | Step | Exact action in the panel | Read | Result |
|---|---|---|---|---|
| 1 | Same Wi-Fi, no address typed | Both Macs on one Wi-Fi. On both: Network = Local network only, **Find devices on this network = on**, Sync notes vault = on, the other Mac's row: Sync = on, address field empty | Both device rows say `connected (direct)` within about 15 s; a note created on A appears on B; the status line says `Up to date` | |
| 2 | macOS Local Network prompt | Fresh install; first time "Find devices on this network" is switched on (with it off nothing should prompt; record that too) | Whether "would like to find devices on local networks" appeared, and for which name (muyad or Muya); System Settings > Privacy & Security > Local Network | |
| 3 | Prompt answered "Don't Allow" (only if row 2 prompted) | Deny; Sync notes vault off, then on | Does the device row stay `offline`? Does a typed address still connect? | |
| 4 | Different networks | A on home Wi-Fi, B on a phone hotspot. On both: Network = Any network, Sync on, device Sync on | Device rows: `connected (direct)` or `connected (relayed)`; time from switch-on to connected | |
| 5 | Sleep and wake | Close A's lid 2 minutes with B awake, edit a note on B, open A | A's row for B returns to connected and the note arrives; time from wake | |
| 6 | Wi-Fi change mid-sync | Copy a folder of many notes into A's vault, then switch A to another Wi-Fi or turn Wi-Fi off and on | Sync resumes; the Conflicts row does not appear; no duplicate files; time | |
| 7 | Obsidian open on both sides | Obsidian open on A and B with the same note shown; replace the note on A | B shows the new text; an unsaved edit on B (if any) appears in Conflicts as a copy | |
| 8 | Strangers on the LAN | Wi-Fi shared with other devices on the same build; once with Sync notes vault off, once with it on and "Find devices" off | No new device row, no connection, no data | |
| 9 | Sync off | Sync notes vault = off on A | Status line `Off`; `lsof -nP -a -p <muyad pid> -i UDP` shows no socket | |
| 10 | Discovery off by default | Sync on, Local network only, "Find devices" never touched | The switch is off; `lsof` shows no `:5353`; a typed address still connects | |
| 11 | Discovery switched off at runtime | Row 1 running, then "Find devices on this network" = off, then type the address | `:5353` closes; the row goes offline, then connected again after the address is typed | |
| 12 | Filter on a real LAN | Row 1 on a network that hands out only global IPv6 (if one is at hand) | Discovery finds nothing; a typed address connects | |
| 13 | Active Mac | Work in Muya on A for a minute, then bring Muya to the front on B | B's status line says `active: this Mac`, A's names B, within about 20 s | |
| 14 | Mass delete review | Sync off on B; delete most notes on A; Sync on on B | B's row for A shows `Waiting: n deletions need your review`; nothing is deleted until Review… is confirmed; the dialog names the same n | |
| 15 | Manual mode | Mode = Manual on both; edit a note on A; press Sync now on A only | The note reaches B without a press on B; without any press it does not arrive | |

## P2 Task 11 results (2026-12-20, code half; hardware half is open)

**Research**

| Question | Finding |
|---|---|
| Crate | `iroh-mdns-address-lookup` 0.6.1 (crates.io, 2026-10-20; 0.6.0 and older also depend on `iroh ^1.0.0`, `default-features = false`). Built on `swarm-discovery` 0.6.6. Resolves to iroh 1.7.0 already in the lock, no second iroh |
| API (read in source) | `Endpoint::builder(..).address_lookup(MdnsAddressLookup::builder().service_name(..))`; `advertise(bool)`, `discovery_cadence`, `addr_filter`. iroh calls `resolve(endpoint_id)` when it dials by id with no or too few addresses |
| Broadcast | UDP multicast 5353 (224.0.0.251 and ff02::fb), TTL 16, loopback delivery on. Announced: instance `<endpoint id, base32>._muya-notes._udp.local`, SRV/A/AAAA with every local IP and the UDP port, TXT only if a relay URL or user data exists (neither in Local mode). No host name. Queries: PTR for the service name. Recorded in PRD 6.8 |
| Passive only? | No useful form. `advertise(false)` stops announcing but the socket and queries remain, and the other Mac then has nothing to find. Both sides must announce |
| Licences | New components: `iroh-mdns-address-lookup` (MIT OR Apache-2.0), `swarm-discovery` (Apache-2.0), `acto` (Apache-2.0 OR MIT), `hickory-proto` 0.26.4 (MIT OR Apache-2.0), `smol_str` 0.1.24, `critical-section` (MIT OR Apache-2.0). `licence-check`: 542 -> 548 components, 0 copyleft, 0 unknown |
| Advisories | `osv-scanner scan source -L Cargo.lock` (it queries the OSV API with package names and versions; no file uploaded): 3 advisories, all on crates already in the lock before (chrono, curve25519-dalek, fxhash); none on a new crate |
| macOS prompt | Apple TN3179: macOS allows local network access automatically for any daemon started by launchd, any root program, and command-line tools run from Terminal or SSH; other programs are blocked until the user grants it, and macOS attributes a helper to its responsible app. muyad runs as a launchd service, so no prompt is expected. **Not tested** (cannot be from here); checklist rows 2 and 3 |

**Built**

- `native/crates/muyad/Cargo.toml` dependency; `sync_net.rs`: `NetOptions.mdns`, set for `Network::Local` only; `MdnsAddressLookup` registered on the builder in `SyncNet::bind` (Local and `mdns` only; `Any` is unchanged). `sync_host.rs`: a pinned `bind` (unit-test harness) turns mDNS off.
- Where mDNS addresses enter: inside iroh's own address book, not `PeerBook`. So `learnable()`/`private()` do **not** apply to them, and a LAN host can announce a member's id with any address (loopback, another host). Accepted because (1) the only effect is that iroh sends QUIC packets to that address while dialing a member key, (2) the connection needs the pinned key on the far side, so a wrong host fails the handshake, (3) dials are only ever started for members by the host (`Ctx::dial`), never for a discovered id, (4) a non-member that finds us is refused at the handshake. The remaining cost is a few UDP datagrams to an address a LAN neighbour chose, and a delayed dial if it floods wrong addresses; typed and learned addresses are tried alongside.
- `status`: no change; `connection: Direct` already tells a LAN link from a relay.

**Tests (red first)**

| Test | Red seen |
|---|---|
| `members_find_each_other_over_mdns_with_no_address` (`connect(key, &[])`) | yes, before wiring: "No addressing information available" |
| `an_mdns_device_that_is_not_a_member_is_refused_and_never_dialed` | negative control: handshake hook forced to accept -> red ("must close the connection at the handshake"); restored, `cmp` identical. It passed vacuously before wiring (nothing could connect), so the control is the evidence |
| e2e `devices_with_no_address_typed_find_each_other_over_mdns` and the new `:5353` assertion in `disabling_sync_closes_the_endpoint` | yes: with mDNS forced off both red (60 s timeout; no 5353 socket); restored |

Reliability: the two unit tests 10 of 10. mDNS between two endpoints of one host works (multicast loopback is on), so no `#[ignore]`.

**Found on the way:** with mDNS on in the host unit tests `a_panicking_job_does_not_wedge_the_queue` failed 2 of 12 runs; with a pinned bind turning mDNS off, 0 of 12 and 0 of 10 below.

**Numbers (final tree)**

| Check | Result |
|---|---|
| `cargo test -p muyad --lib sync_` x10 | 10 of 10 green, 49 passed each (was 46; the 2 new mDNS tests plus one earlier test not counted in the previous total), 0 failures |
| `--test vault_sync` | 21 passed (20 + 1 new) |
| `--test notes_sync_rpc` | 6 passed |
| `cargo test -p muya-core --lib vault_sync` | 146 passed (unchanged; run before the last `sync_host.rs` edit, which is in muyad only) |
| `cargo build -p muyad` | ok |
| `licence-check` | 542 -> 548 components, 0 copyleft, 0 unknown |
| release `muyad` | 46,267,088 -> 47,955,376 bytes (+1.69 MB, +3.6%); the "before" file was the release binary already on disk (built before this task) |

Open: checklist above (real hardware), macOS prompt behaviour, mDNS across a real router or VLAN (multicast often does not cross them; falls back to typed or learned addresses).

## P2 Task 11 review fixes (2026-12-20)

| # | Item | Result |
|---|---|---|
| 1 | mDNS failure must not stop sync | Fixed. `SyncNet::bind` builds the endpoint with mDNS, and on failure builds it again without; `SyncNet::lan_discovery()` says which. The host writes one `notes_sync.lan_discovery` audit line (outcome `failed`, reason `mdns_unavailable`). No `status` field: the audit line and the accessor were the cheaper places |
| 2 | 10 s lookup delay | Verified, bounded. Crate `MIN_LOOKUP_DURATION` = 10 s; measured `connect` to an unanswering id with no address: **10.00 s** (error "No addressing information available"). Now bounded to `LOOKUP_WAIT` = 4 s, measured **4.00 s**, error "no answer on the local network", which takes the existing `Unreachable` path and its backoff. Jobs are serial, so a reachable member queued behind such a member waits those 4 s once (measured 4.03 s at host level; was 10.04 s): bounded, not removed. Tick-driven rounds skip a member in backoff; only an explicit `sync_now` retries it at once |
| 3 | Production path untested at host level | Fixed. `opts.mdns &= bind.is_none()` is gone: `Env.mdns: Option<String>` (production `Some("muya-notes")`, unit harnesses `None`, one comment says why). New host tests with mDNS on: `with_lan_discovery_on_an_unreachable_member_does_not_hold_a_reachable_one`, `a_non_member_on_the_lan_is_never_dialed`, `a_failing_lan_discovery_setup_does_not_stop_sync`. `a_panicking_job_does_not_wedge_the_queue` now waits for `last_error` to leave the crashed marker, 30 s deadline, and runs with mDNS on when the machine has a multicast interface |
| 4 | Tests without multicast | Fixed. mDNS tests skip with a printed `SKIPPED <test>: <reason>` when there is no up multicast IPv4 interface (`getifaddrs`) or discovery reports off (net level: `lan_discovery()`; e2e: the audit line). The non-member net test now asserts the handshake refusal reason ("not in group") and zero served requests, and was renamed `a_device_found_over_mdns_that_is_not_a_member_is_refused_at_the_handshake`; "never dialed" is proven at host level. `:5353` assertion in `disabling_sync_closes_the_endpoint` is conditional the same way |
| 5 | PRD 6.8 privacy text | Done (a)-(d); the separate-opt-in-switch question is marked OPEN for the operator, nothing implemented |
| 6 | AC12 / 6.8 wording | Reworded. **Path taken: accepted residual risk.** iroh 1.7 has no hook for looked-up addresses: `AddrFilter` / the crate's `addr_filter` filter what we publish; `AddressLookup::resolve` could be wrapped, but filtering its stream needs the `Stream` trait, i.e. `n0-future` as a direct dependency (rule: no new dependencies) |
| 7 | Import order | Done |

**Red evidence**

| Test | Red |
|---|---|
| `a_failing_mdns_setup_leaves_a_working_endpoint_without_discovery` (80-char service name, a real swarm-discovery failure) | before the fallback: `bind` returned "iroh endpoint: Failed to create an address lookup service" |
| `a_member_that_never_answers_is_given_up_on_quickly` | before the bound: 10.002 s against the 6 s limit |
| host `with_lan_discovery_on_an_unreachable_member_does_not_hold_a_reachable_one` | with `LOOKUP_WAIT` set to 15 s (the crate's 10 s then ends the dial): "the reachable member waited 10.036 s behind the ghost"; restored |
| `a_device_found_over_mdns_that_is_not_a_member_...` negative control | handshake hook forced to accept: "a must close the connection at the handshake: Elapsed"; restored, `cmp` identical |
| host `a_failing_lan_discovery_setup_does_not_stop_sync` | not run red on its own (no `git stash`): the same failing `bind` was red at net level, and `enable` would have failed on `start` |

The host-level non-member test has a positive control (the member in the same window is dialed) but no negative control of its own.

**Found on the way:** a 4 s bound can end before a busy LAN answered (10 parallel mDNS tests on one multicast group: 1 failure in 10 runs, "no answer on the local network"). The net tests dial through `connect_by_lan` (up to 3 attempts; discovery runs on in the background). In the product the backoff is the retry. `tests/notes_sync_rpc.rs` needed `mdns: None` for the new `Env` field (outside the listed scope; compile only).

**Numbers**

| Check | Result |
|---|---|
| `cargo test -p muyad --lib sync_` x10 | 0 failed of 10 (54 passed each). An earlier run of the same tree before `connect_by_lan` failed 1 of 10 (see above) |
| `--test vault_sync` | 21 passed (mDNS e2e ran, not skipped) |
| `--test notes_sync_rpc` | 6 passed |
| `cargo test -p muya-core --lib vault_sync` | 146 passed |
| `cargo build -p muyad` | ok |
| `licence-check` | 548 components, 0 copyleft, 0 unknown |

Not verified: macOS Local Network prompt, a LAN without multicast (the fallback is tested with a failing service name, not with a real multicast-less network), a router or VLAN boundary.

## P2 Task 11 — discovery opt-in and address filter (2026-12-20)

**Fix A: LAN discovery is an opt-in, default off.** `SyncConfig.lan_discovery` (`#[serde(default)]`, false); `lan_service()` in `sync_host.rs` returns the mDNS service name only when `enabled && network == Local && lan_discovery`; a change while running rebuilds the endpoint (`fresh` in `set_config`); `notes_sync.set_config` takes `lan_discovery` (bool); `notes_sync.status` reports `lan_discovery` and `lan_discovery_running`. `NetOptions::new` no longer sets mDNS. PRD 6.8 / AC12: the OPEN question is closed (opt-in, with the reason).

**Fix B: mDNS addresses are filtered.** `iroh::address_lookup::AddressLookup` is a public trait, so a wrapper was possible: `LanOnly<T>` / `LanOnlyBuilder<B>` in `sync_net.rs` forward `publish` untouched and filter what `resolve` yields; an item with no address left is dropped. `learnable()` / `private()` moved to `sync_net.rs` (`pub(crate)`) and `PeerBook` imports them. New direct dependency `n0-future = "0.3.2"` (the version already locked; `Cargo.lock` gains one line, the muyad entry). Consequence (PRD): discovery finds peers only on private IPv4, CGNAT or IPv6 ULA; a LAN with only global IPv6 needs a typed address. Remaining risk: another *private* address announced for a member's key.

**Red evidence**

| Test | Red |
|---|---|
| `lan_discovery_is_off_by_default_and_a_file_without_the_field_loads_off` (muya-core) | before the field existed: E0609 no field `lan_discovery` (compile error, not a behaviour failure) |
| `mdns_is_used_only_when_enabled_local_and_asked_for` | `lan_service` reverted to "Local implies on": `default: off` left `Some("muya-notes")`, right `None` |
| e2e `disabling_sync_closes_the_endpoint` (no `:5353` by default) | same revert: the daemon held `UDP *:5353` (IPv4 and IPv6) |
| e2e `lan_discovery_switch_opens_and_closes_the_mdns_socket` | same revert: status said `lan_discovery:false, lan_discovery_running:true` |
| `the_lookup_wrapper_keeps_only_private_learnable_addresses`, `an_item_with_only_bad_addresses_is_dropped` | negative control, `lan_addr` forced to `true`: all ten addresses came out; the bad-only item was kept. Restored, `cmp` identical |
| `lan_discovery_is_a_known_bool_field_and_off_by_default` (rpc) | not run red on its own (the field was added to the handler in the same step as the test run) |
| "`Network::Any` + `lan_discovery: true` -> no mDNS" | unit-level only (`lan_service`), no endpoint is built: an `Any` endpoint would contact n0's servers |

**Existing tests changed:** mDNS e2e (`devices_with_no_address_typed_find_each_other_over_mdns`) uses `enable_lan`; host tests' `enable` sets `lan_discovery: true` (inert where the harness `Env.mdns` is `None`); the net-level mDNS nodes bind every interface (loopback would now be filtered) and `multicast_interface()` also needs a private IPv4 address on that interface. "Connect by typed address still works with the default config" is covered by every e2e test (`join` types loopback addresses and all run with discovery off).

**Found on the way:** while moving the mDNS net nodes to an unpinned bind, `members_find_each_other_over_mdns_with_no_address` and the non-member test failed 3 times in a row (the item arrived, the dial answered nothing in 4 s), even with the filter forced open; then 0 failures in 12 runs of the same code. Cause not found; watch it.

| Check | Result |
|---|---|
| `cargo test -p muyad --lib sync_` x10 | 0 failed of 10 (57 passed each) |
| `--test vault_sync` | 22 passed (21 + the switch test; mDNS e2e ran, not skipped) |
| `--test notes_sync_rpc` | 7 passed |
| `cargo test -p muya-core --lib vault_sync` | 147 passed |
| `cargo build -p muyad` | ok |
| `licence-check` | 548 components, 0 copyleft, 0 unknown |

## P3 results — Swift panel (2026-12-21)

Commits: plan, `DeviceStatus.addrs`, tasks 1-2 (types, text rules, service), tasks 3-5 (panel, device rows,
delete review, app wiring), task 6 (this entry: `verify-vault-sync.sh`, the stale-status fix).

| Check | Result |
|---|---|
| `bash app/build.sh` | 0 warnings, 0 errors |
| `bash app/build.sh test` | 567 tests, 0 failures |
| `cargo test -p muyad --lib sync_` | 59 passed |
| `cargo test -p muyad --test notes_sync_rpc` | 7 passed |
| `cargo test -p muyad --test vault_sync` | 22 passed |
| `bash app/verify-vault-sync.sh` x3 in a row (final script) | 54 passed, 0 failed, each run |
| Dark and light screenshots (`screencapture -l`, kept out of the repo: they show real interface addresses) | looked at, both fine |
| Leftovers after the runs | no `muya-vs` / `muya-dev` process, no `/tmp/muya-vs.*` |

`verify-vault-sync.sh` starts two dev stacks at once (own `TMPDIR`, `HOME`, sockets, bridge socket), pairs
them over loopback with `rpc-json bridge.*`, and drives every sync action through the panel's `notes-sync-*`
debug commands. `run-dev.sh` gained `MUYA_DEV_HOME_SEED` (copy a directory into the throwaway HOME before
the daemons start); nothing changes when it is unset.

### Product bug found by the script and fixed (daemon)

`muyad` answered `set_config`, `set_device`, `sync_now` and `confirm_deletes` before it published the new
status, so a status read right after an acknowledged write could be the old one. The panel builds its next
write from that read: a device switched on and then given an address was silently switched off again, about
one run in three. `Actor::handle` now publishes before it replies. Test first:
`status_read_after_a_write_shows_the_write`. This is a daemon change inside P3, against the plan's rule;
reported to the operator.

### Negative controls (disabled -> red -> restored, file diffed identical)

| Disabled | Result |
|---|---|
| `publish()` before the `set_device` reply | `status_read_after_a_write_shows_the_write` fails |
| `confirmDeletes` call in the review dialog | row 8 fails (files stay, nothing in version history, Waiting stays) |
| `notes-sync-changed` subscription in the panel | row 3 fails (rows stay offline), later rows follow |
| `notesSync?.appActive()` in `applicationDidBecomeActive` | row 5 fails: the claim stays with A |

### Script changes after the independent review

- Pairing: an empty key now stops the run (an empty prefix made every later match pass).
- Counts are compared exactly (`wait_eq`, `expect_eq`), not as substrings.
- Row 5 first proved nothing: an edit on B claims the group by itself, so the row passed with the
  `app_active` wiring removed. It now changes no file on B and only posts the activation.
- Row 5 used `app-activate`, which brings the test app to the front. One run lost both panels there, most
  likely to a keystroke of whoever was at the Mac (not proven). It now uses `notes-sync-activated`, which
  posts `didBecomeActive` to the delegate without taking focus.
- Row 6: A stays Realtime and B is Manual, so the hold is B ignoring A's change notice (with both Manual it
  held for any reason).

### Deviations from the plan

- Row 6: "Sync now" on A does not hand A's note to B. A round only pulls, and a Manual device ignores a
  peer's change notice, so the note arrives on B's own "Sync now". The script records this as an info line.
  Whether "Sync now" should also ask the peers to pull is an open operator decision.
- Row 10 re-enables the device first (row 9 had cut the pair), proves a file flows, then switches sync off.
- `tasks/todo.md` does not exist in this repository; nothing was written there.

### Not verified

- Two real Macs: the checklist above is unfilled. Sleep and wake, Wi-Fi change, `Any network`, the macOS
  Local Network prompt.
- A real change of window focus by a person (the activation is posted).
- The default device name taken from the host name (the script sets `mac-a` / `mac-b` at once).
- `cargo test --workspace` against the base branch (AC15's second half).
- Low findings left open: Esc drops queued writes; an address field is not normalised when its commit is
  refused; the status error can overwrite the daemon's sentence when write and reload both fail; row 10's
  6 s hold proves the watcher path, not the interval tick; `free_port_pair` can lose its port to another
  process.

## Two-way "Sync now" (2026-12-21, operator decision)

"Sync now" on a Mac pulls from every group member, as before, and now also asks each of them to pull from
this Mac at once, whatever their mode. New wire request `PullNow`; `Changed` keeps its meaning (Realtime
only). The receiver passes it through the same gates as `Changed` (group member, not blocked, vault not
refused, sync on); it skips a refused peer and a peer whose mass delete waits for review. It bypasses the
retry backoff, as a claim does. An older build drops the unknown request and is treated as unreachable.

| Check | Result |
|---|---|
| `cargo test -p muyad --lib sync_` | 65 passed |
| `cargo test -p muyad --test notes_sync_rpc` | 7 passed |
| `cargo test -p muyad --test vault_sync` | 27 passed |
| `cargo test -p muya-core --lib vault_sync` | 147 passed |
| `confirm_deletes_is_bound_to_the_count_that_was_shown` x10 | 0 failed |
| `bash app/verify-vault-sync.sh` (row 6: B in Manual gets A's note on A's Sync now) | 54 passed, 0 failed |

Negative controls (agent's runs): the `needs_confirm` check removed -> the held mass-delete test fails; the
`run.is_some()` guard removed -> the sync-off unit test fails; the receive counter removed -> the positive
test fails. `confirm_deletes_is_bound_to_the_count_that_was_shown` became flaky (1 failure in my first run):
B's Sync now makes A pull, and the test deleted on A before that round; it now waits for it.

Not done: a rate limit for `PullNow` (a group member can make this Mac pull as often as it asks); a run
against a real older build.
