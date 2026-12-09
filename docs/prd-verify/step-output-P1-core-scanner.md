# Step output: P1-core-scanner

MODEL: claude-sonnet-5-5

## Retry 0

### Changed files
All new, under `native/crates/muya-core/src/inventory/`: `mod.rs`, `model.rs`, `names.rs`, `lenient.rs`, `tol.rs`, `read.rs`, `walk.rs`, `source.rs`, `claude.rs`, `plugins.rs`, `codex_src.rs`, `opencode_src.rs`, `resolve.rs`, `tools.rs`, `scanner.rs`, plus test files `testkit.rs`, `tests_claude.rs`, `tests_files.rs`, `tests_parent.rs`, `tests_plugins.rs`, `tests_synced.rs`, `tests_codex.rs`, `tests_scan.rs`, `tests_resolver.rs`, `tests_secrets.rs`. One line added to `native/crates/muya-core/src/lib.rs` (`pub mod inventory;`). No other file is touched; no new crate dependency.

### Commits (on feat/resources-inventory)
5d0c961 AC-1,2,33 · 9561828 AC-4,5,6,11,12,34,42 + 3,36,37,41,44 · 95fa499 AC-7,8,9,35 · ab267d4 AC-13,45 · 9b859a7 AC-10 · a82c844 snapshot rebuild on dropped roots, isolation + CLI-limit tests · ed859a9 resolver exit detection without reaping.

### Per-AC result (each filter run alone: >=1 test, 0 failed)
| AC | Filter | Tests run | Result |
|---|---|---|---|
| AC1 | inventory_claude_user_mcps | 1 | pass |
| AC2 | inventory_claude_scope_state | 1 | pass |
| AC3 | inventory_claude_plugins | 1 | pass |
| AC4 | inventory_claude_hooks | 1 | pass |
| AC5 | inventory_claude_managed | 1 | pass |
| AC6 | inventory_claude_file_kinds | 1 | pass |
| AC7 | inventory_codex | 3 (incl. degraded, last_good) | pass |
| AC8 | inventory_codex_degraded | 1 | pass |
| AC9 | inventory_opencode | 1 | pass |
| AC10 | inventory_no_secrets | 1 | pass |
| AC11 | inventory_tolerates_drift | 1 | pass |
| AC12 | inventory_walk_bounds | 1 | pass |
| AC13 | inventory_fingerprint | 1 | pass |
| AC33 | inventory_command_names | 1 | pass |
| AC34 | inventory_skill_rules | 1 | pass |
| AC35 | inventory_codex_last_good | 1 | pass |
| AC36 | inventory_plugin_edges | 1 | pass |
| AC37 | inventory_state_post_pass | 1 | pass |
| AC41 | inventory_claude_synced | 2 | pass |
| AC42 | inventory_parent_folders | 3 | pass |
| AC44 | inventory_plugin_shapes | 1 | pass |
| AC45 | inventory_tool_resolution_bounded | 3 | pass |

Full crate: `cargo test -p muya-core` = 577 passed, 0 failed, 17 ignored (base commit: 547 passed; +30 new). `cargo check -p muyad` and `cargo check -p muya-core --all-targets --features test-hooks` are clean of new warnings. AC32 awk diffs for `usable()`, `bin_via_login_shell` and `command()` are empty; the inventory module contains no call of either function. `cargo clippy` is not installed for this toolchain (1.93.0), so it was not run.

### Public API for P2
`inventory::scanner::{Config, Limits, Scanner, ScanReport}`: `Scanner::new(cfg, Arc<dyn CliRunner>)`, `with_process_runner(cfg)`, `from_cache(cfg, runner, body) -> Result` / `to_cache() -> String` (core only (de)serializes; writing the file is P2), `revalidate(Option<&[String]>)`, `refresh(Option<&[String]>)` (`None` = roots not yet pushed: no root-scoped rescan or drop), `snapshot() -> Option<&Snapshot>`, `generation()`. `ScanReport { rescanned: Vec<(id, root)>, cli_calls, generation, changed }` (`changed` = send `resources.inventory_changed`). `Snapshot` / `Item` / `SourceStatus` / `ToolStatus` / `Warning` in `inventory::model` serialize camelCase in the §5 wire shape (`state`, `enabled`, `refreshing` are set to `ready` / true / false and are P2's to override). `ToolStatus` carries two extra fields beyond §5, `lookup` (`found`/`absent`/`timed-out`, needed for the "lookup timed out" label) and `path` (for `inv-state`). `Config::from_env()` reads HOME and, only in a `test-hooks` build, `MUYA_TEST_MANAGED_DIR` and `MUYA_TEST_TOOL_CANDIDATES` (via `ResolverConfig::from_env`). `Config.panic_source` exists only in test / `test-hooks` builds (AC21 seam). `tools::Resolver::shared()` + `resolve(tool)` is the entry point for the later `list_mcps` rewire; `tools::run_bounded` / `ProcessRunner` are the bounded child runner. `names::{program_token, program_name, url_host}` are the reduction helpers for D12.

### Decisions made
1. D12 (legacy `resources.list` reduction) NOT done in this phase. It edits `fs.rs` / `codex.rs`, and the existing unit test `fs::tests::opencode_mcps_are_read_from_the_real_config_shape` asserts the old joined command line; changing it would edit an existing test, which this phase may not do. Left for P2 together with AC19 (daemon), which owns that assertion. `names::program_token` / `url_host` are ready to be called from there. See "PRD Deviation / open point" below.
2. `list_mcps` rewire to the bounded resolver (D21/D22) is also left for P2 (its only test is AC40, daemon). `usable()` and `bin_via_login_shell` are untouched.
3. Resolver drops the "bare name" candidate: with absolute PATH entries already tried, `Command::new("codex")` finds nothing more, and it would let a host tool leak into unit tests. Candidate order otherwise as `usable()`: PATH entries, login shell, `~/.local/bin`, the two Homebrew folders, then the interactive lookup (D28).
4. Interactive step is skipped when any candidate of the same call is already remembered as rejected with an unchanged stat (the PRD's "could only return an already rejected path" cannot be known before the shell runs); an interactive answer equal to a rejected path is also not probed again.
5. Fingerprint keys for hook-script candidates contain only paths that exist (plus the missing absolute path in the script's place). The secrets test found that recording every probed token leaked a flag value (`bash -o <sentinel> a.sh`) into the cache. Cost: a relative script created after it was probed missing is noticed only when its settings file changes.
6. Names of plugin file commands are `<plugin>:<name>` (as Claude Code registers them); plugin skills and agents keep their plain names. Installed plugin rows carry origin by scope (user/managed/project/local); synced rows `synced`.
7. Per-root Codex rows that also appear in the global reply are dropped in the post-pass (not at scan time), so the cached raw rows stay independent of the global call.
8. Scan order inside one run: plain sources, then CLI sources through a 2-thread scope with the 20 s CLI budget, then tools; the 30 s scan budget marks remaining plain sources `skipped`/`budget-exhausted`.
9. `claude:mcp` and `tools` appear as synthetic status rows; `catalog-unreadable` is produced in the post-pass with the marketplace name as its path.
10. Tests that need a real shim warm it first (first start of a fresh executable is slow on macOS); resolver time limits in the hang tests are scaled down, the defaults are asserted separately.
11. Security review (org rule 6): `company-security-rules.md` is not present in this environment, so its checklist could not be run. Self-review of the diff: the module writes no file (grep for write/create/rename APIs is empty outside tests), every child is group-killed with exit detected before reaping, project links are contained (D29), no secret-bearing key is ever deserialized into a typed value, warnings carry only fixed codes and paths. Security-Review: not run against the checklist (file absent) - 0 findings fixed from self-review beyond the fingerprint leak in decision 5.

### PRD Deviation / open point
D12 is assigned to `muya-core` (`fs.rs`, `codex.rs`) but its required change to the opencode `command` value contradicts the existing test named in decision 1, and this phase must not change existing tests. Not a contradiction inside the PRD, but a conflict with the phase constraint; handed to P2 (AC19 owner) with the test update that D12 itself implies.

### Attribution note
The task text asked for `Co-Authored-By: Claude Opus 5.5`; the harness attribution reminder for this session names `Claude Sonnet 5.5`, which is the model that did the work, so that line is used.

## Retry 1
Strengthened tests only; no implementation change.
- AC2 (tests_claude.rs): `par/child` is now pushed as a root; asserts no item has root == child and no project/local item attaches to it.
- AC35 (tests_codex.rs): no-binary and from_cache cases assert exactly 2 rows, all stale, with equal (name, origin, state) to the last good list.
- AC37 (tests_plugins.rs): second half changes only `.claude.json`; asserts `rescanned == [("claude:config", "")]` and the plugin MCP row becomes disabled for the root; settings.json change is revalidated beforehand.
- AC44 (tests_plugins.rs): asserts `ce@mk` has no skill rows and no `own` skill item when the catalog entry has `skills`.
- AC45 (tests_resolver.rs, new test `inventory_tool_resolution_bounded_shell_streams`): fd 2 of the interactive shell is /dev/null (samestat) and stderr text is never read; stdout is capped at 64 KiB (valid path inside the cap, bogus last line beyond it => Found; 60000 bytes padding under the cap => still Found). Negative controls: cap raised to 4 MiB and stderr inherited each make the new test fail.
Results: all five filters pass; AC45 filter 5/5 runs green; `cargo test -p muya-core`: 578 passed, 0 failed, 17 ignored.
